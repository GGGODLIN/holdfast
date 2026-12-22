//! What must come out for packets worked out by hand, and for ones taken from a real cluster.

use super::*;

/// A machine that has acknowledged everything up to 1000 and sends 5000 next, and its peer the other way round.
fn quiet() -> Connection {
    let mut connection = Connection::default();
    connection.peer_sent(&Segment {
        seq: 900,
        ack: 5000,
        length: 100,
        window: 70,
        flags: ACK | PSH,
        ..stamped(11, 21)
    });
    connection.machine_sent(&Segment { seq: 5000, ack: 1000, window: 80, flags: ACK, ..stamped(22, 11) });
    connection
}

fn stamped(stamp: u32, echo: u32) -> Segment {
    Segment { stamp, echo, stamped: 1, ..Segment::default() }
}

fn probe() -> Segment {
    Segment { seq: 999, ack: 5000, window: 70, flags: ACK, ..stamped(500, 22) }
}

fn asleep(segment: Segment) -> Verdict {
    judge(true, Some(&quiet()), &segment)
}

#[test]
fn a_probe_with_or_without_its_byte_is_answered_as_the_machine_would() {
    assert_eq!(asleep(probe()), Verdict::Answer);
    assert_eq!(asleep(Segment { length: 1, ..probe() }), Verdict::Answer);
    let said = Segment { seq: 5000, ack: 1000, window: 80, flags: ACK, ..stamped(22, 11) };
    assert_eq!(quiet().answer(), said);
}

#[test]
fn an_awake_machine_gets_everything_itself() {
    for segment in [probe(), Segment { seq: 1000, length: 5, ..probe() }, Segment { flags: SYN, ..probe() }] {
        assert_eq!(judge(false, Some(&quiet()), &segment), Verdict::Pass);
        assert_eq!(judge(false, None, &segment), Verdict::Pass);
    }
}

#[test]
fn anything_new_wakes_the_machine() {
    let news = [
        ("data", Segment { seq: 1000, length: 1, ..probe() }),
        ("data behind some old", Segment { seq: 999, length: 2, ..probe() }),
        ("a close", Segment { seq: 1000, flags: ACK | FIN, ..probe() }),
        ("a reset", Segment { seq: 1000, flags: RST, ..probe() }),
        ("an opening", Segment { seq: 77, ack: 0, flags: SYN, ..probe() }),
        ("urgent data", Segment { flags: ACK | URG, ..probe() }),
        ("no acknowledgement", Segment { flags: 0, ..probe() }),
        ("a further acknowledgement", Segment { ack: 5001, ..probe() }),
        ("a wider window", Segment { window: 71, ..probe() }),
        ("a closed window", Segment { window: 0, ..probe() }),
        ("a gap before it", Segment { seq: 1001, ..probe() }),
        ("more old data than a probe has", Segment { seq: 998, length: 2, ..probe() }),
    ];
    for (what, segment) in news {
        assert_eq!(asleep(segment), Verdict::HoldAndWake, "{what}");
    }
}

#[test]
fn a_mere_repetition_wakes_nobody() {
    assert_eq!(asleep(Segment { seq: 1000, ..probe() }), Verdict::Hold);
}

#[test]
fn a_connection_it_has_not_seen_both_ways_is_left_to_the_machine() {
    assert_eq!(judge(true, None, &probe()), Verdict::HoldAndWake);
    let mut half = Connection::default();
    half.machine_sent(&Segment { seq: 5000, ack: 1000, window: 80, flags: ACK, ..Segment::default() });
    assert_eq!(judge(true, Some(&half), &probe()), Verdict::HoldAndWake);
    let mut other = Connection::default();
    other.peer_sent(&probe());
    assert_eq!(judge(true, Some(&other), &probe()), Verdict::HoldAndWake);
}

#[test]
fn sequence_numbers_may_pass_the_end_of_their_range() {
    let mut connection = Connection::default();
    connection.peer_sent(&Segment {
        seq: u32::MAX - 2,
        ack: u32::MAX,
        length: 3,
        window: 70,
        flags: ACK,
        ..Segment::default()
    });
    connection.machine_sent(&Segment {
        seq: u32::MAX,
        ack: 0,
        length: 4,
        window: 80,
        flags: ACK,
        ..Segment::default()
    });
    connection.peer_sent(&Segment { seq: 0, ack: 3, window: 70, flags: ACK, ..Segment::default() });
    let probe = Segment { seq: u32::MAX, ack: 3, window: 70, flags: ACK, ..Segment::default() };
    assert_eq!(judge(true, Some(&connection), &probe), Verdict::Answer);
    assert_eq!((connection.answer().seq, connection.answer().ack), (3, 0));
    assert_eq!(judge(true, Some(&connection), &Segment { length: 2, ..probe }), Verdict::HoldAndWake);
}

