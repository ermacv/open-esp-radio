//! The layout's sections: the one place their names are written.
//!
//! The family layer's `[[sections]]` names, for each image, the spans its
//! linker script places, the symbols of their bounds and of their load
//! images and what the boot does with each (copies it from its load image,
//! zeroes it, refuses every input of it, or keeps it). Its `[link]` holds
//! each image's output sections in its script's order (their region, their
//! consumer's requirement of memory, their owners' alignments, their input
//! sections), the requirements, the inputs a link drops and each entry's
//! directives. Everything else that names them is made from these tables:
//! both images' linker scripts, the runtime's declarations of the bounds
//! and its entry's copies and clears, the bootstrap's clear and stack, the
//! layout crate's zeroed table, the facts' `[staged] zeroed-inputs` and the
//! bounds of the placement rules (`span`).

use alloc::{
    collections::BTreeSet,
    format,
    string::{String, ToString},
    vec::Vec,
};

use serde::{Deserialize, Serialize};
use toml::{Table, Value};

use crate::{Error, Result};

/// The image whose linker script places a span.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum SectionImage {
    /// The flash-resident first stage.
    Bootstrap,
    /// The stage-two image in PSRAM.
    Runtime,
}

/// What the image's boot does with a span.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum AtBoot {
    /// The entry copies it from its load image, word by word.
    Copied,
    /// The entry zeroes it, word by word.
    Zeroed,
    /// The script refuses every input of it and asserts it empty: no entry
    /// initializes it.
    Refused,
    /// The entry does not touch it.
    Kept,
    /// Of a standard section: copied where it runs in another region than the one its image is
    /// loaded in, kept where it is loaded. [`Layout::placed`] puts the one or the other
    /// in its place.
    AsPlaced,
}

/// One span of output sections of one image: its output sections are the
/// [`Output`]s that name it, in their order.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Section {
    pub image: SectionImage,
    /// The span's name in the generated code, a Rust identifier, unique in
    /// its image.
    pub id: String,
    /// The symbols of its `[start, end)`; none for a span the script bounds
    /// by no symbol of its own.
    pub bounds: Option<[String; 2]>,
    /// The symbols of its load image's `[start, end)`, for a span the entry
    /// copies or may copy: of one that is read where it is loaded, its bounds.
    pub load: Option<[String; 2]>,
    pub at_boot: AtBoot,
}

/// A region of memory as an image's script sees it: a `[memory]` region.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum LinkRegion {
    Sram,
    Retained,
    Psram,
    FlashXip,
    /// The words the mask ROM keeps for the bootstrap (`[rom] stood`): a chip whose ROM
    /// keeps none has neither the region nor the outputs in it.
    RomStood,
    /// The one of a standard section, which the image or the chip says: what the
    /// row has until [`Layout::placed`] puts the region in its place.
    Standard(crate::StandardSection),
}

impl From<crate::RuntimeRegion> for LinkRegion {
    fn from(region: crate::RuntimeRegion) -> Self {
        match region {
            crate::RuntimeRegion::Sram => Self::Sram,
            crate::RuntimeRegion::Psram => Self::Psram,
        }
    }
}

/// An owner's alignment of an address, by the fact that states it.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Alignment {
    /// `[interrupts] vector-table-alignment-bytes`: the base of `mtvt`.
    VectorTable,
    /// `[staged] image-segment-alignment-bytes`: a loaded segment's start.
    ImageSegment,
    /// The hart's word ([`crate::Widths::WORD_BYTES`]): the step of the
    /// entries' loops, which move one by `lw` and `sw`.
    EntryLoopStep,
    /// `[staged] flash-tuning-page-bytes`: the flash timing sweep's page.
    FlashTuningPage,
}

/// Where an output section lies, when it does not follow the latest one in
/// its region.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum OutputPlace {
    #[default]
    Follows,
    /// Its region's origin.
    Origin,
    /// The chip's boot stage word, below the second stage's retained tail
    /// (`oer_build_chip_boot_chain::second_stage::boot_stage_word`).
    BootStageWord,
    /// The bootstrap's count of the starts, right below the boot's stage word
    /// (`oer_build_chip_boot_chain::second_stage::start_words`).
    StartWords,
    /// The next page of the image segment, after the segment's header
    /// (`[staged] mmu-page-bytes`, `image-segment-header-bytes`). A segment
    /// that ends on a page's first octet takes that page too: the packer
    /// lengthens it.
    SegmentPage,
}

