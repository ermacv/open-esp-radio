//! Renders the PAC from the chip's register model (`../registers/`) and the
//! facts of the units it names, by the register model's tool.
use std::path::{Path, PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=build.rs");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").ok_or("cargo sets OUT_DIR")?);
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../..");
    for input in oer_tools_registers_model::render_into(&root, "esp32s31", &out)? {
        println!("cargo:rerun-if-changed={}", input.display());
    }
    Ok(())
}
