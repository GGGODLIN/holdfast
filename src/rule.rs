//! The rule the packet program follows, called here as the program calls it: `bpf/rule.h`, compiled a second time.

use std::os::raw::c_int;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Segment {
    pub seq: u32,
    pub ack: u32,
    pub length: u32,
    pub stamp: u32,
    pub echo: u32,
    pub window: u16,
    pub flags: u8,
    pub stamped: u8,
    /// One more than the shift of later windows that an opening segment asks for.
    pub scale: u8,
    pad: [u8; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Connection {
    pub machine_next: u32,
    pub machine_ack: u32,
    pub machine_stamp: u32,
    pub machine_echo: u32,
    pub peer_next: u32,
    pub peer_ack: u32,
    pub machine_window: u16,
    pub peer_window: u16,
    pub machine_seen: u8,
    pub peer_seen: u8,
    pub stamped: u8,
    pub owes: u8,
    pub machine_closed: u8,
    pub peer_closed: u8,
    opener_scale: u8,
    pad: u8,
}

pub const FIN: u8 = 0x01;
pub const SYN: u8 = 0x02;
pub const RST: u8 = 0x04;
pub const PSH: u8 = 0x08;
pub const ACK: u8 = 0x10;
pub const URG: u8 = 0x20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Pass,
    Answer,
    HoldAndWake,
    Hold,
}

unsafe extern "C" {
    fn hf_test_judge(guarded: c_int, connection: *const Connection, segment: *const Segment) -> c_int;
    fn hf_test_note_machine(connection: *mut Connection, segment: *const Segment);
    fn hf_test_note_peer(connection: *mut Connection, segment: *const Segment);
    fn hf_test_answer(connection: *const Connection, answer: *mut Segment);
    fn hf_test_read(header: *const u8, total: u32, segment: *mut Segment) -> u32;
    fn hf_test_write(header: *mut u8, ports: *const u8, segment: *const Segment) -> u32;
}

pub fn judge(guarded: bool, connection: Option<&Connection>, segment: &Segment) -> Verdict {
    let connection = connection.map_or(std::ptr::null(), std::ptr::from_ref);
    // SAFETY: both point at live values laid out as the C side has them; null is one it takes.
    match unsafe { hf_test_judge(guarded.into(), connection, segment) } {
        0 => Verdict::Pass,
        1 => Verdict::Answer,
        2 => Verdict::HoldAndWake,
        3 => Verdict::Hold,
        other => panic!("no verdict: {other}"),
    }
}

impl Connection {
    pub fn machine_sent(&mut self, segment: &Segment) {
        // SAFETY: both point at live values laid out as the C side has them.
        unsafe { hf_test_note_machine(self, segment) }
    }

    pub fn peer_sent(&mut self, segment: &Segment) {
        // SAFETY: as above.
        unsafe { hf_test_note_peer(self, segment) }
    }

    pub fn answer(&self) -> Segment {
        let mut answer = Segment::default();
        // SAFETY: as above.
        unsafe { hf_test_answer(self, &mut answer) };
        answer
    }
}

/// The header's length and what it says, or nothing when it is no TCP header.
pub fn read(header: &[u8], total: u32) -> Option<(u32, Segment)> {
    let mut whole = [0; 60];
    whole[..header.len()].copy_from_slice(header);
    let mut segment = Segment::default();
    // SAFETY: the C side reads 60 bytes and writes one segment.
    let length = unsafe { hf_test_read(whole.as_ptr(), total, &mut segment) };
    (length > 0).then_some((length, segment))
}

pub fn write(ports: [u8; 4], segment: &Segment) -> Vec<u8> {
    let mut whole = [0; 60];
    // SAFETY: the C side reads four bytes of ports and one segment and writes 60 bytes at the most.
    let length = unsafe { hf_test_write(whole.as_mut_ptr(), ports.as_ptr(), segment) };
    whole[..length as usize].to_vec()
}

mod examples;
mod properties;
