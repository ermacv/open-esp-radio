//! `cargo registers`: the generated outputs of a chip's register model and
//! the register checks. `generate` renders the thin PAC
//! (`chips/<chip>/pac/src/generated.rs`) and the DMA-window linker fragment
//! (`chips/<chip>/platform/layout/linker/dma-window.x`) from the chip root, its block
//! types, layouts and evidence catalogs and its ownership policy
//! (`chips/<chip>/registers/`).
#![expect(
    clippy::print_stdout,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::print_stderr,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::string_slice,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::cast_possible_truncation,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::cast_sign_loss,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]
#![expect(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    reason = "host tool: the ban covers the code an image reaches"
)]

use std::path::{Path, PathBuf};

use oer_tools_os_durable::FileSystem;
use oer_tools_registers_model::Chip;

pub mod checks;
mod host;
pub mod signatures;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// The generated files of `chip` below the checkout `root`.
pub struct Outputs {
    /// The thin PAC's generated module.
    pub pac: PathBuf,
    /// The linker fragment of the chip's images.
    pub linker: PathBuf,
    /// The family layout crate's zeroed regions, from the family's
    /// `[[sections]]`: every chip's run writes the same.
    pub zeroed_regions: PathBuf,
    /// The family bootstrap entry's stack and clear, from the family's
    /// `[[sections]]`.
    pub bootstrap_entry: PathBuf,
    /// The stack analysis's coverage reviews, from the chip's facts, the
    /// family's `[[sections]]` and the hand-written reviews.
    pub stack_coverage: PathBuf,
    /// The runtime stage's entry script.
    pub runtime_script: PathBuf,
    /// The bootstrap stage's entry script.
    pub bootstrap_script: PathBuf,
    /// The directory of the modules' parts: `<module>/module.x`.
    pub modules: PathBuf,
}

impl Outputs {
    pub fn of(root: &Path, chip: &str) -> Self {
        let family = root.join("chips/family/platform");
        let chip = root.join("chips").join(chip);
        Self {
            pac: chip.join("pac/src/generated.rs"),
            linker: chip.join("platform/layout/linker/dma-window.x"),
            zeroed_regions: family.join("layout/src/generated/zeroed-regions.rs"),
            bootstrap_entry: family.join("bootstrap/src/generated/entry.s"),
            stack_coverage: family.join("layout/stack-coverage.toml"),
            runtime_script: chip.join("platform/layout/linker/runtime.x"),
            bootstrap_script: chip.join("platform/layout/linker/bootstrap.x"),
            modules: chip.join("platform/layout/linker/modules"),
        }
    }
}

/// Load `chip`'s model and policy below the checkout `root` in `fs`,
/// checking every rule of both, and render the PAC in memory: a policy
/// record that renders nothing is refused there.
pub fn validate(fs: &dyn FileSystem, root: &Path, chip: &str) -> Result<()> {
    let chip = Chip::load(fs, root, chip)?;
    let policy = chip.policy(fs)?;
    oer_tools_registers_model::chip_render::render(&chip.model, &policy)?;
    Ok(())
}

/// The outputs of a chip's register model as the generator writes them.
pub struct Rendered {
    /// The thin PAC's generated module, formatted.
    pub pac: String,
    /// The linker fragment of the chip's images.
    pub linker: String,
    /// The family layout crate's zeroed regions.
    pub zeroed_regions: String,
    /// The family bootstrap entry's stack and clear.
    pub bootstrap_entry: String,
    /// The stack analysis's coverage reviews.
    pub stack_coverage: String,
    /// The chip's linker scripts.
    pub scripts: oer_tools_chip_render::script::Scripts,
    /// The module the module's part is of: its layer's file stem.
    pub module: String,
}