/// Whether a loader loads a kept span's section.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Bytes {
    #[default]
    Loaded,
    /// Reserved memory: nothing loads it.
    Reserved,
}

/// What the render writes in a section, beside its inputs.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Body {
    /// The stage-two header (`[staged.stage-two]`).
    StageTwoHeader,
    /// The payload's end: a full MMU page and one real byte.
    PayloadEnd,
    /// Each hart's interrupt stack.
    InterruptStacks,
    /// The task stack of each hart whose region is the output's: an image where no hart's is
    /// has no such output.
    TaskStacks,
    /// Up to the region's end.
    RegionEnd,
    /// The end of what the image has in the flash's window (`[link.symbols] flash-end`), filled up
    /// to the granule of the memory attributes, whose chain ends the window there.
    FlashEnd,
    /// The word that holds the name of the image's table of texts
    /// (`[link.symbols] texts-name`).
    TextsName,
    /// The ends of each span of the runtime's code, two words a span
    /// (`[link.symbols] code-spans`).
    CodeSpans,
}

/// A size a span has at least, by the fact that states it.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Least {
    /// `[staged] flash-tuning-reference-bytes`.
    FlashTuningReference,
}

/// A symbol among a section's inputs, `offset` bytes after where it lies.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Mark {
    pub mark: String,
    #[serde(default)]
    pub offset: u32,
}

/// A list of input sections that an image's link writes.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct List {
    pub list: PathList,
}

/// The functions of an image's path, by where they lie.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum PathList {
    /// Those that the image has in the SRAM.
    PathInSram,
    /// The others, in the order in which they run.
    PathInOrder,
}

/// A line of a section's inputs: input section patterns, a symbol among
/// them, or a list that the link brings.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(untagged)]
pub enum Input {
    Sections(Vec<String>),
    Mark(Mark),
    List(List),
}

/// An output section of one image, in its script's order.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Output {
    pub image: SectionImage,
    pub name: String,
    /// The span it belongs to.
    pub span: Option<String>,
    pub region: LinkRegion,
    /// The [`Requirement`] of its consumer.
    pub requires: String,
    #[serde(default)]
    pub align: Vec<Alignment>,
    /// The location counter's alignment before its start bound.
    pub start_align: Option<Alignment>,
    #[serde(default)]
    pub place: OutputPlace,
    #[serde(default)]
    pub bytes: Bytes,
    /// The standard section that this output stands beside: it is there only where the
    /// entry copies that section, and takes from it what runs before the copy.
    pub beside_copied: Option<crate::StandardSection>,
    pub body: Option<Body>,
    pub least: Option<Least>,
    #[serde(default)]
    pub inputs: Vec<Input>,
}

impl Output {
    /// Its input section patterns, in order.
    pub fn patterns(&self) -> impl Iterator<Item = &String> {
        self.inputs.iter().flat_map(|input| match input {
            Input::Sections(patterns) => patterns.as_slice(),
            Input::Mark(_) | Input::List(_) => &[],
        })
    }

    /// The symbols it defines among its inputs.
    pub fn marks(&self) -> impl Iterator<Item = &Mark> {
        self.inputs.iter().filter_map(|input| match input {
            Input::Mark(mark) => Some(mark),
            Input::Sections(_) | Input::List(_) => None,
        })
    }
}

/// What a region allows, or what a requirement needs.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum LinkAccess {
    R,
    Rw,
    Rx,
    Rwx,
}

/// A property a region's attributes give it (`[memory.attributes]`).
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Property {
    /// `kind = "dma"`.
    Dma,
    /// `kind = "retained"`.
    Retained,
    /// `kind = "mapped"`.
    Mapped,
    /// `cached = true`.
    Cached,
}

impl Property {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dma => "dma",
            Self::Retained => "retained",
            Self::Mapped => "mapped",
            Self::Cached => "cached",
        }
    }
}

