# Holdfast

**Idle [virtax](https://virtax.dev) machines go to sleep. Their TCP connections do not notice.**

Holdfast is an add-on for a virtax worker. Give a machine the label `holdfast=on` and it is hibernated whenever it has
nothing to do, which frees its memory and processors. While it sleeps, the host answers its peers' keepalive probes
for it. The first packet that brings something new wakes it, and the conversation goes on over the same connection.
Nothing changes in the machine, in its peers or in virtax.

```
                                    hibernated alone     with Holdfast
requests answered                            5 of 10          10 of 10
resets the client got                              1                 0
its one connection                              lost              kept
first answer after the sleep                   never            0.22 s
```

That is the output of `holdfast demo`, which you can run on your own cluster. The
[replay](https://holdfast-replay.vercel.app) shows the same run in the browser, packet by packet; its source is in
[`replay/`](replay/). The [video](https://youtu.be/Qy0Q6eUzqm4) (under three minutes) shows Holdfast with a Redis client
in a real terminal.

## Why

virtax hibernates a machine in a fraction of a second and wakes it as fast. A machine that others hold connections to
cannot use that. While it sleeps, its address belongs to nobody, so a packet sent to it from its own network is taken
for one to the outside and leaves the worker. Where this was tested, a capture on every card shows it go out on `eth0`
and a reset come back in there, and the connection was gone before the machine could wake. virtax wakes machines for new
connections that come through a host with `--wakes`; for connections that exist already, and for traffic between
machines, nothing does.

## Try it

You need a virtax cluster with one worker, and on that worker: Linux 6.17 or later, which virtax itself asks for,
systemd 254 or later, root, Rust 1.100, `clang`, `libbpf-dev`, and `tcpdump` for the demo. On Ubuntu or Debian:

```sh
sudo apt install build-essential clang libbpf-dev tcpdump
git clone https://github.com/GGGODLIN/holdfast && cd holdfast
cargo build --release

export VIRTAX_API=…  VIRTAX_API_KEY=…            # as for vx
sudo --preserve-env=VIRTAX_API,VIRTAX_API_KEY target/release/holdfast start --idle 20
sudo target/release/holdfast demo                 # about two minutes; removes what it makes
```

| | |
|---|---|
| `holdfast start [--idle SECONDS]` | checks the worker, says what is missing, then runs as a service |
| `vx machine update MACHINE --label holdfast=on` | has Holdfast keep a machine; without the label it is woken and left awake |
| `holdfast status` | every machine it keeps: asleep or awake, and why |
| `holdfast demo [--record FILE]` | one conversation, with and without Holdfast |
| `holdfast remove` | wakes every machine it put to sleep, then leaves nothing behind |

`holdfast` stands for `sudo target/release/holdfast` here; it is not put on the `PATH`. `start` also needs
`--preserve-env=VIRTAX_API,VIRTAX_API_KEY` after `sudo`, as above.

`start` copies the program to `/usr/local/lib/holdfast` and keeps the address and key of the API in
`/etc/holdfast/environment`, readable by root alone. `remove` deletes both.

## How it works

**In the packet path.** A small eBPF program sits on every machine's tap, in front of virtax's own (tcx programs stand
in line; virtax puts its own last). For each connection of a managed machine it keeps the sequence numbers, window and
timestamps that passed. Once the machine is told to sleep, each packet for it is judged:

| the packet | what becomes of it |
|---|---|
| is a keepalive probe: at most one byte, and one the machine has acknowledged | answered with what the machine last sent: never more than it acknowledged itself |
| brings data, a close, a reset, a further acknowledgement, another window, or anything odd | held, and the machine is woken; TCP sends data and a close again |
| repeats a bare acknowledgement | held |

None of them goes on to any other device of the worker. That rule is one C header, [`src/bpf/rule.h`](src/bpf/rule.h),
with no map, clock or helper in it. The kernel program and the tests compile the same file.

**When it sleeps.** All of this has to hold for the whole idle time: no data on any connection; on each, the machine has
sent something since it was last sent something; every connection the machine lists itself is one that both sides were
seen on; its processors, and its waiting for disks, at 5% or less, in whole percents. The storage pool must also have
room for its memory: hibernation stalls half way when it has not. If in doubt, the machine stays awake, and `holdfast
status` says why.

**The hard moment** is falling asleep. virtax refuses a wake until the machine rests, and a request may arrive before,
between or after any two steps. What must survive the daemon is on disk or in the kernel; what it holds in memory, such
as how long a machine was idle, the next one finds out anew. One function that remembers nothing,
[`src/life.rs`](src/life.rs), decides the next step from what is so now. So it may be killed at any time: the packet
program goes on answering, and the next daemon decides as the last would have. If systemd gives the daemon up, everyone
is woken.

## How it was tested

Whether a request was answered and a connection lived is judged by what the client reads from its one socket, and by a
packet capture. What Holdfast says serves to count wakes, and to check what it tells its user.

One run of everything, on one version, 28 tests on real machines and none failed:

| what was done | what came of it |
|---|---|
| a request to a sleeping machine, 100 times | 100 answered, 0.18 to 0.26 s from request to answer |
| a request within a second before or after the order to sleep, 200 times | 200 answered; 100 of them the machine had taken before it slept |
| asleep for ten minutes, two clients probing every 5 s | nobody woken, both connections kept; a third, that nobody answered for, timed out |
| five machines asleep at once, each asked at the same moment | all answered |
| eight connections asking one sleeping machine at once | all answered, woken once |
| the daemon killed while machines sleep, and while it puts one to sleep | the next request is answered |
| the daemon unable to come back | systemd has every machine woken |
| `holdfast remove` | every machine it put to sleep awake; no program, map, unit or file left |


- **The rule** is checked on 60,000 random conversations against a reference that keeps places in the stream as 64-bit
  numbers that never wrap, and a peer that takes a segment or not as RFC 9293 and RFC 7323 have it.
- **The decision** is run through every state that can be reached with two requests, two crashes, two failures, a user
  who hibernates and wakes the machine too, and Holdfast being removed at any moment: about 180,000. The model of virtax behind it is written down at the top of
  [`every_order.rs`](src/life/every_order.rs), and holds no more than it says.
- **The tests themselves** are checked by [`tests/mutants.py`](tests/mutants.py), which breaks the rule and the decision
  in 16 ways and expects the right test to notice each.

```sh
cargo test                       # seconds, no cluster
tests/cluster/all.sh             # about 40 minutes, on a worker made for it
```

Run the second only on a single-node cluster that nobody else uses, with `VIRTAX_API` and `VIRTAX_API_KEY` set. It stops
and starts virtax's worker and control services, breaks Holdfast's own files on purpose, and needs `python3`, `vx`,
`tcpdump`, `bpftool` and `nft`, and `sudo` without a password.

**Where.** virtax 0.1.18 as released, on Ubuntu 26.04 under WSL 2 on a desktop, so in a virtual machine two levels deep.
The kernel is Microsoft's 6.18 for WSL, built with the one option more that virtax's host module asks for. Times are
those of that setting. The virtual processors were kept from halting (`idle=poll`): when they halted, plain Python
programs went wrong on that computer, with no virtax on it. So before and after each part of the run the machine was
checked with such a program; it was right every time, and the kernel logged no fault.

## What it does not do

- One worker, IPv4, TCP, between machines on the same virtax network. A machine with a connection to the outside, or
  through a public port or a virtax host, is kept awake, not broken.
- What a machine does by its own clock waits while it sleeps. A peer that waits for a late answer, such as a blocking
  queue read, keeps it awake.
- It is servers that sleep. A machine that asked another one and has its answer looks like one that was asked and has
  not answered: data came, and none went back. It stays awake, and `holdfast status` says so.
- A connection that Holdfast never saw both sides of keeps the machine awake for as long as the machine lists it, also
  when its peer is long gone. That ends when the machine's own TCP finds out, or when the program that holds it is
  restarted.
- Only TCP wakes a machine. One that serves UDP can be taken for idle, and what is sent to it over UDP while it sleeps
  is dropped: do not label it.
- Application heartbeats carry data, so they wake it. Only TCP's own keepalives are answered for it.
- A held request waits for the peer's TCP to send it again: here about a fifth of a second in all. A peer that has been
  resending for long may wait longer.
- TCP does not send a reset again. One that is held wakes the machine, but the machine hears of the lost connection only
  when it next uses it, or when its own keepalive asks.
- Holdfast cannot tell how many requests a connection carries. A machine that has answered one of several, or a part of
  one, and then uses hardly any processor or disk for the whole idle time, can be put to sleep; the rest of the answer
  comes once something wakes it.
- Two sleeping machines are woken one after the other.
- It keeps up to 65,536 connections on a worker. A peer on the machine's network that opens very many can fill that
  table; then machines stay awake or are woken more than they need, and no connection is cut.
- virtax does not say when an order it did not answer can no longer take effect. Holdfast lets go of the machine after
  15 seconds; should such an order come through later still, that machine sleeps with nobody answering for it.
- It was never run on bare metal, on more than one worker, or with more than five machines asleep.

## What is new

All of it was written during the virtax Holiday Hackathon, from 22 December 2026 on, with the help of AI models. It
uses the [virtax Rust SDK](https://crates.io/crates/virtax) and [aya](https://aya-rs.dev); no code of virtax is in it.

Apache-2.0. The packet program and its rule are also offered under GPL-2.0, as the kernel asks of the helpers they use.
