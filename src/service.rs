//! Holdfast as a service of this worker: put there by `start`, taken away by `remove`.

use std::fs;
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::net::UnixDatagram;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use virtax::Client;

use crate::node::Node;
use crate::record::Record;
use crate::report::STATUS;

pub const RECORD: &str = "/var/lib/holdfast";
const SETTINGS: &str = "/etc/holdfast";
const ENVIRONMENT: &str = "/etc/holdfast/environment";
/// The service runs a copy that only root can change and that stays when the one it was made of is gone.
const PROGRAMS: &str = "/usr/local/lib/holdfast";
const PROGRAM: &str = "/usr/local/lib/holdfast/holdfast";
const UNIT: &str = "/etc/systemd/system/holdfast.service";
const NAME: &str = "holdfast.service";
/// What wakes everyone when the daemon will not run.
const LET_GO_UNIT: &str = "/etc/systemd/system/holdfast-let-go.service";
const LET_GO_NAME: &str = "holdfast-let-go.service";
/// The longest that is waited for one more machine to wake.
pub const LET_GO: Duration = Duration::from_secs(30);
/// What of the caller's environment says how the cluster's API is reached.
const API: [&str; 2] = ["VIRTAX_API", "VIRTAX_API_KEY"];
/// The first kernel in which programs can stand in line on a device, before virtax's own.
const KERNEL: (u32, u32) = (6, 6);
/// The first that knows `RestartMode`.
const SYSTEMD: u32 = 254;

/// Checks that Holdfast can work here, then starts it now and with every start of the host.
///
/// # Errors
///
/// Everything that is missing, each with what to do about it.
pub async fn start(idle: Duration) -> Result<()> {
    let missing = missing().await;
    if !missing.is_empty() {
        bail!(
            "Holdfast cannot run here yet:\n{}",
            missing.iter().map(|one| format!("  - {one}")).collect::<Vec<_>>().join("\n")
        );
    }
    fs::create_dir_all(SETTINGS)?;
    let mut environment =
        fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(ENVIRONMENT)?;
    for name in API {
        writeln!(environment, "{name}={}", std::env::var(name)?)?;
    }
    fs::create_dir_all(PROGRAMS)?;
    // Not written over: it may be running.
    let new = format!("{PROGRAM}.new");
    fs::copy(std::env::current_exe()?, &new)?;
    fs::set_permissions(&new, fs::Permissions::from_mode(0o755))?;
    fs::rename(new, PROGRAM)?;
    fs::write(UNIT, unit(idle))?;
    fs::write(LET_GO_UNIT, let_go_unit())?;
    systemctl(&["daemon-reload"])?;
    systemctl(&["enable", "--quiet", NAME])?;
    if systemctl(&["restart", NAME]).is_err() {
        let said = Command::new("journalctl").args(["-u", NAME, "-n", "10", "--no-pager", "-o", "cat"]).output()?;
        bail!("it does not start; it last said:\n{}", String::from_utf8_lossy(&said.stdout));
    }
    Ok(())
}

/// Lets every machine go and takes away all that `start` and the daemon put here. Where nothing is, it does nothing.
///
/// # Errors
///
/// The machines that cannot be woken: then all stays as it is, so that their connections hold.
pub async fn remove() -> Result<()> {
    // SAFETY: a plain question.
    ensure!(unsafe { libc::geteuid() } == 0, "run it as root: use sudo");
    if Path::new(UNIT).exists() {
        // The daemon lets go of all by itself when it is stopped.
        let _ = systemctl(&["disable", "--now", "--quiet", NAME]);
        let _ = systemctl(&["stop", LET_GO_NAME]);
        // That it failed on its way out is no matter, that it still runs is.
        let state = Command::new("systemctl").args(["is-active", NAME]).output()?;
        let state = String::from_utf8_lossy(&state.stdout).trim().to_owned();
        ensure!(["inactive", "failed"].contains(&state.as_str()), "the daemon does not stop: it is {state}");
    }
    if Record::open(RECORD)?.all()?.is_empty() && !crate::plane::guards()? {
        crate::plane::remove()?;
    } else {
        settings();
        let let_go = async { Node::open(RECORD, STATUS).await?.let_go(LET_GO).await };
        let_go.await.context("nothing was taken away, as some machines still need it")?;
        crate::plane::remove()?;
    }
    for path in [UNIT, LET_GO_UNIT] {
        gone(fs::remove_file(path)).context(path)?;
    }
    for path in [SETTINGS, RECORD, PROGRAMS, "/run/holdfast"] {
        gone(fs::remove_dir_all(path)).context(path)?;
    }
    if Path::new("/run/systemd/system").exists() {
        systemctl(&["daemon-reload"])?;
        let _ = systemctl(&["reset-failed", NAME, LET_GO_NAME]);
    }
    Ok(())
}

/// Takes what is not said of the API from what `start` was told.
pub fn settings() {
    let settings = fs::read_to_string(ENVIRONMENT).unwrap_or_default();
    for (name, value) in settings.lines().filter_map(|line| line.split_once('=')) {
        if std::env::var_os(name).is_none() {
            // SAFETY: called before anything else of this process reads or writes the environment.
            unsafe { std::env::set_var(name, value) };
        }
    }
}

