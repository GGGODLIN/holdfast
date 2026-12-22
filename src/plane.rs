//! The packet program and what it keeps, held in the kernel by pins so that it outlives this process.

use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use aya::maps::{HashMap, MapData};
use aya::programs::SchedClassifier;
use aya::programs::links::{FdLink, LinkOrder};
use aya::programs::tc::{SchedClassifierLink, TcAttach, TcAttachType};
use aya::{Ebpf, EbpfLoader, Pod};

const PINS: &str = "/sys/fs/bpf/holdfast";
const PROGRAM: &str = "holdfast_tap";
const TAPS: &str = "virtax-x";

static OBJECT: &[u8] = aya::include_bytes_aligned!(concat!(env!("OUT_DIR"), "/holdfast.bpf.o"));

/// What the packet program keeps of a managed machine: `struct machine` in `holdfast.bpf.c`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Machine {
    pub guarded: u32,
    pad: u32,
    pub answered: u64,
    pub held: u64,
}

// SAFETY: integers alone, laid out without a hole.
unsafe impl Pod for Machine {}

pub struct Plane {
    ebpf: Ebpf,
}

impl Plane {
    /// Loads the packet program over the maps an earlier one left, if any.
    pub fn open() -> Result<Self> {
        std::fs::create_dir_all(links()).with_context(|| format!("{PINS} cannot be made"))?;
        let mut ebpf = EbpfLoader::new()
            .default_map_pin_directory(PINS)
            .load(OBJECT)
            .context("the kernel refused the packet program")?;
        program(&mut ebpf)?
            .load()
            .context("the kernel refused the packet program")?;
        Ok(Self { ebpf })
    }

    /// Puts the program before virtax's own on every machine's tap, and forgets the taps that are gone.
    pub fn attach(&mut self) -> Result<Vec<String>> {
        let taps = taps()?;
        for entry in std::fs::read_dir(links())? {
            let entry = entry?;
            if !taps.iter().any(|tap| tap.pin() == entry.path()) {
                std::fs::remove_file(entry.path())?;
            }
        }
        for tap in &taps {
            if tap.pin().exists() {
                continue;
            }
            let program = program(&mut self.ebpf)?;
            let place = TcAttach::Tcx {
                attach_type: TcAttachType::Ingress,
                order: LinkOrder::first(),
            };
            let id = program
                .attach(tap.index, place)
                .with_context(|| format!("not attached to {}", tap.name))?;
            let link: SchedClassifierLink = program.take_link(id)?;
            FdLink::try_from(link)?.pin(tap.pin())?;
        }
        Ok(taps.into_iter().map(|tap| tap.name).collect())
    }

    pub fn machines(&mut self) -> Result<HashMap<&mut MapData, u32, Machine>> {
        Ok(HashMap::try_from(
            self.ebpf.map_mut("hf_machines").context("no hf_machines")?,
        )?)
    }

    /// Says whether packets for the machine at `address` are kept from virtax.
    pub fn guard(&mut self, address: Ipv4Addr, guarded: bool) -> Result<()> {
        let mut machines = self.machines()?;
        let key = u32::from_ne_bytes(address.octets());
        let now = machines.get(&key, 0).unwrap_or_default();
        machines.insert(
            &key,
            &Machine {
                guarded: guarded.into(),
                ..now
            },
            0,
        )?;
        Ok(())
    }
}

/// Takes the program off every tap and forgets all it kept.
pub fn remove() -> Result<()> {
    match std::fs::remove_dir_all(PINS) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error).context(PINS),
        _ => Ok(()),
    }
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
}

fn links() -> PathBuf {
    Path::new(PINS).join("links")
}

fn program(ebpf: &mut Ebpf) -> Result<&mut SchedClassifier> {
    Ok(ebpf
        .program_mut(PROGRAM)
        .context("no program")?
        .try_into()?)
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
            taps.push(Tap {
                name,
                index: index.trim().parse()?,
            });
        }
    }
    Ok(taps)
}
