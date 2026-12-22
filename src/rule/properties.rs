//! What must hold for every packet, tried on conversations made up at random.
//!
//! The judge of right and wrong here knows nothing of the rule: it keeps places in the byte streams as 64-bit
//! numbers that never go round, and a peer that takes a segment or not as RFC 9293 and RFC 7323 have it.

use proptest::prelude::*;

use super::*;

/// One step of a conversation; the numbers say how much of what is possible is taken, in 1/255ths.
#[derive(Clone, Copy, Debug)]
enum Step {
    MachineSends { length: u16, acknowledges: u8 },
    MachineRepeats { back: u8, acknowledges: u8 },
    MachineProbes,
    PeerSends { length: u16, acknowledges: u8 },
    PeerRepeats { back: u8 },
    MachineWindow(u16),
    PeerWindow(u16),
}

/// Both ends, by what really passed between them.
#[derive(Clone, Debug)]
struct Truth {
    /// Where the machine's stream has come to, and the peer's.
    machine: u64,
    peer: u64,
    /// The furthest each has acknowledged of the other's.
    machine_acknowledged: u64,
    peer_acknowledged: u64,
    machine_window: u16,
    peer_window: u16,
    stamps: bool,
    clock: u32,
    machine_stamp: u32,
    record: Connection,
}

/// How a connection comes to be known.
#[derive(Clone, Copy, Debug)]
enum Opening {
    Peer,
    Machine,
    /// It was there before anyone watched.
    Before,
}

fn part(of: u64, share: u8) -> u64 {
    of * u64::from(share) / 255
}

fn wire(place: u64) -> u32 {
    place as u32
}

impl Truth {
    fn new(machine: u64, peer: u64, stamps: bool, clock: u32, opening: Opening, before: Connection) -> Self {
        let mut new = Self {
            machine,
            peer,
            machine_acknowledged: peer,
            peer_acknowledged: machine,
            machine_window: 500,
            peer_window: 600,
            stamps,
            clock,
            machine_stamp: 0,
            record: before,
        };
        // An opening takes one place, and the first of the two acknowledges nothing: its number is no number.
        let opens = |seq: u64, flags, ack| Segment { flags, ack, ..new.segment(seq - 1, 0, 0, 500) };
        let (from_machine, from_peer) = (wire(machine), wire(peer));
        match opening {
            Opening::Peer => {
                let (first, second) = (opens(peer, SYN, 0), opens(machine, SYN | ACK, from_peer));
                new.record.peer_sent(&first);
                new.record.machine_sent(&second);
            }
            Opening::Machine => {
                let (first, second) = (opens(machine, SYN, 0), opens(peer, SYN | ACK, from_machine));
                new.record.machine_sent(&first);
                new.record.peer_sent(&second);
            }
            Opening::Before => {}
        }
        new.step(Step::MachineSends { length: 0, acknowledges: 255 });
        new.step(Step::PeerSends { length: 0, acknowledges: 255 });
        new
    }

    fn segment(&self, seq: u64, ack: u64, length: u64, window: u16) -> Segment {
        let stamped = u8::from(self.stamps);
        let stamp = if self.stamps { self.clock } else { 0 };
        Segment {
            seq: wire(seq),
            ack: wire(ack),
            length: length as u32,
            stamp,
            echo: 0,
            window,
            flags: ACK,
            stamped,
            ..Segment::default()
        }
    }

    fn machine_says(&mut self, seq: u64, length: u64) {
        let segment = self.segment(seq, self.machine_acknowledged, length, self.machine_window);
        self.machine_stamp = segment.stamp;
        self.record.machine_sent(&segment);
    }

