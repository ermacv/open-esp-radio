//! A chip's linker scripts, rendered where a link is made: each stage's entry (`runtime.x`,
//! `bootstrap.x`) and its module's part (`modules/<module>/module.x`),
//! built from the facts' regions and the family's link rows
//! (`[link]`, [`oer_build_chip_facts::sections`]) and rendered by the
//! engine (`oer-build-link-script`).
//!
//! What the rows say is placed as they say; what follows from them is
//! derived here: a span's bounds and load bounds, the step alignment of a
//! span an entry copies or zeroes, and the assertions of what the facts
//! promise the link (a refused span is empty, a copy is word-aligned, a
//! multi-section copy loads as one, the header has its size, the DMA
//! storage does not start at its region's origin). A region's fit is the linker's own
//! check of its `MEMORY` lines.

use alloc::{
    boxed::Box,
    collections::BTreeSet,
    format,
    string::{String, ToString},
    vec,
    vec::Vec,
};

use oer_build_chip_facts::roots::{Presence, RootKind, Stage, roots};
use oer_build_chip_facts::sections::{
    Alignment, AtBoot, Body, Bytes, Carries, Input, Layout, Least, LinkAccess, LinkRegion,
    Output as Row, OutputPlace, Property, Section, SectionImage,
};
use oer_build_chip_facts::stacks::{
    ANALYSIS_LINK, Stack, Symbol as StackSymbol, size_variable, symbol,
};
use oer_build_chip_facts::{
    Attributes, Facts, HeaderWord, Region as Bounds, RegionAccess, RegionKind, RegionName, Result,
    RuntimeRegion, StandardSection, Vectors, Widths,
};
use oer_build_link_script::{
    Access, Assert, Contents, Directive, Entry, Expr, Item, Kind, Place, Range, Region,
    Requirement, Script, Sections, Source, Statement, Symbol, check, render,
};

use crate::StagedLayout;
use crate::stacks::Names;

/// The family's facts, its link rows, and what we decided of its boot.
const FAMILY: &str = "soc/espressif/family/facts/layers/family.toml";
const LINK: &str = oer_build_chip_facts::LINK_ROWS;
const BOOT: &str = "soc/espressif/family/decisions/layers/boot.toml";

/// What a chip's scripts are built from.
pub struct Chip<'a> {
    pub facts: &'a Facts,
    pub layout: &'a StagedLayout,
    pub rows: &'a Layout,
    pub vectors: &'a Vectors,
    /// The module's layer, relative to the root
    /// (`soc/<vendor>/<id>/facts/modules/<module>.toml`).
    pub module_file: &'a str,
}

/// A chip's rendered scripts.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Scripts {
    pub runtime: String,
    pub bootstrap: String,
    /// The module's part, which both entries include.
    pub module: String,
}

/// The engine's refusal as the facts' error.
pub(crate) fn refused(error: oer_build_link_script::Error) -> oer_build_chip_facts::Error {
    format!("the link engine refuses the scripts: {error}").into()
}

/// The scripts of the tracked chip `id`, from its facts and the family's
/// link rows, and the files they are read from: of an image that names no
/// region for a task stack.
pub fn tracked(id: &str) -> Result<(Scripts, Vec<String>)> {
    tracked_with(id, |_| Ok(None), |_| Ok(None))
}

/// The same for an image whose word of the region of a hart's task stack is `stack`'s, and of a
/// standard section's `section`'s.
pub fn tracked_with(
    id: &str,
    stack: impl Fn(u32) -> Result<Option<RuntimeRegion>>,
    section: impl Fn(StandardSection) -> Result<Option<RuntimeRegion>>,
) -> Result<(Scripts, Vec<String>)> {
    let (facts, files) = oer_build_chip_facts::tracked::facts(id)?;
    let rows = placed(&facts, section)?;
    let mut vectors = Vectors::of(&facts)?;
    for hart in 0..vectors.harts {
        if let Some(region) = stack(hart)? {
            vectors.stack_regions.insert(hart, region);
        }
    }
    let (module_file, _) = crate::link::module_layer(&files)?;
    let (layout, layout_files) = StagedLayout::tracked(id)?;
    let scripts = scripts(&Chip {
        facts: &facts,
        layout: &layout,
        rows: &rows,
        vectors: &vectors,
        module_file,
    })?;
    Ok((scripts, layout_files))
}

/// The family's rows of an image of the chip `facts` whose word of the region of a standard
/// section is `section`'s: what it leaves out is the chip's.
pub fn placed(
    facts: &Facts,
    section: impl Fn(StandardSection) -> Result<Option<RuntimeRegion>>,
) -> Result<Layout> {
    let chip = facts
        .memory
        .as_ref()
        .ok_or("a chip's sections need `[memory]`")?
        .sections;
    let mut image = Vec::new();
    for standard in StandardSection::ALL {
        image.push((standard, section(standard)?));
    }
    Ok(
        oer_build_chip_facts::sections::family()?.placed(&chip.with(|wanted| {
            image
                .iter()
                .find(|(section, _)| *section == wanted)
                .and_then(|(_, region)| *region)
        })),
    )
}

/// The chip's scripts, checked together: each entry with the module's part.
pub fn scripts(chip: &Chip<'_>) -> Result<Scripts> {
    let module = module(chip)?;
    let runtime = entry(chip, SectionImage::Runtime)?;
    let bootstrap = entry(chip, SectionImage::Bootstrap)?;
    let link = taking_everything(chip)?;
    check(&[&runtime, &module, &link]).map_err(refused)?;
    check(&[&bootstrap, &module]).map_err(refused)?;
    Ok(Scripts {
        runtime: render(&runtime).map_err(refused)?,
        bootstrap: render(&bootstrap).map_err(refused)?,
        module: render(&module).map_err(refused)?,
    })
}

/// The part of a link that takes every insert row: a strict
/// section of each kind and both stacks of every hart, so that the engine
/// checks each row against the runtime's entry.
fn taking_everything(chip: &Chip<'_>) -> Result<Script> {
    use crate::parts::{Datum, HartStacks, LinkData, Selected, Strict};
    let datum = || Datum {
        value: 0,
        source: link_row("an image that takes every insert row"),
    };
    // Each kind's one input takes the name of the insert row that carries
    // it: the imagined image needs some name, and the rows have one.
    let one = |carries: Carries| -> Result<BTreeSet<Selected>> {
        let row = chip
            .rows
            .link
            .inserts
            .iter()
            .find(|row| row.carries == carries)
            .ok_or_else(|| format!("no insert row carries `{carries:?}`"))?;
        Ok([Selected {
            file: "image.o".into(),
            section: row.name.clone(),
        }]
        .into_iter()
        .collect())
    };
    let data = LinkData {
        purpose: crate::parts::Purpose::Image,
        stacks: (0..chip.vectors.harts)
            .map(|hart| HartStacks {
                hart,
                task: datum(),
                interrupt: datum(),
                task_guard: datum(),
                interrupt_guard: datum(),
                interrupt_from_bound: Some(datum()),
            })
            .collect(),
        strict: Strict {
            code: one(Carries::StrictCode)?,
            constants: one(Carries::StrictConstants)?,
            data: one(Carries::StrictData)?,
            zeroed: one(Carries::StrictZeroed)?,
        },
    };
    crate::parts::link_script(chip.rows, &data)
}

/// A number as an expression.
fn number(value: u32) -> Expr {
    Expr::Number(u64::from(value))
}

/// A fact of the family.
fn family(fact: impl Into<String>) -> Source {
    Source::new(fact, FAMILY)
}

/// A row of the family's sections and links.
pub(crate) fn link_row(fact: impl Into<String>) -> Source {
    Source::new(fact, LINK)
}

impl<'a> Chip<'a> {
    fn chip(&self, fact: impl Into<String>) -> Source {
        Source::new(fact, oer_build_chip_facts::chip_file(&self.facts.id))
    }

    /// A fact of the vendor SDK's second stage the chip boots through.
    fn stage(&self, fact: impl Into<String>) -> Source {
        Source::new(
            fact,
            oer_build_chip_boot_chain::second_stage::file(&self.facts.id),
        )
    }

    /// A fact of the chip's ROM, in its revision's file.
    fn rom_source(&self, fact: impl Into<String>) -> Result<Source> {
        let rom = self.facts.rom.as_ref().ok_or("the chip has no `[rom]`")?;
        Ok(Source::new(fact, rom_file(self.facts, rom)))
    }

    fn module_source(&self, fact: impl Into<String>) -> Source {
        Source::new(fact, self.module_file)
    }

    fn header(&self, image: SectionImage) -> String {
        format!(
            "@generated where the link is made, from the facts of `{}` and the\n\
             family's link rows ({LINK}); do not edit.\n\
             The {} stage's entry script.",
            self.facts.id,
            match image {
                SectionImage::Runtime => "runtime",
                SectionImage::Bootstrap => "bootstrap",
            },
        )
    }

