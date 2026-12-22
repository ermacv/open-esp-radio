//! Renders the memory map's windows, the MMU's page and the devices'
//! chip selects from the chip facts.
use std::path::{Path, PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=build.rs");
    let (facts, files) = oer_tools_chip_facts::tracked::facts("esp32s31")?;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../..");
    for file in files {
        println!("cargo:rerun-if-changed={}", root.join(file).display());
    }
    let out = PathBuf::from(std::env::var_os("OUT_DIR").ok_or("cargo sets OUT_DIR")?);
    std::fs::write(
        out.join("memory.rs"),
        oer_tools_chip_render::memory_map(&facts)?,
    )?;
    std::fs::write(
        out.join("devices.rs"),
        oer_tools_chip_render::devices(&facts)?,
    )?;
    Ok(())
}
