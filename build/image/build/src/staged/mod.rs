//! The staged pipeline: the ESP-IDF bootloader loads the platform bootstrap,
//! which embeds the packed stage-two runtime and stages it into PSRAM.
//!
//! The runtime is compiled and checked as the caller requests; it is
//! flattened and packed with its checksum, embedded in the bootstrap, whose
//! own stack is checked with the runtime's; the bootstrap ELF is then encoded
//! as the application of the vendor SDK's partition table with its second
//! stage's application header, and the bootloader in the mode the ROM reads
//! it in, the partition table and the OTA selection of the first slot are
//! encoded beside it ([`crate::boot`]).

use std::path::{Path, PathBuf};

use crate::encode;
use crate::encode::Encoding;
use oer_build_chip_boot_chain::{
    partitions::{self, PartitionTable},
    second_stage::SecondStage,
};
use oer_build_chip_profile::{
    image_harts::ImageHart,
    image_sections::ImageSections,
    policy::{StackPaint, StackPolicy},
};
use oer_build_image_bundle::{Content, ImageBundle, Staged, files};
use oer_host_os_files::FileSystem;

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
    profile: &'a oer_build_chip_profile::Profile,
    instrumentation: &'a Instrumentation,
    policy: &'a StackPolicy,
    /// The chip's frame coverage reviews, rendered from its facts.
    reviews: &'a oer_build_image_checks::stack::CoveragePolicy,
    harts: &'a [ImageHart],
    sections: ImageSections,
    /// The trap entries the image installs in place of the chip's.
    installed: &'a [oer_build_image_checks::roots::InstalledTrap],
    /// The probe's functions that wait on a word behind the data cache on purpose.
    cached_polls: &'a [String],
    own_reviews: &'a [oer_build_image_checks::stack::CoverageReview],
    panics: &'a oer_build_image_checks::panics::Contract,
    /// The numbers of its radio.
    radio: Option<oer_build_image_radio::Numbers>,
    /// The path of its role; none where it asks for none.
    path: Option<crate::role::InWorkspace<'a>>,
    output: &'a Path,
    /// The runtime link the last build left in the output, read before the
    /// output was emptied.
    previous_link: Option<&'a crate::strict::PreviousLink>,
    log: &'a BuildLog<'a>,
    /// The clock each step's time is measured by.
    clock: oer_build_image_report::steps::Clock<'a>,
}

pub(crate) struct Compiled {
    runtime_elf: PathBuf,
    /// The packed runtime's payload CRC-32.
    runtime_crc32: u32,
    /// The runtime's table of texts, whose name the packed runtime has.
    program_texts: oer_build_image_bundle::texts::ImageTexts,
    bootstrap_elf: PathBuf,
    values: crate::large_values::Report,
    /// The image's record, its provenance begun and the runtime's memory
    /// and gates in it.
    sizes: crate::sizes::Building,
}

/// The file each stage's links append their steps' times to
/// ([`oer_build_image_checks::linker::STEPS_ENV`]), in the output.
pub(crate) fn link_steps_file(stage: &str) -> String {
    format!("{stage}-link-steps.jsonl")
}

/// The steps the links of `stage` appended to `file` in `fs`, each named
/// after its stage.
pub(crate) fn link_steps(
    fs: &dyn FileSystem,
    file: &Path,
    stage: &str,
) -> Result<Vec<oer_build_image_report::steps::Step>> {
    String::from_utf8(fs.read(file)?)?
        .lines()
        .map(|line| {
            let mut step: oer_build_image_report::steps::Step = serde_json::from_str(line)?;
            step.name = format!("{stage} link: {}", step.name);
            Ok(step)
        })
        .collect()
}

