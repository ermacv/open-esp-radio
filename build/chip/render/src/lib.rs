//! The sources a build generates from the facts (`oer-build-chip-facts`),
//! where a person writing them by hand could err: a chip's `LAYOUT` and ROM
//! linker script (its layout crate's build script), the vector tables' constructor, the
//! per-line entries and the CPU lines of the
//! interrupt table (the staged runtime's build script), the stacks' script
//! and tables, the PMA program, the hart geometry and the boot chain's
//! copies and clears. Each render is a pure function of the facts, so the
//! same facts give the same text; what the facts answer (the vectors'
//! geometry, the roots, the PMA chain) is the model's.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

extern crate alloc;

use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};

use oer_build_chip_boot_chain::second_stage::{self, SecondStage};
use oer_build_chip_facts::stacks::{analysis_isr_stack_bytes, analysis_stack_bytes};
use oer_build_chip_facts::{Facts, Region, Result};

/// Add formatted text to a `String`, which cannot refuse it.
macro_rules! add {
    ($text:expr, $($format:tt)+) => {
        $text.push_str(&format!($($format)+))
    };
}

/// [`add`], with the line's end.
macro_rules! add_line {
    ($text:expr, $($format:tt)+) => {{
        add!($text, $($format)+);
        $text.push('\n');
    }};
}

pub mod link;
pub mod parts;
pub mod pma;
pub mod script;
pub mod sections;
pub mod stacks;
pub mod vectors;

/// The interrupt table of `template` with the chip's layout: `@contexts` is
/// the context declaration and `@layout(name)` that entry's line, context and
/// hart. Every entry of the layout is used once.
pub fn interrupt_table(facts: &Facts, template: &str) -> Result<String> {
    let layout = facts
        .interrupt_layout
        .as_ref()
        .ok_or_else(|| format!("{}: the table needs `[interrupt-layout]`", facts.id))?;
    let contexts = layout
        .contexts
        .iter()
        .map(|(name, level)| format!("{name}: {level};"))
        .collect::<Vec<_>>()
        .join(" ");
    let mut table = template.replace("@contexts", &format!("contexts {{ {contexts} }}"));
    for entry in &layout.entries {
        if !layout.contexts.contains_key(&entry.context) {
            return Err(format!("{}: `{}` names no context", facts.id, entry.name).into());
        }
        let marker = format!("@layout({})", entry.name);
        if table.matches(&marker).count() != 1 {
            return Err(format!("{}: the table must name `{}` once", facts.id, entry.name).into());
        }
        table = table.replace(
            &marker,
            &format!(
                "line {}, context {}, hart {}",
                entry.line, entry.context, entry.hart
            ),
        );
    }
    if let Some((_, after)) = table.split_once("@layout(") {
        let row = after.split_once('\n').map_or(after, |(row, _)| row);
        return Err(format!("{}: `@layout({row}` has no layout entry", facts.id).into());
    }
    Ok(table)
}

/// A typed PAC selection for the boot clock owner. Register encodings stay
/// in the register model; a missing policy is an error, never an inherited root.
pub fn lp_fast_source(facts: &Facts) -> Result<String> {
    let variant = match facts
        .lp_fast_source
        .ok_or_else(|| format!("{}: LP-fast startup needs `lp-fast-source`", facts.id))?
    {
        oer_build_chip_facts::LpFastSource::Xtal => "Xtal",
    };
    Ok(format!(
        "// Generated from chip/profile `lp-fast-source`; edit the facts.\n\
         pub const LP_FAST_SOURCE: LpFastSource = LpFastSource::{variant};\n"
    ))
}

/// The flash's capacity in bytes (the `flash` device's `size-mib`), as
/// the bootstrap's `include!` reads it: a `u32` literal.
pub fn flash_capacity(facts: &Facts) -> Result<String> {
    let bytes = facts
        .memory_mib(oer_build_chip_facts::DeviceRole::Flash)
        .ok_or_else(|| {
            format!(
                "{}: the flash capacity needs a sized `flash` device",
                facts.id
            )
        })?
        .checked_mul(1 << 20)
        .ok_or("the module's flash capacity fits u32")?;
    Ok(format!("{bytes}u32\n"))
}

/// The module's antenna gain in hundredths of a dBi (`[module.antenna]`), as
/// the board's crate `include!`s it: an `i32` literal.
pub fn antenna_gain(facts: &Facts) -> Result<String> {
    let antenna = facts
        .module
        .as_ref()
        .and_then(|module| module.antenna)
        .ok_or_else(|| format!("{}: the power limits need the module's antenna", facts.id))?;
    Ok(format!("{}i32\n", antenna.gain_mbi))
}

/// The flash offset the bootstrap's XIP window base shows, as the
/// bootstrap's `include!` reads it (a `u32` literal), and the tracked file
/// it is read from: the application partition of the chip's partition
/// table, where the image pipeline writes the image whose mapped segments
/// lie at their window offsets.
pub fn flash_image(facts: &Facts) -> Result<(String, String)> {
    let flash_mib = facts
        .memory_mib(oer_build_chip_facts::DeviceRole::Flash)
        .ok_or_else(|| format!("{}: the flash image needs a sized `flash` device", facts.id))?;
    let flash_bytes = u64::from(flash_mib)
        .checked_mul(1 << 20)
        .ok_or("the module's flash capacity fits u64")?;
    let table = oer_build_chip_boot_chain::partitions::read(
        &mut oer_build_chip_boot_chain::tracked::Tracked,
        &facts.id,
        flash_bytes,
    )?;
    Ok((
        format!("{:#x}u32\n", table.application().offset),
        table.file.clone(),
    ))
}

/// The memory map's windows the MMUs map, and the MMU's page:
/// `[memory] flash-xip`, `[memory] psram-window` and `[staged]
/// mmu-page-bytes`, each window its virtual addresses as a range.
pub fn memory_map(facts: &Facts) -> Result<String> {
    let memory = facts
        .memory
        .as_ref()
        .ok_or_else(|| format!("{}: the memory map needs `[memory]`", facts.id))?;
    let window = memory
        .psram_window
        .ok_or_else(|| format!("{}: the memory map needs `[memory] psram-window`", facts.id))?;
    let staged = facts
        .staged
        .as_ref()
        .ok_or_else(|| format!("{}: the MMU's page is `[staged] mmu-page-bytes`", facts.id))?;
    Ok(format!(
        "// Generated from the chip facts; edit the facts.\n\
         /// `[memory] flash-xip`: the flash MMU's window.\n\
         pub const FLASH_XIP: core::ops::Range<u32> = {};\n\
         /// `[memory] psram-window`: the PSRAM MMU's window.\n\
         pub const PSRAM_WINDOW: core::ops::Range<u32> = {};\n\
         /// `[staged] mmu-page-bytes`: the page of the MMU that maps both.\n\
         pub const MMU_PAGE_BYTES: u32 = {:#x};\n",
        range(memory.flash_xip),
        range(window),
        staged.mmu_page_bytes,
    ))
}

