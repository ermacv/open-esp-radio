//! Generates the runtime's vector entries, the constructor of an image's vector
//! tables and the interrupt table's CPU lines from the facts of the
//! chip the HAL selects through the platform port, whose build publishes its
//! id as the port's `chip` metadata (`DEP_OER_SOC_ESPRESSIF_FAMILY_CONTRACTS_PLATFORM_CHIP`)
//! (`oer_build_chip_render::vectors`):
//! `vectors.rs`, `vector-tables.rs`, `vector-markers.rs`, `vectors.s`, the
//! secondary harts' entries and roots (`secondary.s`, `secondary.rs`), and sets
//! `chip_vectors`. Without a chip (host tests of
//! this package alone) it generates nothing.
//!
//! It also sets `isr_stack_guard` unless the image declines its interrupt
//! stacks' guards (`OPEN_RADIO_ISR_STACK_GUARD`, which the image pipeline
//! sets from `[package.metadata.open-radio] isr-stack-guard`; absent, as in
//! host tests, the key's default, placed), and `stack_guard` unless it
//! declines its task stacks' (`OPEN_RADIO_STACK_GUARD`, from
//! `stack-guard`): only then is a guard's arming compiled. And `stack_paint`
//! unless the pipeline says that the image's stacks are `plain`
//! (`OPEN_RADIO_STACK_PAINT`): only then does the start paint them and is their depth asked.

use std::path::{Path, PathBuf};

/// The variable that carries the image's used harts, one bit a hart.
const USED_HARTS: &str = "OPEN_RADIO_USED_HARTS";

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=DEP_OER_SOC_ESPRESSIF_FAMILY_CONTRACTS_PLATFORM_CHIP");
    println!("cargo::rustc-check-cfg=cfg(chip_vectors)");
    for (variable, cfg, words) in [
        (
            "OPEN_RADIO_ISR_STACK_GUARD",
            "isr_stack_guard",
            ["placed", "declined"],
        ),
        (
            "OPEN_RADIO_STACK_GUARD",
            "stack_guard",
            ["placed", "declined"],
        ),
        (
            "OPEN_RADIO_STACK_PAINT",
            "stack_paint",
            ["painted", "plain"],
        ),
    ] {
        choice(variable, cfg, words)?;
    }
    let Some(id) = std::env::var_os("DEP_OER_SOC_ESPRESSIF_FAMILY_CONTRACTS_PLATFORM_CHIP") else {
        return Ok(());
    };
    let id = id
        .into_string()
        .map_err(|id| format!("the port's chip id {id:?} is not UTF-8"))?;
    let id = id.as_str();
    let (facts, files) = oer_build_chip_facts::tracked::facts(id)?;
    // The harts the image runs (the stage-two header's used-hart word, which
    // the image pipeline sets from the image's `harts`); absent, as in a
    // build outside the pipeline, every hart of the chip.
    println!("cargo:rerun-if-env-changed={USED_HARTS}");
    let vectors = oer_build_chip_facts::Vectors::of(&facts)?;
    let vectors = match std::env::var(USED_HARTS) {
        Err(std::env::VarError::NotPresent) => vectors,
        Ok(mask) => vectors.used_by(
            mask.parse()
                .map_err(|_| format!("{USED_HARTS} is a mask of harts, not {mask:?}"))?,
        )?,
        Err(std::env::VarError::NotUnicode(value)) => {
            return Err(format!("{USED_HARTS} {value:?} is not UTF-8").into());
        }
    };
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../../..");
    for file in files {
        println!("cargo:rerun-if-changed={}", root.join(file).display());
    }
    let out = PathBuf::from(std::env::var_os("OUT_DIR").ok_or("cargo sets OUT_DIR")?);
    // An image that runs secondary harts has their generated entries: the
    // PMA program and one `SECONDARY_ENTRY` per hart. The Rust of the
    // entries is generated always: without a secondary it names none.
    let secondary_assembly = if vectors.secondaries().next().is_some() {
        let pma = oer_build_chip_facts::Pma::of(&facts)?;
        oer_build_chip_render::vectors::secondary_assembly(&vectors, &pma)
    } else {
        String::new()
    };
    let secondary_rust = oer_build_chip_render::vectors::secondary_rust(&vectors);
    // The layout's sections are the family's: every chip shares them.
    let layout = oer_build_chip_facts::sections::family()?;
    for (name, text) in [
        (
            "section-symbols.rs",
            oer_build_chip_render::sections::runtime_symbols(&layout),
        ),
        (
            "entry-sections.s",
            oer_build_chip_render::sections::runtime_entry(&layout),
        ),
        ("secondary.s", secondary_assembly),
        ("secondary.rs", secondary_rust),
        (
            "vectors.rs",
            oer_build_chip_render::vectors::rust(&vectors)?,
        ),
        (
            "vector-markers.rs",
            oer_build_chip_render::vectors::vector_markers(&vectors),
        ),
        (
            "vector-tables.rs",
            oer_build_chip_render::vectors::vector_tables(&vectors)?,
        ),
        (
            "stack-symbols.rs",
            oer_build_chip_render::stacks::symbols(&vectors),
        ),
        (
            "vectors.s",
            oer_build_chip_render::vectors::assembly(&vectors),
        ),
        (
            "stack-paint.s",
            oer_build_chip_render::vectors::stack_paint(&vectors),
        ),
    ] {
        std::fs::write(out.join(name), text)?;
    }
    println!("cargo::rustc-cfg=chip_vectors");
    Ok(())
}

/// Set `cfg` unless `variable` declines it: absent or the first of its two words sets it, the
/// second does not.
fn choice(
    variable: &str,
    cfg: &str,
    [yes, no]: [&str; 2],
) -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo::rustc-check-cfg=cfg({cfg})");
    println!("cargo:rerun-if-env-changed={variable}");
    match std::env::var(variable).as_deref() {
        Err(std::env::VarError::NotPresent) => println!("cargo::rustc-cfg={cfg}"),
        Ok(word) if word == yes => println!("cargo::rustc-cfg={cfg}"),
        Ok(word) if word == no => {}
        Ok(other) => return Err(format!("{variable} is {yes:?} or {no:?}, not {other:?}").into()),
        Err(std::env::VarError::NotUnicode(value)) => {
            return Err(format!("{variable} {value:?} is not UTF-8").into());
        }
    }
    Ok(())
}
