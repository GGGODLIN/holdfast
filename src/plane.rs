//! The packet program and what it keeps, held in the kernel by pins so that it outlives this process.

use std::net::{Ipv4Addr, SocketAddrV4};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};
use aya::maps::{HashMap, MapData, MapError, RingBuf};
use aya::programs::SchedClassifier;
use aya::programs::links::{FdLink, LinkOrder};
use aya::programs::tc::{SchedClassifierLink, TcAttach, TcAttachType};
use aya::{Ebpf, EbpfLoader, Pod};

use crate::idle::Seen;

const PINS: &str = "/sys/fs/bpf/holdfast";
const PROGRAM: &str = "holdfast_tap";
const TAPS: &str = "virtax-x";
/// How long a closed connection is kept: its last packets may come again.
const LINGER: Duration = Duration::from_secs(60);

static OBJECT: &[u8] = aya::include_bytes_aligned!(concat!(env!("OUT_DIR"), "/holdfast.bpf.o"));

/// What the packet program keeps of a managed machine: `struct machine` in `holdfast.bpf.c`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Machine {
    pub guarded: u32,
    pub news: u32,
    pub answered: u64,
    pub held: u64,
    pub slept: u64,
}

/// Which connection of which machine: `struct key`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key {
    machine: u32,
    peer: u32,
    machine_port: [u8; 2],
    peer_port: [u8; 2],
}

/// What passed on it: `struct connection` in `holdfast.bpf.c`, with `struct hf_connection` of `rule.h` in it.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Connection {
    numbers: [u32; 6],
    windows: [u16; 2],
    machine_seen: u8,
    peer_seen: u8,
    stamped: u8,
    owes: u8,
    machine_closed: u8,
    peer_closed: u8,
    pad: [u8; 6],
    used: u64,
}

impl Connection {
    fn closed(&self) -> bool {
        self.machine_closed != 0 && self.peer_closed != 0
    }
}

// SAFETY: integers alone, laid out without a hole.
unsafe impl Pod for Machine {}
// SAFETY: as above.
unsafe impl Pod for Key {}
// SAFETY: as above.
unsafe impl Pod for Connection {}

pub struct Plane {
    ebpf: Ebpf,
    /// How often a tap was found that had already carried something past the program.
    late: u64,
}

impl Plane {
    /// Loads the packet program over the maps an earlier one left, if any, and puts it on every tap.
    pub fn open() -> Result<Self> {
        std::fs::create_dir_all(links()).with_context(|| format!("{PINS} cannot be made"))?;
        let mut ebpf = EbpfLoader::new()
            .default_map_pin_directory(PINS)
            .load(OBJECT)
            .context("the kernel refused the packet program")?;
        program(&mut ebpf)?.load().context("the kernel refused the packet program")?;
        let mut plane = Self { ebpf, late: 0 };
        plane.attach()?;
        Ok(plane)
    }

    /// Puts the program before virtax's own on every machine's tap that lacks it, and forgets the taps that are gone.
    ///
    /// What is known of a connection holds only while nothing passed unseen: when a tap already carried something,
    /// every connection of an awake machine is to be seen anew.
    pub fn attach(&mut self) -> Result<()> {
        let taps = taps()?;
        for entry in std::fs::read_dir(links())? {
            let entry = entry?;
            if !taps.iter().any(|tap| tap.pin() == entry.path()) {
                std::fs::remove_file(entry.path())?;
            }
        }
        let mut late = false;
        for tap in taps.iter().filter(|tap| !tap.pin().exists()) {
            let place = TcAttach::Tcx { attach_type: TcAttachType::Ingress, order: LinkOrder::first() };
            let program = program(&mut self.ebpf)?;
            let id = match program.attach(tap.index, place) {
                // Gone since it was listed.
                Err(_) if !tap.exists() => continue,
                attached => attached.with_context(|| format!("not attached to {}", tap.name))?,
            };
            let link: SchedClassifierLink = program.take_link(id)?;
            FdLink::try_from(link)?.pin(tap.pin())?;
            late |= tap.carried_something();
        }
        if late {
            self.late += 1;
            let machines = self.machines()?;
            let awake = |key: &Key| machines.get(&key.machine, 0).is_ok_and(|machine| machine.guarded == 0);
            let unsure: Vec<Key> = self.connections()?.keys().filter_map(Result::ok).filter(awake).collect();
            self.drop_connections(&unsure)?;
        }
        Ok(())
    }