/// What a section's consumer requires of the memory it lies in.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Requirement {
    pub name: String,
    pub access: LinkAccess,
    #[serde(default)]
    pub present: Vec<Property>,
    #[serde(default)]
    pub absent: Vec<Property>,
    /// The section does not begin at its region's first address, which its
    /// consumer reads as no address.
    #[serde(default)]
    pub off_origin: bool,
    /// The outputs of this requirement are one span, by this name: the runtime reads it whole, and
    /// the link refuses another output inside it.
    #[serde(default)]
    pub one_span: Option<String>,
    pub consumer: String,
}

/// Input sections an image's link drops.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Dropped {
    pub image: SectionImage,
    pub inputs: Vec<String>,
    pub reason: String,
}

/// A section of metadata every image keeps and no memory takes.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Metadata {
    pub name: String,
    /// The octets before its first input.
    #[serde(default)]
    pub begins: u32,
    pub reason: String,
}

/// An entry script's directives.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct EntryScript {
    pub arch: String,
    pub entry: String,
    #[serde(default)]
    pub externs: Vec<String>,
    #[serde(default)]
    pub includes: Vec<String>,
    /// The region a copied span's load image lies in: where the image is
    /// loaded. None for an image whose loader places every section.
    pub load: Option<LinkRegion>,
}

/// The symbols the scripts define or keep and the hand-written code names
/// (`[link.symbols]`).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct LinkSymbols {
    /// The stage-two header's used-hart word.
    pub used_harts: String,
    /// The stage-two header's CRC word.
    pub payload_crc32: String,
    /// The word of the name of an image's table of texts.
    pub texts_name: String,
    /// The end of what the bootstrap's image has in the flash's window.
    pub flash_end: String,
    /// The table of the ends of each span of the runtime's code.
    pub code_spans: String,
    /// A secondary hart's fault stub, followed by the hart's number.
    pub secondary_fault: String,
    /// A secondary hart's report, followed by the hart's number.
    pub secondary_report: String,
}

/// The scripts' `MEMORY` regions' names (`[link.regions]`).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct LinkRegions {
    pub sram: String,
    pub retained: String,
    /// The bootstrap's view of the PSRAM.
    pub psram: String,
    /// Stage two's PSRAM, after the bootstrap's probe page.
    pub runtime_psram: String,
    /// The bootstrap's flash window after the image segment's header.
    pub flash_xip: String,
    /// The words the mask ROM keeps for the bootstrap.
    pub rom_stood: String,
}

/// The family's `[link]`: the images' output sections in their scripts'
/// order and what they are checked against.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Link {
    pub runtime: EntryScript,
    pub bootstrap: EntryScript,
    pub symbols: LinkSymbols,
    pub regions: LinkRegions,
    pub requirements: Vec<Requirement>,
    #[serde(default)]
    pub dropped: Vec<Dropped>,
    #[serde(default)]
    pub metadata: Vec<Metadata>,
    pub outputs: Vec<Output>,
    /// The runtime's output sections an image's own link adds.
    #[serde(default)]
    pub inserts: Vec<Insert>,
}

/// What an output section an image's link adds carries.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Carries {
    /// The code the first link's analysis finds strict, by input section.
    StrictCode,
    /// The read-only data that code reaches.
    StrictConstants,
    /// The initialized data it reaches.
    StrictData,
    /// The zero-filled data it reaches.
    StrictZeroed,
}

/// An output section of the runtime an image's link adds after `after`,
/// inside `after`'s span: its region, its consumer and its range are
/// `after`'s.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Insert {
    pub after: String,
    pub name: String,
    pub carries: Carries,
}

impl Link {
    /// The output sections of `image`, in its script's order.
    pub fn outputs_of(&self, image: SectionImage) -> impl Iterator<Item = &Output> {
        self.outputs
            .iter()
            .filter(move |output| output.image == image)
    }

    /// The output sections of `section`, in their order.
    pub fn outputs_in<'a>(&'a self, section: &'a Section) -> impl Iterator<Item = &'a Output> {
        self.outputs_of(section.image)
            .filter(|output| output.span.as_deref() == Some(section.id.as_str()))
    }

    pub fn requirement(&self, name: &str) -> Option<&Requirement> {
        self.requirements
            .iter()
            .find(|requirement| requirement.name == name)
    }

