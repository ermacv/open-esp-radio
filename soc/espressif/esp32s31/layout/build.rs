//! Generates from the chip facts the board's `LAYOUT`, the windows of its memory and the MMU's page, and
//! the devices' chip selects.

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (layout, files) = oer_build_chip_render::tracked_layout("esp32s31")?;
    let (facts, read) = oer_build_chip_facts::tracked::facts("esp32s31")?;
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../..");
    for file in files.into_iter().chain(read) {
        println!("cargo:rerun-if-changed={}", root.join(file).display());
    }
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").ok_or("cargo sets OUT_DIR")?);
    std::fs::write(out.join("layout.rs"), layout)?;
    std::fs::write(
        out.join("memory.rs"),
        oer_build_chip_render::memory_map(&facts)?,
    )?;
    std::fs::write(
        out.join("devices.rs"),
        oer_build_chip_render::devices(&facts)?,
    )?;
    Ok(())
}
