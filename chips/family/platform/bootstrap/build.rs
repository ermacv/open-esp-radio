//! Renders the entry's stack top and clear (`entry.s`) from the family's
//! `[[sections]]` (`oer_tools_chip_render::sections::bootstrap_entry`), and
//! its PMA program (`pma.s`) from the chain of the chip the HAL selects
//! through the platform port (`DEP_OER_CHIPS_FAMILY_PLATFORM_PORT_CHIP`,
//! `oer_tools_chip_render::pma`), into the build directory, where the entry
//! includes them. Without a chip the program does not assemble.

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=DEP_OER_CHIPS_FAMILY_PLATFORM_PORT_CHIP");
    let layout = oer_tools_chip_facts::sections::family()?;
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").ok_or("cargo sets OUT_DIR")?);
    std::fs::write(
        out.join("entry.s"),
        oer_tools_chip_render::sections::bootstrap_entry(&layout)?,
    )?;
    let pma = match std::env::var_os("DEP_OER_CHIPS_FAMILY_PLATFORM_PORT_CHIP") {
        None => oer_tools_chip_render::pma::WITHOUT_CHIP.into(),
        Some(id) => {
            let id = id
                .into_string()
                .map_err(|id| format!("the port's chip id {id:?} is not UTF-8"))?;
            let (facts, files) = oer_tools_chip_facts::tracked::facts(&id)?;
            let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../..");
            for file in files {
                println!("cargo:rerun-if-changed={}", root.join(file).display());
            }
            oer_tools_chip_render::pma::assembly(&oer_tools_chip_facts::Pma::of(&facts)?)
        }
    };
    std::fs::write(out.join("pma.s"), pma)?;
    Ok(())
}
