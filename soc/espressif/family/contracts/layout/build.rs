//! Renders `section!` (`sections.rs`) from the family's link rows and the
//! runtime's zeroed regions (`zeroed-regions.rs`) from its `[[sections]]`
//! (`oer_build_chip_render::sections`) and the size of the bootstrap's words
//! (`start-words.rs`) into the build directory, where the crate includes them.

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=build.rs");
    let layout = oer_build_chip_facts::sections::family()?;
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").ok_or("cargo sets OUT_DIR")?);
    std::fs::write(
        out.join("sections.rs"),
        oer_build_chip_render::sections::section_names(&layout),
    )?;
    std::fs::write(
        out.join("zeroed-regions.rs"),
        oer_build_chip_render::sections::zeroed_regions(&layout),
    )?;
    std::fs::write(
        out.join("start-words.rs"),
        oer_build_chip_render::sections::start_words(),
    )?;
    Ok(())
}
