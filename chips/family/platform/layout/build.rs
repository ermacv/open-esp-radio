//! Generates the runtime's zeroed regions (`zeroed-regions.rs`, read by
//! `zeroed.rs`) from the family's `[[sections]]`
//! (`oer_chips_family_facts::sections`), which every chip shares.

use std::path::PathBuf;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=../../facts/layers/family.toml");
    let sections = oer_chips_family_facts::sections::family()?;
    let out = PathBuf::from(std::env::var_os("OUT_DIR").ok_or("cargo sets OUT_DIR")?);
    std::fs::write(
        out.join("zeroed-regions.rs"),
        oer_chips_family_facts::generate::zeroed_regions(&sections),
    )?;
    Ok(())
}