#[test]
fn what_a_machine_sends_again_does_not_take_its_place_back() {
    let mut connection = quiet();
    connection.machine_sent(&Segment { seq: 5000, ack: 1000, length: 40, window: 80, flags: ACK, ..stamped(23, 11) });
    // Its own keepalive probe, one before what the peer acknowledged, and an old segment sent again.
    connection.machine_sent(&Segment { seq: 5039, ack: 1000, window: 81, flags: ACK, ..stamped(24, 11) });
    connection.machine_sent(&Segment { seq: 5000, ack: 1000, length: 10, window: 82, flags: ACK, ..stamped(25, 11) });
    let said = Segment { seq: 5040, ack: 1000, window: 82, flags: ACK, ..stamped(25, 11) };
    assert_eq!(connection.answer(), said);
}

/// The first packet of a connection acknowledges nothing, and the number it carries for it is none: taken for one, it
/// stands before or after the true ones as chance has it.
#[test]
fn the_first_packet_of_a_connection_acknowledges_nothing() {
    let far = 0xc000_0000;
    let says = |seq, ack, flags| Segment { seq, ack, window: 70, flags, ..Segment::default() };
    let mut opened_by_the_machine = Connection::default();
    opened_by_the_machine.machine_sent(&says(50, 0, SYN));
    opened_by_the_machine.peer_sent(&says(far, 51, SYN | ACK));
    opened_by_the_machine.machine_sent(&says(51, far + 1, ACK));
    assert_eq!(opened_by_the_machine.answer().ack, far + 1);
    let data = Segment { length: 1, ..says(far + 1, 51, ACK) };
    assert_eq!(judge(true, Some(&opened_by_the_machine), &data), Verdict::HoldAndWake);

    let mut opened_by_the_peer = Connection::default();
    opened_by_the_peer.peer_sent(&says(100, 0, SYN));
    opened_by_the_peer.machine_sent(&says(far, 101, SYN | ACK));
    opened_by_the_peer.peer_sent(&says(101, far + 1, ACK));
    opened_by_the_peer.machine_sent(&Segment { length: 1, ..says(far + 1, 101, ACK) });
    assert_eq!(judge(true, Some(&opened_by_the_peer), &says(100, far + 2, ACK)), Verdict::HoldAndWake);
}

#[test]
fn an_opening_starts_the_record_anew() {
    let mut connection = quiet();
    connection.machine_sent(&Segment { seq: 20, window: 61, flags: SYN, ..Segment::default() });
    assert_eq!(judge(true, Some(&connection), &probe()), Verdict::HoldAndWake, "the peer of before is not this one");
    connection.peer_sent(&Segment { seq: 10, ack: 21, window: 60, flags: SYN | ACK, ..Segment::default() });
    connection.machine_sent(&Segment { seq: 21, ack: 11, window: 61, flags: ACK, ..Segment::default() });
    assert_eq!((connection.peer_next, connection.machine_next, connection.machine_ack), (11, 21, 11));
    assert_eq!(connection.peer_ack, 21);
}

#[test]
fn a_machine_owes_an_answer_from_the_peers_data_until_it_sends_some() {
    let mut connection = quiet();
    assert_eq!(connection.owes, 1, "the peer's hundred bytes were acknowledged, not answered");
    let says = |length| Segment { seq: 5000, ack: 1000, length, window: 80, flags: ACK, ..Segment::default() };
    connection.machine_sent(&says(3));
    assert_eq!(connection.owes, 0);
    let again = Segment { seq: 900, ack: 5000, length: 100, window: 70, flags: ACK, ..Segment::default() };
    connection.peer_sent(&again);
    assert_eq!(connection.owes, 0, "nothing new was asked");
    connection.peer_sent(&Segment { seq: 1000, flags: ACK | FIN, length: 0, ..again });
    assert_eq!(connection.owes, 1, "a close is to be answered with one");
}

#[test]
fn an_older_answer_sent_again_does_not_settle_a_new_request() {
    let mut connection = quiet();
    let says = |length| Segment { seq: 5000, ack: 1000, length, window: 80, flags: ACK, ..Segment::default() };
    connection.machine_sent(&says(30));
    connection.peer_sent(&Segment { seq: 1000, ack: 5030, length: 9, window: 70, flags: ACK, ..Segment::default() });
    connection.machine_sent(&says(30));
    assert_eq!(connection.owes, 1);
    connection.machine_sent(&Segment { seq: 5030, ack: 1009, ..says(4) });
    assert_eq!(connection.owes, 0);
}

#[test]
fn a_connection_the_machine_closed_first_owes_nothing_once_the_peer_closed_too() {
    let mut connection = quiet();
    connection.machine_sent(&Segment { seq: 5000, ack: 1000, window: 80, flags: ACK | FIN, ..Segment::default() });
    connection.peer_sent(&Segment { seq: 1000, ack: 5001, window: 70, flags: ACK | FIN, ..Segment::default() });
    assert_eq!((connection.owes, connection.machine_closed, connection.peer_closed), (0, 1, 1));
}

