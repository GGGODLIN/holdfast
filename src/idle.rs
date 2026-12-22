//! Whether a machine that runs has nothing to do, and if not, what keeps it awake.
//!
//! Three things are looked at: what passed on its connections, which the packet program saw; which connections the
//! machine itself says it has; and how busy its processors were.

use std::fmt;
use std::net::{IpAddr, SocketAddr, SocketAddrV4};
use std::time::Duration;

/// The share of its processors' time, in hundredths, up to which a machine counts as doing nothing.
pub const BUSY: u64 = 5;

/// A connection counts as in use this long after something passed on it.
const TALKS: Duration = Duration::from_secs(1);

/// What the packet program knows of a connection of the machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seen {
    pub local: SocketAddrV4,
    pub peer: SocketAddrV4,
    /// Something of both sides passed since it is watched: only then can it be answered for the machine.
    pub both: bool,
    /// The peer sent something and the machine has sent nothing after it.
    pub owes: bool,
    /// Since something other than bare acknowledgements passed.
    pub quiet: Duration,
}

/// What keeps a machine awake.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Awake {
    Owes(SocketAddrV4),
    Talks(SocketAddrV4),
    Busy(u64),
    /// Of this connection only one side passes from machine to machine here, as when the peer is outside.
    OneSided(SocketAddrV4),
    /// Nothing passed on this one since it is watched.
    Unseen(SocketAddrV4),
    /// This one is of a kind the packet program does not read.
    NotIpv4(String),
    /// Nothing keeps it, but not for long enough.
    Lately(Duration),
    /// It has no net: nothing could wake it.
    NoNet,
    /// The storage pool lacks room for its memory: put away then, it would stand still half way, for as long as
    /// that lasts.
    NoRoom,
    /// It does not say.
    Silent(String),
}

impl fmt::Display for Awake {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Owes(peer) => write!(f, "{peer} waits for its answer"),
            Self::Talks(peer) => write!(f, "it talks with {peer}"),
            Self::Busy(share) => write!(f, "its processors are {share}% busy"),
            Self::OneSided(peer) => write!(f, "only one side of its connection with {peer} passes here"),
            Self::Unseen(peer) => write!(f, "nothing passed yet on its connection with {peer}"),
            Self::NotIpv4(peer) => write!(f, "its connection with {peer} is not over IPv4"),
            Self::Lately(left) => write!(f, "idle, to sleep in {} s", left.as_secs()),
            Self::NoNet => write!(f, "it has no net, so nothing could wake it"),
            Self::NoRoom => write!(f, "the storage pool has no room for its memory"),
            Self::Silent(why) => write!(f, "it does not say what it does: {why}"),
        }
    }
}

/// What the wire alone tells of it: enough to leave the machine itself unasked.
#[must_use]
pub fn by_traffic(seen: &[Seen]) -> Option<Awake> {
    let owes = seen.iter().find(|one| one.owes).map(|one| Awake::Owes(one.peer));
    owes.or_else(|| seen.iter().find(|one| one.quiet < TALKS).map(|one| Awake::Talks(one.peer)))
}

/// A connection as the machine lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Socket {
    local: Option<SocketAddrV4>,
    /// Or, when it is not of the kind the packet program reads, how it is written.
    peer: Result<SocketAddrV4, String>,
}

/// Reads what a machine has in `/proc/net/tcp` or `tcp6`: the connections that are alive, without those to itself.
///
/// # Errors
///
/// The line that is not as the kernel writes them.
pub fn sockets(table: &str) -> Result<Vec<Socket>, String> {
    let mut lines = table.lines();
    if !lines.next().is_some_and(|first| first.trim_start().starts_with("sl ")) {
        return Err("its table of connections has another form".into());
    }
    let mut alive = Vec::new();
    for line in lines {
        let odd = || format!("its table of connections has the line {line:?}");
        let mut words = line.split_whitespace().skip(1);
        let (Some(local), Some(peer), Some(state)) = (words.next(), words.next(), words.next()) else {
            return Err(odd());
        };
        let (local, peer) = (address(local).ok_or_else(odd)?, address(peer).ok_or_else(odd)?);
        if [LISTENS, LINGERS, CLOSED].contains(&state) || local.ip() == peer.ip() {
            continue;
        }
        alive.push(match (local, peer) {
            (SocketAddr::V4(local), SocketAddr::V4(peer)) => Socket { local: Some(local), peer: Ok(peer) },
            _ => Socket { local: None, peer: Err(peer.to_string()) },
        });
    }
    Ok(alive)
}