    fn attributes(&self, name: RegionName) -> Result<Attributes> {
        self.facts
            .memory
            .as_ref()
            .and_then(|memory| memory.attributes.get(&name).copied())
            .ok_or_else(|| {
                format!("{}: `[memory.attributes]` has no `{name}`", self.facts.id).into()
            })
    }

    /// The `MEMORY` line `name` of the region `bounds` with the attributes of
    /// `attributes`.
    fn region(
        &self,
        name: &str,
        bounds: Bounds,
        attributes: RegionName,
        source: Source,
    ) -> Result<Region> {
        let attributes = self.attributes(attributes)?;
        let kind = match attributes.kind {
            RegionKind::Dma => Property::Dma,
            RegionKind::Retained => Property::Retained,
            RegionKind::Mapped => Property::Mapped,
        };
        let mut properties = vec![kind.as_str().to_string()];
        if attributes.cached() {
            properties.push(Property::Cached.as_str().to_string());
        }
        Ok(Region {
            name: name.into(),
            origin: u64::from(bounds.origin()),
            length: u64::from(bounds.length()),
            access: match attributes.access {
                RegionAccess::Rx => Access::Rx,
                RegionAccess::Rwx => Access::Rwx,
            },
            properties,
            source,
        })
    }

    /// The outputs of `image` on this chip: those in the ROM's words are left out where its
    /// ROM keeps none, and those of task stacks in a region where no hart's lies.
    fn outputs_of(&self, image: SectionImage) -> impl Iterator<Item = &'a Row> + use<'a> {
        let kept = self
            .facts
            .rom
            .as_ref()
            .is_some_and(|rom| rom.stood.is_some());
        let rows = self.rows;
        let vectors = self.vectors;
        rows.link
            .outputs_of(image)
            .filter(move |row| kept || row.region != LinkRegion::RomStood)
            .filter(move |row| {
                row.body != Some(Body::TaskStacks)
                    || (0..vectors.harts)
                        .any(|hart| link_region(vectors.stack_region(hart)) == row.region)
            })
    }

    /// The region `region` names in `image`'s script.
    fn region_name(&self, image: SectionImage, region: LinkRegion) -> Result<&'a str> {
        region_name(self.rows, image, region)
    }

    /// An owner's alignment, with the fact that states it.
    fn alignment(&self, alignment: Alignment) -> (Expr, Source) {
        let alignments = self.layout.alignments;
        let (value, file, fact) = match alignment {
            Alignment::VectorTable => (
                alignments.vector_table_bytes,
                FAMILY,
                "`[interrupts] vector-table-alignment-bytes`: the base of `mtvt`",
            ),
            Alignment::ImageSegment => (
                alignments.image_segment_bytes,
                FAMILY,
                "`[staged] image-segment-alignment-bytes`: a loaded segment's start",
            ),
            Alignment::EntryLoopStep => (
                alignments.entry_loop_step_bytes,
                FAMILY,
                "the ISA's word, which `lw` and `sw` move: the entries' loops' step",
            ),
            Alignment::FlashTuningPage => (
                alignments.flash_tuning_page_bytes,
                BOOT,
                "`[staged] flash-tuning-page-bytes`: the flash timing sweep's page",
            ),
        };
        (number(value), Source::new(fact, file))
    }

    fn step(&self) -> (Expr, Source) {
        self.alignment(Alignment::EntryLoopStep)
    }

    fn span(&self, image: SectionImage, id: &str) -> Result<&Section> {
        self.rows
            .sections
            .iter()
            .find(|section| section.image == image && section.id == id)
            .ok_or_else(|| format!("the {image:?} image has no span `{id}`").into())
    }

    /// The bounds of the code that the runtime's entry lies in.
    fn entry_text(&self) -> Result<&[String; 2]> {
        let entry = self
            .facts
            .placement
            .as_ref()
            .and_then(|placement| placement.entry.as_ref())
            .ok_or("the runtime's `[placement]` names its entry's text")?;
        let link = &self.rows.link;
        let text = link
            .outputs_of(SectionImage::Runtime)
            .find(|row| row.name == ".text")
            .ok_or("the runtime has a `.text`")?;
        Ok(entry.text_of(Some(text.region), link.runtime.load))
    }

    fn bounds(&self, image: SectionImage, id: &str) -> Result<&[String; 2]> {
        self.span(image, id)?
            .bounds
            .as_ref()
            .ok_or_else(|| format!("the {image:?} span `{id}` has no bounds").into())
    }
}

/// The region `region` names in `image`'s script: a name of
/// `[link.regions]`. The runtime sees stage two's PSRAM, the bootstrap the
/// whole PSRAM and its flash window.
pub(crate) fn region_name(rows: &Layout, image: SectionImage, region: LinkRegion) -> Result<&str> {
    let names = &rows.link.regions;
    Ok(match (image, region) {
        (_, LinkRegion::Sram) => &names.sram,
        (_, LinkRegion::Retained) => &names.retained,
        (SectionImage::Runtime, LinkRegion::Psram) => &names.runtime_psram,
        (SectionImage::Bootstrap, LinkRegion::Psram) => &names.psram,
        (SectionImage::Bootstrap, LinkRegion::FlashXip) => &names.flash_xip,
        (SectionImage::Bootstrap, LinkRegion::RomStood) => &names.rom_stood,
        (_, LinkRegion::Standard(section)) => {
            return Err(format!("the rows place no `{}`", section.name()).into());
        }
        (SectionImage::Runtime, LinkRegion::FlashXip | LinkRegion::RomStood) => {
            return Err(format!("the {image:?} image has no `{region:?}` region").into());
        }
    })
}

/// The engine's requirement of the row's consumer.
pub(crate) fn requirement(rows: &Layout, row: &Row) -> Result<Requirement> {
    let need = rows
        .link
        .requirement(&row.requires)
        .ok_or_else(|| format!("`{}` requires `{}`, no requirement", row.name, row.requires))?;
    let names = |properties: &[Property]| {
        properties
            .iter()
            .map(|property| property.as_str().to_string())
            .collect()
    };
    Ok(Requirement {
        access: match need.access {
            LinkAccess::R => Access::R,
            LinkAccess::Rw => Access::Rw,
            LinkAccess::Rx => Access::Rx,
            LinkAccess::Rwx => Access::Rwx,
        },
        present: names(&need.present),
        absent: names(&need.absent),
        source: link_row(format!("`{}`: {}", need.name, need.consumer)),
    })
}

/// What the boot does with a span's bytes, as its loops see it.
fn looped(span: &Section) -> bool {
    matches!(span.at_boot, AtBoot::Copied | AtBoot::Zeroed)
}

/// The stage-two header's words in the facts' order
/// (`[staged.stage-two] words`), each the value it names; the CRC word's
/// place is the symbol the runtime reads.
fn stage_two_header(chip: &Chip<'_>, body: &mut Vec<Statement>) -> Result<()> {
    let staged = chip
        .facts
        .staged
        .as_ref()
        .ok_or("the stage-two header needs `[staged]`")?;
    let stage_two = &staged.stage_two;
    let [image_start, payload_end] = chip.bounds(SectionImage::Runtime, "image")?;
    // The bootstrap clears the BSS that lies with the payload: one elsewhere is the
    // runtime's entry's alone, and may lie where the bootstrap runs.
    let row = chip
        .rows
        .link
        .outputs_of(SectionImage::Runtime)
        .find(|row| row.name == ".bss")
        .ok_or("the runtime has a `.bss`")?;
    let [bss_start, bss_end] = if Some(row.region) == chip.rows.link.runtime.load {
        chip.bounds(SectionImage::Runtime, "bss")?
    } else {
        &[payload_end.clone(), payload_end.clone()]
    };
    // The code that the bootstrap jumps into: the ordinary code, or what lies beside it
    // where the entry copies that.
    let [text_start, text_end] = chip.entry_text()?;
    let symbols = &chip.rows.link.symbols;
    let header = |fact: &str| Source::new(format!("`[staged.stage-two]`: {fact}"), BOOT);
    for word in &stage_two.words {
        let (value, source) = match word {
            HeaderWord::Magic => (number(stage_two.magic), header("the \"STG2\" magic")),
            HeaderWord::AbiVersion => (
                number(stage_two.abi_version),
                header("the bootstrap and runtime ABI version"),
            ),
            HeaderWord::ImageStart => (
                Expr::symbol(image_start),
                header("the PSRAM address the image is linked at"),
            ),
            HeaderWord::Entry => (
                Expr::symbol(&chip.rows.link.runtime.entry),
                header("the entry, on the inherited stack"),
            ),
            HeaderWord::PayloadEnd => (
                Expr::symbol(payload_end),
                header("the initialized payload's end"),
            ),
            HeaderWord::BssStart => (
                Expr::symbol(bss_start),
                header("the PSRAM BSS the bootstrap clears; the runtime clears it again"),
            ),
            HeaderWord::BssEnd => (Expr::symbol(bss_end), header("the PSRAM BSS's end")),
            HeaderWord::HeaderSize => (number(stage_two.header_bytes), header("the header's size")),
            HeaderWord::TextStart => (
                Expr::symbol(text_start),
                header("the executable range's start"),
            ),
            HeaderWord::TextEnd => (Expr::symbol(text_end), header("the executable range's end")),
            HeaderWord::UsedHarts => (
                Expr::symbol(&symbols.used_harts),
                header("a bit a hart with a task stack: the bootstrap opens its bus"),
            ),
            HeaderWord::PayloadCrc32 => {
                body.push(Statement::Symbol(Symbol::here(
                    &symbols.payload_crc32,
                    header("where the packer writes the payload CRC-32"),
                )));
                (
                    number(0),
                    header("the payload CRC-32, which the host's packer writes"),
                )
            }
        };
        body.push(Statement::Word(value, source));
    }
    Ok(())
}

