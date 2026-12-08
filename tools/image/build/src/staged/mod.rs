//! The staged pipeline: the ESP-IDF bootloader loads the platform bootstrap,
//! which embeds the packed stage-two runtime and stages it into PSRAM.
//!
//! The runtime is compiled and checked as the caller requests; it is
//! flattened and packed with its checksum, embedded in the bootstrap, whose
//! own stack is checked with the runtime's; the bootstrap ELF is then encoded
//! as the application of the chip's partition table with the flash map's
//! application settings, and the bootloader in the mode the ROM reads it in,
//! the partition tables and the OTA selection of the first slot are encoded
//! beside it.

use std::path::{Path, PathBuf};

use crate::encode;
use crate::encode::Encoding;
use oer_tools_chip_profile::policy::StackPolicy;
use oer_tools_image_bundle::{ImageBundle, Staged, files};
use oer_tools_os_durable::FileSystem;

use crate::{
    ImageSpec, Result,
    build_log::BuildLog,
    exclusion::{Building, Hold, Lease},
    instrumentation::Instrumentation,
    write_new,
};

mod compile;
pub(crate) use compile::cargo;

pub(crate) struct CompileInput<'a> {
    spec: &'a ImageSpec,
    profile: &'a oer_tools_chip_profile::Profile,
    instrumentation: &'a Instrumentation,
    policy: &'a StackPolicy,
    task_stack_proven: bool,
    /// The task stacks' reserve the image chose under a proven bound.
    task_stack_reserve: Option<u32>,
    critical_section_hart: u32,
    harts: &'a [u32],
    irq_stacks: &'a crate::irq_stack::IrqStackChoices,
    /// The trap entries the image installs in place of the chip's.
    installed: &'a [oer_tools_image_checks::roots::InstalledTrap],
    panics: &'a oer_tools_image_checks::panics::Contract,
    /// The highest hot level the image takes.
    hot: Option<oer_tools_image_checks::linker::hot::Level>,
    output: &'a Path,
    /// The runtime link the last build left in the output, read before the
    /// output was emptied.
    previous_link: Option<&'a crate::strict::PreviousLink>,
    log: &'a BuildLog<'a>,
}

pub(crate) struct Compiled {
    runtime_elf: PathBuf,
    /// The packed runtime's payload CRC-32.
    runtime_crc32: u32,
    bootstrap_elf: PathBuf,
    values: crate::large_values::Report,
    sizes: crate::sizes::Summary,
}

/// The staged images' MMU page: bootstrap flash sources and stage two
/// use 64-KiB pages.
const MMU_PAGE_SIZE: u32 = 0x1_0000;
const LOADER_REPORT: &str = "bootstrap-loader.txt";

/// What the image's manifest declares for its build.
pub(crate) struct Declared<'a> {
    pub(crate) instrumentation: &'a Instrumentation,
    pub(crate) task_stack: crate::task_stack::TaskStackChoices,
    pub(crate) critical_section_hart: u32,
    pub(crate) harts: &'a [u32],
    pub(crate) irq_stacks: &'a crate::irq_stack::IrqStackChoices,
    /// The trap entries the image installs in place of the chip's.
    pub(crate) installed: &'a [oer_tools_image_checks::roots::InstalledTrap],
    pub(crate) panics: &'a oer_tools_image_checks::panics::Contract,
    /// The highest hot level the image takes.
    pub(crate) hot: Option<oer_tools_image_checks::linker::hot::Level>,
}

