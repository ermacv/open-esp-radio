//! Renders the numbers that the image chose of its radio: its manifest's, by the image pipeline.

use std::path::PathBuf;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=build.rs");
    println!(
        "cargo:rerun-if-env-changed={}",
        oer_build_image_radio::VARIABLE
    );
    let out = PathBuf::from(std::env::var_os("OUT_DIR").ok_or("cargo sets OUT_DIR")?);
    let handed = std::env::var(oer_build_image_radio::VARIABLE).ok();
    std::fs::write(
        out.join("numbers.rs"),
        oer_build_image_radio::rendered(handed.as_deref())?,
    )?;
    Ok(())
}