/// Render every output of `chip` from its model below the checkout `root`
/// in `fs`. `rustfmt` starts under `parent` and must end within
/// `rustfmt_limit` of its spawn.
pub fn render(
    parent: oer_tools_os_process::Parent,
    fs: &dyn FileSystem,
    root: &Path,
    chip: &str,
    rustfmt_limit: std::time::Duration,
) -> Result<Rendered> {
    let loaded = Chip::load(fs, root, chip)?;
    let policy = loaded.policy(fs)?;
    let rust = oer_tools_registers_model::chip_render::render(&loaded.model, &policy)?;
    let pac = host::format(
        parent,
        &format!(
            "// @generated by `cargo registers generate --chip {chip}` from\n\
             // chips/{chip}/registers; do not edit.\n\n{rust}"
        ),
        "2024",
        rustfmt_limit,
    )?;
    let (facts, files) =
        oer_tools_chip_facts::tracked::facts(chip).map_err(|error| error.to_string())?;
    agrees_with_facts(&loaded.model, &facts)?;
    let linker = oer_tools_registers_model::chip_render::dma_window(&loaded.model)?;
    let layout_rows =
        oer_tools_chip_facts::sections::family().map_err(|error| error.to_string())?;
    let zeroed_regions = oer_tools_chip_render::sections::zeroed_regions(&layout_rows);
    let bootstrap_entry = oer_tools_chip_render::sections::bootstrap_entry(&layout_rows)
        .map_err(|error| error.to_string())?;
    let vectors = oer_tools_chip_facts::Vectors::of(&facts).map_err(|error| error.to_string())?;
    let stack_coverage =
        oer_tools_chip_render::stacks::coverage(&vectors).map_err(|error| error.to_string())?;
    let module_file = files
        .iter()
        .find(|file| file.contains("/facts/modules/"))
        .ok_or_else(|| format!("{chip}: the facts name no module layer"))?;
    let module = Path::new(module_file)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .ok_or_else(|| format!("{module_file}: a module layer has a name"))?
        .to_string();
    let (layout, _) =
        oer_tools_chip_render::StagedLayout::tracked(chip).map_err(|error| error.to_string())?;
    let dma = loaded
        .model
        .dma_low_bits()
        .map(|low| oer_tools_chip_render::script::DmaLowBits {
            bits: low.bits,
            field: low.field,
        });
    let scripts = oer_tools_chip_render::script::scripts(&oer_tools_chip_render::script::Chip {
        facts: &facts,
        layout: &layout,
        rows: &layout_rows,
        vectors: &vectors,
        dma: dma.as_ref(),
        module_file,
    })
    .map_err(|error| error.to_string())?;
    Ok(Rendered {
        pac,
        linker,
        zeroed_regions,
        bootstrap_entry,
        stack_coverage,
        scripts,
        module,
    })
}

/// Refuse a register model that disagrees with its chip's facts: a block
/// outside a secondary hart's windows ([`instances_in_windows`]), a reset
/// cause the model does not name ([`reset_cause_named`]). A chip whose facts
/// have no `[hart-entry]` or no `[reset-cause]` skips that check.
pub fn agrees_with_facts(
    model: &oer_tools_registers_model::chip_model::ChipModel,
    facts: &oer_tools_chip_facts::Facts,
) -> Result<()> {
    if facts.hart_entry.is_some() {
        let windows =
            oer_tools_chip_facts::PmaWindow::of(facts).map_err(|error| error.to_string())?;
        instances_in_windows(model, &windows)?;
    }
    if let Some(reset_cause) = &facts.reset_cause {
        reset_cause_named(model, reset_cause)?;
    }
    Ok(())
}

/// Refuse the facts' `[reset-cause]` unless the model has its field and the
/// field a value of its `power-on` name.
pub fn reset_cause_named(
    model: &oer_tools_registers_model::chip_model::ChipModel,
    reset_cause: &oer_tools_chip_facts::ResetCause,
) -> Result<()> {
    model.field(&reset_cause.field).ok_or_else(|| {
        format!(
            "`[reset-cause] field` {} is no field of the register model",
            reset_cause.field
        )
    })?;
    model
        .field_value(&reset_cause.field, &reset_cause.power_on)
        .map(|_| ())
        .ok_or_else(|| {
            format!(
                "`[reset-cause] power-on` {} is no value of {}",
                reset_cause.power_on, reset_cause.field
            )
            .into()
        })
}

/// Refuse an instance of `model` whose words do not all lie in one window of
/// `windows` (a secondary hart's `[hart-entry] pma`) that reads and writes:
/// the hart's entry gives every address outside its windows no access, so
/// such a block would fault on that hart.
pub fn instances_in_windows(
    model: &oer_tools_registers_model::chip_model::ChipModel,
    windows: &[oer_tools_chip_facts::PmaWindow],
) -> Result<()> {
    for instance in model.instances() {
        let start = instance.base;
        let end = start.saturating_add(instance.extent.size);
        let inside = windows.iter().any(|window| {
            let (read, write, _) = window.access.bits();
            read && write && u64::from(window.start) <= start && end <= u64::from(window.end)
        });
        if !inside {
            return Err(format!(
                "instance {} at {start:#010x}..{end:#010x} lies in no `[hart-entry] pma` window \
                 that reads and writes",
                instance.name
            )
            .into());
        }
    }
    Ok(())
}