    /// Changes whenever something may have passed unseen.
    #[must_use]
    pub fn late(&self) -> u64 {
        self.late
    }

    /// The addresses of machines something arrived for, as it arrives.
    pub fn news(&mut self) -> Result<RingBuf<MapData>> {
        Ok(self.ebpf.take_map("hf_news").context("no hf_news")?.try_into()?)
    }

    pub fn machine(&self, address: Ipv4Addr) -> Result<Machine> {
        Ok(self.machines()?.get(&number(address), 0).unwrap_or_default())
    }

    /// Starts keeping what passes for the machine at `address`, if that is not done already.
    pub fn manage(&mut self, address: Ipv4Addr) -> Result<()> {
        match self.machines()?.get(&number(address), 0) {
            Err(MapError::KeyNotFound) => self.write(address, Machine::default()),
            known => Ok(known.map(|_| ())?),
        }
    }

    /// Keeps the packets for the machine at `address` from virtax; with `news`, something is taken to have come already.
    pub fn guard(&mut self, address: Ipv4Addr, news: bool) -> Result<()> {
        let now = self.machine(address)?;
        self.write(address, Machine { guarded: 1, news: news.into(), slept: now.slept + 1, ..now })
    }

    /// Lets them through again.
    pub fn release(&mut self, address: Ipv4Addr) -> Result<()> {
        let now = self.machine(address)?;
        self.write(address, Machine { guarded: 0, news: 0, ..now })
    }

    /// Whether a peer of the machine at `address` waits for it to send something.
    pub fn owes(&self, address: Ipv4Addr) -> Result<bool> {
        Ok(self.seen(address)?.iter().any(|one| one.owes))
    }

    /// What passed on the connections of the machine at `address` that are not closed.
    pub fn seen(&self, address: Ipv4Addr) -> Result<Vec<Seen>> {
        let (machine, now) = (number(address), now());
        let connections = self.connections()?;
        let its =
            connections.iter().filter_map(Result::ok).filter(|(key, one)| key.machine == machine && !one.closed());
        let end = |address: u32, port| SocketAddrV4::new(address.to_ne_bytes().into(), u16::from_be_bytes(port));
        Ok(its
            .map(|(key, one)| Seen {
                local: end(key.machine, key.machine_port),
                peer: end(key.peer, key.peer_port),
                both: one.machine_seen != 0 && one.peer_seen != 0,
                owes: one.owes != 0,
                quiet: now.saturating_sub(Duration::from_nanos(one.used)),
            })
            .collect())
    }

    /// Forgets the connections that ended a while ago.
    pub fn sweep(&mut self) -> Result<()> {
        let old = now().saturating_sub(LINGER);
        let ended =
            |(key, one): (Key, Connection)| (one.closed() && Duration::from_nanos(one.used) < old).then_some(key);
        let ended: Vec<Key> = self.connections()?.iter().filter_map(Result::ok).filter_map(ended).collect();
        self.drop_connections(&ended)
    }