/// The word of the name of the image's table of texts.
fn texts_name(chip: &Chip<'_>, body: &mut Vec<Statement>) {
    let source =
        || link_row("the name of the image's table of texts, which the image pipeline writes");
    body.push(Statement::Align(number(4), source()));
    body.push(Statement::Symbol(Symbol::here(
        &chip.rows.link.symbols.texts_name,
        source(),
    )));
    body.push(Statement::Word(number(0), source()));
}

/// The ends of each span of the runtime's code ([`crate::sections::CODE`]), its start's word first.
fn code_spans(chip: &Chip<'_>, body: &mut Vec<Statement>) -> Result<()> {
    let source = || link_row("the ends of each span of the code, for the fatal path");
    body.push(Statement::Align(number(4), source()));
    body.push(Statement::Symbol(Symbol::here(
        &chip.rows.link.symbols.code_spans,
        source(),
    )));
    for span in crate::sections::CODE {
        for end in chip.bounds(SectionImage::Runtime, span)? {
            body.push(Statement::Word(Expr::symbol(end), source()));
        }
    }
    Ok(())
}

/// Each hart's interrupt stack, from the region's start: its bottom, its
/// guard's end and its top.
fn interrupt_stacks(chip: &Chip<'_>, body: &mut Vec<Statement>) {
    let source = |fact: &str| chip.chip(format!("`[interrupts] harts`: {fact}"));
    for hart in 0..chip.vectors.harts {
        let names = Names::of(hart);
        body.push(Statement::Symbol(Symbol::here(
            names.isr_bottom,
            source("each hart's interrupt stack"),
        )));
        body.push(Statement::Symbol(Symbol {
            name: names.isr_guard_end,
            value: Expr::Dot
                .plus(Expr::symbol(&names.isr_guard_bytes))
                .absolute(),
            source: source("its guard starts at its bottom"),
        }));
        body.push(Statement::Dot(
            Expr::Dot.plus(Expr::symbol(&names.isr_bytes)),
            source("its size, the image's link data"),
        ));
        body.push(Statement::Symbol(Symbol::here(
            names.isr_top,
            source("each hart's interrupt stack"),
        )));
    }
}

/// A region of the runtime's as the link rows name it.
const fn link_region(region: RuntimeRegion) -> LinkRegion {
    match region {
        RuntimeRegion::Sram => LinkRegion::Sram,
        RuntimeRegion::Psram => LinkRegion::Psram,
    }
}

/// The task stack of each hart whose region is `region`: its guard below its
/// bottom, aligned to the guard's size and the stack's alignment, then the stack.
fn task_stacks(chip: &Chip<'_>, region: LinkRegion, body: &mut Vec<Statement>) {
    let (alignment, alignment_source) = stack_alignment(chip);
    let source = |fact: &str| chip.chip(format!("`[interrupts] harts`: {fact}"));
    for hart in (0..chip.vectors.harts)
        .filter(|hart| link_region(chip.vectors.stack_region(*hart)) == region)
    {
        let names = Names::of(hart);
        let used = Expr::symbol(&names.task_bytes).gt(number(0));
        body.push(Statement::Dot(
            used.clone().choose(
                Expr::Dot.align(Expr::Max(vec![
                    alignment.clone(),
                    Expr::symbol(&names.task_guard_bytes),
                ])),
                Expr::Dot,
            ),
            alignment_source.clone(),
        ));
        body.push(Statement::Symbol(Symbol::here(
            names.task_guard,
            source("a used hart's task stack guard, aligned to its size (NAPOT)"),
        )));
        body.push(Statement::Dot(
            Expr::Dot.plus(used.choose(Expr::symbol(&names.task_guard_bytes), number(0))),
            source("the guard's size, the image's link data"),
        ));
        body.push(Statement::Symbol(Symbol::here(
            names.task_bottom,
            source("each hart's task stack"),
        )));
        body.push(Statement::Dot(
            Expr::Dot.plus(Expr::symbol(&names.task_bytes)),
            source("its size, the image's link data"),
        ));
        body.push(Statement::Symbol(Symbol::here(
            names.task_top,
            source("each hart's task stack"),
        )));
    }
    body.push(Statement::Align(alignment, alignment_source));
}

fn stack_alignment(chip: &Chip<'_>) -> (Expr, Source) {
    (
        number(chip.layout.alignments.stack_bytes),
        family("`[staged] stack-alignment-bytes`: a stack's top at every call"),
    )
}

/// The payload's end: one whole MMU page at least, and one real byte, so
/// that a flat file holds the trailing alignment.
fn payload_end(chip: &Chip<'_>, region: &str, body: &mut Vec<Statement>) -> Result<()> {
    let last = chip
        .layout
        .mmu_page_bytes
        .checked_sub(1)
        .ok_or("an MMU page has bytes")?;
    body.push(Statement::Dot(
        Expr::Max(vec![Expr::Dot, Expr::origin(region).plus(number(last))]),
        family("`[staged] mmu-page-bytes`: the bootstrap maps the payload's last page whole"),
    ));
    body.push(Statement::Byte(
        number(0),
        link_row("a flat file holds section contents: one real byte keeps the padding"),
    ));
    Ok(())
}

/// The end of what the image has in the flash's window, on a bound that the memory attributes
/// name. The octets up to it are the image's own: behind it the packer lays the image's sum and
/// digest, and then lies whatever the flash held.
fn flash_end(chip: &Chip<'_>, body: &mut Vec<Statement>) -> Result<()> {
    let csrs = chip
        .facts
        .pma
        .ok_or("the end of the flash's window needs the family's `[pma]`")?;
    body.push(Statement::Byte(
        number(0),
        link_row("a flat file holds section contents: one real byte keeps the filling"),
    ));
    body.push(Statement::Align(
        number(csrs.granule),
        family("`[pma] granule`: an attribute's bound keeps no lower bits"),
    ));
    body.push(Statement::Symbol(Symbol::here(
        &chip.rows.link.symbols.flash_end,
        link_row(
            "the end of the image in the flash's window, for the chain of the memory attributes",
        ),
    )));
    Ok(())
}

/// One row as the engine's output section, with what its span derives.
struct Built {
    output: oer_build_link_script::Output,
    /// The span's load symbols, after its last section.
    after: Vec<Symbol>,
}

