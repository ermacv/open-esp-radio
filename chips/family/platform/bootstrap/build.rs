//! Generates the bootstrap entry's stack and clear (`bootstrap-entry.s`)
//! from the family's `[[sections]]` (`oer_chips_family_facts::sections`),
//! which every chip shares: the entry loads the top of the `stack` span and
//! zeroes the zeroed spans the bootstrap's linker script bounds.

use std::path::PathBuf;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=../../facts/layers/family.toml");
    let sections = oer_chips_family_facts::sections::family()?;
    let out = PathBuf::from(std::env::var_os("OUT_DIR").ok_or("cargo sets OUT_DIR")?);
    std::fs::write(
        out.join("bootstrap-entry.s"),
        oer_chips_family_facts::generate::bootstrap_entry(&sections)?,
    )?;
    Ok(())
}
