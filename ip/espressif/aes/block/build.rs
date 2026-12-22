//! Renders the unit's registers and divisions (its facts, `../facts/`) by
//! the register shape's tool.
use std::path::{Path, PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=build.rs");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").ok_or("cargo sets OUT_DIR")?);
    let directory = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .ok_or("the block's crate lies in its unit's directory")?;
    for file in oer_tools_registers_shape::unit::render_into(directory, &out)? {
        println!("cargo:rerun-if-changed={}", file.display());
    }
    Ok(())
}