    /// Stops keeping what passes for the machine at `address`.
    pub fn leave(&mut self, address: Ipv4Addr) -> Result<()> {
        self.forget_connections(address)?;
        let map = self.ebpf.map_mut("hf_machines").context("no hf_machines")?;
        let mut machines: HashMap<_, u32, Machine> = HashMap::try_from(map)?;
        match machines.remove(&number(address)) {
            Err(MapError::KeyNotFound) | Ok(()) => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    /// Forgets what passed on the connections of the machine at `address`.
    pub fn forget_connections(&mut self, address: Ipv4Addr) -> Result<()> {
        let machine = number(address);
        let its: Vec<Key> =
            self.connections()?.keys().filter_map(Result::ok).filter(|key| key.machine == machine).collect();
        self.drop_connections(&its)
    }

    /// The addresses of the machines whose packets are kept from virtax.
    pub fn guarded(&self) -> Result<Vec<Ipv4Addr>> {
        let machines = self.machines()?;
        let guarded = machines.iter().filter_map(Result::ok).filter(|(_, machine)| machine.guarded != 0);
        Ok(guarded.map(|(address, _)| address.to_ne_bytes().into()).collect())
    }

    pub fn machines(&self) -> Result<HashMap<&MapData, u32, Machine>> {
        Ok(HashMap::try_from(self.ebpf.map("hf_machines").context("no hf_machines")?)?)
    }

    fn connections(&self) -> Result<HashMap<&MapData, Key, Connection>> {
        Ok(HashMap::try_from(self.ebpf.map("hf_connections").context("no hf_connections")?)?)
    }

    fn drop_connections(&mut self, keys: &[Key]) -> Result<()> {
        let map = self.ebpf.map_mut("hf_connections").context("no hf_connections")?;
        let mut connections: HashMap<_, Key, Connection> = HashMap::try_from(map)?;
        for key in keys {
            // The program drops them too, on a reset.
            let _ = connections.remove(key);
        }
        Ok(())
    }

    fn write(&mut self, address: Ipv4Addr, machine: Machine) -> Result<()> {
        let map = self.ebpf.map_mut("hf_machines").context("no hf_machines")?;
        HashMap::try_from(map)?.insert(&number(address), &machine, 0)?;
        Ok(())
    }
}

/// Whether some machine's packets are kept from virtax now.
pub fn guards() -> Result<bool> {
    Ok(Path::new(PINS).exists() && !Plane::open()?.guarded()?.is_empty())
}

/// Takes the program off every tap and forgets all it kept.
pub fn remove() -> Result<()> {
    match std::fs::remove_dir_all(PINS) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error).context(PINS),
        _ => Ok(()),
    }
}

/// An address as the packet program has it: as it stands on the wire.
fn number(address: Ipv4Addr) -> u32 {
    u32::from_ne_bytes(address.octets())
}

/// The time by the clock the packet program reads.
fn now() -> Duration {
    let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: it writes one timespec where it is told.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut time) };
    Duration::new(time.tv_sec as u64, time.tv_nsec as u32)
}

struct Tap {
    name: String,
    index: u32,
}

impl Tap {
    /// Named by its index too: a machine that woke has a tap of the same name that is another device.
    fn pin(&self) -> PathBuf {
        links().join(format!("{}-{}", self.name, self.index))
    }

    fn device(&self) -> PathBuf {
        Path::new("/sys/class/net").join(&self.name)
    }

    fn exists(&self) -> bool {
        std::fs::read_to_string(self.device().join("ifindex")).is_ok_and(|index| index.trim() == self.index.to_string())
    }

    /// Whether its machine sent anything before now. The kernel counts a packet a moment after it is dealt with, so
    /// one that slipped by just before the program was attached is given that moment.
    fn carried_something(&self) -> bool {
        std::thread::sleep(std::time::Duration::from_millis(1));
        std::fs::read_to_string(self.device().join("statistics/rx_packets")).is_ok_and(|count| count.trim() != "0")
    }
}

fn links() -> PathBuf {
    Path::new(PINS).join("links")
}

fn program(ebpf: &mut Ebpf) -> Result<&mut SchedClassifier> {
    Ok(ebpf.program_mut(PROGRAM).context("no program")?.try_into()?)
}

fn taps() -> Result<Vec<Tap>> {
    let mut taps = Vec::new();
    for entry in std::fs::read_dir("/sys/class/net")? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with(TAPS) {
            continue;
        }
        // One that is gone by now is no tap any more.
        if let Ok(index) = std::fs::read_to_string(entry.path().join("ifindex")) {
            taps.push(Tap { name, index: index.trim().parse()? });
        }
    }
    Ok(taps)
}