    pub fn entry(&self, image: SectionImage) -> &EntryScript {
        match image {
            SectionImage::Runtime => &self.runtime,
            SectionImage::Bootstrap => &self.bootstrap,
        }
    }
}

/// The family's spans and the link's rows.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Layout {
    pub sections: Vec<Section>,
    pub link: Link,
}

impl Layout {
    /// These rows with each standard section in its region of `regions`, the image's
    /// word or the chip's, and with what follows of it: whether the entry copies the
    /// section, and the outputs and spans that are there only where it does.
    #[must_use]
    pub fn placed(mut self, regions: &crate::StandardSections) -> Self {
        let loaded = self.link.runtime.load;
        let copied = |section| Some(LinkRegion::from(regions.of(section))) != loaded;
        self.link
            .outputs
            .retain(|output| output.beside_copied.is_none_or(copied));
        // An input lies in one output: what stands beside a section has it, and not the section.
        let beside: Vec<(crate::StandardSection, Vec<String>)> = self
            .link
            .outputs
            .iter()
            .filter_map(|output| {
                Some((output.beside_copied?, output.patterns().cloned().collect()))
            })
            .collect();
        for output in &mut self.link.outputs {
            for (section, taken) in &beside {
                if output.region == LinkRegion::Standard(*section) {
                    output.inputs.retain_mut(|input| match input {
                        Input::Sections(patterns) => {
                            patterns.retain(|pattern| !taken.contains(pattern));
                            !patterns.is_empty()
                        }
                        Input::Mark(_) | Input::List(_) => true,
                    });
                }
            }
        }
        let outputs = &self.link.outputs;
        self.sections.retain(|span| {
            span.at_boot != AtBoot::Kept
                || outputs.iter().any(|output| {
                    output.image == span.image && output.span.as_deref() == Some(&span.id)
                })
        });
        for span in &mut self.sections {
            if span.at_boot == AtBoot::AsPlaced {
                let elsewhere = outputs.iter().any(|output| {
                    output.image == span.image
                        && output.span.as_deref() == Some(&span.id)
                        && matches!(output.region, LinkRegion::Standard(section) if copied(section))
                });
                span.at_boot = if elsewhere {
                    AtBoot::Copied
                } else {
                    AtBoot::Kept
                };
            }
        }
        for output in &mut self.link.outputs {
            if let LinkRegion::Standard(section) = output.region {
                output.region = regions.of(section).into();
            }
        }
        self
    }

    /// Every symbol `section` defines: its bounds, its load bounds and the
    /// marks among its outputs' inputs.
    pub fn symbols<'a>(&'a self, section: &'a Section) -> impl Iterator<Item = &'a str> {
        section
            .bounds
            .iter()
            .chain(&section.load)
            .flatten()
            .map(String::as_str)
            .chain(
                self.link
                    .outputs_in(section)
                    .flat_map(Output::marks)
                    .map(|mark| mark.mark.as_str()),
            )
    }

    /// The input sections of a zeroed or refused span, in their outputs'
    /// order; none for the others.
    pub fn inputs<'a>(&'a self, section: &'a Section) -> impl Iterator<Item = &'a String> {
        let taken = matches!(section.at_boot, AtBoot::Zeroed | AtBoot::Refused);
        self.link
            .outputs_in(section)
            .filter(move |_| taken)
            .flat_map(Output::patterns)
    }

