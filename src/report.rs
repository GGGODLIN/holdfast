//! What Holdfast says: one line for each thing that happened, and the state of every machine now.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

pub const STATUS: &str = "/run/holdfast/status.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Stage {
    Awake,
    FallingAsleep,
    Asleep,
    Waking,
}

impl Stage {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Awake => "awake",
            Self::FallingAsleep => "falling asleep",
            Self::Asleep => "asleep",
            Self::Waking => "waking",
        }
    }
}

/// A managed machine now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    pub name: String,
    pub stage: Stage,
    pub why: String,
    /// How often it was told to sleep since Holdfast came to this worker.
    pub slept: u64,
    /// How many probes were answered for it in all, and how many packets kept from it.
    pub answered: u64,
    pub held: u64,
}

/// All of them, by id.
pub type States = BTreeMap<String, State>;

#[derive(Serialize)]
struct Event<'a> {
    at: f64,
    machine: &'a str,
    #[serde(flatten)]
    state: &'a State,
}

pub struct Report {
    states: Mutex<States>,
    path: PathBuf,
}

impl Report {
    pub fn open(path: impl Into<PathBuf>) -> Result<Self> {
        let path = path.into();
        let directory = path.parent().context("a status file stands in a directory")?;
        fs::create_dir_all(directory).with_context(|| format!("{} cannot be made", directory.display()))?;
        let report = Self { states: Mutex::default(), path };
        report.write(&States::new())?;
        Ok(report)
    }

    /// Keeps `state` as the machine's, and says so when `news` is set or it came to another stage.
    pub fn tell(&self, machine: &str, state: State, news: bool) {
        let mut states = self.states.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let before = states.insert(machine.into(), state.clone());
        if before.as_ref() == Some(&state) {
            return;
        }
        if news || before.is_none_or(|before| before.stage != state.stage) {
            say(&Event { at: now(), machine, state: &state });
        }
        if let Err(why) = self.write(&states) {
            eprintln!("{} is not written: {why:#}", self.path.display());
        }
    }

    #[must_use]
    pub fn states(&self) -> States {
        self.states.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }

    pub fn forget(&self, machine: &str) {
        let mut states = self.states.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        states.remove(machine);
        let _ = self.write(&states);
    }

    fn write(&self, states: &States) -> Result<()> {
        let new = self.path.with_extension("new");
        fs::write(&new, serde_json::to_vec(states)?)?;
        Ok(fs::rename(&new, &self.path)?)
    }
}

/// What was last written there.
pub fn read(path: &Path) -> Result<States> {
    let text = fs::read(path).with_context(|| format!("{} cannot be read", path.display()))?;
    serde_json::from_slice(&text).with_context(|| format!("{} is not a status", path.display()))
}

fn say(what: &impl Serialize) {
    if let Ok(line) = serde_json::to_string(what) {
        println!("{line}");
    }
}

fn now() -> f64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    (since.as_secs_f64() * 1000.0).round() / 1000.0
}
