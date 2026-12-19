//! Renders the entry's stack top and clear (`entry.s`) from the family's
//! `[[sections]]` (`oer_tools_chip_render::sections::bootstrap_entry`) into
//! the build directory, where the entry includes it.

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=build.rs");
    let layout = oer_tools_chip_facts::sections::family()?;
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").ok_or("cargo sets OUT_DIR")?);
    std::fs::write(
        out.join("entry.s"),
        oer_tools_chip_render::sections::bootstrap_entry(&layout)?,
    )?;
    Ok(())
}