fn build(chip: &Chip<'_>, image: SectionImage, rows: &[&Row], index: usize) -> Result<Built> {
    let row = rows.get(index).ok_or("a row of the image")?;
    let region = chip.region_name(image, row.region)?;
    let source = link_row(format!("[[link.outputs]] `{}`", row.name));
    let span = row
        .span
        .as_deref()
        .map(|id| chip.span(image, id))
        .transpose()?;
    let members: Vec<usize> = rows
        .iter()
        .enumerate()
        .filter(|(_, other)| span.is_some() && other.span == row.span)
        .map(|(at, _)| at)
        .collect();
    let first = members.first() == Some(&index);
    let last = members.last() == Some(&index);
    let (step, step_source) = chip.step();
    let entry = chip.rows.link.entry(image);
    let contents = match span.map(|span| span.at_boot) {
        Some(AtBoot::Copied) => {
            let load = entry.load.ok_or_else(|| {
                format!(
                    "the {image:?} image copies `{}` from no load region",
                    row.name
                )
            })?;
            let into = chip.region_name(image, load)?;
            if into == region {
                Contents::InPlace
            } else if first {
                Contents::Copied {
                    into: into.into(),
                    step: step.clone(),
                }
            } else {
                Contents::Continues(Range::Copied)
            }
        }
        Some(AtBoot::Zeroed | AtBoot::Refused) if first => Contents::Zeroed,
        Some(AtBoot::Zeroed | AtBoot::Refused) => Contents::Continues(Range::Zeroed),
        Some(AtBoot::AsPlaced) => {
            return Err(format!("the rows place no `{}`", row.name).into());
        }
        Some(AtBoot::Kept) | None => match row.bytes {
            // An image whose loader fills one region alone copies the rest itself.
            Bytes::Loaded
                if entry
                    .load
                    .map(|load| chip.region_name(image, load))
                    .transpose()?
                    .is_some_and(|load| load != region) =>
            {
                return Err(format!(
                    "the {image:?} image's `{}` lies in `{region}`, where nothing loads it, and \
                     no `copied` span fills it",
                    row.name
                )
                .into());
            }
            Bytes::Loaded => Contents::InPlace,
            Bytes::Reserved => Contents::Zeroed,
        },
    };
    let mut align = Vec::new();
    if first && span.is_some_and(looped) {
        align.push(step.clone());
    }
    if row.body == Some(Body::TaskStacks) {
        align.push(stack_alignment(chip).0);
    }
    align.extend(
        row.align
            .iter()
            .map(|alignment| chip.alignment(*alignment).0),
    );
    let place = match row.place {
        OutputPlace::Follows => Place::Follows,
        OutputPlace::Origin => Place::Origin,
        OutputPlace::BootStageWord => Place::At(number(chip.layout.boot_stage_word)),
        OutputPlace::StartWords => Place::At(number(chip.layout.start_words)),
        OutputPlace::SegmentPage => {
            let previous = rows
                .get(..index)
                .and_then(|before| before.iter().rev().find(|other| other.region == row.region))
                .ok_or_else(|| format!("`{}` follows no section of its region", row.name))?;
            // One step past the segment before: a segment that ends on a page
            // is lengthened into the next one by the packer, whose own page
            // the next segment then is not.
            Place::At(
                Expr::end(&previous.name)
                    .plus(number(chip.layout.alignments.image_segment_bytes))
                    .align(number(chip.layout.mmu_page_bytes))
                    .plus(number(chip.layout.image_segment_header_bytes)),
            )
        }
    };
    let bounds = span.and_then(|span| span.bounds.as_ref());
    let mut body = Vec::new();
    if first {
        if let Some(alignment) = row.start_align {
            let (value, source) = chip.alignment(alignment);
            body.push(Statement::Align(value, source));
        }
        if let Some([start, _]) = bounds {
            body.push(Statement::Symbol(Symbol::here(start, source.clone())));
        }
    }
    match row.body {
        Some(Body::StageTwoHeader) => stage_two_header(chip, &mut body)?,
        Some(Body::InterruptStacks) => interrupt_stacks(chip, &mut body),
        Some(Body::TaskStacks) => task_stacks(chip, row.region, &mut body),
        Some(Body::RegionEnd) => body.push(Statement::Dot(
            Expr::region_end(region),
            link_row("the stack takes the rest of its region"),
        )),
        Some(Body::PayloadEnd) => payload_end(chip, region, &mut body)?,
        Some(Body::FlashEnd) => flash_end(chip, &mut body)?,
        Some(Body::TextsName) => texts_name(chip, &mut body),
        Some(Body::CodeSpans) => code_spans(chip, &mut body)?,
        None => {}
    }
    for input in &row.inputs {
        body.push(match input {
            Input::Sections(patterns) => Statement::Inputs(patterns.clone()),
            Input::List(list) => Statement::Include(
                crate::parts::list(list.list).into(),
                link_row("`[package.metadata.open-radio] path`: what the image's link lists"),
            ),
            Input::Mark(mark) => Statement::Symbol(Symbol {
                name: mark.mark.clone(),
                value: if mark.offset == 0 {
                    Expr::Dot.absolute()
                } else {
                    Expr::Dot.plus(number(mark.offset))
                },
                source: source.clone(),
            }),
        });
    }
    if last && let Some([_, end]) = bounds {
        if span.is_some_and(looped) {
            body.push(Statement::Align(step, step_source));
        }
        body.push(Statement::Symbol(Symbol::here(end, source.clone())));
    }
    let mut after = Vec::new();
    if last
        && let Some(span) = span
        && let Some([load_start, load_end]) = &span.load
    {
        let first_name = members
            .first()
            .and_then(|at| rows.get(*at))
            .map(|first| first.name.as_str())
            .ok_or("a span has a first section")?;
        after.push(Symbol {
            name: load_start.clone(),
            value: Expr::load_addr(first_name),
            source: source.clone(),
        });
        after.push(Symbol {
            name: load_end.clone(),
            value: Expr::load_end(&row.name),
            source: source.clone(),
        });
    }
    Ok(Built {
        output: oer_build_link_script::Output {
            name: row.name.clone(),
            region: region.into(),
            place,
            contents,
            align,
            body,
            requirement: requirement(chip.rows, row)?,
            source,
        },
        after,
    })
}

/// The `SECTIONS` of `image`: its rows in order with their spans' load
/// symbols, the metadata it keeps and the inputs it drops.
fn sections(chip: &Chip<'_>, image: SectionImage) -> Result<Sections> {
    let rows: Vec<&Row> = chip.outputs_of(image).collect();
    let mut entries = Vec::new();
    for index in 0..rows.len() {
        let built = build(chip, image, &rows, index)?;
        entries.push(Entry::Output(Box::new(built.output)));
        entries.extend(built.after.into_iter().map(Entry::Symbol));
    }
    for metadata in &chip.rows.link.metadata {
        entries.push(Entry::Info {
            name: metadata.name.clone(),
            begins: metadata.begins,
            source: link_row(&metadata.reason),
        });
    }
    for dropped in chip
        .rows
        .link
        .dropped
        .iter()
        .filter(|dropped| dropped.image == image)
    {
        entries.push(Entry::Discard {
            inputs: dropped.inputs.clone(),
            source: link_row(&dropped.reason),
        });
    }
    Ok(Sections {
        entries,
        insert: None,
    })
}

fn assert(condition: Expr, message: impl Into<String>, source: Source) -> Item {
    Item::Assert(Assert {
        condition,
        message: message.into(),
        source,
    })
}

/// What the rows promise the link, for `image`.
fn derived_asserts(chip: &Chip<'_>, image: SectionImage) -> Result<Vec<Item>> {
    let rows: Vec<&Row> = chip.outputs_of(image).collect();
    let mut items = Vec::new();
    let (step, _) = chip.step();
    let spans = chip.rows.sections.iter().filter(|span| span.image == image);
    for span in spans {
        let members: Vec<&&Row> = rows
            .iter()
            .filter(|row| row.span.as_deref() == Some(span.id.as_str()))
            .collect();
        let (Some(first), Some(last)) = (members.first(), members.last()) else {
            continue;
        };
        let at = |fact: &str| link_row(format!("[[sections]] `{}`: {fact}", span.id));
        match (span.at_boot, &span.bounds, &span.load) {
            (AtBoot::Refused, _, _) => {
                for row in &members {
                    items.push(assert(
                        Expr::size(&row.name).eq(number(0)),
                        format!("{}: nothing is placed in {}", span.id, row.name),
                        at("refused: the boot gives it no meaning"),
                    ));
                }
            }
            (AtBoot::Copied, Some([start, end]), Some([load_start, _])) => {
                items.push(assert(
                    Expr::symbol(load_start)
                        .modulo(step.clone())
                        .eq(number(0))
                        .and(
                            Expr::symbol(end)
                                .minus(Expr::symbol(start))
                                .modulo(step.clone())
                                .eq(number(0)),
                        ),
                    format!("{}: the entry's copy is on its step", span.id),
                    at("copied by the entry's word loop"),
                ));
                if members.len() > 1 {
                    items.push(assert(
                        Expr::load_addr(&last.name)
                            .minus(Expr::addr(&last.name))
                            .eq(Expr::load_addr(&first.name).minus(Expr::addr(&first.name))),
                        format!("{}: its sections load as one copy", span.id),
                        at("copied by one loop"),
                    ));
                }
            }
            (AtBoot::Zeroed, Some([start, end]), _) => items.push(assert(
                Expr::symbol(start).modulo(step.clone()).eq(number(0)).and(
                    Expr::symbol(end)
                        .minus(Expr::symbol(start))
                        .modulo(step.clone())
                        .eq(number(0)),
                ),
                format!("{}: the entry's clear is on its step", span.id),
                at("zeroed by the entry's word loop"),
            )),
            _ => {}
        }
    }
    for (index, row) in rows.iter().enumerate() {
        let fixed = match row.place {
            OutputPlace::BootStageWord => Some((
                chip.layout.boot_stage_word,
                Widths::WORD_BYTES,
                "the boot's stage word",
                "the boot's stage word is one word",
                "the boot's stage word, below `[memory] retained-reserved-tail`",
            )),
            OutputPlace::StartWords => Some((
                chip.layout.start_words,
                oer_build_chip_boot_chain::second_stage::START_BYTES,
                "the count of the starts",
                "the count of the starts is its words",
                "the count of the starts, below the boot's stage word",
            )),
            OutputPlace::Follows | OutputPlace::Origin | OutputPlace::SegmentPage => None,
        };
        if let Some((address, bytes, what, size, source)) = fixed {
            items.push(assert(
                Expr::size(&row.name).le(number(bytes)),
                size,
                chip.stage(source),
            ));
            for before in rows
                .iter()
                .take(index)
                .filter(|other| other.region == row.region)
            {
                items.push(assert(
                    Expr::end(&before.name).le(number(address)),
                    format!("{} reaches {what}", before.name),
                    chip.chip(format!("{what} lies above the records")),
                ));
            }
        }
        if let Some(Least::FlashTuningReference) = row.least {
            let span = row.span.as_deref().ok_or("a least size bounds a span")?;
            let [start, end] = chip.bounds(image, span)?;
            let (page, _) = chip.alignment(Alignment::FlashTuningPage);
            items.push(assert(
                Expr::symbol(start).modulo(page).eq(number(0)).and(
                    Expr::symbol(end)
                        .minus(Expr::symbol(start))
                        .ge(number(chip.layout.flash_tuning_reference_bytes)),
                ),
                "the flash tuning reference spans its aligned bytes",
                Source::new(
                    "`[staged] flash-tuning-reference-bytes`",
                    oer_build_chip_facts::boot_decisions(&chip.facts.id),
                ),
            ));
        }
        if row.body == Some(Body::StageTwoHeader) {
            items.push(assert(
                Expr::size(&row.name).eq(number(chip.layout.stage_two.header_bytes)),
                "the stage-two header has its size",
                Source::new("`[staged.stage-two] words`, a word each", BOOT),
            ));
        }
        if row.body == Some(Body::RegionEnd)
            && let Some(span) = &row.span
        {
            let [bottom, top] = chip.bounds(image, span)?;
            let (alignment, source) = stack_alignment(chip);
            items.push(assert(
                Expr::symbol(top)
                    .gt(Expr::symbol(bottom))
                    .and(Expr::symbol(top).modulo(alignment).eq(number(0))),
                format!("the {span} has room and its top is on the stack's alignment"),
                source,
            ));
        }
    }
    for row in &rows {
        if let Some(need) = chip.rows.link.requirement(&row.requires)
            && need.off_origin
        {
            let region = chip.region_name(image, row.region)?;
            items.push(assert(
                Expr::size(&row.name)
                    .eq(number(0))
                    .or(Expr::addr(&row.name).gt(Expr::origin(region))),
                format!("{} begins at its region's origin", row.name),
                link_row(format!(
                    "[[link.requirements]] `{}`: `off-origin`",
                    need.name
                )),
            ));
        }
    }
    for (span, [start, end]) in crate::sections::one_spans(chip.rows, image) {
        for row in rows.iter().filter(|row| row.requires != span.requirement) {
            items.push(assert(
                Expr::size(&row.name)
                    .eq(number(0))
                    .or(Expr::symbol(&end).le(Expr::addr(&row.name)))
                    .or(Expr::addr(&row.name)
                        .plus(Expr::size(&row.name))
                        .le(Expr::symbol(&start))),
                format!(
                    "{} lies inside the {} memory, which is one span",
                    row.name, span.name
                ),
                link_row(format!(
                    "[[link.requirements]] `{}`: `one-span`",
                    span.requirement
                )),
            ));
        }
    }
    Ok(items)
}

