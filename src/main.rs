use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Result, bail};
use clap::{Parser, Subcommand};
use holdfast::node::Node;
use holdfast::report::{self, STATUS, States};
use holdfast::{demo, service};
use tokio::signal::unix::{SignalKind, signal};

/// Lets idle virtax machines hibernate without their TCP connections breaking.
///
/// Give a machine the label holdfast=on and it is put to sleep whenever it has nothing to do. While it sleeps its peers
/// are told that it is still there, and the first thing that needs it wakes it.
#[derive(Parser)]
#[command(version)]
struct Holdfast {
    #[command(subcommand)]
    what: What,
}

#[derive(Subcommand)]
enum What {
    /// Check this worker, then start keeping its labelled machines, now and after every restart
    Start {
        /// How long a machine has to do nothing before it sleeps
        #[arg(long, value_name = "SECONDS", default_value_t = 60, value_parser = clap::value_parser!(u64).range(1..))]
        idle: u64,
    },
    /// Show each labelled machine: whether it sleeps, and if not, why
    Status {
        /// As JSON
        #[arg(long)]
        json: bool,
    },
    /// Wake every machine it put to sleep, then leave nothing of Holdfast on this worker
    Remove,
    /// Show the difference on this cluster: one conversation with a machine that is simply hibernated, and the same
    /// with one that Holdfast keeps
    Demo {
        /// How long the machine sleeps each time
        #[arg(long, value_name = "SECONDS", default_value_t = 20)]
        asleep: u64,
        /// Write everything that happened to this file, as JSON
        #[arg(long, value_name = "FILE")]
        record: Option<PathBuf>,
    },
    #[command(hide = true)]
    LetGo,
    #[command(hide = true)]
    Daemon {
        #[arg(long)]
        idle: u64,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    match Holdfast::parse().what {
        What::Start { idle } => {
            service::start(Duration::from_secs(idle)).await?;
            println!("Holdfast runs. Label a machine and it sleeps once it did nothing for {idle} s:");
            println!("  vx machine update MACHINE --label holdfast=on");
        }
        What::Status { json } => status(json)?,
        What::Remove => {
            service::remove().await?;
            println!("Holdfast is gone. Every machine it put to sleep is awake.");
        }
        What::Demo { asleep, record } => {
            if !service::runs() {
                bail!("Holdfast does not run here: start it with holdfast start");
            }
            service::settings();
            demo::run(Duration::from_secs(asleep), record.as_deref()).await?;
        }
        What::LetGo => Node::open(service::RECORD, STATUS).await?.let_go(service::LET_GO).await?,
        What::Daemon { idle } => {
            let node = Node::open(service::RECORD, STATUS).await?;
            service::ready();
            let mut told = signal(SignalKind::terminate())?;
            tokio::select! {
                () = node.run(Duration::from_secs(idle)) => {}
                // With the host going down its machines go too: there is nobody to wake them for.
                _ = told.recv() => if !service::host_stops() { node.let_go(service::LET_GO).await? },
            }
        }
    }
    Ok(())
}

fn status(json: bool) -> Result<()> {
    if !service::runs() {
        bail!("Holdfast does not run here: start it with holdfast start");
    }
    let states = report::read(Path::new(STATUS))?;
    if json {
        println!("{}", serde_json::to_string_pretty(&states)?);
    } else if states.is_empty() {
        println!("no machine carries the label holdfast=on");
    } else {
        show(&states);
    }
    Ok(())
}

fn show(states: &States) {
    let name = states.values().map(|state| state.name.len()).max().unwrap_or(0).max(4);
    println!("{:<24} {:<name$} {:<14} {:>5} {:>8}  WHY", "MACHINE", "NAME", "NOW", "SLEPT", "ANSWERED");
    for (id, state) in states {
        let now = state.stage.name();
        println!("{id:<24} {:<name$} {now:<14} {:>5} {:>8}  {}", state.name, state.slept, state.answered, state.why);
    }
}