/// A connection that is opened and then left alone, as pools keep them: the machine never sent anything but its half
/// of the opening, whose window is the one that is not scaled.
#[test]
fn a_connection_nothing_was_sent_on_yet_can_be_answered_for() {
    let opening = |scale, ack, flags| Segment { seq: 100, ack, window: 65160, flags, scale, ..Segment::default() };
    for (theirs, ours, window) in [(8, 8, 65160 >> 7), (8, 0, 65160), (0, 8, 65160), (1, 1, 65160)] {
        let mut connection = Connection::default();
        connection.peer_sent(&opening(theirs, 0, SYN));
        connection.machine_sent(&opening(ours, 101, SYN | ACK));
        assert_eq!(judge(true, Some(&connection), &probe()), Verdict::HoldAndWake, "the peer has not taken it up");
        connection.peer_sent(&Segment { seq: 101, ack: 101, window: 502, flags: ACK, ..Segment::default() });
        let probe = Segment { seq: 100, ack: 101, window: 502, flags: ACK, ..Segment::default() };
        assert_eq!(judge(true, Some(&connection), &probe), Verdict::Answer);
        let said = Segment { seq: 101, ack: 101, window, flags: ACK, ..Segment::default() };
        assert_eq!(connection.answer(), said, "asked for {theirs} and {ours}");
        assert_eq!(connection.owes, 0);
    }
}

#[test]
fn it_reads_the_scale_an_opening_asks_for() {
    // The options of a Linux client: segment size, selective acknowledgements, timestamps, nothing, scale 7.
    let opening = bytes("ceda23283fa4720600000000a002faf000000000020405b40402080aea25209b0000000001030307");
    let (length, segment) = read(&opening, 40).unwrap();
    assert_eq!((length, segment.scale, segment.stamped, segment.flags), (40, 8, 1, SYN));
    assert_eq!(read(&bytes(REAL_PROBE), 32).unwrap().1.scale, 0);
}

fn bytes(hex: &str) -> Vec<u8> {
    (0..hex.len()).step_by(2).map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap()).collect()
}

/// Taken from a Linux client and a Linux machine on virtax 0.1.17, 2026-12-22, the machine awake.
const REAL_PROBE: &str = "ceda23283fa4720663979a29801001fb14ad00000101080aea2528ab75f6985b";
const REAL_ANSWER: &str = "2328ceda63979a293fa47207801001f714ad00000101080a75f69c5aea251caf";
/// The first data sent once it slept.
const REAL_DATA: &str = "ceda23283fa4720763979a29801801fb14c400000101080aea25367875f69c5a";

#[test]
fn for_a_real_probe_it_says_byte_for_byte_what_the_machine_itself_said() {
    let (_, probe) = read(&bytes(REAL_PROBE), 32).unwrap();
    let (_, answer) = read(&bytes(REAL_ANSWER), 32).unwrap();
    let mut connection = Connection::default();
    connection.peer_sent(&probe);
    connection.machine_sent(&answer);
    assert_eq!(judge(true, Some(&connection), &probe), Verdict::Answer);
    let mut said = write([0x23, 0x28, 0xce, 0xda], &connection.answer());
    said[16..18].copy_from_slice(&bytes(REAL_ANSWER)[16..18]); // the checksum is the packet program's to set
    assert_eq!(said, bytes(REAL_ANSWER));
    let (_, data) = read(&bytes(REAL_DATA), 32 + 23).unwrap();
    assert_eq!(judge(true, Some(&connection), &data), Verdict::HoldAndWake);
}

#[test]
fn a_header_that_cannot_be_one_is_not_read() {
    let real = bytes(REAL_PROBE);
    let with = |at: usize, value: u8| {
        let mut changed = real.clone();
        changed[at] = value;
        changed
    };
    assert_eq!(read(&with(12, 0x40), 32), None, "shorter than a header can be");
    assert_eq!(read(&with(12, 0xf0), 32), None, "longer than the packet");
    assert_eq!(read(&real, 31), None, "cut short");
    // One whose options make no sense is still a packet, and may bring something: it is the machine's to deal with.
    let mut connection = Connection::default();
    connection.peer_sent(&read(&real, 32).unwrap().1);
    connection.machine_sent(&read(&bytes(REAL_ANSWER), 32).unwrap().1);
    assert_eq!(judge(true, Some(&connection), &read(&real, 32).unwrap().1), Verdict::Answer);
    for (what, options) in [
        ("no length", "02000000"),
        ("a length too short", "02010000"),
        ("a length past the end", "0101010c"),
        ("a timestamp cut short", "01010802"),
        ("a report of what came out of order", "0101050a"),
        ("an option it does not know, twelve bytes long", "1e0c0000"),
    ] {
        let mut odd = real.clone();
        odd[20..24].copy_from_slice(&bytes(options));
        let (_, segment) = read(&odd, 32).unwrap();
        assert_eq!(judge(true, Some(&connection), &segment), Verdict::HoldAndWake, "{what}");
    }
}
