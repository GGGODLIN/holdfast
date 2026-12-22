//! Which machines Holdfast told to hibernate, on disk: written down before the order is given.

use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};

pub struct Record {
    directory: PathBuf,
}

impl Record {
    pub fn open(directory: impl Into<PathBuf>) -> Result<Self> {
        let directory = directory.into();
        fs::create_dir_all(&directory).with_context(|| format!("{} cannot be made", directory.display()))?;
        Ok(Self { directory })
    }

    /// Writes `machine` down as told to hibernate now, and has it on the disk before it returns.
    pub fn add(&self, machine: &str) -> Result<()> {
        self.write(machine, SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
    }

    /// Writes down that the order was answered: whoever reads this later need not wait for it to take effect.
    pub fn settle(&self, machine: &str) -> Result<()> {
        self.write(machine, 0)
    }

    fn write(&self, machine: &str, at: u64) -> Result<()> {
        let new = self.directory.join(format!(".{machine}.new"));
        let mut file = File::create(&new)?;
        writeln!(file, "{at}")?;
        file.sync_all()?;
        fs::rename(&new, self.directory.join(machine))?;
        File::open(&self.directory)?.sync_all()?;
        Ok(())
    }

    /// When `machine` was told to hibernate, if it is written down.
    pub fn told(&self, machine: &str) -> Result<Option<SystemTime>> {
        match fs::read_to_string(self.directory.join(machine)) {
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error).context(format!("the record of {machine}")),
            Ok(text) => {
                // That it is written down is what counts; when, only for the first seconds.
                let at = text.trim().parse().unwrap_or_else(|_| {
                    eprintln!("the record of {machine} says {text:?} and no time: taken for an old one");
                    0
                });
                Ok(Some(UNIX_EPOCH + Duration::from_secs(at)))
            }
        }
    }

    /// Every machine written down.
    pub fn all(&self) -> Result<Vec<String>> {
        let mut machines = Vec::new();
        for entry in fs::read_dir(&self.directory)? {
            let name = entry?.file_name().to_string_lossy().into_owned();
            if !name.starts_with('.') {
                machines.push(name);
            }
        }
        Ok(machines)
    }

    pub fn strike(&self, machine: &str) -> Result<()> {
        match fs::remove_file(self.directory.join(machine)) {
            Err(error) if error.kind() != ErrorKind::NotFound => Err(error.into()),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_machine_written_down_stays_so_whatever_became_of_its_record() {
        let directory = std::env::temp_dir().join(format!("holdfast-record-{}", std::process::id()));
        let record = Record::open(&directory).unwrap();
        assert_eq!(record.told("mch_1").unwrap(), None);
        record.add("mch_1").unwrap();
        assert!(record.told("mch_1").unwrap().unwrap().elapsed().unwrap() < Duration::from_secs(5));
        record.settle("mch_1").unwrap();
        assert_eq!(record.told("mch_1").unwrap(), Some(UNIX_EPOCH));
        for broken in ["", "soon", "\0\0\0"] {
            fs::write(directory.join("mch_1"), broken).unwrap();
            assert_eq!(record.told("mch_1").unwrap(), Some(UNIX_EPOCH), "{broken:?}");
        }
        // One that was cut short before it took its place is none yet.
        fs::write(directory.join(".mch_2.new"), "17").unwrap();
        assert_eq!(record.all().unwrap(), ["mch_1"]);
        record.strike("mch_1").unwrap();
        record.strike("mch_1").unwrap();
        assert!(record.all().unwrap().is_empty());
        fs::remove_dir_all(directory).unwrap();
    }
}