/// Each device's chip select on its role's command port, as the knowledge
/// crate's `devices` module reads it: `<ROLE>_CHIP_SELECT`, a value of
/// `oer-portable-bus-contracts-command-port`'s `ChipSelectLine`; and the voltages it runs at,
/// `<ROLE>_SUPPLY`, where the facts state them.
pub fn devices(facts: &Facts) -> Result<String> {
    let mut out = String::from("// Generated from the chip facts; edit the facts.\n");
    for device in facts.devices() {
        let oer_build_chip_facts::Attach::CommandPort(attach) = &device.attach;
        let (role, name) = match device.role {
            oer_build_chip_facts::DeviceRole::Psram => ("psram", "PSRAM"),
            oer_build_chip_facts::DeviceRole::Flash => ("flash", "FLASH"),
        };
        let select = match attach.chip_select {
            oer_build_chip_facts::ChipSelect::Zero => "Zero",
            oer_build_chip_facts::ChipSelect::One => "One",
        };
        out.push_str(&format!(
            "/// The `{role}` device's chip select on its command port.\n\
             pub const {name}_CHIP_SELECT: ChipSelectLine = ChipSelectLine::{select};\n"
        ));
        if let Some(supply) = device.supply_mv {
            out.push_str(&format!(
                "/// The voltages the `{role}` device runs at.\n\
                 pub const {name}_SUPPLY: SupplyRange = SupplyRange {{\n\
                 least: Microvolts::from_millivolts({}),\n\
                 most: Microvolts::from_millivolts({}),\n}};\n",
                supply.least, supply.most
            ));
        }
    }
    if let (Some(_), Some(rom)) = (
        facts.device(oer_build_chip_facts::DeviceRole::Flash),
        &facts.rom,
    ) {
        let mode = boot_mode(rom.boot.first_image_mode);
        out.push_str(&format!(
            "/// The mode the ROM reads the flash's first image in\n\
             /// (`[rom.boot] first-image-mode`), which the stages after it keep.\n\
             pub const FLASH_BOOT_MODE: SpiMode = SpiMode::{mode};\n"
        ));
    }
    Ok(out)
}

/// The protocol mode (JESD251's, `oer-portable-bus-contracts-command-port`'s `SpiMode`)
/// of an image header's read mode `mode`.
fn boot_mode(mode: oer_build_chip_facts::FlashMode) -> &'static str {
    match mode {
        oer_build_chip_facts::FlashMode::Qio => "QuadIo",
        oer_build_chip_facts::FlashMode::Qout => "QuadOutput",
        oer_build_chip_facts::FlashMode::Dio => "DualIo",
        oer_build_chip_facts::FlashMode::Dout => "DualOutput",
    }
}

fn region(region: Region) -> String {
    format!(
        "const {{ oer_soc_espressif_family_contracts_layout::Region::new({:#010x}, {:#010x}).expect(\"region end fits u32\") }}",
        region.origin(),
        region.length()
    )
}

/// A region's virtual addresses as a range: its end fits 32 bits, as the
/// facts' region proves.
fn range(region: Region) -> String {
    format!("{:#010x}..{:#010x}", region.origin(), region.end())
}

/// What the shared linker scripts align to, each value its owner's fact
/// (`[staged]` and `[interrupts]`, with their `SOURCE:`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LinkAlignments {
    /// The entries' copy and zero loops' step.
    pub entry_loop_step_bytes: u32,
    /// The start of a segment the second-stage loader loads.
    pub image_segment_bytes: u32,
    /// The stack pointer's alignment at a call.
    pub stack_bytes: u32,
    /// The vector table's base (`mtvt`).
    pub vector_table_bytes: u32,
    /// The page of the flash timing sweep.
    pub flash_tuning_page_bytes: u32,
}

/// A chip's staged-boot layout as its facts give it: the one place its
/// values and the regions derived from them are computed. The chip's
/// `LAYOUT` is rendered from it ([`layout`]) and the links read it
/// ([`link`]).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StagedLayout {
    pub id: String,
    pub board: String,
    pub sram: Region,
    pub bootstrap_sram: Region,
    pub second_stage_loader_start: u32,
    pub flash_xip: Region,
    pub psram: Region,
    pub bootstrap_psram_bytes: u32,
    pub mmu_page_bytes: u32,
    pub image_segment_header_bytes: u32,
    pub retained: Region,
    pub retained_reserved_tail: u32,
    pub boot_stage_word: u32,
    /// The count of the starts, right below it.
    pub start_words: u32,
    pub analysis_stack_bytes: u32,
    pub stacks: Region,
    pub analysis_isr_stack_bytes: u32,
    pub harts: u32,
    pub boot_hart: u32,
    pub flash_tuning_reference_bytes: u32,
    /// Derived: the bootstrap's Flash-mapped text, `flash_xip` after the ESP
    /// image segment header.
    pub bootstrap_flash_text: Region,
    /// Derived: stage two's PSRAM, `psram` after the bootstrap's probe page,
    /// as the model computes it (`Memory::runtime_psram`).
    pub runtime_psram: Region,
    pub alignments: LinkAlignments,
    /// The stage-two header: its magic, ABI version, words in order and
    /// what follows from them (`[staged.stage-two]`).
    pub stage_two: oer_build_chip_facts::StageTwo,
    /// Derived: each word of the stage-two header at its offset, in the
    /// facts' order.
    pub stage_two_offsets: Vec<(oer_build_chip_facts::HeaderWord, u32)>,
}

/// `region` after its first `bytes`, or none when they do not fit.
fn after(region: Region, bytes: u32) -> Option<Region> {
    let length = region.length().checked_sub(bytes)?;
    Region::new(region.origin().checked_add(bytes)?, length).ok()
}

