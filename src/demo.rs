//! The same conversation twice: with a machine that is simply hibernated, and with one that Holdfast keeps.
//!
//! What it counts is what the client gets on its one connection; what the cluster and the wire say stands beside it.

use std::net::Ipv4Addr;
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::{mpsc, watch};
use tokio_stream::StreamExt;
use tokio_stream::wrappers::ReceiverStream;
use virtax::{
    Arrival, Bytes, Client, DiskId, Exec, Machine, MachineId, Net, NetworkId, Phase, RemoveDisks, Size, Typed, Written,
};

use crate::node::LABEL;

const IMAGE: &str = "mirror.gcr.io/library/python:3.14-alpine";
/// Requests before and after the sleep.
const ASKS: u32 = 5;
const ANSWER: Duration = Duration::from_secs(15);
const SERVER: &str = include_str!("demo/server.py");
const CLIENT: &str = include_str!("demo/client.py");

/// Something that happened, by the seconds since its leg began.
#[derive(Clone, Debug, Serialize)]
struct Moment {
    at: f64,
    who: &'static str,
    what: String,
}

#[derive(Clone, Debug, Serialize)]
struct Packet {
    at: f64,
    device: String,
    out: bool,
    from: String,
    to: String,
    flags: String,
    length: u32,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Outcome {
    pub asked: u32,
    pub answered: u32,
    pub resets: u32,
    /// How the connection ended, when it did.
    pub ended: Option<String>,
    /// From the first request after the sleep to its answer.
    pub first_answer: Option<f64>,
}

#[derive(Serialize)]
struct Leg {
    holdfast: bool,
    machine: String,
    client: String,
    server: String,
    outcome: Outcome,
    moments: Vec<Moment>,
    packets: Vec<Packet>,
}

#[derive(Serialize)]
struct Recording {
    recorded: u64,
    holdfast: &'static str,
    virtax: String,
    kernel: String,
    architecture: &'static str,
    legs: Vec<Leg>,
}

#[derive(Deserialize)]
struct Said {
    kind: String,
    id: Option<u32>,
    why: Option<String>,
}

/// Runs it, asleep for `asleep` each time, and writes what happened to `record` when asked to.
///
/// # Errors
///
/// What kept it from running to its end. The machines it made are removed either way.
pub async fn run(asleep: Duration, record: Option<&Path>) -> Result<()> {
    let client = Client::from_env().await.context("the control API that VIRTAX_API names")?;
    let mut made = Made { client: client.clone(), disks: Vec::new(), machines: Vec::new(), networks: Vec::new() };
    let ran = tokio::select! {
        ran = both(&client, &mut made, asleep) => ran,
        _ = tokio::signal::ctrl_c() => Err(anyhow::anyhow!("stopped by hand")),
    };
    println!("removing what this made…");
    made.remove().await;
    let recording = ran?;
    let (without, with) = (&recording.legs[0].outcome, &recording.legs[1].outcome);
    println!("\n{:<34}{:>18}{:>18}", "", "hibernated alone", "with Holdfast");
    let row = |what, one: String, other: String| println!("{what:<34}{one:>18}{other:>18}");
    let answers = |one: &Outcome| format!("{} of {}", one.answered, one.asked);
    row("requests answered", answers(without), answers(with));
    row("resets the client got", without.resets.to_string(), with.resets.to_string());
    let kept = |one: &Outcome| if one.ended.is_none() { "kept" } else { "lost" }.to_owned();
    row("its one connection", kept(without), kept(with));
    let first = |one: &Outcome| one.first_answer.map_or_else(|| "never".into(), |took| format!("{took:.2} s"));
    row("first answer after the sleep", first(without), first(with));
    if let Some(path) = record {
        std::fs::write(path, serde_json::to_vec(&recording)?).with_context(|| path.display().to_string())?;
        println!("\nwhat happened is in {}", path.display());
    }
    Ok(())
}

async fn both(client: &Client, made: &mut Made, asleep: Duration) -> Result<Recording> {
    let mut legs = Vec::new();
    for holdfast in [false, true] {
        println!("{}", if holdfast { "\nwith Holdfast:" } else { "hibernated alone:" });
        legs.push(leg(client, made, holdfast, asleep).await?);
    }
    let release = std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
    Ok(Recording {
        recorded: SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),
        holdfast: env!("CARGO_PKG_VERSION"),
        virtax: client.version().await.map(|version| version.build.to_string()).unwrap_or_default(),
        kernel: release.trim().to_owned(),
        architecture: std::env::consts::ARCH,
        legs,
    })
}