/// Render every output of `chip` ([`render`]) and write them in `fs`, or
/// with `check` compare them with the files as they are. Nothing is
/// written unless every output renders.
pub fn generate(
    parent: oer_tools_os_process::Parent,
    fs: &dyn FileSystem,
    root: &Path,
    chip: &str,
    check: bool,
    rustfmt_limit: std::time::Duration,
) -> Result<()> {
    let outputs = Outputs::of(root, chip);
    let rendered = render(parent, fs, root, chip, rustfmt_limit)?;
    let pac_path = host::destination(fs, &outputs.pac)?;
    let linker_path = host::destination(fs, &outputs.linker)?;
    let zeroed_path = host::destination(fs, &outputs.zeroed_regions)?;
    let entry_path = host::destination(fs, &outputs.bootstrap_entry)?;
    let coverage_path = host::destination(fs, &outputs.stack_coverage)?;
    let runtime_path = host::destination(fs, &outputs.runtime_script)?;
    let bootstrap_path = host::destination(fs, &outputs.bootstrap_script)?;
    let module_path =
        host::destination(fs, &outputs.modules.join(&rendered.module).join("module.x"))?;
    host::publish(
        fs,
        &[
            (&pac_path, rendered.pac),
            (&linker_path, rendered.linker),
            (&zeroed_path, rendered.zeroed_regions),
            (&entry_path, rendered.bootstrap_entry),
            (&coverage_path, rendered.stack_coverage),
            (&runtime_path, rendered.scripts.runtime),
            (&bootstrap_path, rendered.scripts.bootstrap),
            (&module_path, rendered.scripts.module),
        ],
        check,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_tools_chip_facts::{PmaAccess, PmaWindow};
    use oer_tools_registers_model::synthetic;

    fn window(name: &str, start: u32, end: u32, access: PmaAccess) -> PmaWindow {
        PmaWindow {
            name: name.into(),
            start,
            end,
            access,
        }
    }

    /// The synthetic chip's four instances lie at 0x6000_0000..0x6000_5000.
    fn model() -> oer_tools_registers_model::chip_model::ChipModel {
        synthetic::load(&synthetic::edited::<&str, &str, &str>(&[]).expect("the fixture"))
            .expect("the fixture loads")
            .0
    }

    #[test]
    fn every_instance_in_a_read_write_window_passes() {
        let windows = [
            window("low", 0x1000_0000, 0x2000_0000, PmaAccess::Rwx),
            window("blocks", 0x6000_0000, 0x6001_0000, PmaAccess::Rw),
        ];
        instances_in_windows(&model(), &windows).expect("every instance is inside");
    }

    #[test]
    fn an_instance_outside_every_window_is_refused_by_name() {
        // The window ends inside COUNTER (0x6000_4000..0x6000_5000).
        let windows = [window("blocks", 0x6000_0000, 0x6000_4800, PmaAccess::Rw)];
        let error = instances_in_windows(&model(), &windows)
            .expect_err("COUNTER crosses the window's end")
            .to_string();
        assert!(error.contains("instance COUNTER"), "{error}");
    }

    fn reset_cause(field: &str, power_on: &str) -> oer_tools_chip_facts::ResetCause {
        oer_tools_chip_facts::ResetCause {
            field: field.into(),
            power_on: power_on.into(),
        }
    }

    #[test]
    fn the_reset_cause_names_a_field_and_one_of_its_values() {
        let model = model();
        reset_cause_named(&model, &reset_cause("RADIO0.RAD_CONFIG.MODE", "FAST"))
            .expect("FAST is a value of MODE");
        let error = reset_cause_named(&model, &reset_cause("RADIO0.RAD_CONFIG.MODE", "WARP"))
            .expect_err("WARP is no value")
            .to_string();
        assert!(error.contains("power-on` WARP"), "{error}");
        let error = reset_cause_named(&model, &reset_cause("RADIO0.RAD_CONFIG.NONE", "FAST"))
            .expect_err("no such field")
            .to_string();
        assert!(
            error.contains("RADIO0.RAD_CONFIG.NONE is no field"),
            "{error}"
        );
    }

    /// The S31's facts, whose windows and reset cause the synthetic model
    /// does not meet.
    fn s31() -> oer_tools_chip_facts::Facts {
        oer_tools_chip_facts::tracked::facts("esp32s31")
            .expect("the S31's facts load")
            .0
    }

    #[test]
    fn the_generator_refuses_a_block_outside_the_facts_windows() {
        let mut facts = s31();
        facts.reset_cause = None;
        let error = agrees_with_facts(&model(), &facts)
            .expect_err("the synthetic blocks lie at 0x6000_0000, in no S31 window")
            .to_string();
        assert!(
            error.contains("lies in no `[hart-entry] pma` window"),
            "{error}"
        );
    }

    #[test]
    fn the_generator_refuses_a_reset_cause_the_model_does_not_name() {
        let mut facts = s31();
        facts.hart_entry = None;
        let error = agrees_with_facts(&model(), &facts)
            .expect_err("the synthetic model has no reset-cause field")
            .to_string();
        assert!(error.contains("`[reset-cause] field`"), "{error}");
    }

    #[test]
    fn a_chip_without_either_fact_skips_both_checks() {
        let mut facts = s31();
        facts.hart_entry = None;
        facts.reset_cause = None;
        agrees_with_facts(&model(), &facts).expect("nothing to check");
    }

    #[test]
    fn a_window_without_write_access_holds_no_instance() {
        let windows = [window("blocks", 0x6000_0000, 0x6001_0000, PmaAccess::Rx)];
        let error = instances_in_windows(&model(), &windows)
            .expect_err("a read-only window refuses")
            .to_string();
        assert!(error.contains("instance RADIO0"), "{error}");
    }
}