/// The runtime's own assertions: the entry lies in its text, and the
/// stacks' geometry.
fn runtime_asserts(chip: &Chip<'_>) -> Result<Vec<Item>> {
    let mut items = Vec::new();
    let entry = &chip.rows.link.runtime.entry;
    let [start, end] = chip.entry_text()?;
    items.push(assert(
        Expr::symbol(entry)
            .ge(Expr::symbol(start))
            .and(Expr::symbol(entry).lt(Expr::symbol(end))),
        "the runtime's entry lies in its text",
        link_row("`[placement] entry`"),
    ));
    let vectors = chip.vectors;
    let (alignment, _) = stack_alignment(chip);
    let source = |fact: &str| chip.chip(format!("`[interrupts] harts`: {fact}"));
    for hart in 0..vectors.harts {
        let names = Names::of(hart);
        let sram = chip.region_name(SectionImage::Runtime, LinkRegion::Sram)?;
        let stacks = chip.region_name(
            SectionImage::Runtime,
            link_region(vectors.stack_region(hart)),
        )?;
        for (stack, kind, region) in [(Stack::Isr, "irq", sram), (Stack::Main, "task", stacks)] {
            let bottom = Expr::symbol(symbol(hart, StackSymbol::Bottom(stack)));
            let top = Expr::symbol(symbol(hart, StackSymbol::Top(stack)));
            let bytes = Expr::symbol(size_variable(hart, stack));
            items.push(assert(
                top.clone().minus(bottom.clone()).eq(bytes.clone()),
                format!("hart {hart} exact {kind} stack allocation"),
                source("a stack is its size"),
            ));
            items.push(assert(
                bottom
                    .ge(Expr::origin(region))
                    .and(top.le(Expr::region_end(region))),
                format!("hart {hart} {kind} stack outside memory"),
                source("a stack lies in its region"),
            ));
            items.push(assert(
                bytes.modulo(alignment.clone()).eq(number(0)),
                format!("hart {hart} {kind} stack alignment"),
                stack_alignment(chip).1,
            ));
        }
        let isr_bytes = Expr::symbol(&names.isr_bytes);
        let isr_guard = Expr::symbol(&names.isr_guard_bytes);
        items.push(assert(
            isr_bytes
                .clone()
                .eq(number(0))
                .or(isr_guard.clone().eq(number(0)))
                .choose(
                    number(1),
                    isr_bytes.clone().gt(isr_guard.clone()).and(
                        Expr::symbol(&names.isr_bottom)
                            .modulo(isr_guard.clone())
                            .eq(number(0)),
                    ),
                ),
            format!("hart {hart} IRQ stack bottom must be guard aligned with usable storage"),
            source("the interrupt stack's guard lies at its bottom, aligned to its size"),
        ));
        let task_bytes = Expr::symbol(&names.task_bytes);
        let task_guard = Expr::symbol(&names.task_guard_bytes);
        for (stack, kind, bytes, guard) in [
            (Stack::Isr, "interrupt", &isr_bytes, &isr_guard),
            (Stack::Main, "task", &task_bytes, &task_guard),
        ] {
            items.push(assert(
                Expr::defined(symbol(hart, StackSymbol::GuardWatched(stack)))
                    .gt(Expr::defined(ANALYSIS_LINK))
                    .choose(
                    bytes.clone().gt(number(0)).and(guard.clone().ge(number(4))).and(
                        guard
                            .clone()
                            .op(oer_build_link_script::Op::BitAnd, guard.clone().minus(number(1)))
                            .eq(number(0)),
                    ),
                    number(1),
                ),
                format!("hart {hart}'s watched {kind} stack guard must be placed, a power of two of octets"),
                source("the guard's trigger watches a naturally aligned power of two (NAPOT)"),
            ));
        }
        items.push(assert(
            task_bytes
                .clone()
                .eq(number(0))
                .or(task_guard.clone().eq(number(0)))
                .choose(
                    number(1),
                    Expr::symbol(&names.task_guard)
                        .modulo(task_guard)
                        .eq(number(0))
                        .and(Expr::symbol(&names.task_guard).ge(Expr::origin(stacks))),
                ),
            format!("hart {hart} task stack guard must be aligned to its size in its region"),
            source("the task stack's guard lies below its bottom, aligned to its size"),
        ));
        items.push(assert(
            Expr::symbol(&names.isr_top).lt(Expr::symbol(&names.task_bottom)),
            format!("hart {hart}'s interrupt stack must lie below its task stack"),
            source("the trap entry tells the stacks apart by an unsigned compare"),
        ));
        if hart != vectors.boot_hart {
            let root = format!("{}{hart}", chip.rows.link.symbols.secondary_fault);
            items.push(assert(
                Expr::defined(root).gt(Expr::defined(ANALYSIS_LINK)).choose(
                    task_bytes
                        .clone()
                        .gt(number(0))
                        .and(isr_bytes.clone().gt(number(0))),
                    number(1),
                ),
                format!("hart {hart} is started by this image, so it needs both stacks"),
                source("the entry and the root of a hart that is started run on them"),
            ));
            items.push(assert(
                task_bytes.eq(number(0)).eq(isr_bytes.eq(number(0))),
                format!("hart {hart} task and IRQ use must agree"),
                source("a secondary hart uses both stacks or neither"),
            ));
        }
    }
    let [_, isr_end] = chip.bounds(SectionImage::Runtime, "isr")?;
    let isr = chip
        .rows
        .link
        .outputs_in(chip.span(SectionImage::Runtime, "isr")?)
        .next()
        .map_or("the `isr` span", |row| row.name.as_str());
    if vectors.secondaries().next().is_some() {
        let bit = chip
            .facts
            .rom
            .as_ref()
            .and_then(|rom| rom.secondary)
            .ok_or("a secondary hart's entry needs `[rom.secondary]`")?
            .direct_jump_bit;
        // The ROM's `main` path runs for a boot word below the bit: the
        // entry's address is the word.
        let direct = 1_u32
            .checked_shl(bit)
            .ok_or("`[rom.secondary] direct-jump-bit` is a bit of a word")?;
        for hart in vectors.secondaries() {
            items.push(assert(
                Expr::symbol(isr_end).lt(number(direct)),
                format!(
                    "hart {hart}'s entry in {isr} takes the ROM main path: boot word bit {bit} clear"
                ),
                chip.rom_source(format!(
                    "`[rom.secondary] direct-jump-bit`: the ROM takes a secondary hart's `main` \
                     path for a boot word with bit {bit} clear"
                ))?,
            ));
        }
    }
    let boot = Names::of(vectors.boot_hart);
    items.push(assert(
        Expr::symbol(&boot.task_bytes)
            .gt(number(0))
            .and(Expr::symbol(&boot.isr_bytes).gt(number(0))),
        "boot hart needs both stacks",
        source("the boot hart runs the image"),
    ));
    Ok(items)
}