/// What the image's manifest declares for its build.
pub(crate) struct Declared<'a> {
    pub(crate) instrumentation: &'a Instrumentation,
    /// The harts it runs, with what it says of the stacks of each.
    pub(crate) harts: &'a [ImageHart],
    /// Whether its start paints them.
    pub(crate) paint: StackPaint,
    /// What its program has of the flash's window.
    pub(crate) flash_window: oer_build_chip_facts::FlashWindow,
    /// Where it says that its sections lie.
    pub(crate) sections: ImageSections,
    /// The trap entries the image installs in place of the chip's.
    pub(crate) installed: &'a [oer_build_image_checks::roots::InstalledTrap],
    /// The probe's functions that wait on a word behind the data cache on purpose.
    pub(crate) cached_polls: &'a [String],
    /// The image's reviews of its own assembly.
    pub(crate) reviews: &'a [oer_build_image_checks::stack::CoverageReview],
    pub(crate) panics: &'a oer_build_image_checks::panics::Contract,
    /// The numbers of its radio.
    pub(crate) radio: Option<oer_build_image_radio::Numbers>,
    /// The path of its role; none where it asks for none.
    pub(crate) path: Option<crate::role::InWorkspace<'a>>,
    /// What its console speaks.
    pub(crate) console: crate::console::Console,
}

/// What a build runs in: the file system its files are in and the clock
/// its steps are measured by.
#[derive(Clone, Copy)]
pub(crate) struct Environment<'a> {
    pub(crate) fs: &'a dyn FileSystem,
    pub(crate) clock: oer_build_image_report::steps::Clock<'a>,
}