const LISTENS: &str = "0A";
const LINGERS: &str = "06";
const CLOSED: &str = "07";

/// An address as the kernel writes it there: words in the machine's own byte order, which for all virtax runs on is
/// the little one.
fn address(text: &str) -> Option<SocketAddr> {
    let (ip, port) = text.split_once(':')?;
    let words: Vec<[u8; 4]> = (0..ip.len())
        .step_by(8)
        .map(|at| u32::from_str_radix(ip.get(at..at + 8)?, 16).ok().map(u32::to_le_bytes))
        .collect::<Option<_>>()?;
    let ip = match words[..] {
        [four] => IpAddr::from(four),
        [_, _, _, _] => IpAddr::from(<[u8; 16]>::try_from(words.concat()).ok()?).to_canonical(),
        _ => return None,
    };
    Some(SocketAddr::new(ip, u16::from_str_radix(port, 16).ok()?))
}

/// A connection of the machine that Holdfast cannot answer for.
#[must_use]
pub fn by_sockets(sockets: &[Socket], seen: &[Seen]) -> Option<Awake> {
    sockets.iter().find_map(|socket| {
        let peer = match &socket.peer {
            Ok(peer) => *peer,
            Err(words) => return Some(Awake::NotIpv4(words.clone())),
        };
        match seen.iter().find(|one| Some(one.local) == socket.local && one.peer == peer) {
            Some(one) if one.both => None,
            Some(_) => Some(Awake::OneSided(peer)),
            None => Some(Awake::Unseen(peer)),
        }
    })
}

/// The time its processors were busy and the time there was, since it started, from `/proc/stat`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Load {
    busy: u64,
    all: u64,
}

impl Load {
    /// # Errors
    ///
    /// What was there in place of the kernel's own first line.
    pub fn read(stat: &str) -> Result<Self, String> {
        let odd = || format!("its processors' times begin {:?}", stat.chars().take(40).collect::<String>());
        let times = stat.lines().next().and_then(|line| line.strip_prefix("cpu ")).ok_or_else(odd)?;
        let times: Vec<u64> = times.split_whitespace().map_while(|time| time.parse().ok()).collect();
        // Waiting for a disk stands apart from being idle here, and counts as busy. What guests of its own used
        // comes after the eighth and is in the first already.
        let [_, _, _, idle, _, _, _, _, ..] = times[..] else { return Err(odd()) };
        let all = times[..8].iter().sum();
        Ok(Self { busy: all - idle, all })
    }

