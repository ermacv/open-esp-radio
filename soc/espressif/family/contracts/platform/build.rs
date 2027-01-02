//! Generates the hart geometry of the chip the chip's platform selects by a feature
//! (`geometry.rs`, the PAC's generator `hart_geometry` over the same facts)
//! and publishes the chip's id as this package's `chip` metadata. Without a
//! chip feature it generates nothing.

use std::path::{Path, PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rustc-check-cfg=cfg(chip_geometry)");
    let chips: Vec<&str> = oer_build_chip_facts::tracked::ids()
        .into_iter()
        .filter(|id| std::env::var_os(format!("CARGO_FEATURE_{}", id.to_uppercase())).is_some())
        .collect();
    let id = match chips.as_slice() {
        [] => return Ok(()),
        [id] => *id,
        _ => {
            return Err(
                format!("a chip's platform selects exactly one chip, not {chips:?}").into(),
            );
        }
    };
    let (facts, files) = oer_build_chip_facts::tracked::facts(id)?;
    let vectors = oer_build_chip_facts::Vectors::of(&facts)?;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../../..");
    for file in files {
        println!("cargo::rerun-if-changed={}", root.join(file).display());
    }
    let out = PathBuf::from(std::env::var_os("OUT_DIR").ok_or("cargo sets OUT_DIR")?);
    let mut geometry = oer_build_chip_render::hart_geometry(vectors.harts, vectors.boot_hart)?;
    geometry.push_str(&oer_build_chip_render::debug_triggers(&facts)?);
    geometry.push_str(&oer_build_chip_render::exception_frames(&facts)?);
    std::fs::write(out.join("geometry.rs"), geometry)?;
    println!("cargo::rustc-cfg=chip_geometry");
    println!("cargo::metadata=chip={id}");
    Ok(())
}
