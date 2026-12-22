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
    connection.machine_sent(&Segment {
        seq: 5000,
        ack: 1000,
        window: 80,
        flags: ACK,
        ..stamped(22, 11)
    });
    connection
}

fn stamped(stamp: u32, echo: u32) -> Segment {
    Segment {
        stamp,
        echo,
        stamped: 1,
        ..Segment::default()
    }
}

fn probe() -> Segment {
    Segment {
        seq: 999,
        ack: 5000,
        window: 70,
        flags: ACK,
        ..stamped(500, 22)
    }
}

fn asleep(segment: Segment) -> Verdict {
    judge(true, Some(&quiet()), &segment)
}

#[test]
fn a_probe_with_or_without_its_byte_is_answered_as_the_machine_would() {
    assert_eq!(asleep(probe()), Verdict::Answer);
    assert_eq!(
        asleep(Segment {
            length: 1,
            ..probe()
        }),
        Verdict::Answer
    );
    let said = Segment {
        seq: 5000,
        ack: 1000,
        window: 80,
        flags: ACK,
        ..stamped(22, 11)
    };
    assert_eq!(quiet().answer(), said);
}

#[test]
fn an_awake_machine_gets_everything_itself() {
    for segment in [
        probe(),
        Segment {
            seq: 1000,
            length: 5,
            ..probe()
        },
        Segment {
            flags: SYN,
            ..probe()
        },
    ] {
        assert_eq!(judge(false, Some(&quiet()), &segment), Verdict::Pass);
        assert_eq!(judge(false, None, &segment), Verdict::Pass);
    }
}

#[test]
fn anything_new_wakes_the_machine() {
    let news = [
        (
            "data",
            Segment {
                seq: 1000,
                length: 1,
                ..probe()
            },
        ),
        (
            "data behind some old",
            Segment {
                seq: 999,
                length: 2,
                ..probe()
            },
        ),
        (
            "a close",
            Segment {
                seq: 1000,
                flags: ACK | FIN,
                ..probe()
            },
        ),
        (
            "a reset",
            Segment {
                seq: 1000,
                flags: RST,
                ..probe()
            },
        ),
        (
            "an opening",
            Segment {
                seq: 77,
                ack: 0,
                flags: SYN,
                ..probe()
            },
        ),
        (
            "urgent data",
            Segment {
                flags: ACK | URG,
                ..probe()
            },
        ),
        (
            "no acknowledgement",
            Segment {
                flags: 0,
                ..probe()
            },
        ),
        (
            "a further acknowledgement",
            Segment {
                ack: 5001,
                ..probe()
            },
        ),
        (
            "a wider window",
            Segment {
                window: 71,
                ..probe()
            },
        ),
        (
            "a closed window",
            Segment {
                window: 0,
                ..probe()
            },
        ),
        (
            "a gap before it",
            Segment {
                seq: 1001,
                ..probe()
            },
        ),
    ];
    for (what, segment) in news {
        assert_eq!(asleep(segment), Verdict::HoldAndWake, "{what}");
    }
}

#[test]
fn a_mere_repetition_wakes_nobody() {
    assert_eq!(
        asleep(Segment {
            seq: 1000,
            ..probe()
        }),
        Verdict::Hold
    );
}

#[test]
fn a_connection_it_has_not_seen_both_ways_is_left_to_the_machine() {
    assert_eq!(judge(true, None, &probe()), Verdict::HoldAndWake);
    let mut half = Connection::default();
    half.machine_sent(&Segment {
        seq: 5000,
        ack: 1000,
        window: 80,
        flags: ACK,
        ..Segment::default()
    });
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
    connection.peer_sent(&Segment {
        seq: 0,
        ack: 3,
        window: 70,
        flags: ACK,
        ..Segment::default()
    });
    let probe = Segment {
        seq: u32::MAX,
        ack: 3,
        window: 70,
        flags: ACK,
        ..Segment::default()
    };
    assert_eq!(judge(true, Some(&connection), &probe), Verdict::Answer);
    assert_eq!((connection.answer().seq, connection.answer().ack), (3, 0));
    assert_eq!(
        judge(true, Some(&connection), &Segment { length: 2, ..probe }),
        Verdict::HoldAndWake
    );
}

#[test]
fn what_a_machine_sends_again_does_not_take_its_place_back() {
    let mut connection = quiet();
    connection.machine_sent(&Segment {
        seq: 5000,
        ack: 1000,
        length: 40,
        window: 80,
        flags: ACK,
        ..stamped(23, 11)
    });
    // Its own keepalive probe, one before what the peer acknowledged, and an old segment sent again.
    connection.machine_sent(&Segment {
        seq: 5039,
        ack: 1000,
        window: 81,
        flags: ACK,
        ..stamped(24, 11)
    });
    connection.machine_sent(&Segment {
        seq: 5000,
        ack: 1000,
        length: 10,
        window: 82,
        flags: ACK,
        ..stamped(25, 11)
    });
    let said = Segment {
        seq: 5040,
        ack: 1000,
        window: 82,
        flags: ACK,
        ..stamped(25, 11)
    };
    assert_eq!(connection.answer(), said);
}

#[test]
fn an_opening_starts_the_record_anew() {
    let mut connection = quiet();
    connection.peer_sent(&Segment {
        seq: 10,
        window: 60,
        flags: SYN,
        ..Segment::default()
    });
    connection.machine_sent(&Segment {
        seq: 20,
        ack: 11,
        window: 61,
        flags: SYN | ACK,
        ..Segment::default()
    });
    assert_eq!(
        (
            connection.peer_next,
            connection.machine_next,
            connection.machine_ack
        ),
        (11, 21, 11)
    );
    assert_eq!(connection.peer_ack, 0, "of the connection before");
}

fn bytes(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap())
        .collect()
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
    assert_eq!(
        read(&with(12, 0x40), 32),
        None,
        "shorter than a header can be"
    );
    assert_eq!(read(&with(12, 0xf0), 32), None, "longer than the packet");
    assert_eq!(read(&real, 31), None, "cut short");
    // An option that says it has no length would be read for ever.
    let (_, segment) = read(
        &with(20, 5)
            .iter()
            .enumerate()
            .map(|(at, b)| if at == 21 { 0 } else { *b })
            .collect::<Vec<_>>(),
        32,
    )
    .unwrap();
    assert_eq!(segment.stamped, 0);
}
