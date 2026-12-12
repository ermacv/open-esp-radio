//! Generates the runtime's vector entries, vector tables, every line's
//! default handler and the interrupt table's CPU lines from the facts of the
//! chip the HAL selects through the platform port, whose build publishes its
//! id as the port's `chip` metadata (`DEP_OER_CHIPS_FAMILY_PLATFORM_PORT_CHIP`)
//! (`oer_chips_family_facts::generate::Vectors`):
//! `vectors.rs`, `vector-tables.rs`, `vector-markers.rs`, `vectors.s`, the
//! secondary harts' entries and roots (`secondary.s`, `secondary.rs`) and the linker script fragment
//! `oer-staged-runtime-vectors.x`, which the runtime linker script includes
//! from this build directory, a library search path of every image that
//! links the runtime, and sets `chip_vectors`. Without a chip (host tests of
//! this package alone) it generates nothing.
//!
//! It also sets `irq_stack_guard` unless the image declines its interrupt
//! stacks' guards (`OPEN_RADIO_IRQ_STACK_GUARD`, which the image pipeline
//! sets from `[package.metadata.open-radio] irq-stack-guard`; absent, as in
//! host tests, the key's default, placed), and `task_stack_guard` unless it
//! declines its task stacks' (`OPEN_RADIO_TASK_STACK_GUARD`, from
//! `task-stack-guard`): only then is a guard's arming compiled.

use std::path::{Path, PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=DEP_OER_CHIPS_FAMILY_PLATFORM_PORT_CHIP");
    println!("cargo::rustc-check-cfg=cfg(chip_vectors)");
    for (variable, cfg) in [
        ("OPEN_RADIO_IRQ_STACK_GUARD", "irq_stack_guard"),
        ("OPEN_RADIO_TASK_STACK_GUARD", "task_stack_guard"),
    ] {
        guard(variable, cfg)?;
    }
    let Some(id) = std::env::var_os("DEP_OER_CHIPS_FAMILY_PLATFORM_PORT_CHIP") else {
        return Ok(());
    };
    let id = id
        .into_string()
        .map_err(|id| format!("the port's chip id {id:?} is not UTF-8"))?;
    let id = id.as_str();
    let (facts, files) = oer_chips_family_facts::generate::tracked(id)?;
    let vectors = oer_chips_family_facts::generate::Vectors::of(&facts)?;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../..");
    for file in files {
        println!("cargo:rerun-if-changed={}", root.join(file).display());
    }
    let out = PathBuf::from(std::env::var_os("OUT_DIR").ok_or("cargo sets OUT_DIR")?);
    // A chip with secondary harts has their generated entries: the PMA
    // program and one `SECONDARY_ENTRY` per hart, and their Rust roots.
    let (secondary_assembly, secondary_rust) = if vectors.secondaries().next().is_some() {
        let pma = oer_chips_family_facts::generate::Pma::of(&facts)?;
        (vectors.secondary_assembly(&pma), vectors.secondary_rust())
    } else {
        (String::new(), String::new())
    };
    for (name, text) in [
        ("secondary.s", secondary_assembly),
        ("secondary.rs", secondary_rust),
        ("vectors.rs", vectors.rust()?),
        ("vector-markers.rs", vectors.vector_markers()),
        ("vector-tables.rs", vectors.vector_tables()?),
        ("stack-symbols.rs", vectors.stack_symbols()),
        ("vectors.s", vectors.assembly()),
        ("oer-staged-runtime-vectors.x", vectors.linker_defaults()),
    ] {
        std::fs::write(out.join(name), text)?;
    }
    println!("cargo:rustc-link-search={}", out.display());
    println!("cargo::rustc-cfg=chip_vectors");
    Ok(())
}

/// Set `cfg` unless `variable` declines the guard it names: absent or
/// `placed` sets it, `declined` does not.
fn guard(variable: &str, cfg: &str) -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo::rustc-check-cfg=cfg({cfg})");
    println!("cargo:rerun-if-env-changed={variable}");
    match std::env::var(variable).as_deref() {
        Err(std::env::VarError::NotPresent) | Ok("placed") => {
            println!("cargo::rustc-cfg={cfg}");
        }
        Ok("declined") => {}
        Ok(other) => {
            return Err(format!("{variable} is \"placed\" or \"declined\", not {other:?}").into());
        }
        Err(std::env::VarError::NotUnicode(value)) => {
            return Err(format!("{variable} {value:?} is not UTF-8").into());
        }
    }
    Ok(())
}