    /// Check both tables.
    pub fn check(&self) -> Result<()> {
        check(&self.sections)?;
        let mut names = BTreeSet::new();
        for output in &self.link.outputs {
            let name = format!("{:?} output `{}`", output.image, output.name);
            if !names.insert((output.image, output.name.as_str())) {
                return Err(format!("{name}: a second output of that name").into());
            }
            if let LinkRegion::Standard(section) = output.region
                && (output.image != SectionImage::Runtime
                    || output.name.strip_prefix('.') != Some(section.name()))
            {
                return Err(format!(
                    "{name}: it is no `{}` of the runtime, whose region it takes",
                    section.name()
                )
                .into());
            }
            if output.beside_copied.is_some() && output.image != SectionImage::Runtime {
                return Err(format!("{name}: only the runtime copies a section").into());
            }
            if self.link.requirement(&output.requires).is_none() {
                return Err(
                    format!("{name}: requires `{}`, no requirement", output.requires).into(),
                );
            }
            if let Some(span) = &output.span
                && !self
                    .sections
                    .iter()
                    .any(|section| section.image == output.image && section.id == *span)
            {
                return Err(format!("{name}: names `{span}`, no span of its image").into());
            }
        }
        self.check_inserts()?;
        let mut symbols = BTreeSet::new();
        for section in &self.sections {
            let name = format!("{:?} span `{}`", section.image, section.id);
            if self.link.outputs_in(section).next().is_none() {
                return Err(format!("{name}: no output section names it").into());
            }
            if matches!(section.at_boot, AtBoot::Zeroed | AtBoot::Refused)
                && self.inputs(section).next().is_none()
            {
                return Err(format!("{name}: a zeroed or refused span takes inputs").into());
            }
            for symbol in self.symbols(section) {
                if !symbols.insert((section.image, symbol)) {
                    return Err(format!("{name}: `{symbol}` is named twice").into());
                }
            }
        }
        Ok(())
    }

    /// Refuse an insert whose anchor is no runtime section of a copied or
    /// zeroed span, or is the last of it: what is added lies between the
    /// span's sections.
    fn check_inserts(&self) -> Result<()> {
        let runtime: Vec<&Output> = self.link.outputs_of(SectionImage::Runtime).collect();
        for insert in &self.link.inserts {
            let name = format!("insert `{}`", insert.name);
            let at = runtime
                .iter()
                .position(|output| output.name == insert.after)
                .ok_or_else(|| format!("{name}: no runtime section `{}`", insert.after))?;
            let anchor = runtime.get(at).ok_or("an anchor's place")?;
            let span = anchor
                .span
                .as_ref()
                .and_then(|id| {
                    self.sections
                        .iter()
                        .find(|span| span.image == SectionImage::Runtime && span.id == *id)
                })
                .ok_or_else(|| format!("{name}: `{}` lies in no span", insert.after))?;
            if !matches!(span.at_boot, AtBoot::Copied | AtBoot::Zeroed) {
                return Err(format!("{name}: `{}` is neither copied nor zeroed", span.id).into());
            }
            let closed = runtime
                .get(at.saturating_add(1))
                .is_some_and(|next| next.span == anchor.span);
            if !closed {
                return Err(format!("{name}: `{}` ends its span", insert.after).into());
            }
        }
        Ok(())
    }

    /// The input sections the runtime's script places in a span its boot
    /// zeroes or refuses, in the spans' order: the image linker refuses
    /// initialized bytes in them.
    pub fn zeroed_inputs(&self) -> Vec<String> {
        self.sections
            .iter()
            .filter(|section| section.image == SectionImage::Runtime)
            .flat_map(|section| self.inputs(section).cloned())
            .collect()
    }
}

/// A lowercase Rust identifier: a letter, then letters, digits or `_`.
fn rust_identifier(id: &str) -> bool {
    id.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && id
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
}

/// Check the spans: unique ids that are Rust identifiers, the bounds each
/// kind needs, and no copy in the bootstrap (its loader places what it
/// loads).
pub fn check(sections: &[Section]) -> Result<()> {
    let mut ids = BTreeSet::new();
    for section in sections {
        let name = format!("{:?} span `{}`", section.image, section.id);
        if !rust_identifier(&section.id) {
            return Err(format!("{name}: the id is no identifier").into());
        }
        if !ids.insert((section.image, section.id.as_str())) {
            return Err(format!("{name}: a second span of that id").into());
        }
        let (bounded, loaded) = match section.at_boot {
            AtBoot::Copied | AtBoot::AsPlaced => (true, true),
            AtBoot::Zeroed | AtBoot::Refused => (true, false),
            AtBoot::Kept => (false, false),
        };
        if bounded && section.bounds.is_none() {
            return Err(format!("{name}: a {:?} span needs its bounds", section.at_boot).into());
        }
        if loaded && section.load.is_none() {
            return Err(format!("{name}: a copied span needs its load bounds").into());
        }
        if section.image == SectionImage::Bootstrap
            && matches!(section.at_boot, AtBoot::Copied | AtBoot::AsPlaced)
        {
            return Err(format!("{name}: the bootstrap copies nothing").into());
        }
    }
    Ok(())
}