/// Build `spec` in `fs` into the output `lease` holds.
pub(crate) fn build<H: Hold>(
    parent: oer_tools_os_process::Parent,
    fs: &dyn FileSystem,
    lease: Lease<H>,
    spec: &ImageSpec,
    profile: &oer_tools_chip_profile::Profile,
    declared: Declared<'_>,
    compile: impl FnOnce(&CompileInput<'_>, &mut ImageBundle) -> Result<Compiled>,
) -> Result<ImageBundle> {
    let Declared {
        instrumentation,
        task_stack,
        critical_section_hart,
        harts,
        irq_stacks,
        installed,
        panics,
        hot,
    } = declared;
    let root = spec.root.as_path();
    let bootstrap_package = profile.bootstrap_package();
    let flash = profile.facts.flash.clone().ok_or("no flash map")?;
    // The last build's runtime link is read before its output is emptied:
    // a link Cargo reports Fresh is validated against it. Every file then
    // goes into the emptied output; the manifest is written only once the
    // whole build succeeded.
    let previous_link = crate::strict::previous_link(fs, lease.output())?;
    let building = Building::begin(fs, lease)?;
    let output = building.directory().to_owned();
    let build = oer_tools_image_bundle::Build::Package(oer_tools_image_bundle::BuildChoice {
        features: spec.application.features.clone(),
        default_features: spec.application.default_features,
        instrumentation: instrumentation
            .classes()
            .map(|class| class.name().to_owned())
            .collect(),
    });
    let mut bundle = ImageBundle::new(&output, profile, flash, build);
    bundle.purpose = spec.purpose;
    bundle.layout_seed = spec.layout_seed;
    let log = BuildLog::create(parent, fs, &output.join(files::BUILD_LOG))?;
    // The image's declared harts resolve the policy's launch templates.
    // The image's own interrupt-stack margin, where it sets one, its choice
    // of the guard, and its task stacks' reserve under a proven bound.
    let task_stack_proven = task_stack.proven;
    let policy = StackPolicy::load(fs, &root.join(&spec.stack_policy))?
        .for_image(harts)?
        .with_image_irq_stack_margin(irq_stacks.margin_percent)
        .with_image_irq_stack_guard(irq_stacks.guard)
        .with_image_task_stack_reserve(task_stack.reserve);
    if task_stack_proven {
        // One source of the size: the bound, not also the policy.
        policy.proven_task_stacks()?;
    }
    let Compiled {
        runtime_elf,
        runtime_crc32,
        bootstrap_elf,
        mut values,
        mut sizes,
    } = compile(
        &CompileInput {
            spec,
            profile,
            instrumentation,
            policy: &policy,
            task_stack_proven,
            task_stack_reserve: task_stack.reserve,
            critical_section_hart,
            harts,
            irq_stacks,
            installed,
            panics,
            hot,
            output: &output,
            previous_link: previous_link.as_ref(),
            log: &log,
        },
        &mut bundle,
    )?;
    // Cache-off placement is a prerequisite for executing a bootstrap, not
    // a reported-only product gate. Audit even a reused ELF and a run/probe.
    let memory = profile
        .facts
        .memory
        .as_ref()
        .ok_or("a staged bootstrap needs its SRAM map")?;
    let placement = fs
        .read(&bootstrap_elf)
        .map_err(|error| format!("{}: {error}", bootstrap_elf.display()).into())
        .and_then(|elf| {
            oer_tools_image_checks::placement::bootstrap(memory.sram, memory.flash_xip, &elf)
        })
        .map_err(|error| log.failed("bootstrap cache-off placement", error))?;
    write_new(
        fs,
        &output.join(oer_tools_image_checks::placement::BOOTSTRAP_REPORT),
        placement.as_bytes(),
    )?;
    bundle
        .reports
        .push(oer_tools_image_checks::placement::BOOTSTRAP_REPORT.into());
    match values.publish(&output) {
        Ok(()) => bundle
            .reports
            .extend(["large-values.json".into(), "large-values.txt".into()]),
        Err(error) => bundle
            .warnings
            .push(format!("large-values report: {error}")),
    }
    match values.publish_taken(&output) {
        Ok(()) => bundle.reports.push("taken.json".into()),
        Err(error) => bundle.warnings.push(format!("taken report: {error}")),
    }
    if let Some(checks) = &spec.checks {
        let outcome = checks
            .bootstrap(
                parent,
                &crate::CheckInput {
                    fs,
                    root,
                    profile,
                    policy: &policy,
                    elf: &bootstrap_elf,
                    flat: None,
                    output: &output,
                    task_stack_proven: false,
                    critical_section_hart,
                    stage_two_elf: Some(&runtime_elf),
                    panics: Some(panics),
                    taken: values.taken("bootstrap", None)?,
                    // The bootstrap installs no trap of the image's.
                    installed: &[],
                },
            )
            .map_err(|error| log.failed("bootstrap checks", error))?;
        if let Some(measured) = &outcome.sizes {
            sizes.elfs.insert("bootstrap".into(), measured.clone());
        }
        crate::apply_outcome(
            fs,
            checks,
            crate::CheckedElf::Bootstrap,
            outcome,
            &mut bundle,
            false,
        )?;
    }

    let elf = fs.read(&bootstrap_elf)?;
    let (application, loader_report) = encode_application(fs, root, profile, &elf, &bundle)
        .map_err(|error| log.failed("encode the ESP application image", error))?;
    if let Some(report) = loader_report {
        write_new(fs, &output.join(LOADER_REPORT), report.as_bytes())?;
        bundle.reports.push(LOADER_REPORT.into());
    }
    write_new(fs, &bundle.application(), &application)?;
    encode_boot_files(fs, root, profile, &elf, &mut bundle)
        .map_err(|error| log.failed("encode the boot files", error))?;
    bundle.staged = Some(Staged {
        bootstrap_package: bootstrap_package.clone(),
        runtime_crc32,
    });

    sizes.publish(fs, &output)?;
    bundle.reports.push(crate::sizes::FILE.into());
    building.publish(fs, bundle)
}

/// The QIO application image of the bootstrap ELF `elf` for the partition
/// at the flash map's application offset of the tree at `root` in `fs`,
/// audited against that partition. The vendor's second stage loads it, so
/// an ELF without the application descriptor it reads is refused before
/// encoding ([`encode::require_app_descriptor`]): `espflash`'s encoder
/// encodes one without an error.
///
/// Public as the pipeline's encoder of an image's application: what the
/// shared bootstrap script links encodes as the loader requires, checked
/// with the pinned linker (`tests/toolchain.rs`).
pub fn encode_application(
    fs: &dyn FileSystem,
    root: &Path,
    profile: &oer_tools_chip_profile::Profile,
    elf: &[u8],
    bundle: &ImageBundle,
) -> Result<(Vec<u8>, Option<String>)> {
    encode::require_app_descriptor(elf).map_err(|error| {
        format!(
            "the bootstrap of the image at {}: {error}",
            bundle.directory.display()
        )
    })?;
    let table = partitions(fs, root, &bundle.flash)?;
    let partition = table
        .iter()
        .find(|partition| partition.application && partition.offset == bundle.flash.application)
        .ok_or_else(|| {
            format!(
                "the partition table has no application partition at {:#x}",
                bundle.flash.application
            )
        })?;
    let encoded = encode::encode(
        elf,
        encode::chip(&profile.facts.espflash_chip)?,
        Encoding::application(&bundle.flash, MMU_PAGE_SIZE)?,
        Some(&root.join(&bundle.flash.partitions)),
        bundle.flash.partition_table,
        Some(&partition.name),
    )?;
    audit_application_image(&encoded.application, partition.size)?;
    let report = audit_loader_mappings(profile, &encoded.application)?;
    Ok((encoded.application, report))
}

/// A loader's segment-count contract is independent of ELF permissions and
/// cannot be downgraded by a diagnostic gate. Check the actual encoded image.
fn audit_loader_mappings(
    profile: &oer_tools_chip_profile::Profile,
    bytes: &[u8],
) -> Result<Option<String>> {
    let Some(expected) = profile
        .facts
        .boot_chain
        .as_ref()
        .and_then(|chain| chain.mapped_segments)
    else {
        return Ok(None);
    };
    let memory = profile
        .facts
        .memory
        .as_ref()
        .ok_or("mapped loader segments need the flash map")?;
    let found = encode::mapped_segment_count(bytes, memory.flash_xip)?;
    if found != usize::from(expected.get()) {
        return Err(format!("bootstrap loader requires {expected} mapped ESP segments, found {found}; flash code is forbidden").into());
    }
    Ok(Some(format!(
        "bootstrap loader mapped-segments={found} expected={expected}\nresult=PASS\n"
    )))
}

/// Encode the staged boot's bootloader (in the mode the ROM reads it in,
/// from any ELF of the application), the partition tables and the OTA
/// selection of the first slot into `bundle`, with the partition table of
/// the tree at `root` in `fs`.
pub(crate) fn encode_boot_files(
    fs: &dyn FileSystem,
    root: &Path,
    profile: &oer_tools_chip_profile::Profile,
    elf: &[u8],
    bundle: &mut ImageBundle,
) -> Result<()> {
    let flash = bundle.flash.clone();
    let table = partitions(fs, root, &flash)?;
    let otadata = table
        .iter()
        .find(|partition| partition.otadata)
        .ok_or("the partition table has no OTA data partition")?;
    if flash.otadata != otadata.offset {
        return Err(format!(
            "the flash map puts the OTA data at {:#x}, the partition table at {:#x}",
            flash.otadata, otadata.offset
        )
        .into());
    }
    let csv = root.join(&flash.partitions);
    let rom = encode::encode(
        elf,
        encode::chip(&profile.facts.espflash_chip)?,
        Encoding::bootloader(&flash, MMU_PAGE_SIZE)?,
        Some(&csv),
        flash.partition_table,
        None,
    )?;
    write_new(
        fs,
        &bundle.bootloader(),
        encode::rom_bootloader(&rom.bootloader)?,
    )?;
    write_new(fs, &bundle.partitions(), &rom.partition_table)?;
    write_new(
        fs,
        &bundle.path(files::OTADATA),
        &encode::ota_selector_image(0),
    )?;
    bundle.otadata = true;
    Ok(())
}

/// The partitions of the flash map's partition table in the tree at `root`
/// in `fs`.
pub fn partitions(
    fs: &dyn FileSystem,
    root: &Path,
    flash: &crate::FlashMap,
) -> Result<Vec<encode::Partition>> {
    encode::partitions(fs, &root.join(&flash.partitions))
}

/// Audit an encoded application image: its ESP-IDF app descriptor and the
/// 64-KiB MMU page size, warning when it nearly fills `capacity`, the bytes
/// of its partition.
pub fn audit_application_image(bytes: &[u8], capacity: u32) -> Result<()> {
    const APP_DESC_OFFSET: usize = 0x20;
    const APP_DESC_MMU_PAGE_LOG2_OFFSET: usize = 180;
    let end = APP_DESC_OFFSET + APP_DESC_MMU_PAGE_LOG2_OFFSET + 1;
    if bytes.len() < end
        || bytes[APP_DESC_OFFSET..APP_DESC_OFFSET + 4] != 0xabcd_5432_u32.to_le_bytes()
        || bytes[APP_DESC_OFFSET + APP_DESC_MMU_PAGE_LOG2_OFFSET] != 16
    {
        return Err("ESP application image has an invalid app descriptor or MMU page size".into());
    }
    if bytes.len() > capacity as usize {
        return Err(format!(
            "the application image ({} bytes) exceeds its partition ({capacity} bytes)",
            bytes.len()
        )
        .into());
    }
    if let Some(warning) = encode::partition_budget_warning(bytes.len() as u64, u64::from(capacity))
    {
        eprintln!("warning: {warning}");
    }
    Ok(())
}

#[cfg(test)]
mod tests;
