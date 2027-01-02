//! `cargo registers`: the generated outputs of a chip's register model and
//! the register checks. The builds render these outputs, and no file of the
//! tree holds one: this prints them for a review.
#![expect(clippy::string_slice, reason = "the sites are the host line's debt")]
#![expect(
    clippy::cast_possible_truncation,
    reason = "the sites are the host line's debt"
)]
#![expect(clippy::cast_sign_loss, reason = "the sites are the host line's debt")]
#![expect(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    reason = "the sites are the host line's debt"
)]
#![forbid(unsafe_code)]

use std::path::Path;

use oer_build_registers_model::Chip;
use oer_host_os_files::FileSystem;

pub mod checks;
mod host;
pub mod signatures;
pub mod tree;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// Load `chip`'s model and policy below the checkout `root` in `fs`,
/// checking every rule of both, and render the PAC in memory: a policy
/// record that renders nothing is refused there.
pub fn validate(fs: &dyn FileSystem, root: &Path, chip: &str) -> Result<()> {
    Chip::load(fs, root, chip)?.pac(fs)?;
    Ok(())
}

/// The tree of `chip`'s peripherals below the checkout `root` in `fs`, as text: the whole put
/// together `by`, or all of the one instance `of`.
///
/// # Errors
/// The model does not load, or has no instance `of`.
pub fn tree(
    fs: &dyn FileSystem,
    root: &Path,
    chip: &str,
    by: tree::By,
    of: Option<&str>,
) -> Result<String> {
    let chip = Chip::load(fs, root, chip)?;
    match of {
        None => Ok(tree::print(&chip.model, by)),
        Some(name) => {
            tree::instance(&chip.model, name).ok_or_else(|| format!("no instance {name}").into())
        }
    }
}

/// What the builds of `chip` render from the checkout `root` in `fs` and no
/// file of the tree holds, each by the name its reader gives it:
///
/// - `pac.rs`, the PAC (its crate's recipe), formatted by `rustfmt`, which
///   starts under `parent` and must end within `rustfmt_limit` of its spawn;
/// - `runtime.x`, `bootstrap.x` and `module.x`, the linker scripts (each
///   link's);
/// - `sections.rs` and `zeroed-regions.rs`, the layout crate's, and `entry.s`,
///   the bootstrap's (their recipes');
/// - `stack-coverage.toml`, the stack analysis's (the image checks', in
///   memory).
pub fn build_outputs(
    parent: oer_host_os_process::Parent,
    fs: &dyn FileSystem,
    root: &Path,
    chip: &str,
    rustfmt_limit: std::time::Duration,
) -> Result<Vec<(&'static str, String)>> {
    let pac = Chip::load(fs, root, chip)?.pac(fs)?;
    let mut outputs = vec![("pac.rs", host::format(parent, &pac, "2024", rustfmt_limit)?)];
    outputs.extend(facts_outputs(chip)?);
    Ok(outputs)
}

/// The part of [`build_outputs`] that comes from the facts alone.
fn facts_outputs(chip: &str) -> Result<[(&'static str, String); 7]> {
    let text = |error: oer_build_chip_facts::Error| error.to_string();
    let (facts, _) = oer_build_chip_facts::tracked::facts(chip).map_err(text)?;
    let rows = oer_build_chip_facts::sections::family().map_err(text)?;
    let vectors = oer_build_chip_facts::Vectors::of(&facts).map_err(text)?;
    let (scripts, _) = oer_build_chip_render::script::tracked(chip).map_err(text)?;
    Ok([
        ("runtime.x", scripts.runtime),
        ("bootstrap.x", scripts.bootstrap),
        ("module.x", scripts.module),
        (
            "sections.rs",
            oer_build_chip_render::sections::section_names(&rows),
        ),
        (
            "zeroed-regions.rs",
            oer_build_chip_render::sections::zeroed_regions(&rows),
        ),
        (
            "entry.s",
            oer_build_chip_render::sections::bootstrap_entry(&rows).map_err(text)?,
        ),
        (
            "stack-coverage.toml",
            oer_build_chip_render::stacks::coverage(&vectors, &rows.link.symbols).map_err(text)?,
        ),
    ])
}

/// Write `outputs` into `directory` in `fs`, which must exist: what a review
/// diffs between two revisions.
pub fn print(
    fs: &dyn FileSystem,
    outputs: Vec<(&'static str, String)>,
    directory: &Path,
) -> Result<()> {
    let files = outputs
        .into_iter()
        .map(|(name, text)| Ok((host::destination(fs, &directory.join(name))?, text)))
        .collect::<Result<Vec<_>>>()?;
    host::publish(fs, &files)
}

/// Check the unit at `directory` in `fs` by itself, as its crate's recipe reads
/// it, a block inside a SoC or a part beside it, as its type's space says; with
/// `print`, write its render into that existing directory. Its type's name.
pub fn unit(fs: &dyn FileSystem, directory: &Path, print: Option<&Path>) -> Result<String> {
    use oer_build_registers_shape::{Space, device::Device, space, unit::Unit};
    let (name, file, text) = match space(fs, directory)? {
        Space::ByteRegisters => {
            let device = Device::load(fs, directory)?;
            (device.name().to_owned(), "device.rs", device.render()?)
        }
        Space::Mmio => {
            let unit = Unit::load(fs, directory)?;
            (unit.name().to_owned(), "registers.rs", unit.render()?)
        }
    };
    if let Some(print) = print {
        let path = host::destination(fs, &print.join(file))?;
        host::publish(fs, &[(path, text)])?;
    }
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_print_writes_each_build_output_by_its_reader_s_name() {
        let fs = oer_host_os_files::Memory::new();
        let directory = Path::new("/review");
        fs.put(&directory.join("other"), b"kept").unwrap();
        let outputs = facts_outputs("esp32s31").unwrap().to_vec();
        print(&fs, outputs.clone(), directory).unwrap();
        for (name, text) in &outputs {
            assert_eq!(
                fs.read(&directory.join(name)).unwrap(),
                text.as_bytes(),
                "{name}"
            );
        }
        // Each its own render: what it holds is in no other output, so that
        // one under another's name is seen.
        for (name, holds) in [
            ("runtime.x", "ENTRY(_runtime_start)"),
            ("bootstrap.x", "ENTRY(_start)"),
            (
                "module.x",
                "The module's memory, which both entries include.",
            ),
            ("sections.rs", "macro_rules! section"),
            ("zeroed-regions.rs", "RUNTIME_ZEROED_REGIONS"),
            ("entry.s", ".macro BOOTSTRAP_CLEAR"),
            ("stack-coverage.toml", "[[reviewed]]"),
        ] {
            let holders: Vec<_> = outputs
                .iter()
                .filter(|(_, text)| text.contains(holds))
                .map(|(output, _)| *output)
                .collect();
            assert_eq!(holders, [name], "{holds}");
        }
        assert_eq!(outputs.len(), 7);
        // What else the directory holds stays.
        assert_eq!(fs.read(&directory.join("other")).unwrap(), b"kept");
    }
}