fn gone(removed: std::io::Result<()>) -> std::io::Result<()> {
    match removed {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

/// Whether the host is on its way down.
#[must_use]
pub fn host_stops() -> bool {
    let said = Command::new("systemctl").arg("is-system-running").output();
    said.is_ok_and(|said| said.stdout.starts_with(b"stopping"))
}

async fn missing() -> Vec<String> {
    let mut missing = Vec::new();
    // SAFETY: a plain question.
    if unsafe { libc::geteuid() } != 0 {
        missing.push("it is not run as root: use sudo --preserve-env=VIRTAX_API,VIRTAX_API_KEY".to_owned());
    }
    if !Path::new("/run/systemd/system").exists() {
        missing.push("systemd does not run this host: Holdfast is a service of it".to_owned());
    } else if systemctl(&["is-active", "--quiet", "virtax-worker"]).is_err() {
        missing.push("virtax-worker does not run here: run this on the cluster's worker".to_owned());
    }
    let said = Command::new("systemctl").arg("--version").output().map(|said| said.stdout).unwrap_or_default();
    if systemd(&String::from_utf8_lossy(&said)).is_none_or(|version| version < SYSTEMD) {
        missing.push(format!("systemd is older than {SYSTEMD}: update it"));
    }
    match fs::read_to_string("/proc/sys/kernel/osrelease").ok().as_deref().and_then(version) {
        Some(version) if version >= KERNEL => {}
        _ => missing.push(format!("the kernel is older than {}.{}: update it", KERNEL.0, KERNEL.1)),
    }
    let unset: Vec<&str> = API.into_iter().filter(|name| std::env::var_os(name).is_none()).collect();
    if !unset.is_empty() {
        missing.push(format!("{} is not set: give the API's address and a key of yours", unset.join(" and ")));
        return missing;
    }
    match workers().await {
        Ok(1) => {}
        Ok(count) => missing.push(format!("the cluster has {count} workers: this version keeps a cluster of one")),
        Err(why) => missing
            .push(format!("the API at {} does not answer: {why:#}", std::env::var("VIRTAX_API").unwrap_or_default())),
    }
    missing
}

async fn workers() -> Result<usize> {
    let client = Client::from_env().await?;
    let totals =
        tokio::time::timeout(Duration::from_secs(10), client.totals()).await.context("no answer in 10 s")??;
    Ok(totals.workers.try_into()?)
}

fn version(release: &str) -> Option<(u32, u32)> {
    let mut parts = release.split(['.', '-']);
    Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}

/// The version in what `systemctl --version` says.
fn systemd(said: &str) -> Option<u32> {
    said.strip_prefix("systemd ")?.split(|end: char| !end.is_ascii_digit()).next()?.parse().ok()
}

fn unit(idle: Duration) -> String {
    format!(
        "[Unit]
Description=Holdfast: idle virtax machines hibernate and keep their connections
After=virtax-worker.service network-online.target
Wants=network-online.target
OnFailure={LET_GO_NAME}
StartLimitIntervalSec=60
StartLimitBurst=10

[Service]
Type=notify
EnvironmentFile={ENVIRONMENT}
ExecStart={PROGRAM} daemon --idle {}
Restart=on-failure
RestartSec=1
# Only the failure that it does not come back from is one to OnFailure.
RestartMode=direct
TimeoutStopSec=infinity

[Install]
WantedBy=multi-user.target
",
        idle.as_secs()
    )
}

fn let_go_unit() -> String {
    format!(
        "[Unit]
Description=Holdfast: wake every machine it put to sleep
StartLimitIntervalSec=0

[Service]
Type=oneshot
EnvironmentFile={ENVIRONMENT}
ExecStart={PROGRAM} let-go
Restart=on-failure
RestartSec=5
"
    )
}

/// Tells systemd that everything is in place.
pub fn ready() {
    if let Some(socket) = std::env::var_os("NOTIFY_SOCKET")
        && let Err(why) = UnixDatagram::unbound().and_then(|from| from.send_to(b"READY=1", socket))
    {
        eprintln!("systemd was not told: {why}");
    }
}

#[must_use]
pub fn runs() -> bool {
    systemctl(&["is-active", "--quiet", NAME]).is_ok()
}

fn systemctl(words: &[&str]) -> Result<()> {
    let done = Command::new("systemctl").args(words).output().context("systemctl does not run")?;
    ensure!(done.status.success(), "systemctl {}: {}", words.join(" "), String::from_utf8_lossy(&done.stderr).trim());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_reads_a_kernels_version() {
        assert_eq!(version("6.17.0-41-generic\n"), Some((6, 17)));
        assert_eq!(version("7.0-rc1"), Some((7, 0)));
        assert_eq!(version("odd"), None);
        assert!(version("6.5.1") < Some(KERNEL) && version("6.17.0") > Some(KERNEL));
    }

    #[test]
    fn it_reads_the_version_of_systemd() {
        assert_eq!(systemd("systemd 257 (257.9-0ubuntu2.1)\n+PAM +AUDIT"), Some(257));
        assert_eq!(systemd("systemd 253-rc3\n"), Some(253));
        assert_eq!(systemd(""), None);
    }
}
