//! The interrupt controller's geometry and its pending owners, from the facts
//! the runtime's vectors are made of (`oer_build_chip_render::vectors`), and the registers of a
//! refused access (`oer_build_chip_render::refused`).
use std::path::{Path, PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=build.rs");
    let (facts, files) = oer_build_chip_facts::tracked::facts("esp32s31")?;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../..");
    for file in files {
        println!("cargo:rerun-if-changed={}", root.join(file).display());
    }
    let out = PathBuf::from(std::env::var_os("OUT_DIR").ok_or("cargo sets OUT_DIR")?);
    let geometry = oer_build_chip_facts::Vectors::of(&facts)?;
    std::fs::write(
        out.join("interrupts.rs"),
        oer_build_chip_render::vectors::rust(&geometry)?
            + &oer_build_chip_render::vectors::clic_bits(&geometry),
    )?;
    std::fs::write(
        out.join("pending.rs"),
        oer_build_chip_render::vectors::pending_banks(&geometry, "oer_soc_espressif_esp32s31_pac"),
    )?;
    let refused = facts
        .refused_access
        .as_ref()
        .ok_or("the chip names `[refused-access]`")?;
    std::fs::write(
        out.join("refused.rs"),
        oer_build_chip_render::refused::rust(refused),
    )?;
    Ok(())
}