impl StagedLayout {
    /// The layout of `facts` booted through `stage`, with the stack
    /// policy's task- and interrupt-stack placeholders of the analysis-only
    /// link.
    pub fn of(
        facts: &Facts,
        stage: &SecondStage,
        analysis_stack_bytes: u32,
        analysis_isr_stack_bytes: u32,
    ) -> Result<Self> {
        let missing = |what: &str| format!("{}: a staged layout needs {what}", facts.id);
        let memory = facts.memory.as_ref().ok_or_else(|| missing("`[memory]`"))?;
        let psram = memory.psram.ok_or_else(|| missing("the module's PSRAM"))?;
        let retained = memory
            .retained
            .ok_or_else(|| missing("`[memory] retained`"))?;
        let kept = stage.memory()?;
        let staged = facts.staged.as_ref().ok_or_else(|| missing("`[staged]`"))?;
        let interrupts = facts
            .interrupts
            .as_ref()
            .ok_or_else(|| missing("`[interrupts]`"))?;
        let harts = u32::try_from(interrupts.harts.len()).map_err(|_| missing("fewer harts"))?;
        let stacks = memory
            .region(memory.stacks.region())
            .ok_or_else(|| missing("the region `[memory] stacks` names"))?;
        Ok(Self {
            id: facts.id.clone(),
            board: facts
                .board
                .as_ref()
                .map_or_else(|| "its module".to_string(), |board| board.name.clone()),
            sram: memory.sram,
            bootstrap_sram: second_stage::bootstrap_sram(memory, facts.rom.as_ref(), stage)?,
            second_stage_loader_start: kept.loader_start,
            flash_xip: memory.flash_xip,
            psram,
            bootstrap_psram_bytes: staged.bootstrap_psram_bytes,
            mmu_page_bytes: staged.mmu_page_bytes,
            image_segment_header_bytes: staged.image_segment_header_bytes,
            retained,
            retained_reserved_tail: kept.retained_reserved_tail,
            boot_stage_word: second_stage::boot_stage_word(memory, stage)?,
            start_words: second_stage::start_words(memory, stage)?,
            analysis_stack_bytes,
            stacks,
            analysis_isr_stack_bytes,
            harts,
            boot_hart: interrupts.boot_hart,
            flash_tuning_reference_bytes: staged.flash_tuning_reference_bytes,
            bootstrap_flash_text: after(memory.flash_xip, staged.image_segment_header_bytes)
                .ok_or_else(|| missing("a Flash window larger than the segment header"))?,
            runtime_psram: memory
                .runtime_psram
                .ok_or_else(|| missing("the runtime's PSRAM"))?,
            alignments: LinkAlignments {
                entry_loop_step_bytes: oer_build_chip_facts::Widths::WORD_BYTES,
                image_segment_bytes: staged.image_segment_alignment_bytes,
                stack_bytes: staged.stack_alignment_bytes,
                vector_table_bytes: interrupts.vector_table_alignment_bytes,
                flash_tuning_page_bytes: staged.flash_tuning_page_bytes,
            },
            stage_two: staged.stage_two.clone(),
            stage_two_offsets: (0u32..)
                .zip(&staged.stage_two.words)
                .map(|(index, word)| {
                    index
                        .checked_mul(oer_build_chip_facts::Widths::WORD_BYTES)
                        .map(|offset| (*word, offset))
                        .ok_or_else(|| missing("a stage-two header whose offsets fit u32"))
                })
                .collect::<core::result::Result<_, _>>()?,
        })
    }

    /// The layout of the tracked chip `id`, from its facts, its second
    /// stage and its stack policy's analysis placeholders, and the files it
    /// reads.
    pub fn tracked(id: &str) -> Result<(Self, Vec<String>)> {
        let (facts, mut files) = oer_build_chip_facts::tracked::facts(id)?;
        let (stage, stage_file) = oer_build_chip_boot_chain::tracked::second_stage(id)?;
        files.push(stage_file);
        let policy = format!("{}/stack.toml", oer_build_chip_facts::platform_dir(id));
        let text = oer_build_chip_facts::tracked::text(&policy)
            .ok_or_else(|| format!("{policy} is not tracked"))?;
        let layout = Self::of(
            &facts,
            &stage,
            analysis_stack_bytes(text)?,
            analysis_isr_stack_bytes(text)?,
        )?;
        files.push(policy);
        Ok((layout, files))
    }
}

/// The Rust source of a chip's `LAYOUT` (`oer_soc_espressif_family_contracts_layout::Layout`)
/// with its compile-time check, from its facts, its second stage and the
/// stack policy's task- and interrupt-stack placeholders of the analysis-only
/// link.
pub fn layout(
    facts: &Facts,
    stage: &SecondStage,
    analysis_stack_bytes: u32,
    analysis_isr_stack_bytes: u32,
) -> Result<String> {
    Ok(layout_source(&StagedLayout::of(
        facts,
        stage,
        analysis_stack_bytes,
        analysis_isr_stack_bytes,
    )?))
}

/// The Rust source of `staged`'s `LAYOUT` and `LINK`.
pub fn layout_source(staged: &StagedLayout) -> String {
    let mut text = String::new();
    add!(
        text,
        "// Generated by `oer_build_chip_render::layout` from the facts of\n\
         // `{id}` (its layers from the ISA to the board) and the chip's stack\n\
         // policy; edit those, not this.\n\n\
         /// The staged-boot layout of `{id}` on {board}.\n\
         pub const LAYOUT: oer_soc_espressif_family_contracts_layout::Layout = oer_soc_espressif_family_contracts_layout::Layout {{\n\
         \x20   sram: {sram},\n\
         \x20   bootstrap_sram: {bootstrap_sram},\n\
         \x20   second_stage_loader_start: {loader:#010x},\n\
         \x20   flash_xip: {flash_xip},\n\
         \x20   psram: {psram},\n\
         \x20   bootstrap_psram_bytes: {probe:#x},\n\
         \x20   mmu_page_bytes: {page:#x},\n\
         \x20   image_segment_header_bytes: {header:#x},\n\
         \x20   retained: {retained},\n\
         \x20   retained_reserved_tail: {tail},\n\
         \x20   boot_stage_word: {boot_stage:#010x},\n\
         \x20   analysis_stack_bytes: {task:#x},\n\
         \x20   stacks: {stacks},\n\
         \x20   analysis_isr_stack_bytes: {irq:#x},\n\
         \x20   harts: {harts},\n\
         \x20   boot_hart: {boot_hart},\n\
         \x20   flash_tuning_reference_bytes: {tuning:#x},\n\
         \x20   bootstrap_flash_text: {flash_text},\n\
         \x20   runtime_psram: {runtime_psram},\n\
         }};\n\n\
         /// What the shared linker scripts align to (`[staged]` and\n\
         /// `[interrupts]`, each with its `SOURCE:`): the links and the\n\
         /// bootstrap's check of the flash sweep's own constant read it.\n\
         pub const LINK: oer_soc_espressif_family_contracts_layout::LinkAlignments = oer_soc_espressif_family_contracts_layout::LinkAlignments {{\n\
         \x20   entry_loop_step_bytes: {step},\n\
         \x20   image_segment_bytes: {segment},\n\
         \x20   stack_bytes: {stack},\n\
         \x20   vector_table_bytes: {table},\n\
         \x20   flash_tuning_page_bytes: {tuning_page:#x},\n\
         }};\n\n\
         const _: () = if let Some(fault) = LAYOUT.fault() {{ panic!(\"{{}}\", fault.message()); }};\n\
         const _: () = if LAYOUT.boot_hart as usize != oer_soc_espressif_family_contracts_layout::boot::BOOT_HART {{ panic!(\"layout boot hart disagrees with the boot contract\"); }};\n",
        id = staged.id,
        board = staged.board,
        sram = region(staged.sram),
        bootstrap_sram = region(staged.bootstrap_sram),
        loader = staged.second_stage_loader_start,
        flash_xip = region(staged.flash_xip),
        psram = region(staged.psram),
        probe = staged.bootstrap_psram_bytes,
        page = staged.mmu_page_bytes,
        header = staged.image_segment_header_bytes,
        retained = region(staged.retained),
        tail = staged.retained_reserved_tail,
        boot_stage = staged.boot_stage_word,
        task = staged.analysis_stack_bytes,
        stacks = region(staged.stacks),
        harts = staged.harts,
        boot_hart = staged.boot_hart,
        irq = staged.analysis_isr_stack_bytes,
        tuning = staged.flash_tuning_reference_bytes,
        flash_text = region(staged.bootstrap_flash_text),
        runtime_psram = region(staged.runtime_psram),
        tuning_page = staged.alignments.flash_tuning_page_bytes,
        step = staged.alignments.entry_loop_step_bytes,
        segment = staged.alignments.image_segment_bytes,
        stack = staged.alignments.stack_bytes,
        table = staged.alignments.vector_table_bytes,
    );
    stage_two_source(&mut text, staged);
    text
}