/// Each entry that a hart takes an exception by lies on the boundary its `mtvec` keeps: off it
/// the hart enters below, in whatever lies there. A secondary hart's is in the images alone
/// that start one.
fn exception_entry_asserts(chip: &Chip<'_>, stage: Stage) -> Result<Vec<Item>> {
    let alignment = chip.vectors.mtvec_alignment;
    Ok(roots(chip.facts, stage)?
        .into_iter()
        .filter(|root| {
            matches!(
                root.kind,
                RootKind::ExceptionEntry | RootKind::SecondaryFault { .. }
            )
        })
        .map(|root| {
            let lies = Expr::symbol(&root.symbol)
                .modulo(number(alignment))
                .eq(number(0));
            assert(
                match root.presence {
                    Presence::Required => lies,
                    Presence::Linked => Expr::defined(&root.symbol).choose(lies, number(1)),
                },
                format!(
                    "the exception entry {} lies off mtvec's alignment",
                    root.symbol
                ),
                family("`[interrupts] mtvec-alignment-bytes`"),
            )
        })
        .collect())
}

/// The harts this image uses: those with a task stack. The stage-two
/// header carries the mask to the bootstrap, which opens their buses.
fn used_harts(chip: &Chip<'_>) -> Result<Item> {
    let mut value = number(0);
    for hart in 0..chip.vectors.harts {
        let bit = 1_u32.checked_shl(hart).ok_or("a hart's bit fits a word")?;
        value = value.plus(
            Expr::symbol(size_variable(hart, Stack::Main))
                .gt(number(0))
                .choose(number(bit), number(0)),
        );
    }
    Ok(Item::Symbol(Symbol {
        name: chip.rows.link.symbols.used_harts.clone(),
        value,
        source: chip.chip("`[interrupts] harts`: a bit a hart with a task stack"),
    }))
}

/// The bootstrap's own assertions: what the second-stage loader loads ends
/// below where it runs.
fn bootstrap_asserts(chip: &Chip<'_>) -> Result<Vec<Item>> {
    let mut items = Vec::new();
    let image = SectionImage::Bootstrap;
    for row in chip.outputs_of(image) {
        if row.region == LinkRegion::Sram
            && row.bytes == Bytes::Loaded
            && row
                .span
                .as_deref()
                .map(|id| chip.span(image, id))
                .transpose()?
                .is_none_or(|span| !matches!(span.at_boot, AtBoot::Zeroed | AtBoot::Refused))
        {
            items.push(assert(
                Expr::end(&row.name).le(number(chip.layout.second_stage_loader_start)),
                format!("{} reaches the second-stage loader", row.name),
                chip.stage("`[memory] loader-start`: the loader runs there while it loads"),
            ));
        }
    }
    Ok(items)
}

/// The entry script of `image`.
fn entry(chip: &Chip<'_>, image: SectionImage) -> Result<Script> {
    let script = chip.rows.link.entry(image);
    let directive = |fact: &str| {
        link_row(format!(
            "[link.{}] {fact}",
            match image {
                SectionImage::Runtime => "runtime",
                SectionImage::Bootstrap => "bootstrap",
            }
        ))
    };
    let mut items = vec![
        Item::Directive(Directive::Arch(script.arch.clone()), directive("arch")),
        Item::Directive(Directive::Entry(script.entry.clone()), directive("entry")),
    ];
    items.extend(
        script
            .externs
            .iter()
            .map(|name| Item::Directive(Directive::Extern(name.clone()), directive("externs"))),
    );
    items.extend(
        script
            .includes
            .iter()
            .map(|name| Item::Directive(Directive::Include(name.clone()), directive("includes"))),
    );
    let layout = chip.layout;
    let sram = match image {
        SectionImage::Runtime => chip.region(
            &chip.rows.link.regions.sram,
            layout.sram,
            RegionName::Sram,
            chip.chip("`[memory] internal-sram`: the image owns all of it"),
        )?,
        SectionImage::Bootstrap => chip.region(
            &chip.rows.link.regions.sram,
            layout.bootstrap_sram,
            RegionName::Sram,
            chip.stage("`[memory] application-sram-end`: the bootstrap's SRAM ends there"),
        )?,
    };
    let mut regions = vec![
        sram,
        chip.region(
            &chip.rows.link.regions.retained,
            layout.retained,
            RegionName::Retained,
            chip.chip("`[memory] retained`: no reset entry initializes it"),
        )?,
    ];
    if image == SectionImage::Bootstrap {
        regions.push(chip.region(
            &chip.rows.link.regions.flash_xip,
            layout.bootstrap_flash_text,
            RegionName::FlashXip,
            family("`[memory] flash-xip` after `[staged] image-segment-header-bytes`"),
        )?);
        if let Some(stood) = chip.facts.rom.as_ref().and_then(|rom| rom.stood) {
            // Internal SRAM like the rest, but no image's: it is kept over the ROM's end.
            regions.push(chip.region(
                &chip.rows.link.regions.rom_stood,
                stood,
                RegionName::Retained,
                chip.rom_source("`[rom] stood`: each hart's last program counter")?,
            )?);
        }
    }
    items.push(Item::Memory(regions));
    items.push(Item::Sections(sections(chip, image)?));
    match image {
        SectionImage::Runtime => {
            items.push(used_harts(chip)?);
            items.extend(derived_asserts(chip, image)?);
            items.extend(runtime_asserts(chip)?);
            items.extend(exception_entry_asserts(chip, Stage::Runtime)?);
        }
        SectionImage::Bootstrap => {
            items.extend(derived_asserts(chip, image)?);
            items.extend(bootstrap_asserts(chip)?);
            items.extend(exception_entry_asserts(chip, Stage::Bootstrap)?);
        }
    }
    Ok(Script {
        header: chip.header(image),
        kind: Kind::Entry,
        items,
    })
}

/// The file of the chip's ROM revision.
fn rom_file(facts: &Facts, rom: &oer_build_chip_facts::Rom) -> String {
    format!(
        "{}/rom-{}.toml",
        oer_build_chip_facts::platform_dir(&facts.id),
        rom.revision
    )
}