    fn step(&mut self, step: Step) {
        self.clock = self.clock.wrapping_add(7);
        match step {
            Step::MachineSends { length, acknowledges } => {
                self.machine_acknowledged += part(self.peer - self.machine_acknowledged, acknowledges);
                self.machine_says(self.machine, length.into());
                self.machine += u64::from(length);
            }
            Step::MachineRepeats { back, acknowledges } => {
                self.machine_acknowledged += part(self.peer - self.machine_acknowledged, acknowledges);
                let unheard = self.machine - self.peer_acknowledged;
                let from = self.machine - part(unheard, back);
                self.machine_says(from, (self.machine - from).min(1000));
            }
            Step::MachineProbes => self.machine_says(self.peer_acknowledged - 1, 0),
            Step::PeerSends { length, acknowledges } => {
                self.peer_acknowledged += part(self.machine - self.peer_acknowledged, acknowledges);
                let segment = self.segment(self.peer, self.peer_acknowledged, length.into(), self.peer_window);
                self.record.peer_sent(&segment);
                self.peer += u64::from(length);
            }
            Step::PeerRepeats { back } => {
                let from = self.peer - part(self.peer - self.machine_acknowledged, back);
                let segment =
                    self.segment(from, self.peer_acknowledged, (self.peer - from).min(1000), self.peer_window);
                self.record.peer_sent(&segment);
            }
            Step::MachineWindow(window) => {
                self.machine_window = window;
                self.machine_says(self.machine, 0);
            }
            Step::PeerWindow(window) => {
                self.peer_window = window;
                let segment = self.segment(self.peer, self.peer_acknowledged, 0, window);
                self.record.peer_sent(&segment);
            }
        }
    }

    /// Whether the peer, which has heard all the machine said, takes `answer` for one of its segments.
    fn peer_takes(&self, answer: &Segment) -> bool {
        let place = |wire: u32, near: u64| {
            let there = (near & !0xffff_ffff) + u64::from(wire);
            [there.wrapping_sub(1 << 32), there, there + (1 << 32)]
                .into_iter()
                .min_by_key(|p| p.abs_diff(near))
                .unwrap()
        };
        let in_place = place(answer.seq, self.machine) == self.machine;
        let acknowledged = place(answer.ack, self.machine_acknowledged);
        let acknowledges = acknowledged >= self.machine_acknowledged && acknowledged <= self.peer;
        let recent = !self.stamps || (answer.stamped == 1 && answer.stamp.wrapping_sub(self.machine_stamp) < 1 << 31);
        in_place && acknowledges && recent && answer.flags == ACK && answer.length == 0
    }
}

/// A packet for the sleeping machine, by its true places.
#[derive(Clone, Copy, Debug)]
struct Arrival {
    from: i32,
    length: u32,
    acknowledges: i32,
    window: Option<u16>,
    flags: u8,
}

fn conversation() -> impl Strategy<Value = Truth> {
    let step = prop_oneof![
        4 => (any::<u16>(), any::<u8>()).prop_map(|(length, acknowledges)| Step::MachineSends { length, acknowledges }),
        2 => (any::<u8>(), any::<u8>()).prop_map(|(back, acknowledges)| Step::MachineRepeats { back, acknowledges }),
        1 => Just(Step::MachineProbes),
        4 => (any::<u16>(), any::<u8>()).prop_map(|(length, acknowledges)| Step::PeerSends { length, acknowledges }),
        2 => any::<u8>().prop_map(|back| Step::PeerRepeats { back }),
        1 => any::<u16>().prop_map(Step::MachineWindow),
        1 => any::<u16>().prop_map(Step::PeerWindow),
    ];
    let opening = prop_oneof![
        2 => Just((Opening::Peer, false)),
        2 => Just((Opening::Machine, false)),
        1 => Just((Opening::Before, false)),
        // On the addresses and ports of an earlier one.
        1 => Just((Opening::Peer, true)),
        1 => Just((Opening::Machine, true)),
    ];
    // Half of them start just before their numbers go round.
    let start = || prop_oneof![(1u64 << 32)..(1 << 33), (1u64 << 33) - 100_000..(1 << 33)];
    (start(), start(), any::<bool>(), any::<u32>(), opening, prop::collection::vec(step, 0..24)).prop_map(
        |(machine, peer, stamps, clock, (opening, again), steps)| {
            let mut before = Connection::default();
            if again {
                before = Truth::new(peer ^ 0xc000_0000, machine ^ 0x9000_0000, true, 5, Opening::Before, before).record;
            }
            let mut truth = Truth::new(machine, peer, stamps, clock, opening, before);
            steps.into_iter().for_each(|step| truth.step(step));
            truth
        },
    )
}

fn arrival() -> impl Strategy<Value = Arrival> {
    let near = || prop_oneof![5 => Just(0), 2 => -2..3, 2 => -70_000..70_000];
    let length = prop_oneof![5 => Just(0u32), 3 => Just(1), 2 => 0u32..65_000];
    let from = prop_oneof![5 => Just(-1), 2 => Just(0), 2 => -3..3, 2 => -70_000..70_000];
    let flags = prop_oneof![6 => Just(ACK), 1 => Just(ACK | PSH), 2 => 0u8..64];
    (from, length, near(), prop::option::weighted(0.2, any::<u16>()), flags)
        .prop_map(|(from, length, acknowledges, window, flags)| Arrival { from, length, acknowledges, window, flags })
}