/// The stage-two header as the facts state it, for the chip's layout to
/// compare with the family's `stage_two` at compile time.
fn stage_two_source(text: &mut String, staged: &StagedLayout) {
    let stage_two = &staged.stage_two;
    add!(
        text,
        "\n/// The stage-two header as the facts state it (`[staged.stage-two]`):\n\
         /// the chip's layout compares the family's `stage_two` with it at\n\
         /// compile time.\n\
         pub mod stage_two {{\n\
         \x20   pub const MAGIC: u32 = {magic:#010x};\n\
         \x20   pub const ABI_VERSION: u32 = {abi};\n\
         \x20   pub const HEADER_BYTES: usize = {bytes};\n",
        magic = stage_two.magic,
        abi = stage_two.abi_version,
        bytes = stage_two.header_bytes,
    );
    for (word, offset) in &staged.stage_two_offsets {
        add!(
            text,
            "    /// Where the header's `{word:?}` word lies.\n\
             \x20   pub const {name}_OFFSET: usize = {offset};\n",
            name = screaming(&format!("{word:?}")),
        );
    }
    text.push_str("}\n");
}

/// `UpperCamel` as `UPPER_SNAKE`.
fn screaming(name: &str) -> String {
    let mut out = String::new();
    for (index, letter) in name.chars().enumerate() {
        if letter.is_ascii_uppercase() && index > 0 {
            out.push('_');
        }
        out.push(letter.to_ascii_uppercase());
    }
    out
}

/// The debug triggers of each hart, from the interrupt contract: the
/// runtime checks the triggers it arms against it at compile time.
pub fn debug_triggers(facts: &Facts) -> Result<String> {
    let interrupts = facts
        .interrupts
        .as_ref()
        .ok_or_else(|| format!("{}: the debug triggers need `[interrupts]`", facts.id))?;
    interrupts.validate()?;
    Ok(format!(
        "/// The debug triggers each hart has, from the chip facts.\npub const DEBUG_TRIGGERS: usize = {};\n",
        interrupts.debug_triggers
    ))
}

/// The exception entries that stand at once on a hart's interrupt stack, from the interrupt
/// contract: the runtime exports the number to the stack analysis.
pub fn exception_frames(facts: &Facts) -> Result<String> {
    let interrupts = facts
        .interrupts
        .as_ref()
        .ok_or_else(|| format!("{}: the exception frames need `[interrupts]`", facts.id))?;
    interrupts.validate()?;
    Ok(format!(
        "/// The exception entries that stand at once on a hart's interrupt stack, from the chip facts.\npub const EXCEPTION_FRAMES: u32 = {};\n",
        interrupts.exception_frames
    ))
}