/// Build `spec` in `environment` into the output `lease` holds.
pub(crate) fn build<H: Hold>(
    parent: oer_host_os_process::Parent,
    environment: Environment<'_>,
    lease: Lease<H>,
    spec: &ImageSpec,
    profile: &oer_build_chip_profile::Profile,
    declared: Declared<'_>,
    compile: impl FnOnce(&CompileInput<'_>, &mut ImageBundle) -> Result<Compiled>,
) -> Result<crate::Built> {
    let Declared {
        instrumentation,
        harts,
        paint,
        flash_window,
        sections,
        installed,
        cached_polls,
        reviews: own_reviews,
        panics,
        radio,
        path,
        console,
    } = declared;
    let Environment { fs, clock } = environment;
    let root = spec.root.as_path();
    let bootstrap_package = profile.bootstrap_package();
    let rom = crate::boot::rom(&profile.facts)?;
    let stage = crate::boot::second_stage(fs, root, &profile.facts.id)?;
    let table = crate::boot::partitions(
        fs,
        root,
        &profile.facts.id,
        crate::boot::flash_mib(&profile.facts)?,
    )?;
    let mut flash = crate::boot::placement(rom, &stage, &table);
    flash.insert(Content::OtaSelection, table.otadata().offset);
    // The last build's runtime link is read before its output is emptied:
    // a link Cargo reports Fresh is validated against it. Every file then
    // goes into the emptied output; the manifest is written only once the
    // whole build succeeded.
    let previous_link = crate::strict::previous_link(fs, lease.output())?;
    let building = Building::begin(fs, lease)?;
    let output = building.directory().to_owned();
    let build = oer_build_image_bundle::Build::Package(oer_build_image_bundle::BuildChoice {
        features: spec.application.features.clone(),
        default_features: spec.application.default_features,
        instrumentation: instrumentation
            .classes()
            .map(|class| class.name().to_owned())
            .collect(),
    });
    let mut bundle = ImageBundle::new(&output, profile, flash, rom.start_after_write, build);
    bundle.purpose = spec.purpose;
    bundle.layout_seed = spec.layout_seed;
    let log = BuildLog::create(parent, fs, &output.join(files::BUILD_LOG))?;
    // The image's declared harts resolve the policy's launch templates, each
    // with what the image says of its stacks.
    let policy = StackPolicy::load(fs, &root.join(&spec.stack_policy))?
        .for_image(harts)?
        .with_image_paint(paint)
        .with_image_flash_window(flash_window)
        .with_image_sections(sections);
    let reviews =
        oer_build_image_checks::stack::CoveragePolicy::of_image(&profile.facts.id, own_reviews)?;
    let Compiled {
        runtime_elf,
        runtime_crc32,
        program_texts,
        bootstrap_elf,
        mut values,
        mut sizes,
    } = compile(
        &CompileInput {
            spec,
            profile,
            instrumentation,
            policy: &policy,
            reviews: &reviews,
            harts,
            sections,
            installed,
            cached_polls,
            own_reviews,
            panics,
            radio,
            path,
            output: &output,
            previous_link: previous_link.as_ref(),
            log: &log,
            clock,
        },
        &mut bundle,
    )?;
    // The compile measured its own steps into the record.
    let mut laps = oer_build_image_report::steps::Laps::start(clock);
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
            oer_build_image_checks::placement::bootstrap(memory.sram, memory.flash_xip, &elf)
        })
        .map_err(|error| log.failed("bootstrap cache-off placement", error))?;
    let part = oer_build_image_report::Part::BootstrapPlacement { placement };
    write_new(fs, &output.join(part.file()), part.render().as_bytes())?;
    bundle.reports.push(part.file().into());
    oer_build_image_report::place(&mut sizes.analyzed.parts, part);
    laps.lap("bootstrap: cache-off placement");
    values
        .publish(&output)
        .map_err(|error| format!("large-values report: {error}"))?;
    bundle
        .reports
        .extend(["large-values.json".into(), "large-values.txt".into()]);
    values
        .publish_taken(&output)
        .map_err(|error| format!("taken report: {error}"))?;
    bundle.reports.push("taken.json".into());
    laps.lap("the large values' and the taken reports");
    if let Some(checks) = &spec.checks {
        let mut outcome = checks
            .bootstrap(
                parent,
                &crate::CheckInput {
                    fs,
                    root,
                    profile,
                    policy: &policy,
                    reviews: &reviews,
                    elf: &bootstrap_elf,
                    flat: None,
                    output: &output,
                    stage_two_elf: Some(&runtime_elf),
                    panics: Some(panics),
                    taken: values.taken("bootstrap", None)?,
                    // The bootstrap installs no trap of the image's.
                    installed: &[],
                    cached_polls: &[],
                    clock,
                },
            )
            .map_err(|error| log.failed("bootstrap checks", error))?;
        if let Some(measured) = &outcome.sizes {
            sizes
                .memory
                .elfs
                .insert("bootstrap".into(), measured.clone());
        }
        laps.extend(std::mem::take(&mut outcome.steps));
        sizes.steps.extend(laps.take());
        crate::apply_outcome(
            fs,
            checks,
            crate::CheckedElf::Bootstrap,
            outcome,
            &mut bundle,
            &mut sizes,
        )?;
    }

    let mut elf = fs.read(&bootstrap_elf)?;
    let texts = crate::texts::of(&elf)
        .and_then(|bootstrap| {
            crate::texts::name_bootstrap(&bootstrap, &crate::texts::symbols()?, &mut elf)?;
            Ok(oer_build_image_bundle::texts::Texts {
                bootstrap,
                program: program_texts,
            })
        })
        .map_err(|error| log.failed("the bootstrap's texts", error))?;
    write_new(
        fs,
        &output.join(files::TEXTS),
        &serde_json::to_vec_pretty(&texts)?,
    )?;
    bundle.reports.push(files::TEXTS.into());
    laps.lap("the texts' tables and names");
    let (application, loader_report) =
        encode_application(profile, &stage, &table, &elf, &bundle)
            .map_err(|error| log.failed("encode the ESP application image", error))?;
    if let Some(loader) = loader_report {
        let part = oer_build_image_report::Part::BootstrapLoader { loader };
        write_new(fs, &output.join(part.file()), part.render().as_bytes())?;
        bundle.reports.push(part.file().into());
        oer_build_image_report::place(&mut sizes.analyzed.parts, part);
    }
    write_new(fs, &bundle.application(), &application)?;
    laps.lap("the application's encoding");
    encode_boot_files(fs, profile, &stage, &table, &elf, &bundle)
        .map_err(|error| log.failed("encode the boot files", error))?;
    laps.lap("the boot files' encoding");
    // The record's own writing is its last step and is not in it.
    bundle.staged = Some(Staged {
        bootstrap_package: bootstrap_package.clone(),
        runtime_crc32,
    });

    sizes.steps.extend(laps.steps());
    let report = crate::sizes::publish(&sizes, fs, &output)?;
    bundle.reports.push(crate::sizes::FILE.into());
    bundle
        .reports
        .push(oer_build_image_report::page::FILE.into());
    Ok(crate::Built {
        console,
        bundle: building.publish(fs, bundle)?,
        report,
        harts: declared.harts.to_vec(),
    })
}