/// The family layer's spans and link rows, which every chip shares: what a
/// build that names no chip (the layout crate's) generates from.
pub fn family() -> Result<Layout> {
    const FAMILY: &str = crate::LINK_ROWS;
    let text = crate::tracked::text(FAMILY).ok_or("the link's rows are tracked")?;
    let mut table: Table = toml::from_str(text).map_err(|error| format!("{FAMILY}: {error}"))?;
    let sections = table
        .remove("sections")
        .ok_or_else(|| format!("{FAMILY} names no `[[sections]]`"))?;
    let link = table
        .remove("link")
        .ok_or_else(|| format!("{FAMILY} names no `[link]`"))?;
    let layout = Layout {
        sections: sections
            .try_into()
            .map_err(|error| format!("{FAMILY}: `[[sections]]`: {error}"))?,
        link: link
            .try_into()
            .map_err(|error| format!("{FAMILY}: `[link]`: {error}"))?,
    };
    layout.check()?;
    Ok(layout)
}

/// Replace every `span` of the runtime's `[placement]` with the symbols it
/// stands for: a range rule's `span = [first, last]` (or `[only]`) is the
/// start of the first span's bounds and the end of the last's; the image's
/// and the entry text's `span` the same.
pub(crate) fn resolve_spans(table: &mut Table) -> Result<()> {
    let bounds: Vec<(String, [String; 2])> = match table.get("sections") {
        None => Vec::new(),
        Some(sections) => {
            let sections: Vec<Section> = sections
                .clone()
                .try_into()
                .map_err(|error| format!("`[[sections]]`: {error}"))?;
            check(&sections)?;
            sections
                .into_iter()
                .filter(|section| section.image == SectionImage::Runtime)
                .filter_map(|section| Some((section.id, section.bounds?)))
                .collect()
        }
    };
    let span = |value: &Value| -> Result<[String; 2]> {
        let ids: Vec<&str> = value
            .as_array()
            .and_then(|ids| ids.iter().map(Value::as_str).collect())
            .ok_or("a `span` is an array of span ids")?;
        let bound = |id: &str| {
            bounds
                .iter()
                .find(|(each, _)| each == id)
                .map(|(_, bounds)| bounds)
                .ok_or_else(|| {
                    Error::from(format!(
                        "`span` names `{id}`, no bounded span of the runtime"
                    ))
                })
        };
        match ids.as_slice() {
            [only] => Ok(bound(only)?.clone()),
            [first, last] => Ok([bound(first)?[0].clone(), bound(last)?[1].clone()]),
            _ => Err("a `span` names one span or the first and the last".into()),
        }
    };
    let Some(Value::Table(placement)) = table.get_mut("placement") else {
        return Ok(());
    };
    if let Some(Value::Table(image)) = placement.get_mut("image")
        && let Some(value) = image.remove("span")
    {
        let [start, end] = span(&value)?;
        image.insert("start".to_string(), Value::String(start));
        image.insert("end".to_string(), Value::String(end));
    }
    if let Some(Value::Table(entry)) = placement.get_mut("entry")
        && let Some(value) = entry.remove("span")
    {
        let [start, end] = span(&value)?;
        entry.insert(
            "text".to_string(),
            Value::Array(alloc::vec![Value::String(start), Value::String(end)]),
        );
        if let Some(value) = entry.remove("beside-copied") {
            let [start, end] = span(&value)?;
            entry.insert(
                "beside-copied-text".to_string(),
                Value::Array(alloc::vec![Value::String(start), Value::String(end)]),
            );
        }
    }
    if let Some(Value::Array(rules)) = placement.get_mut("range") {
        for rule in rules {
            if let Some(fields) = rule.as_table_mut()
                && let Some(value) = fields.remove("span")
            {
                let [start, end] = span(&value)?;
                fields.insert(
                    "range".to_string(),
                    Value::Array(alloc::vec![Value::String(start), Value::String(end)]),
                );
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