/// The chip's checked HP-hart identities, shared by the PAC, HAL and vectors.
pub fn hart_geometry(harts: u32, boot_hart: u32) -> Result<String> {
    if harts == 0 || harts > u32::from(u8::MAX) || boot_hart >= harts {
        return Err(
            "HP harts are a nonempty contiguous byte-indexed geometry with one boot hart".into(),
        );
    }
    let mut rust = format!(
        "/// The HP-hart count from the platform fact.\npub const HARTS: usize = {harts};\n"
    );
    rust.push_str("/// A checked architectural HP-hart index; no execution authority.\n#[derive(Clone, Copy, Debug, Eq, PartialEq)]\n#[repr(u8)]\npub enum Hart {\n");
    for hart in 0..harts {
        add_line!(rust, "H{hart} = {hart},");
    }
    rust.push_str("}\n#[derive(Clone, Copy, Debug, Eq, PartialEq)]\npub struct InvalidHart { pub raw: u32 }\nimpl Hart {\npub const fn new(raw: u32) -> Result<Self, InvalidHart> { match raw {\n");
    for hart in 0..harts {
        add_line!(rust, "{hart} => Ok(Self::H{hart}),");
    }
    rust.push_str(
        r#"_ => Err(InvalidHart { raw }), } }
/// A fixed index admitted at monomorphization, even in runtime code.
pub const fn constant<const ID: usize>() -> Self {
    const {
        if ID >= HARTS { panic!("the hart lies inside the chip geometry"); }
        match ID {
"#,
    );
    for hart in 0..harts {
        add_line!(rust, "{hart} => Self::H{hart},");
    }
    rust.push_str(
        r#"_ => panic!("invalid fixed hart"), }
    }
}
pub const fn get(self) -> usize { self as usize }
pub const fn index(self) -> oer_portable_values_bounded::Index<HARTS> { match self {
"#,
    );
    for hart in 0..harts {
        add_line!(
            rust,
            "Self::H{hart} => oer_portable_values_bounded::Index::constant::<{hart}>(),"
        );
    }
    rust.push_str("} }\n/// Select a hart's value without a runtime bounds check.\npub const fn at<T>(self, values: &[T; HARTS]) -> &T { match self {\n");
    for hart in 0..harts {
        add_line!(rust, "Self::H{hart} => &values[{hart}],");
    }
    rust.push_str(
        "} }\npub const fn at_mut<T>(self, values: &mut [T; HARTS]) -> &mut T { match self {\n",
    );
    for hart in 0..harts {
        add_line!(rust, "Self::H{hart} => &mut values[{hart}],");
    }
    rust.push_str("} }\npub const ALL: [Self; HARTS] = [");
    for hart in 0..harts {
        add!(rust, "Self::H{hart},");
    }
    rust.push_str("];\npub const SECONDARIES: [SecondaryHart; HARTS - 1] = [");
    for hart in (0..harts).filter(|h| *h != boot_hart) {
        add!(rust, "SecondaryHart::H{hart},");
    }
    rust.push_str("];\n}\n/// A nonboot hart and its ROM boot-word index.\n#[derive(Clone, Copy, Debug, Eq, PartialEq)]\npub enum SecondaryHart {\n");
    for hart in (0..harts).filter(|h| *h != boot_hart) {
        add_line!(rust, "H{hart},");
    }
    rust.push_str("}\nimpl SecondaryHart {\npub const fn hart(self) -> Hart { match self {\n");
    for hart in (0..harts).filter(|h| *h != boot_hart) {
        add_line!(rust, "Self::H{hart} => Hart::H{hart},");
    }
    rust.push_str(
        "} }\npub const fn index(self) -> oer_portable_values_bounded::Index<{ HARTS - 1 }> { match self {\n",
    );
    for (index, hart) in (0..harts).filter(|h| *h != boot_hart).enumerate() {
        add_line!(
            rust,
            "Self::H{hart} => oer_portable_values_bounded::Index::constant::<{index}>(),"
        );
    }
    rust.push_str("} }\n}\n");
    add_line!(
        rust,
        "/// The primary initialization hart.\npub const BOOT_HART: Hart = Hart::H{boot_hart};"
    );
    Ok(rust)
}

/// The generated `LAYOUT` of the tracked chip `id`, from its facts and its
/// stack policy's analysis placeholders, and the files it reads.
pub fn tracked_layout(id: &str) -> Result<(String, Vec<String>)> {
    let (staged, files) = StagedLayout::tracked(id)?;
    Ok((layout_source(&staged), files))
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_build_chip_facts::roots::entry_symbols;
    use oer_build_chip_facts::{Facts, Pma, Vectors};

    /// The tracked facts of `id`.
    fn tracked(id: &str) -> Facts {
        oer_build_chip_facts::tracked::facts(id)
            .expect("the tracked facts load")
            .0
    }

    /// The S31's tracked second stage.
    fn s31_stage() -> SecondStage {
        oer_build_chip_boot_chain::tracked::second_stage("esp32s31")
            .expect("the tracked second stage")
            .0
    }

    #[test]
    fn lp_fast_selection_is_generated_from_the_profile_and_requires_a_policy() {
        let mut facts = tracked("esp32s31");
        assert_eq!(
            facts.lp_fast_source,
            Some(oer_build_chip_facts::LpFastSource::Xtal)
        );
        assert!(
            lp_fast_source(&facts)
                .expect("explicit policy")
                .contains("pub const LP_FAST_SOURCE: LpFastSource = LpFastSource::Xtal;")
        );
        facts.lp_fast_source = None;
        assert!(lp_fast_source(&facts).is_err());
    }

    #[test]
    fn the_stage_two_header_renders_each_word_where_the_facts_order_puts_it() {
        let mut facts = tracked("esp32s31");
        let render = |facts: &Facts| {
            layout_source(
                &StagedLayout::of(facts, &s31_stage(), 0x8000, 0x8000).expect("staged layout"),
            )
        };
        let text = render(&facts);
        assert!(
            text.contains("pub const MAGIC: u32 = 0x32475453;"),
            "{text}"
        );
        assert!(
            text.contains("pub const HEADER_BYTES: usize = 48;"),
            "{text}"
        );
        assert!(
            text.contains("pub const MAGIC_OFFSET: usize = 0;"),
            "{text}"
        );
        assert!(
            text.contains("pub const USED_HARTS_OFFSET: usize = 40;"),
            "{text}"
        );
        assert!(
            text.contains("pub const PAYLOAD_CRC32_OFFSET: usize = 44;"),
            "{text}"
        );
        // The facts' order moves the words, not the render.
        facts
            .staged
            .as_mut()
            .expect("staged")
            .stage_two
            .words
            .swap(0, 1);
        let swapped = render(&facts);
        assert!(
            swapped.contains("pub const MAGIC_OFFSET: usize = 4;"),
            "{swapped}"
        );
        assert!(
            swapped.contains("pub const ABI_VERSION_OFFSET: usize = 0;"),
            "{swapped}"
        );
    }

    #[test]
    fn the_memory_map_is_the_facts_windows_and_page() {
        let mut facts = tracked("esp32s31");
        let memory = facts.memory.as_mut().unwrap();
        memory.flash_xip = Region::new(0x1000_0000, 0x0100_0000).unwrap();
        memory.psram_window = Some(Region::new(0x2000_0000, 0x0200_0000).unwrap());
        facts.staged.as_mut().unwrap().mmu_page_bytes = 0x8000;
        let rust = memory_map(&facts).unwrap();
        for wanted in [
            "pub const FLASH_XIP: core::ops::Range<u32> = 0x10000000..0x11000000;",
            "pub const PSRAM_WINDOW: core::ops::Range<u32> = 0x20000000..0x22000000;",
            "pub const MMU_PAGE_BYTES: u32 = 0x8000;",
        ] {
            assert!(rust.contains(wanted), "{wanted}\n{rust}");
        }
        facts.memory.as_mut().unwrap().psram_window = None;
        assert!(memory_map(&facts).is_err());
    }

    #[test]
    fn each_device_s_chip_select_is_rendered_by_its_role() {
        let mut facts = tracked("esp32s31");
        let rendered = devices(&facts).unwrap();
        assert!(
            rendered.contains("pub const PSRAM_CHIP_SELECT: ChipSelectLine = ChipSelectLine::One;"),
            "{rendered}"
        );
        assert!(
            rendered
                .contains("pub const FLASH_CHIP_SELECT: ChipSelectLine = ChipSelectLine::Zero;"),
            "{rendered}"
        );
        let supply = "pub const PSRAM_SUPPLY: SupplyRange = SupplyRange {\n\
                      least: Microvolts::from_millivolts(1620),\n\
                      most: Microvolts::from_millivolts(1980),\n};";
        assert!(rendered.contains(supply), "{rendered}");
        assert!(!rendered.contains("FLASH_SUPPLY"), "{rendered}");
        facts.module = None;
        assert!(!devices(&facts).unwrap().contains("FLASH_CHIP_SELECT"));
    }

    #[test]
    fn the_flash_s_boot_mode_is_the_first_image_s_mode() {
        let mut facts = tracked("esp32s31");
        for (mode, wanted) in [
            (oer_build_chip_facts::FlashMode::Qio, "QuadIo"),
            (oer_build_chip_facts::FlashMode::Qout, "QuadOutput"),
            (oer_build_chip_facts::FlashMode::Dio, "DualIo"),
            (oer_build_chip_facts::FlashMode::Dout, "DualOutput"),
        ] {
            facts.rom.as_mut().unwrap().boot.first_image_mode = mode;
            let wanted = format!("pub const FLASH_BOOT_MODE: SpiMode = SpiMode::{wanted};");
            let rendered = devices(&facts).unwrap();
            assert!(rendered.contains(&wanted), "{wanted}\n{rendered}");
        }
        facts.module = None;
        assert!(!devices(&facts).unwrap().contains("FLASH_BOOT_MODE"));
    }

    /// Sets the module's flash device's size.
    fn flash_mib(facts: &mut Facts, mib: u32) {
        let module = facts.module.as_mut().expect("the module");
        let flash = module
            .devices
            .iter_mut()
            .find(|device| device.role == oer_build_chip_facts::DeviceRole::Flash)
            .expect("the module's flash");
        flash.size_mib = Some(mib);
    }

    #[test]
    fn the_flash_capacity_is_the_module_s_mebibytes() {
        let mut facts = tracked("esp32s31");
        flash_mib(&mut facts, 4);
        assert_eq!(flash_capacity(&facts).unwrap(), "4194304u32\n");
        flash_mib(&mut facts, 4096);
        assert!(flash_capacity(&facts).is_err());
        facts.module = None;
        assert!(flash_capacity(&facts).is_err());
    }

    #[test]
    fn the_antenna_gain_is_the_module_s_and_is_never_made_up() {
        let mut facts = tracked("esp32s31");
        facts.module.as_mut().unwrap().antenna =
            Some(oer_build_chip_facts::Antenna { gain_mbi: -40 });
        assert_eq!(antenna_gain(&facts).unwrap(), "-40i32\n");
        facts.module.as_mut().unwrap().antenna = None;
        assert!(antenna_gain(&facts).is_err());
        facts.module = None;
        assert!(antenna_gain(&facts).is_err());
    }

    #[test]
    fn the_flash_image_is_the_application_partition_s_offset() {
        let mut facts = tracked("esp32s31");
        let (offset, file) = flash_image(&facts).unwrap();
        assert_eq!(offset, "0x10000u32\n");
        assert_eq!(
            file,
            "soc/espressif/esp32s31/vendor/esp-idf/partitions/applications.csv"
        );
        flash_mib(&mut facts, 0);
        assert!(
            flash_image(&facts).is_err(),
            "a table that does not fit the flash"
        );
        facts.module = None;
        assert!(flash_image(&facts).is_err());
    }

    /// The two alignments of the CLIC are two facts: each render takes its
    /// own, so facts where they differ tell a swap apart (the tracked chip
    /// has both at 64).
    #[test]
    fn the_vector_table_and_mtvec_alignments_render_each_from_its_own_fact() {
        for (table, mtvec) in [(64, 256), (128, 64)] {
            let mut facts = tracked("esp32s31");
            let interrupts = facts.interrupts.as_mut().expect("interrupts");
            interrupts.vector_table_alignment_bytes = table;
            interrupts.mtvec_alignment_bytes = mtvec;
            let vectors = Vectors::of(&facts).expect("vectors");
            let rust = vectors::rust(&vectors).expect("Rust");
            assert!(
                rust.contains(&format!(
                    "pub const VECTOR_TABLE_ALIGNMENT_BYTES: usize = {table};"
                )),
                "{rust}"
            );
            assert!(
                rust.contains(&format!(
                    "pub const MTVEC_ALIGNMENT_BYTES: usize = {mtvec};"
                )),
                "{rust}"
            );
            let tables = vectors::vector_tables(&vectors).expect("vector tables");
            assert!(
                tables.contains(&format!("#[repr(C, align({table}))]")),
                "{tables}"
            );
            let staged =
                StagedLayout::of(&facts, &s31_stage(), 0x8000, 0x8000).expect("staged layout");
            assert_eq!(staged.alignments.vector_table_bytes, table);
            assert!(
                layout_source(&staged).contains(&format!("vector_table_bytes: {table},")),
                "the layout's table alignment"
            );
        }
    }

    #[test]
    fn levels_derive_from_mnlbits_and_excess_level_bits_are_refused() {
        let mut facts = tracked("esp32s31");
        let contract = facts.interrupts.as_mut().expect("interrupt contract");
        assert_eq!(
            contract.levels().expect("level count"),
            1 << contract.level_bits
        );
        assert_eq!(contract.control_bits - contract.level_bits, 0);
        contract.level_bits -= 1;
        contract.validate().expect("fewer level bits fit");
        let expected = 1 << contract.level_bits;
        let vectors = Vectors::of(&facts).expect("vectors");
        assert_eq!(vectors.levels, expected);
        assert!(
            vectors::rust(&vectors)
                .expect("Rust")
                .contains(&format!("levels: {expected},"))
        );
        let contract = facts.interrupts.as_mut().expect("interrupt contract");
        contract.level_bits = contract.control_bits + 1;
        assert!(contract.validate().is_err());
    }

    #[test]
    fn the_vectors_follow_the_chip_s_lines_and_harts() {
        let s31 = Vectors::of(&tracked("esp32s31")).expect("vectors");
        let assembly = vectors::assembly(&s31);
        let entries: Vec<_> = assembly
            .lines()
            .filter_map(|line| line.trim().strip_prefix("ISR_ENTRY "))
            .collect();
        assert_eq!(entries.len(), (s31.harts * (s31.lines - 1)) as usize);
        for hart in 0..s31.harts {
            assert!(entries.contains(&format!("{hart}, 1").as_str()));
            assert!(entries.contains(&format!("{hart}, {}", s31.lines - 1).as_str()));
            assert!(!entries.contains(&format!("{hart}, 0").as_str()));
        }
        let tables = vectors::vector_tables(&s31).expect("vector tables");
        let markers = vectors::vector_markers(&s31);
        syn::parse_file(&tables).expect("typed Rust table");
        syn::parse_file(&markers).expect("address declarations macro");
        assert_eq!(
            tables
                .matches("VectorTable([Some(&crate::layout::_runtime_isr_unserved),")
                .count(),
            s31.harts as usize
        );
        assert_eq!(
            tables.matches("Some(entered(rows, ").count(),
            (s31.harts * (s31.lines - 1)) as usize
        );
        assert_eq!(
            tables.matches("None,").count(),
            (s31.harts * (s31.slots - s31.lines)) as usize
        );
        assert!(!assembly.contains(".word") && !assembly.contains(".fill"));
        for (hart, line) in s31.entries() {
            let symbol = Vectors::entry(hart, line);
            assert!(markers.contains(&format!(
                "safe static {symbol}: crate::stacks::VectorEntry;"
            )));
            assert!(tables.contains(&format!(
                "Some(entered(rows, {hart}, {line}, &crate::layout::{symbol})),"
            )));
        }
        // The same facts give the same text.
        let again = Vectors::of(&tracked("esp32s31")).expect("vectors");
        assert_eq!(
            (vectors::assembly(&again), vectors::rust(&again).ok()),
            (vectors::assembly(&s31), vectors::rust(&s31).ok())
        );
    }

    /// Each hart's two stacks are filled whole, from the bottom to the top.
    #[test]
    fn the_paint_fills_every_stack_of_every_hart() {
        let vectors = Vectors::of(&tracked("esp32s31")).expect("vectors");
        let paint = vectors::stack_paint(&vectors);
        let named = |register: &str| -> Vec<&str> {
            paint
                .lines()
                .filter_map(|line| line.trim().strip_prefix(register))
                .collect()
        };
        assert_eq!(
            named("la t0, "),
            [
                "__runtime_isr_stack_hart0_bottom",
                "__runtime_stack_hart0_bottom",
                "__runtime_isr_stack_hart1_bottom",
                "__runtime_stack_hart1_bottom",
            ]
        );
        assert_eq!(
            named("la t1, "),
            [
                "__runtime_isr_stack_hart0_top",
                "__runtime_stack_hart0_top",
                "__runtime_isr_stack_hart1_top",
                "__runtime_stack_hart1_top",
            ]
        );
    }

    #[test]
    fn nothing_of_a_hart_the_image_does_not_run_is_generated() {
        let chip = Vectors::of(&tracked("esp32s31")).unwrap();
        assert_eq!(chip.used, 0b11);
        let one = chip.clone().used_by(0b01).unwrap();
        let entries = |vectors: &Vectors| -> Vec<String> {
            vectors::assembly(vectors)
                .lines()
                .filter(|line| line.contains("ISR_ENTRY "))
                .map(str::to_owned)
                .collect()
        };
        assert_eq!(entries(&one).len(), 47);
        assert!(
            entries(&one)
                .iter()
                .all(|line| line.starts_with("    ISR_ENTRY 0,"))
        );
        assert_eq!(entries(&chip).len(), 94);
        let markers = vectors::vector_markers(&one);
        assert!(!markers.contains("_h1_"), "{markers}");
        assert!(markers.contains("_h0_l47"), "{markers}");
        let tables = vectors::vector_tables(&one).unwrap();
        assert!(tables.contains("type VectorTables = [VectorTable; 1]"));
        assert_eq!(
            tables
                .matches("VectorTable([Some(&crate::layout::_runtime_isr_unserved),")
                .count(),
            1
        );
        let pma = Pma::of(&tracked("esp32s31")).unwrap();
        assert!(!vectors::secondary_assembly(&one, &pma).contains("SECONDARY_ENTRY"));
        // An image of one hart has no hart to launch: the bound of the launch fails.
        assert!(!vectors::secondary_rust(&one).contains("secondary::Entry for"));
        assert!(
            vectors::secondary_rust(&chip)
                .contains("secondary::Entry for crate::secondary::SecondaryHart<1>")
        );
        // The stacks' markers stay the chip's geometry: an unused hart's are
        // empty ranges (the layout's script, made from the chip's vectors).
        assert_eq!(stacks::symbols(&one), stacks::symbols(&chip));
        // Both harts: what the chip's vectors are.
        let both = chip.clone().used_by(0b11).unwrap();
        assert_eq!(
            vectors::vector_tables(&both).unwrap(),
            vectors::vector_tables(&chip).unwrap()
        );
        assert_eq!(vectors::assembly(&both), vectors::assembly(&chip));
        assert!(
            vectors::vector_tables(&chip)
                .unwrap()
                .contains("type VectorTables = [VectorTable; 2]")
        );
        // A hart below the highest the image runs keeps its table's place,
        // with no word: hart 1 of three, with harts 0 and 2 run.
        let mut three = chip.clone();
        three.harts = 3;
        let gap = three.used_by(0b101).unwrap();
        let tables = vectors::vector_tables(&gap).unwrap();
        let rows: Vec<&str> = tables.split("VectorTable([").skip(2).collect();
        assert_eq!(rows.len(), 3);
        assert!(rows[0].contains("_runtime_isr_h0_l1))"));
        assert!(!rows[1].contains("Some("), "{}", rows[1]);
        assert!(rows[2].contains("_runtime_isr_h2_l1))"));
        assert!(vectors::secondary_rust(&gap).contains("_runtime_start_h2"));
        assert!(!vectors::secondary_rust(&gap).contains("_runtime_start_h1"));
        // A hart outside the chip, or no boot hart, is refused.
        assert!(chip.clone().used_by(0b111).is_err());
        assert!(chip.clone().used_by(0b10).is_err());
    }

    #[test]
    fn every_line_of_synthetic_geometries_has_an_entry_and_a_coverage_review() {
        let mut vectors = Vectors::of(&tracked("esp32s31")).unwrap();
        vectors.lines = 4;
        vectors.slots = 8;
        for harts in [1, 3, 7] {
            vectors.harts = harts;
            vectors.boot_hart = harts - 1;
            vectors.used = (1 << harts) - 1;
            let coverage = stacks::coverage(
                &vectors,
                &oer_build_chip_facts::sections::family()
                    .unwrap()
                    .link
                    .symbols,
            )
            .unwrap();
            let symbols = stacks::symbols(&vectors);
            let tables = vectors::vector_tables(&vectors).expect("vector tables");
            let markers = vectors::vector_markers(&vectors);
            let assembly = vectors::assembly(&vectors);
            syn::parse_file(&tables).expect("synthetic Rust table");
            assert_eq!(
                tables
                    .matches("VectorTable([Some(&crate::layout::_runtime_isr_unserved),")
                    .count(),
                harts as usize
            );
            // The image places the table: nothing here is unsafe.
            assert!(!tables.contains("unsafe"));
            assert!(!markers.contains("unsafe"));
            // Secondary entries are instantiated for exactly the secondaries,
            // after the PMA program, and no longer park in the vector assembly.
            assert!(!assembly.contains("_runtime_start_h"));
            let pma = Pma::of(&tracked("esp32s31")).expect("PMA chain");
            let secondary = vectors::secondary_assembly(&vectors, &pma);
            assert_eq!(
                secondary.matches("SECONDARY_ENTRY ").count(),
                (harts - 1) as usize
            );
            assert!(
                secondary.find(".endm").unwrap()
                    < secondary.find("SECONDARY_ENTRY").unwrap_or(usize::MAX)
            );
            assert!(!secondary.contains(&format!("SECONDARY_ENTRY {},", vectors.boot_hart)));
            let rust = vectors::secondary_rust(&vectors);
            syn::parse_file(&rust).expect("secondary Rust");
            // The roots are the images' (`secondary_entry!`), not generated.
            assert!(!rust.contains("runtime_secondary_main_h"));
            for hart in vectors.secondaries() {
                assert!(secondary.contains(&format!(
                    "SECONDARY_ENTRY {hart}, _runtime_start_h{hart}, _runtime_secondary_fault_h{hart}\n"
                )));
                assert!(rust.contains(&format!("safe static _runtime_start_h{hart}: [u8; 0];")));
            }
            for hart in 0..harts {
                for line in 1..vectors.lines {
                    assert!(coverage.contains(&format!("{:?}", Vectors::entry(hart, line))));
                }
                assert_eq!(
                    coverage.contains(&format!("\"_runtime_start_h{hart}\"")),
                    hart != vectors.boot_hart
                );
                assert!(symbols.contains(&format!("__runtime_stack_hart{hart}_bottom")));
            }
            assert!(
                vectors::assembly(&vectors)
                    .contains(&format!("__runtime_stack_hart{}_top", vectors.boot_hart))
            );
            assert_eq!(
                entry_symbols(&vectors).len(),
                (harts * (vectors.lines - 1)) as usize
            );
        }
    }

    #[test]
    fn the_layout_is_the_facts_and_the_stack_policy_s_placeholders() {
        let facts = tracked("esp32s31");
        let tasks = 0x4000;
        let layout = layout(&facts, &s31_stage(), tasks, 0x8000).expect("a staged layout");
        for field in [
            "sram: const { oer_soc_espressif_family_contracts_layout::Region::new(0x2f000000, 0x00080000).expect(\"region end fits u32\") },",
            "bootstrap_sram: const { oer_soc_espressif_family_contracts_layout::Region::new(0x2f000000, 0x0007afc0).expect(\"region end fits u32\") },",
            "second_stage_loader_start: 0x2f06cfb0,",
            "psram: const { oer_soc_espressif_family_contracts_layout::Region::new(0x50000000, 0x01000000).expect(\"region end fits u32\") },",
            "retained: const { oer_soc_espressif_family_contracts_layout::Region::new(0x2e000000, 0x00008000).expect(\"region end fits u32\") },",
            "retained_reserved_tail: 24,",
            "boot_stage_word: 0x2e007fe4,",
            "analysis_isr_stack_bytes: 0x8000,",
            "analysis_stack_bytes: 0x4000,",
            "stacks: const { oer_soc_espressif_family_contracts_layout::Region::new(0x50000000, 0x01000000).expect(\"region end fits u32\") },",
            "flash_tuning_reference_bytes: 0x10000,",
            "mmu_page_bytes: 0x10000,",
        ] {
            assert!(layout.contains(field), "{field}\n{layout}");
        }
        assert!(layout.contains("const _: () = if let Some(fault) = LAYOUT.fault() {"));
        for field in [
            "entry_loop_step_bytes: 4,",
            "image_segment_bytes: 4,",
            "stack_bytes: 16,",
            "vector_table_bytes: 64,",
            "flash_tuning_page_bytes: 0x1000,",
        ] {
            assert!(layout.contains(field), "{field}\n{layout}");
        }
        // The same facts give the same text.
        assert_eq!(
            layout,
            super::layout(&facts, &s31_stage(), tasks, 0x8000).expect("again")
        );
        assert!(
            super::layout(&facts, &s31_stage(), 0x40000, 0x8000)
                .expect("bigger")
                .contains("analysis_stack_bytes: 0x40000,")
        );

        let peer = SecondStage::of(
            "c5.toml",
            include_str!("../../../../soc/espressif/esp32c5/vendor/esp-idf/second-stage.toml"),
        )
        .expect("the peer's second stage");
        assert!(
            super::layout(&facts, &peer, tasks, 0x8000)
                .expect_err("no memory of the second stage")
                .to_string()
                .contains("states no `[memory]`")
        );
    }

    #[test]
    fn a_generated_layout_must_agree_with_bootstrap_hart_admission() {
        let mut facts = tracked("esp32s31");
        let interrupts = facts.interrupts.as_ref().expect("interrupt contract");
        let other = interrupts
            .harts
            .iter()
            .copied()
            .find(|hart| *hart != interrupts.boot_hart)
            .expect("the chip has a secondary hart");
        let tasks = 16;
        let build = tempfile::tempdir().expect("a private compiler fixture");
        let layout_sources = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../soc/espressif/family/contracts/layout/src");
        let prefix = format!(
            "mod oer_soc_espressif_family_contracts_layout {{\n#[path = {boot:?}] pub mod boot;\n#[path = {memory:?}] mod memory;\npub use memory::{{Layout, LinkAlignments, Region}};\n}}\n",
            boot = layout_sources.join("boot.rs"),
            memory = layout_sources.join("memory.rs"),
        );
        let compile = |name: &str, generated: String| {
            let source = build.path().join(format!("{name}.rs"));
            std::fs::write(&source, format!("{prefix}{generated}\nfn main() {{}}\n"))
                .expect("fixture source");
            std::process::Command::new("rustc")
                .args([
                    "--edition=2024",
                    "--emit=metadata",
                    "--crate-name=boot_hart_layout",
                ])
                .arg("--out-dir")
                .arg(build.path())
                .arg(source)
                .current_dir(build.path())
                .output()
                .expect("the pinned Rust compiler runs")
        };
        let admitted = compile(
            "admitted",
            super::layout(&facts, &s31_stage(), tasks, 0x8000).expect("layout"),
        );
        assert!(
            admitted.status.success(),
            "{}",
            String::from_utf8_lossy(&admitted.stderr)
        );
        facts
            .interrupts
            .as_mut()
            .expect("interrupt contract")
            .boot_hart = other;
        let refused = compile(
            "refused",
            super::layout(&facts, &s31_stage(), tasks, 0x8000).expect("layout"),
        );
        let stderr = String::from_utf8_lossy(&refused.stderr);
        assert!(!refused.status.success(), "{stderr}");
        assert!(
            stderr.contains("E0080")
                && stderr.contains("layout boot hart disagrees with the boot contract"),
            "{stderr}"
        );
    }

    #[test]
    fn empty_vector_line_or_hart_geometry_is_refused_without_saturation() {
        let mut vectors = Vectors::of(&tracked("esp32s31")).unwrap();
        vectors.lines = 0;
        assert!(
            vectors::rust(&vectors)
                .unwrap_err()
                .to_string()
                .contains("line count is zero")
        );
        vectors.lines = 2;
        vectors.harts = 0;
        assert!(
            vectors::rust(&vectors)
                .unwrap_err()
                .to_string()
                .contains("hart count is zero")
        );
    }

    fn layout_facts() -> Facts {
        let (mut facts, _) =
            oer_build_chip_facts::tracked::facts("esp32s31").expect("the tracked facts load");
        facts.interrupt_layout = Some(oer_build_chip_facts::InterruptLayout {
            contexts: std::collections::BTreeMap::from([("radio".to_owned(), 3)]),
            entries: vec![oer_build_chip_facts::InterruptLayoutEntry {
                name: "wifi".to_owned(),
                line: 21,
                context: "radio".to_owned(),
                hart: 0,
            }],
        });
        facts
    }

    #[test]
    fn the_table_takes_its_lines_and_levels_from_the_facts() {
        let table = interrupt_table(&layout_facts(), "@contexts\nwifi: @layout(wifi),\n")
            .expect("every entry is named once");
        assert_eq!(
            table,
            "contexts { radio: 3; }\nwifi: line 21, context radio, hart 0,\n"
        );
    }

    #[test]
    fn a_row_without_a_layout_entry_is_refused() {
        let error = interrupt_table(&layout_facts(), "@layout(wifi) @layout(ghost)\n")
            .expect_err("`ghost` has no entry");
        assert!(error.to_string().contains("ghost"), "{error}");
    }

    #[test]
    fn a_layout_entry_without_a_row_is_refused() {
        let error = interrupt_table(&layout_facts(), "@contexts\n").expect_err("no row");
        assert!(error.to_string().contains("wifi"), "{error}");
    }

    #[test]
    fn an_entry_naming_an_unknown_context_is_refused() {
        let mut facts = layout_facts();
        if let Some(layout) = facts.interrupt_layout.as_mut() {
            layout.contexts.clear();
        }
        let error = interrupt_table(&facts, "@layout(wifi)\n").expect_err("no context");
        assert!(error.to_string().contains("no context"), "{error}");
    }

    #[test]
    fn the_chip_layout_stands_on_lines_and_levels_it_has() {
        let (facts, _) =
            oer_build_chip_facts::tracked::facts("esp32s31").expect("the tracked facts load");
        let geometry = Vectors::of(&facts).expect("the vectors");
        let layout = facts
            .interrupt_layout
            .as_ref()
            .expect("the S31 has a layout");
        for entry in &layout.entries {
            assert!(
                u32::from(entry.line) >= geometry.first_source_line
                    && u32::from(entry.line) < geometry.lines,
                "{}",
                entry.name
            );
            assert!(u32::from(entry.hart) < geometry.harts, "{}", entry.name);
        }
    }
}