/// The QIO application image of the bootstrap ELF `elf` for the
/// application partition of the chip's partition table, audited against
/// that partition. The vendor's second stage loads it, so
/// an ELF without the application descriptor it reads is refused before
/// encoding ([`encode::require_app_descriptor`]): `espflash`'s encoder
/// encodes one without an error.
///
/// Public as the pipeline's encoder of an image's application: what the
/// shared bootstrap script links encodes as the loader requires, checked
/// with the pinned linker (`tests/toolchain.rs`).
pub fn encode_application(
    profile: &oer_build_chip_profile::Profile,
    stage: &SecondStage,
    table: &PartitionTable,
    elf: &[u8],
    bundle: &ImageBundle,
) -> Result<(
    Vec<u8>,
    Option<oer_build_image_report::placement::BootstrapLoader>,
)> {
    encode::require_app_descriptor(elf).map_err(|error| {
        format!(
            "the bootstrap of the image at {}: {error}",
            bundle.directory.display()
        )
    })?;
    let encoded = encode::encode(
        elf,
        encode::chip(&profile.facts.espflash_chip)?,
        Encoding::application(
            &stage.application_header,
            crate::boot::flash_mib(&profile.facts)?,
            crate::boot::mmu_page_bytes(&profile.facts)?,
        )?,
    )?;
    let memory = profile
        .facts
        .memory
        .as_ref()
        .ok_or("mapped loader segments need the chip's flash window")?;
    let application = encode::lay::in_its_place(encoded.application, memory.flash_xip)?;
    audit_application_image(&application, table.application().size)?;
    let report = audit_loader_mappings(profile, stage, &application)?;
    Ok((application, report))
}

/// The second stage's segment-count contract is independent of ELF
/// permissions and cannot be downgraded by a diagnostic gate. Check the
/// actual encoded image.
fn audit_loader_mappings(
    profile: &oer_build_chip_profile::Profile,
    stage: &SecondStage,
    bytes: &[u8],
) -> Result<Option<oer_build_image_report::placement::BootstrapLoader>> {
    let expected = stage.memory()?.mapped_segments;
    let memory = profile
        .facts
        .memory
        .as_ref()
        .ok_or("mapped loader segments need the chip's flash window")?;
    let found = encode::mapped_segment_count(bytes, memory.flash_xip)?;
    if found != usize::from(expected.get()) {
        return Err(format!("bootstrap loader requires {expected} mapped ESP segments, found {found}; flash code is forbidden").into());
    }
    Ok(Some(oer_build_image_report::placement::BootstrapLoader {
        mapped_segments: found,
    }))
}

/// Encode the staged boot's bootloader (in the mode the ROM reads it in,
/// from any ELF of the application), the partition `table` and the OTA
/// selection of the first slot into `bundle`.
pub(crate) fn encode_boot_files(
    fs: &dyn FileSystem,
    profile: &oer_build_chip_profile::Profile,
    stage: &SecondStage,
    table: &PartitionTable,
    elf: &[u8],
    bundle: &ImageBundle,
) -> Result<()> {
    let rom = encode::encode(
        elf,
        encode::chip(&profile.facts.espflash_chip)?,
        Encoding::bootloader(
            crate::boot::rom(&profile.facts)?,
            &stage.application_header,
            crate::boot::flash_mib(&profile.facts)?,
            crate::boot::mmu_page_bytes(&profile.facts)?,
        )?,
    )?;
    write_new(
        fs,
        &bundle.bootloader(),
        encode::rom_bootloader(&rom.bootloader)?,
    )?;
    write_new(fs, &bundle.partitions(), &table.binary()?)?;
    write_new(
        fs,
        &bundle.path(files::OTADATA),
        &partitions::ota_selection(0),
    )?;
    Ok(())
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