impl Arrival {
    fn segment(&self, truth: &Truth) -> Segment {
        let from = truth.machine_acknowledged.wrapping_add_signed(self.from.into());
        let acknowledges = truth.peer_acknowledged.wrapping_add_signed(self.acknowledges.into());
        let window = self.window.unwrap_or(truth.peer_window);
        Segment { flags: self.flags, ..truth.segment(from, acknowledges, self.length.into(), window) }
    }

    /// Whether it tells the machine anything it does not know.
    fn is_news(&self, truth: &Truth) -> bool {
        let ends = i64::from(self.from) + i64::from(self.length);
        let marks = self.flags & !PSH != ACK;
        let window = self.window.is_some_and(|window| window != truth.peer_window);
        marks || window || ends > 0 || self.acknowledges > 0
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 20_000, max_global_rejects: 1_000_000, ..ProptestConfig::default() })]

    /// P1: the machine is never made to acknowledge what it did not.
    #[test]
    fn an_answer_never_acknowledges_more_than_the_machine_did(truth in conversation()) {
        let further = truth.record.answer().ack.wrapping_sub(wire(truth.machine_acknowledged));
        prop_assert!(further == 0 || further > 1 << 31, "{further} further");
    }

    /// P2: what is new to the machine is neither answered for it nor sent on.
    #[test]
    fn news_always_wakes_the_machine((truth, arrival) in (conversation(), arrival())) {
        prop_assume!(arrival.is_news(&truth));
        prop_assert_eq!(judge(true, Some(&truth.record), &arrival.segment(&truth)), Verdict::HoldAndWake);
    }

    /// P3: a probe with nothing new is answered, and the peer takes the answer.
    #[test]
    fn a_probe_is_always_answered_and_the_answer_taken((truth, arrival) in (conversation(), arrival())) {
        prop_assume!(!arrival.is_news(&truth) && arrival.from < 0 && arrival.length <= 1);
        prop_assert_eq!(judge(true, Some(&truth.record), &arrival.segment(&truth)), Verdict::Answer);
        let answer = truth.record.answer();
        prop_assert!(truth.peer_takes(&answer), "{:?} not taken", answer);
    }

    /// What is written is read back the same, whatever options stood before it.
    #[test]
    fn a_header_says_what_was_written(seq: u32, ack: u32, window: u16, flags in 0u8..64, stamps in prop::option::of(any::<(u32, u32)>()), data in 0u32..65_000) {
        let (stamp, echo) = stamps.unwrap_or_default();
        let segment = Segment { seq, ack, length: data, stamp, echo, window, flags, stamped: stamps.is_some().into(), ..Segment::default() };
        let header = write([1, 2, 3, 4], &segment);
        prop_assert_eq!(read(&header, header.len() as u32 + data), Some((header.len() as u32, segment)));
    }

    /// Bytes that are no header are refused or read within their length, never beyond it.
    #[test]
    fn any_bytes_are_read_without_harm(header in prop::collection::vec(any::<u8>(), 20..=60), total in 0u32..70_000) {
        match read(&header, total) {
            Some((length, segment)) => {
                prop_assert_eq!(length, u32::from(header[12] >> 4) * 4);
                prop_assert!(length >= 20 && length + segment.length == total);
            }
            None => prop_assert!(header[12] >> 4 < 5 || u32::from(header[12] >> 4) * 4 > total),
        }
    }
}

/// The two that skip what is not theirs would hold of nothing if everything were skipped.
#[test]
fn the_arrivals_tried_are_of_every_sort() {
    use proptest::strategy::ValueTree;
    use proptest::test_runner::TestRunner;

    let mut runner = TestRunner::deterministic();
    let (mut news, mut probes, mut repeats) = (0, 0, 0);
    for _ in 0..2000 {
        let truth = conversation().new_tree(&mut runner).unwrap().current();
        let arrival = arrival().new_tree(&mut runner).unwrap().current();
        match (arrival.is_news(&truth), arrival.from < 0) {
            (true, _) => news += 1,
            (false, true) => probes += 1,
            (false, false) => repeats += 1,
        }
    }
    assert!(news > 400 && probes > 200 && repeats > 20, "{news} news, {probes} probes, {repeats} repeats");
}
