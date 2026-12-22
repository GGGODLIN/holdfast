//! Drives the packet program by hand, for the cluster tests that need no daemon.

use anyhow::{Result, bail};
use holdfast::plane::{self, Plane};

fn main() -> Result<()> {
    let words: Vec<String> = std::env::args().skip(1).collect();
    match words.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["attach"] => println!("{}", Plane::open()?.attach()?.join("\n")),
        ["detach"] => plane::remove()?,
        ["guard", address] => {
            let mut plane = Plane::open()?;
            plane.attach()?;
            plane.guard(address.parse()?, true)?;
        }
        ["manage" | "unguard", address] => {
            let mut plane = Plane::open()?;
            plane.attach()?;
            plane.guard(address.parse()?, false)?;
        }
        ["show"] => {
            for found in Plane::open()?.machines()?.iter() {
                let (address, machine) = found?;
                println!(
                    "{} {machine:?}",
                    std::net::Ipv4Addr::from(address.to_ne_bytes())
                );
            }
        }
        _ => bail!("attach, detach, manage ADDRESS, guard ADDRESS, unguard ADDRESS or show"),
    }
    Ok(())
}
