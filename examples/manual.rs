//! Drives the packet program and the keeper by hand, for the cluster tests that are to decide themselves when a
//! machine sleeps.

use std::net::Ipv4Addr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Result, bail};
use holdfast::keeper::keep;
use holdfast::node::{Node, Rest};
use holdfast::plane::{self, Plane};
use tokio::io::{AsyncBufReadExt, BufReader};

#[tokio::main]
async fn main() -> Result<()> {
    let words: Vec<String> = std::env::args().skip(1).collect();
    match words.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["attach"] => Plane::open()?.attach()?,
        ["detach"] => plane::remove()?,
        ["manage", address] => Plane::open()?.manage(address.parse()?)?,
        ["guard", address] => Plane::open()?.guard(address.parse()?, false)?,
        ["unguard", address] => Plane::open()?.release(address.parse()?)?,
        ["show"] => {
            for found in Plane::open()?.machines()?.iter() {
                let (address, machine) = found?;
                println!("{} {machine:?}", Ipv4Addr::from(address.to_ne_bytes()));
            }
        }
        // Keeps one machine, and takes it for idle at each line it is given.
        ["keep", machine] => {
            let node = Node::open("/tmp/holdfast-manual", "/tmp/holdfast-manual.json").await?;
            let told = Arc::new(AtomicBool::new(false));
            let managed = Arc::new(AtomicBool::new(true));
            let mut kept = node.find(machine, Rest::WhenTold(Arc::clone(&told)), managed).await?;
            let look = kept.look();
            tokio::spawn(async move { keep(&mut kept).await });
            let mut lines = BufReader::new(tokio::io::stdin()).lines();
            while lines.next_line().await?.is_some() {
                told.store(true, Ordering::Relaxed);
                look.notify_one();
            }
        }
        _ => bail!("attach, detach, manage ADDRESS, guard ADDRESS, unguard ADDRESS, show or keep MACHINE"),
    }
    Ok(())
}
