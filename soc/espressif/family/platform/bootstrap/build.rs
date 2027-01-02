//! Renders the entry's stack top and clear (`entry.s`) from the family's
//! `[[sections]]` (`oer_build_chip_render::sections::bootstrap_entry`), and
//! its PMA program (`pma.s`) from the chain of the chip that its platform selects
//! through the platform port (`DEP_OER_SOC_ESPRESSIF_FAMILY_CONTRACTS_PLATFORM_CHIP`,
//! `oer_build_chip_render::pma::tracked`) and the alignment of its exception
//! entry (`trap.s`, `oer_build_chip_render::vectors::exception_entry`) from the
//! same chip, into the build directory, where the entry includes them. Without a
//! chip neither assembles.

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=DEP_OER_SOC_ESPRESSIF_FAMILY_CONTRACTS_PLATFORM_CHIP");
    let layout = oer_build_chip_facts::sections::family()?;
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").ok_or("cargo sets OUT_DIR")?);
    std::fs::write(
        out.join("entry.s"),
        oer_build_chip_render::sections::bootstrap_entry(&layout)?,
    )?;
    let chip = std::env::var_os("DEP_OER_SOC_ESPRESSIF_FAMILY_CONTRACTS_PLATFORM_CHIP")
        .map(|id| {
            id.into_string()
                .map_err(|id| format!("the port's chip id {id:?} is not UTF-8"))
        })
        .transpose()?;
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../../..");
    for (name, (text, files)) in [
        (
            "pma.s",
            oer_build_chip_render::pma::tracked(chip.as_deref())?,
        ),
        (
            "trap.s",
            oer_build_chip_render::vectors::exception_entry(chip.as_deref())?,
        ),
    ] {
        for file in files {
            println!("cargo:rerun-if-changed={}", root.join(file).display());
        }
        std::fs::write(out.join(name), text)?;
    }
    Ok(())
}