    /// The share it was busy since `before`, in hundredths.
    #[must_use]
    pub fn since(self, before: Self) -> u64 {
        let all = self.all.saturating_sub(before.all);
        (100 * self.busy.saturating_sub(before.busy)).checked_div(all).unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use super::*;

    const US: Ipv4Addr = Ipv4Addr::new(10, 64, 0, 3);
    const THEM: Ipv4Addr = Ipv4Addr::new(10, 64, 0, 4);

    fn seen() -> Seen {
        Seen {
            local: SocketAddrV4::new(US, 9000),
            peer: SocketAddrV4::new(THEM, 52954),
            both: true,
            owes: false,
            quiet: Duration::from_secs(100),
        }
    }

    #[test]
    fn a_request_without_its_answer_keeps_it_awake_however_long_ago() {
        let asked = Seen { owes: true, ..seen() };
        assert_eq!(by_traffic(&[seen(), asked]), Some(Awake::Owes(asked.peer)));
        assert_eq!(by_traffic(&[seen(), seen()]), None, "answered is done with");
    }

    #[test]
    fn a_connection_in_use_keeps_it_awake() {
        let busy = Seen { quiet: Duration::from_millis(300), ..seen() };
        assert_eq!(by_traffic(&[seen(), busy]), Some(Awake::Talks(busy.peer)));
        assert_eq!(by_traffic(&[]), None);
    }

    /// Of a Linux 6.18 machine: one listens, one is a peer's, one goes to itself, one is closed but for its timer.
    const TABLE: &str = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 00000000:2328 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 1 1 0000000000000000 100 0 0 10 0
   1: 0300400A:2328 0400400A:CEDA 01 00000000:00000000 00:00000000 00000000     0        0 2 1 0000000000000000 20 4 30 10 -1
   2: 0100007F:2328 0100007F:9C40 01 00000000:00000000 00:00000000 00000000     0        0 3 1 0000000000000000 20 4 30 10 -1
   3: 0300400A:2328 0400400A:CEDB 06 00000000:00000000 03:00000F9F 00000000     0        0 0 3 0000000000000000
";
    /// The same peer on a socket that takes both kinds of address, and one of the other kind.
    const TABLE6: &str = "  sl  local_address                         remote_address                        st
   0: 0000000000000000FFFF00000300400A:2328 0000000000000000FFFF00000400400A:CEDC 08 00000000:00000000 00:00000000
   1: B80D0120000000000000000001000000:0050 B80D0120000000000000000002000000:CEDD 01 00000000:00000000 00:00000000
   2: 00000000000000000000000001000000:0050 00000000000000000000000001000000:CEDE 01 00000000:00000000 00:00000000
";

    #[test]
    fn it_reads_the_connections_that_are_alive() {
        let peer = |port| Ok(SocketAddrV4::new(THEM, port));
        let local = Some(SocketAddrV4::new(US, 9000));
        assert_eq!(sockets(TABLE), Ok(vec![Socket { local, peer: peer(0xceda) }]));
        let six = sockets(TABLE6).unwrap();
        assert_eq!(six.len(), 2);
        assert_eq!(six[0], Socket { local, peer: peer(0xcedc) });
        assert_eq!(six[1].peer, Err("[2001:db8::2]:52957".into()));
    }

    #[test]
    fn a_table_it_cannot_read_is_no_empty_one() {
        for odd in ["", "<html>", "  sl  local_address rem_address   st\n   0: 0300400A:2328 04"] {
            assert!(sockets(odd).is_err(), "{odd:?}");
        }
        assert_eq!(sockets("  sl  local_address rem_address   st tx_queue\n"), Ok(vec![]));
    }

    #[test]
    fn every_connection_it_has_must_be_one_that_can_be_answered() {
        let ours = sockets(TABLE).unwrap();
        assert_eq!(by_sockets(&ours, &[seen()]), None);
        let half = Seen { both: false, ..seen() };
        assert_eq!(by_sockets(&ours, &[half]), Some(Awake::OneSided(half.peer)));
        let other = Seen { peer: SocketAddrV4::new(THEM, 1), ..seen() };
        assert_eq!(by_sockets(&ours, &[other]), Some(Awake::Unseen(seen().peer)));
        assert_eq!(by_sockets(&sockets(TABLE6).unwrap()[1..], &[]), Some(Awake::NotIpv4("[2001:db8::2]:52957".into())));
    }

    #[test]
    fn waiting_for_its_disk_is_being_busy() {
        // user nice system idle iowait irq softirq steal
        let before = Load::read("cpu  100 0 50 1000 10 0 0 0 0 0\ncpu0 1 2 3 4\n").unwrap();
        let read = |line: &str| Load::read(line).unwrap().since(before);
        assert_eq!(read("cpu  100 0 50 1100 10 0 0 0 0 0\n"), 0);
        assert_eq!(read("cpu  110 0 50 1090 10 0 0 0 0 0\n"), 10);
        assert_eq!(read("cpu  100 0 50 1050 60 0 0 0 0 0\n"), 50);
        assert_eq!(read("cpu  100 0 50 1000 10 0 0 0 0 0\n"), 0, "no time passed");
        assert!(Load::read("cpu0 1 2 3 4").is_err() && Load::read("cpu  1 2").is_err() && Load::read("").is_err());
    }
}
