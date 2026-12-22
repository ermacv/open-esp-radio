//! Renders the regulatory domains (`facts/domains.toml`) by their tool.
use std::path::{Path, PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=build.rs");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").ok_or("cargo sets OUT_DIR")?);
    let facts = Path::new(env!("CARGO_MANIFEST_DIR")).join("facts/domains.toml");
    let read = oer_build_regulatory_generate::render_into(&facts, &out)?;
    println!("cargo:rerun-if-changed={}", read.display());
    Ok(())
}
