//! Compiles the packet program for the kernel, and the rule it follows a second time for the tests:
//! both from the same `rule.h`.

use std::path::PathBuf;
use std::process::Command;

fn main() -> anyhow::Result<()> {
    println!("cargo::rerun-if-changed=src/bpf");
    let out = PathBuf::from(std::env::var("OUT_DIR")?);
    cc::Build::new()
        .file("src/bpf/rule_for_tests.c")
        .warnings(true)
        .warnings_into_errors(true)
        .compile("rule");

    let architecture = std::env::var("CARGO_CFG_TARGET_ARCH")?;
    let include = format!("/usr/include/{architecture}-linux-gnu");
    let clang = std::env::var("HOLDFAST_CLANG").unwrap_or_else(|_| "clang".into());
    let status = Command::new(&clang)
        .args([
            "-target", "bpf", "-mcpu=v3", "-O2", "-g", "-Wall", "-Werror", "-I", &include, "-c",
        ])
        .arg("src/bpf/holdfast.bpf.c")
        .arg("-o")
        .arg(out.join("holdfast.bpf.o"))
        .status()
        .map_err(|error| {
            anyhow::anyhow!("{clang} does not run ({error}): install clang and libbpf-dev")
        })?;
    anyhow::ensure!(
        status.success(),
        "{clang} could not compile the packet program"
    );
    Ok(())
}