#[derive(Clone)]
struct Story {
    began: Instant,
    moments: Arc<Mutex<Vec<Moment>>>,
}

impl Story {
    fn tell(&self, who: &'static str, what: impl Into<String>) {
        let (at, what) = (self.began.elapsed().as_secs_f64(), what.into());
        println!("  {at:6.2} s  {who:<8} {what}");
        self.moments.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(Moment { at, who, what });
    }
}

async fn leg(client: &Client, made: &mut Made, holdfast: bool, asleep: Duration) -> Result<Leg> {
    let network = client.networks().create().name("holdfast-demo").await?.id;
    made.networks.push(network.clone());
    let server = made.machine(&network, ["python3", "-u", "-c", SERVER].map(String::from).to_vec()).await?;
    let asker = made.machine(&network, ["sleep", "1000000"].map(String::from).to_vec()).await?;
    let (there, here) = (address(&server)?, address(&asker)?);
    if holdfast {
        client.machine(&server.id).update().label(LABEL.0, LABEL.1).await?;
        // It is watched before its connection begins.
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
    let story = Story { began: Instant::now(), moments: Arc::default() };
    let (wire, packets) = capture(there, here)?;
    let (tell_phase, phase) = watch::channel(Phase::Running);
    let watching = tokio::spawn(follow(client.clone(), server.id.clone(), story.clone(), tell_phase));
    let mut talk = Talk::open(client, &asker.id, there, story.clone()).await?;

    for _ in 0..ASKS {
        talk.ask().await?;
    }
    if !holdfast {
        story.tell("demo", "hibernates the machine");
        client.machine(&server.id).hibernate().wait().await?;
    }
    until(phase.clone(), Phase::Hibernated).await.context("the machine did not go to sleep")?;
    tokio::time::sleep(asleep).await;
    ensure!(*phase.borrow() == Phase::Hibernated, "the machine woke though nobody needed it");
    // Alone it is woken by hand before the last one: too late for its connection.
    for _ in 0..ASKS - 1 {
        talk.ask().await?;
    }
    if !holdfast {
        story.tell("demo", "wakes the machine by hand");
        client.machine(&server.id).wake().wait().await?;
    }
    talk.ask().await?;
    tokio::time::sleep(Duration::from_millis(300)).await;
    watching.abort();
    drop(wire);
    let moments = story.moments.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
    let packets = packets.await.unwrap_or_default();
    let start = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs_f64() - story.began.elapsed().as_secs_f64();
    let packets: Vec<Packet> = packets.into_iter().map(|packet| Packet { at: packet.at - start, ..packet }).collect();
    let ends = |packet: &&Packet| packet.out && packet.flags.contains('R') && packet.to.starts_with(&here.to_string());
    let resets = packets.iter().filter(ends).count().try_into()?;
    let outcome = Outcome { resets, ..talk.outcome };
    Ok(Leg {
        holdfast,
        machine: server.id.to_string(),
        client: here.to_string(),
        server: there.to_string(),
        outcome,
        moments,
        packets,
    })
}

fn address(machine: &Machine) -> Result<Ipv4Addr> {
    let address = machine.shape.nets().find_map(|net| net.address.as_deref()).context("the machine got no address")?;
    Ok(address.parse()?)
}

/// Says each phase the cluster has the machine in.
async fn follow(client: Client, id: MachineId, story: Story, tell: watch::Sender<Phase>) {
    let mut changes = client.machine(&id).watch();
    while let Some(Ok(machine)) = changes.next().await {
        if *tell.borrow() != machine.phase {
            story.tell("cluster", format!("the machine is {}", machine.phase));
            tell.send_replace(machine.phase);
        }
    }
}

async fn until(mut phase: watch::Receiver<Phase>, wanted: Phase) -> Result<()> {
    tokio::time::timeout(Duration::from_secs(300), phase.wait_for(|now| *now == wanted)).await??;
    Ok(())
}

/// The client's one connection.
struct Talk {
    typed: mpsc::Sender<Typed>,
    heard: mpsc::Receiver<Said>,
    outcome: Outcome,
    story: Story,
}

impl Talk {
    async fn open(client: &Client, asker: &MachineId, server: Ipv4Addr, story: Story) -> Result<Self> {
        let (typed, input) = mpsc::channel(8);
        let command = ["python3", "-u", "-c", CLIENT, &server.to_string()].map(String::from);
        let mut written = client.machine(asker).exec(Exec::new(command), ReceiverStream::new(input)).await?;
        let (tell, heard) = mpsc::channel(64);
        tokio::spawn(async move {
            let mut rest = Vec::new();
            while let Some(Ok(next)) = written.next().await {
                let Written::Output(bytes) = next else { continue };
                rest.extend(bytes);
                while let Some(end) = rest.iter().position(|byte| *byte == b'\n') {
                    let line: Vec<u8> = rest.drain(..=end).collect();
                    if let Ok(said) = serde_json::from_slice(&line) {
                        let _ = tell.send(said).await;
                    }
                }
            }
        });
        let mut talk = Self { typed, heard, outcome: Outcome::default(), story };
        let first = tokio::time::timeout(ANSWER, talk.heard.recv()).await.context("the client does not connect")?;
        ensure!(first.is_some_and(|said| said.kind == "open"), "the client does not connect");
        talk.story.tell("client", "opened its connection");
        Ok(talk)
    }

    async fn ask(&mut self) -> Result<()> {
        self.outcome.asked += 1;
        let id = self.outcome.asked;
        if let Some(why) = &self.outcome.ended {
            self.story.tell("client", format!("cannot send request {id}: {why}"));
            return Ok(());
        }
        self.story.tell("client", format!("sends request {id}"));
        let sent = Instant::now();
        self.typed.send(Typed::Chunk(format!("{id}\n").into_bytes())).await.ok().context("the client is gone")?;
        loop {
            match tokio::time::timeout(ANSWER.saturating_sub(sent.elapsed()), self.heard.recv()).await {
                Ok(Some(said)) if said.kind == "reply" && said.id == Some(id) => {
                    self.outcome.answered += 1;
                    let took = sent.elapsed().as_secs_f64();
                    if id == ASKS + 1 {
                        self.outcome.first_answer = Some(took);
                    }
                    self.story.tell("client", format!("has the answer to request {id} after {took:.2} s"));
                    break;
                }
                Ok(Some(said)) if said.kind == "end" => {
                    let why = said.why.unwrap_or_else(|| "closed".into());
                    self.story.tell("client", format!("lost its connection: {why}"));
                    self.outcome.ended = Some(why);
                    break;
                }
                Ok(Some(_)) => {}
                Ok(None) => bail!("the client is gone"),
                Err(_) => {
                    self.story.tell("client", format!("has no answer to request {id} after {} s", ANSWER.as_secs()));
                    break;
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        Ok(())
    }
}

/// Every packet between the two on any device, as tcpdump has it, until its process is dropped.
fn capture(one: Ipv4Addr, other: Ipv4Addr) -> Result<(tokio::process::Child, tokio::task::JoinHandle<Vec<Packet>>)> {
    let mut tcpdump = tokio::process::Command::new("tcpdump")
        .args([
            "-i",
            "any",
            "-nn",
            "-l",
            "-tt",
            "tcp",
            "and",
            "host",
            &one.to_string(),
            "and",
            "host",
            &other.to_string(),
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .context("tcpdump does not run: install it")?;
    let mut lines = BufReader::new(tcpdump.stdout.take().context("no output")?).lines();
    let reading = tokio::spawn(async move {
        let mut packets = Vec::new();
        while let Ok(Some(line)) = lines.next_line().await {
            packets.extend(packet(&line));
        }
        packets
    });
    Ok((tcpdump, reading))
}

fn packet(line: &str) -> Option<Packet> {
    // 1797954.12 virtax-x1 In  IP 10.64.0.4.52954 > 10.64.0.3.9000: Flags [P.], seq 1:24, ack 1, …, length 23
    let mut words = line.split_whitespace();
    let (at, device, way) = (words.next()?.parse().ok()?, words.next()?, words.next()?);
    let (_, from, _, to) = (words.next()?, words.next()?, words.next()?, words.next()?);
    let flags = line.split_once("Flags [")?.1.split_once(']')?.0;
    let length = line.rsplit_once("length ")?.1.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()?;
    Some(Packet {
        at,
        device: device.into(),
        out: way == "Out",
        from: from.into(),
        to: to.trim_end_matches(':').into(),
        flags: flags.into(),
        length,
    })
}

struct Made {
    client: Client,
    disks: Vec<DiskId>,
    machines: Vec<MachineId>,
    networks: Vec<NetworkId>,
}

impl Made {
    async fn machine(&mut self, network: &NetworkId, args: Vec<String>) -> Result<Machine> {
        let disk = self.client.disks().from_image(IMAGE).name("holdfast-demo").await?;
        self.disks.push(disk.id.clone());
        self.client.disk(&disk.id).ready().await?;
        let new = self.client.machines().create_oci(&disk.id, Size::new(1, Bytes::mib(256)));
        let machine = new.name("holdfast-demo").net(Net::new("eth0", network)).args(args).await?;
        self.machines.push(machine.id.clone());
        match self.client.machine(&machine.id).start().wait().await {
            Ok(Arrival::Arrived(machine)) => Ok(machine),
            Ok(other) => bail!("a machine did not start: {:?}", other.machine().waiting),
            // It is on its way since it was made.
            Err(_) => Ok(self.client.machine(&machine.id).until(Phase::Running).await?),
        }
    }

    async fn remove(&self) {
        for id in &self.machines {
            let machine = self.client.machine(id);
            let _ = machine.stop().force().wait().await;
            if let Err(why) = machine.remove().disks(RemoveDisks::All).await {
                eprintln!("{id} is still there: {why}");
            }
        }
        for id in &self.disks {
            // Most went with their machine.
            let _ = self.client.disk(id).remove().await;
        }
        for id in &self.networks {
            if let Err(why) = self.client.network(id).remove().await {
                eprintln!("{id} is still there: {why}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_reads_what_tcpdump_writes() {
        let line = "1797953379.013554 virtax-x60f6786 In  IP 10.64.0.4.52954 > 10.64.0.3.9000: Flags [P.], seq 1:24, ack 1, win 507, options [nop,nop,TS val 3928307320 ecr 1979096154], length 23";
        let packet = packet(line).unwrap();
        assert_eq!((packet.device.as_str(), packet.out, packet.length), ("virtax-x60f6786", false, 23));
        assert_eq!((packet.from.as_str(), packet.to.as_str()), ("10.64.0.4.52954", "10.64.0.3.9000"));
        assert_eq!((packet.at, packet.flags.as_str()), (1797953379.013554, "P."));
        assert!(super::packet("tcpdump: listening on any").is_none());
    }
}