/// The module's part: its PSRAM, whole for the bootstrap and after the
/// bootstrap's probe page for stage two.
fn module(chip: &Chip<'_>) -> Result<Script> {
    let layout = chip.layout;
    let items = vec![Item::Memory(vec![
        chip.region(
            &chip.rows.link.regions.psram,
            layout.psram,
            RegionName::Psram,
            chip.module_source("`[module] psram` at `[memory] psram-window`'s origin"),
        )?,
        chip.region(
            &chip.rows.link.regions.runtime_psram,
            layout.runtime_psram,
            RegionName::Psram,
            chip.module_source("`[module] psram` after `[staged] bootstrap-psram-bytes`"),
        )?,
    ])];
    Ok(Script {
        header: format!(
            "@generated where the link is made, from the facts of `{}` and its\n\
             module ({}); do not edit.\n\
             The module's memory, which both entries include.",
            chip.facts.id, chip.module_file
        ),
        kind: Kind::Part,
        items,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_build_chip_facts::tracked;

    const MODULE: &str = "soc/espressif/esp32s31/facts/modules/esp32-s31-wroom.toml";

    /// The tracked S31's inputs, for a test to edit.
    struct Inputs {
        facts: Facts,
        layout: StagedLayout,
        rows: Layout,
        vectors: Vectors,
    }

    fn inputs() -> Inputs {
        let (facts, _) = tracked::facts("esp32s31").unwrap();
        let (layout, _) = StagedLayout::tracked("esp32s31").unwrap();
        let vectors = Vectors::of(&facts).unwrap();
        let rows = oer_build_chip_facts::sections::family()
            .unwrap()
            .placed(&facts.memory.as_ref().unwrap().sections);
        Inputs {
            facts,
            layout,
            rows,
            vectors,
        }
    }

    fn scripts_of(inputs: &Inputs) -> Result<Scripts> {
        scripts(&Chip {
            facts: &inputs.facts,
            layout: &inputs.layout,
            rows: &inputs.rows,
            vectors: &inputs.vectors,
            module_file: MODULE,
        })
    }

    fn lines(text: &str) -> Vec<&str> {
        text.lines().collect()
    }

    fn row<'a>(rows: &'a mut Layout, image: SectionImage, name: &str) -> &'a mut Row {
        rows.link
            .outputs
            .iter_mut()
            .find(|row| row.image == image && row.name == name)
            .unwrap()
    }

    #[test]
    fn the_boot_word_bound_is_the_rom_s_bit() {
        let mut inputs = inputs();
        inputs.facts.rom.as_mut().unwrap().secondary = Some(oer_build_chip_facts::RomSecondary {
            direct_jump_bit: 30,
        });
        let runtime = scripts_of(&inputs).unwrap().runtime;
        assert!(
            runtime.contains("(__runtime_isr_text_end < 0x40000000)"),
            "{runtime}"
        );
        assert!(runtime.contains("boot word bit 30 clear"));
        // A chip with a secondary hart and a ROM that says nothing of how
        // it starts one is refused.
        inputs.facts.rom.as_mut().unwrap().secondary = None;
        let error = scripts_of(&inputs).unwrap_err().to_string();
        assert!(error.contains("[rom.secondary]"), "{error}");
    }

    #[test]
    fn the_header_s_words_follow_the_facts_order() {
        let mut inputs = inputs();
        let stage_two = &mut inputs.facts.staged.as_mut().unwrap().stage_two;
        stage_two.words.swap(2, 3);
        let runtime = scripts_of(&inputs).unwrap().runtime;
        let entry = runtime.find("LONG(_runtime_start);").unwrap();
        let start = runtime.find("LONG(__runtime_image_start);").unwrap();
        assert!(entry < start, "{runtime}");
    }

    /// Two words a span, start first, in the SRAM's initialized data: the fatal path reads them where the
    /// compiler does not know them.
    #[test]
    fn the_ends_of_the_code_s_spans_are_words_of_the_sram() {
        let runtime = scripts_of(&inputs()).unwrap().runtime;
        let (_, data) = runtime.split_once("\n  .critical.data :").unwrap();
        let (output, _) = data.split_once("} >").unwrap();
        let words: Vec<&str> = output
            .lines()
            .skip_while(|line| line.trim() != "__runtime_code_spans = ABSOLUTE(.);")
            .filter_map(|line| line.trim().strip_prefix("LONG("))
            .collect();
        assert_eq!(
            words,
            [
                "__runtime_text_start);",
                "__runtime_text_end);",
                "__runtime_isr_text_start);",
                "__runtime_isr_text_end);",
            ]
        );
    }

    #[test]
    fn the_names_the_hand_written_code_reads_are_the_rows() {
        let mut inputs = inputs();
        inputs.rows.link.symbols.payload_crc32 = "crc_word".into();
        inputs.rows.link.symbols.used_harts = "used_word".into();
        inputs.rows.link.regions.runtime_psram = "STAGE_TWO".into();
        let scripts = scripts_of(&inputs).unwrap();
        for wanted in ["crc_word = ABSOLUTE(.);", "LONG(used_word);"] {
            assert!(scripts.runtime.contains(wanted), "{wanted}");
        }
        assert!(scripts.module.contains("  STAGE_TWO (RWX) :"));
        assert!(scripts.runtime.contains("> STAGE_TWO"));
    }

    #[test]
    fn each_image_names_only_its_own_regions() {
        let inputs = inputs();
        let scripts = scripts_of(&inputs).unwrap();
        let names = &inputs.rows.link.regions;
        // The module defines every region of both images; an image's
        // script names only the regions its image owns.
        let named = |script: &str| -> Vec<String> {
            let mut named: Vec<String> = [
                &names.sram,
                &names.retained,
                &names.psram,
                &names.runtime_psram,
                &names.flash_xip,
                &names.rom_stood,
            ]
            .into_iter()
            .filter(|region| {
                [
                    format!("> {region}\n"),
                    format!("ORIGIN({region})"),
                    format!("LENGTH({region})"),
                ]
                .iter()
                .any(|use_| script.contains(use_.as_str()))
            })
            .cloned()
            .collect();
            named.sort();
            named
        };
        let sorted = |regions: &[&String]| -> Vec<String> {
            let mut regions: Vec<String> = regions.iter().map(|region| (*region).clone()).collect();
            regions.sort();
            regions
        };
        assert_eq!(
            named(&scripts.runtime),
            sorted(&[&names.sram, &names.retained, &names.runtime_psram])
        );
        assert_eq!(
            named(&scripts.bootstrap),
            sorted(&[
                &names.sram,
                &names.retained,
                &names.psram,
                &names.flash_xip,
                &names.rom_stood
            ])
        );
    }

    #[test]
    fn a_chip_whose_rom_keeps_no_counter_has_neither_the_region_nor_the_output() {
        let mut inputs = inputs();
        let with = scripts_of(&inputs).unwrap().bootstrap;
        assert!(with.contains("ROM_STOOD (RWX) :") && with.contains(".rom.stood"));
        inputs.facts.rom.as_mut().unwrap().stood = None;
        let without = scripts_of(&inputs).unwrap().bootstrap;
        assert!(!without.contains("ROM_STOOD") && !without.contains(".rom.stood"));
    }

    #[test]
    fn the_module_declares_its_memory_and_no_symbol() {
        let module = scripts_of(&inputs()).unwrap().module;
        assert!(module.contains("MEMORY"), "{module}");
        assert!(
            !lines(&module).iter().any(|line| line.ends_with(';')),
            "{module}"
        );
    }

    #[test]
    fn a_region_moves_by_its_fact_alone() {
        let before = scripts_of(&inputs()).unwrap();
        let mut moved = inputs();
        moved.layout.sram = Bounds::new(
            moved.layout.sram.origin() + 0x1000,
            moved.layout.sram.length(),
        )
        .unwrap();
        let after = scripts_of(&moved).unwrap();
        let (before, after) = (lines(&before.runtime), lines(&after.runtime));
        assert_eq!(before.len(), after.len());
        let changed: Vec<_> = before
            .iter()
            .zip(&after)
            .filter(|(old, new)| old != new)
            .map(|(_, new)| *new)
            .collect();
        assert_eq!(
            changed,
            ["  SRAM (RWX) : ORIGIN = 0x2f001000, LENGTH = 0x80000"]
        );
    }

    #[test]
    fn a_row_in_a_region_that_does_not_meet_its_consumer_is_refused() {
        let mut inputs = inputs();
        row(&mut inputs.rows, SectionImage::Runtime, ".dma.bss").region = LinkRegion::Psram;
        let error = scripts_of(&inputs).unwrap_err().to_string();
        assert!(error.contains(".dma.bss"), "{error}");
        // Strict code needs memory the cache does not hold.
        let mut inputs = self::inputs();
        row(&mut inputs.rows, SectionImage::Bootstrap, ".text").region = LinkRegion::FlashXip;
        assert!(scripts_of(&inputs).is_err());
    }

    #[test]
    fn a_span_is_bounded_where_its_sections_start_and_end() {
        let runtime = scripts_of(&inputs()).unwrap().runtime;
        let isr = runtime.find(".isr.text ALIGN").unwrap();
        let start = runtime
            .find("__runtime_isr_text_start = ABSOLUTE(.);")
            .unwrap();
        let end_section = runtime.find(".isr.end :").unwrap();
        let end = runtime
            .find("__runtime_isr_text_end = ABSOLUTE(.);")
            .unwrap();
        assert!(isr < start && start < end_section && end_section < end);
        // A multi-section copy loads from its first section to its last.
        assert!(runtime.contains("__runtime_isr_text_load_start = LOADADDR(.isr.text);"));
        assert!(
            runtime
                .contains("__runtime_isr_text_load_end = (LOADADDR(.isr.end) + SIZEOF(.isr.end));")
        );
        assert!(runtime.contains("\"isr: its sections load as one copy\""));
    }

    #[test]
    fn a_copy_into_its_own_region_lies_in_place() {
        let runtime = scripts_of(&inputs()).unwrap().runtime;
        let data = runtime
            .lines()
            .find(|line| line.trim_start().starts_with(".data "))
            .unwrap();
        assert!(!data.contains("AT("), "{data}");
        assert!(runtime.contains("__runtime_data_load_start = LOADADDR(.data);"));
        // The interrupt code is copied from the image in PSRAM.
        let isr = runtime
            .lines()
            .find(|line| line.trim_start().starts_with(".isr.text "))
            .unwrap();
        assert!(isr.contains("AT(ALIGN((ADDR(.runtime.header)"), "{isr}");
    }

    #[test]
    fn a_loaded_section_that_nothing_fills_is_refused() {
        // A row moved behind the rows' back: its span is still read where it is loaded.
        for name in [".text", ".rodata", ".data"] {
            let mut inputs = inputs();
            row(&mut inputs.rows, SectionImage::Runtime, name).region = LinkRegion::Sram;
            let error = scripts_of(&inputs).unwrap_err().to_string();
            assert!(error.contains(&format!("`{name}` lies in")), "{error}");
        }
        // The entry clears `.bss`, wherever it lies.
        let mut inputs = inputs();
        row(&mut inputs.rows, SectionImage::Runtime, ".bss").region = LinkRegion::Sram;
        scripts_of(&inputs).unwrap();
    }

    /// The scripts and the entry's loops of an image that puts `moved` into the SRAM.
    fn moved(moved: &[StandardSection]) -> (String, String) {
        let mut inputs = inputs();
        inputs.rows = placed(&inputs.facts, |section| {
            Ok(moved.contains(&section).then_some(RuntimeRegion::Sram))
        })
        .unwrap();
        (
            scripts_of(&inputs).unwrap().runtime,
            crate::sections::runtime_entry(&inputs.rows),
        )
    }

    /// The line that opens the output `name`.
    fn opens<'a>(script: &'a str, name: &str) -> Option<&'a str> {
        script
            .lines()
            .find(|line| line.trim_start().starts_with(&format!("{name} ")))
    }

    #[test]
    fn a_section_that_the_image_moves_is_loaded_with_the_payload_and_copied_by_the_entry() {
        for (section, name) in [
            (StandardSection::Text, "text"),
            (StandardSection::Rodata, "rodata"),
            (StandardSection::Data, "data"),
        ] {
            let copy = format!("la a0, __runtime_{name}_load_start");
            let (script, entry) = moved(&[]);
            assert!(!opens(&script, &format!(".{name}")).unwrap().contains("AT("));
            assert!(!entry.contains(&copy), "{entry}");
            let (script, entry) = moved(&[section]);
            assert!(opens(&script, &format!(".{name}")).unwrap().contains("AT("));
            assert_eq!(entry.matches(&copy).count(), 1, "{entry}");
        }
    }

    /// What copies the ordinary code runs beside it, in the payload, and the bootstrap jumps there.
    #[test]
    fn the_entry_lies_beside_the_code_that_it_copies() {
        let (script, _) = moved(&StandardSection::ALL);
        let entry = opens(&script, ".entry.text").unwrap();
        assert!(!entry.contains("AT("), "{entry}");
        let at = |text: &str| script.find(text).unwrap();
        assert!(at("*(.text._start") < at("*(.text .text.*)"));
        // The header's words end where the next output begins.
        let header = |script: &str| script.split_once("\n  .isr.stack ").unwrap().0.to_owned();
        assert!(header(&script).contains("LONG(__runtime_entry_text_start);"));
        assert!(!header(&script).contains("LONG(__runtime_text_start);"));
        let (script, _) = moved(&[StandardSection::Rodata]);
        assert_eq!(opens(&script, ".entry.text"), None);
        assert!(header(&script).contains("LONG(__runtime_text_start);"));
    }

    /// The bootstrap clears what the header names as the BSS: where it lies elsewhere than the
    /// payload, over the bootstrap itself among other places, the header names none.
    #[test]
    fn the_header_names_no_bss_that_does_not_lie_with_the_payload() {
        let words = |region| {
            let mut inputs = inputs();
            row(&mut inputs.rows, SectionImage::Runtime, ".bss").region = region;
            let runtime = scripts_of(&inputs).unwrap().runtime;
            let named = |symbol: &str| {
                runtime
                    .lines()
                    .filter(|line| line.trim() == format!("LONG({symbol});"))
                    .count()
            };
            [
                named("__runtime_payload_end"),
                named("__runtime_bss_start"),
                named("__runtime_bss_end"),
            ]
        };
        assert_eq!(words(LinkRegion::Psram), [1, 1, 1]);
        assert_eq!(words(LinkRegion::Sram), [3, 0, 0]);
    }

    #[test]
    fn the_task_stacks_follow_the_region_the_facts_name() {
        let mut inputs = inputs();
        inputs.vectors.stacks = RuntimeRegion::Sram;
        let runtime = scripts_of(&inputs).unwrap().runtime;
        assert!(runtime.contains(
            ".sram.stack ALIGN((ADDR(.dma.bss) + SIZEOF(.dma.bss)), MAX(0x10, ALIGNOF(.sram.stack))) (NOLOAD) :"
        ));
        assert!(
            runtime
                .contains(".bss ALIGN((ADDR(.runtime.payload_end) + SIZEOF(.runtime.payload_end))")
        );
    }

    #[test]
    fn a_hart_s_task_stack_lies_in_the_region_named_for_it_alone() {
        let mut inputs = inputs();
        inputs.vectors.stack_regions.insert(0, RuntimeRegion::Sram);
        let runtime = scripts_of(&inputs).unwrap().runtime;
        let section = |name: &str| {
            let begins = format!("{name} ALIGN(");
            runtime
                .lines()
                .skip_while(|line| !line.trim_start().starts_with(&begins))
                .take_while(|line| !line.trim_start().starts_with("} >"))
                .collect::<String>()
        };
        let bottom = |hart: u32| symbol(hart, StackSymbol::Bottom(Stack::Main));
        let [internal, external] = [section(".sram.stack"), section(".stack")];
        assert!(internal.contains(&bottom(0)) && !internal.contains(&bottom(1)));
        assert!(external.contains(&bottom(1)) && !external.contains(&bottom(0)));
    }

    /// The runtime's lines that hold a section off its region's origin.
    fn off_origin(rows: &Layout) -> Vec<String> {
        let mut inputs = inputs();
        inputs.rows = rows.clone();
        let runtime = scripts_of(&inputs).unwrap().runtime;
        lines(&runtime)
            .into_iter()
            .filter(|line| line.contains("begins at its region's origin"))
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn a_section_whose_consumer_reads_the_origin_as_none_begins_past_it() {
        let mut rows = inputs().rows;
        assert_eq!(
            off_origin(&rows),
            [".dma.bss"].map(|section| format!(
                "ASSERT(((SIZEOF({section}) == 0) || (ADDR({section}) > ORIGIN(SRAM))), \
                 \"{section} begins at its region's origin\");"
            ))
        );
        for need in &mut rows.link.requirements {
            need.off_origin = false;
        }
        assert_eq!(off_origin(&rows), Vec::<String>::new());
    }

    /// Every other output with something in it lies before the DMA memory or behind it: the MAC is
    /// held to one pair of limits, and what lay between would be within its reach.
    #[test]
    fn nothing_but_dma_memory_lies_inside_it() {
        let runtime = scripts_of(&inputs()).unwrap().runtime;
        let refused =
            |output: &str| format!("\"{output} lies inside the dma memory, which is one span\"");
        for output in [".critical.bss", ".isr.stack", ".text", ".stack"] {
            assert!(runtime.contains(&refused(output)), "{output}");
        }
        assert!(!runtime.contains(&refused(".dma.bss")));
        assert!(runtime.contains(
            "ASSERT((((SIZEOF(.critical.bss) == 0) || (__runtime_dma_bss_end <= ADDR(.critical.bss))) \
             || ((ADDR(.critical.bss) + SIZEOF(.critical.bss)) <= __runtime_dma_bss_start)), "
        ));
    }

    /// Every image's link refuses an entry that a hart would not enter at.
    #[test]
    fn each_exception_entry_is_asserted_on_the_boundary_of_the_facts() {
        let mut inputs = inputs();
        inputs.vectors.mtvec_alignment = 128;
        let scripts = scripts_of(&inputs).unwrap();
        let asserted = |script: &str| {
            lines(script)
                .into_iter()
                .filter(|line| line.contains("lies off mtvec's alignment"))
                .map(|line| line.split(", \"").next().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            asserted(&scripts.bootstrap),
            ["ASSERT(((_bootstrap_trap % 0x80) == 0)"]
        );
        assert_eq!(
            asserted(&scripts.runtime),
            [
                "ASSERT(((_start_trap % 0x80) == 0)",
                "ASSERT((DEFINED(_runtime_secondary_fault_h1) ? \
                 ((_runtime_secondary_fault_h1 % 0x80) == 0) : 1)",
            ]
        );
    }

    #[test]
    fn a_refused_span_is_asserted_empty_and_takes_no_bytes() {
        let scripts = scripts_of(&inputs()).unwrap();
        assert!(
            scripts
                .bootstrap
                .contains(".unsupported ALIGN(ORIGIN(PSRAM), ALIGNOF(.unsupported)) (NOLOAD) :")
        );
        assert!(
            scripts
                .bootstrap
                .contains("ASSERT((SIZEOF(.unsupported) == 0)")
        );
        assert!(
            scripts
                .runtime
                .contains("ASSERT((SIZEOF(.retained.unsupported) == 0)")
        );
    }

    #[test]
    fn the_module_part_holds_the_module_s_psram() {
        let module = scripts_of(&inputs()).unwrap().module;
        assert!(module.contains("  PSRAM (RWX) : ORIGIN = 0x50000000, LENGTH = 0x1000000"));
        assert!(module.contains("  RUNTIME_PSRAM (RWX) : ORIGIN = 0x50010000, LENGTH = 0xff0000"));
    }

    #[test]
    fn an_insert_whose_anchor_lies_in_place_is_refused() {
        let mut inputs = inputs();
        // `.isr.text` loads where it runs: nothing copies it, so nothing
        // can be inserted inside a copy after it.
        let code = row(&mut inputs.rows, SectionImage::Runtime, ".text")
            .requires
            .clone();
        for name in [".isr.text", ".uncached.text", ".path.text", ".isr.end"] {
            let anchor = row(&mut inputs.rows, SectionImage::Runtime, name);
            anchor.region = LinkRegion::Psram;
            anchor.requires.clone_from(&code);
        }
        let error = scripts_of(&inputs).unwrap_err().to_string();
        assert!(error.contains(".strict.text"), "{error}");
    }
}
