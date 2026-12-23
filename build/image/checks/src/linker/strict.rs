//! Placement selected by the interrupt analysis after the first link.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::Result;
use crate::interrupts::{InterruptPlacement, InterruptStacks, interrupt_stacks_of};
use crate::stack::{Image, StackAudit};
use oer_build_chip_profile::policy::StackPolicy;
use oer_os_files::inputs::Inputs;
use oer_portable_values_address_space::{Address, Image as Space, Offset};

pub(crate) mod data;
mod fingerprint;
pub use data::{PlacedObject, Unplaced};
pub use fingerprint::Fingerprint;

/// An analysis specification; only links using the runtime script consume it.
pub const SPEC_ENV: &str = "OER_IMAGE_INTERRUPTS";
pub const SPEC_FILE: &str = "image-linker.toml";
/// The parts of the runtime's link the image linker writes beside its
/// specification before each link, in its order: the image's and the
/// link's (`oer_build_chip_render::parts`).
pub const PARTS: [&str; 2] = [
    oer_build_chip_render::parts::IMAGE,
    oer_build_chip_render::parts::LINK,
];
pub const PLACEMENT: &str = "strict-placement.toml";

/// The same chip, stack policy and pinned ROM/summaries as the image check.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Spec {
    pub root: PathBuf,
    pub chip: String,
    pub stack_policy: PathBuf,
    /// The harts the image declares: they resolve the stack policy's launch
    /// templates (`StackPolicy::for_image`).
    #[serde(default)]
    pub harts: Vec<u32>,
    /// The interrupt-stack sizes the image declares for harts whose bound
    /// is not proven (`[package.metadata.open-radio] isr-stack`).
    #[serde(default)]
    pub isr_stacks: Vec<super::isr_stacks::DeclaredIsrStack>,
    /// The stack sizes the image declares for harts whose bound is
    /// not proven (`[package.metadata.open-radio] stack`).
    #[serde(default)]
    pub stacks: Vec<super::stack::DeclaredMainStack>,
    /// The margin above a proven stack bound the image chose
    /// (`stack-margin-percent`); absent, the stack policy's.
    #[serde(default)]
    pub stack_margin_percent: Option<u32>,
    /// Whether the image places its interrupt stacks' guards
    /// (`isr-stack-guard`).
    #[serde(default)]
    pub isr_stack_guard: oer_build_chip_profile::policy::StackGuard,
    /// Whether the image places its task stacks' guards
    /// (`stack-guard`).
    #[serde(default)]
    pub stack_guard: oer_build_chip_profile::policy::StackGuard,
    /// The highest hot level the image takes (`hot`); absent, none.
    #[serde(default)]
    pub hot: Option<super::hot::Level>,
    /// The trap entries the image installs in place of the chip's
    /// (`installed-trap`).
    #[serde(default)]
    pub installed_traps: Vec<crate::roots::InstalledTrap>,
    /// The image's reviews of its own assembly (`stack-reviews`).
    #[serde(default)]
    pub stack_reviews: Vec<crate::stack::CoverageReview>,
}

impl Spec {
    pub fn read(
        fs: &dyn oer_os_files::FileSystem,
        path: &Path,
        inputs: &mut Inputs,
    ) -> Result<Self> {
        Ok(toml::from_str(&inputs.read_to_string(fs, path)?)?)
    }

    fn image(
        &self,
        parent: oer_os_process::Parent,
        fs: &dyn oer_os_files::FileSystem,
        elf: &Path,
        inputs: &mut Inputs,
    ) -> Result<Option<(Image, oer_build_chip_profile::Profile, StackPolicy)>> {
        let profile =
            oer_build_chip_profile::Profile::load_with_inputs(fs, &self.root, &self.chip, inputs)?;
        if profile.facts.memory.is_none() || profile.facts.interrupts.is_none() {
            return Ok(None);
        }
        let policy = oer_build_chip_profile::policy::StackPolicy::load_with_inputs(
            fs,
            &self.stack_policy,
            inputs,
        )?
        .for_image(&self.harts)?
        .with_image_stack_margin(self.stack_margin_percent)
        .with_image_guards(self.isr_stack_guard, self.stack_guard);
        let profile = policy.runtime_profile(&profile)?;
        // Compiler facts are an input of the link: the list the wrapper
        // wrote beside this link's output names every crate's facts.
        let taken = oer_build_image_stack::taken::assemble(
            &oer_build_image_stack::taken::list_path(elf),
            &oer_build_image_stack::taken::Host,
        )?;
        let mut image = Image::read_with_inputs(
            parent,
            fs,
            &self.root,
            &profile,
            elf,
            crate::stack::Link {
                stage: oer_build_chip_facts::roots::Stage::Runtime,
                taken: &taken,
                installed: &self.installed_traps,
            },
            inputs,
        )?;
        image.hold_isr_stacks_to(&policy)?;
        Ok(Some((image, profile, policy)))
    }
}

/// An allocated input section and the symbols its object actually defines.
#[derive(Clone, Debug)]
pub(crate) struct InputSection {
    /// File, or `archive:member`, in LLD's input-file selector syntax.
    pub file: String,
    pub index: oer_analysis_elf::SectionIndex,
    pub name: String,
    pub size: Offset,
    /// What the section's bytes are: a data section moves by it.
    pub fill: Fill,
    /// Whether the link keeps the section whole or merges its pieces.
    pub pieces: Pieces,
    pub symbols: Vec<InputSymbol>,
}

/// The input sections of the link's objects: the executable ones and the
/// data.
#[derive(Clone, Copy)]
pub(crate) struct InputSections<'a> {
    pub code: &'a [InputSection],
    pub data: &'a [InputSection],
}

/// A symbol an input section defines, at its offset in the section.
#[derive(Clone, Debug)]
pub(crate) struct InputSymbol {
    pub name: String,
    pub offset: Offset,
    pub size: Offset,
}

impl InputSection {
    /// Whether the section defines `name`.
    pub(crate) fn defines(&self, name: &str) -> bool {
        self.symbols.iter().any(|symbol| symbol.name == name)
    }
}

/// What an input section holds, which chooses the output section a data
/// section moves into.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Fill {
    /// Bytes the image carries and never writes (no `SHF_WRITE`):
    /// `.critical.rodata`, so that what reads them as constants (a jump
    /// table) still finds them read-only.
    ReadOnly,
    /// Bytes the image carries and writes: `.critical.data`.
    Initialized,
    /// Zero-filled (`SHT_NOBITS`): `.critical.bss`.
    Zero,
}

/// How the link lays an input section out.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Pieces {
    /// Whole: a symbol's address less its offset is the section's start.
    Whole,
    /// Mergeable (`SHF_MERGE`): the link keeps each piece once wherever it
    /// finds it, so only a symbol's own extent places an address.
    Merged,
}

/// A function to move into SRAM, by its symbols and its size.
#[derive(Debug)]
pub(crate) struct Requested {
    pub(crate) name: String,
    pub(crate) symbols: Vec<String>,
    pub(crate) size: Offset,
}

/// One strict function moved with its whole defining input section.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PlacedFunction {
    pub name: String,
    pub symbol: String,
    pub file: String,
    pub section: String,
    pub section_index: usize,
    pub size: u64,
    pub section_bytes: u64,
    pub other_symbols: Vec<String>,
}

/// The linker selection, preserved beside the fragment in the image bundle.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Placement {
    #[serde(default)]
    pub functions: Vec<PlacedFunction>,
    /// The data the strict code of hardware handlers and of the terminal
    /// path reaches, moved with its whole input sections.
    #[serde(default)]
    pub objects: Vec<PlacedObject>,
    /// The addresses that code reaches which no input section holds.
    #[serde(default)]
    pub unplaced: Vec<Unplaced>,
    #[serde(default)]
    pub isr_stacks: Vec<super::isr_stacks::Allocation>,
    /// The per-hart task stacks, each sized from its proven bound or the
    /// image's declaration.
    #[serde(default)]
    pub stacks: Vec<super::stack::Allocation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<Fingerprint>,
}

impl Placement {
    /// No selection metadata means this image did not use automatic placement.
    /// The record is read in `fs`.
    pub fn read(fs: &dyn oer_os_files::FileSystem, directory: &Path) -> Result<Self> {
        match fs.read(&directory.join(PLACEMENT)) {
            Ok(bytes) => Ok(toml::from_str(&String::from_utf8(bytes).map_err(
                |error| std::io::Error::new(std::io::ErrorKind::InvalidData, error),
            )?)?),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error.into()),
        }
    }

    pub(crate) fn select(
        requested: &[Requested],
        sections: &[InputSection],
        free: u64,
    ) -> Result<Self> {
        let mut functions = Vec::new();
        let mut moved = BTreeSet::new();
        let mut bytes = 0_u64;
        for function in requested {
            for symbol in &function.symbols {
                script_name(symbol, &function.name, false)?;
            }
            let candidates: Vec<_> = sections
                .iter()
                .filter(|section| {
                    function
                        .symbols
                        .iter()
                        .any(|symbol| section.defines(symbol))
                })
                .collect();
            let [section] = candidates.as_slice() else {
                return Err(format!(
                    "strict function {} has {} defining input sections; expected exactly one",
                    function.name,
                    candidates.len()
                )
                .into());
            };
            script_name(&section.name, &function.name, false)?;
            script_name(&section.file, &function.name, true)?;
            let symbol = function
                .symbols
                .iter()
                .find(|symbol| section.defines(symbol))
                .ok_or("selected section has no defining symbol")?;
            // ELF can contain several input sections with the same name.
            // LLD's file/section selector moves all of them, so account for
            // that entire group, including every co-resident symbol.
            let group: Vec<_> = sections
                .iter()
                .filter(|candidate| {
                    candidate.file == section.file && candidate.name == section.name
                })
                .collect();
            let section_bytes = group.iter().try_fold(0_u64, |total, section| {
                total
                    .checked_add(u64::from(section.size.get()))
                    .ok_or("strict input section size overflow")
            })?;
            if moved.insert((&section.file, &section.name)) {
                bytes = bytes
                    .checked_add(section_bytes)
                    .ok_or("strict input section size overflow")?;
            }
            functions.push(PlacedFunction {
                name: function.name.clone(),
                symbol: symbol.clone(),
                file: section.file.clone(),
                section: section.name.clone(),
                section_index: section.index.get(),
                size: u64::from(function.size.get()),
                section_bytes,
                other_symbols: group
                    .iter()
                    .flat_map(|section| &section.symbols)
                    .map(|other| &other.name)
                    .filter(|name| *name != symbol)
                    .cloned()
                    .collect(),
            });
        }
        if bytes > free {
            return Err(format!("strict input sections need {bytes} bytes; only {free} bytes of SRAM are free (short by {} bytes)", bytes - free).into());
        }
        Ok(Self {
            functions,
            objects: Vec::new(),
            unplaced: Vec::new(),
            isr_stacks: Vec::new(),
            stacks: Vec::new(),
            fingerprint: None,
        })
    }

    /// The input sections the second link selects, by file and section,
    /// each kind in its own section: the strict code, the read-only data,
    /// the writable data the image carries and the zero-filled data. Exact
    /// selectors cannot collect a similarly named section from another
    /// object.
    pub fn strict(&self) -> oer_build_chip_render::parts::Strict {
        use oer_build_chip_render::parts::{Selected, Strict};
        let selected = |file: &String, section: &String| Selected {
            file: file.clone(),
            section: section.clone(),
        };
        let data = |fill: Fill| {
            self.objects
                .iter()
                .filter(|object| object.fill == fill)
                .map(|object| selected(&object.file, &object.section))
                .collect()
        };
        Strict {
            code: self
                .functions
                .iter()
                .map(|function| selected(&function.file, &function.section))
                .collect(),
            constants: data(Fill::ReadOnly),
            data: data(Fill::Initialized),
            zeroed: data(Fill::Zero),
        }
    }

    /// Whether the link's part `link` selects exactly this placement's input
    /// sections: the part of the link this record was made with.
    pub fn selected_by(&self, link: &[u8]) -> bool {
        let Ok(text) = std::str::from_utf8(link) else {
            return false;
        };
        let strict = self.strict();
        let expected: BTreeSet<String> =
            [strict.code, strict.constants, strict.data, strict.zeroed]
                .into_iter()
                .flatten()
                .map(|selected| format!("\"{}\"(\"{}\");", selected.file, selected.section))
                .collect();
        let written: BTreeSet<String> = text
            .lines()
            .map(str::trim)
            .filter(|line| line.starts_with('"'))
            .map(str::to_owned)
            .collect();
        written == expected
    }

    /// The bytes of the input sections moved: each file and section
    /// selector's group once.
    fn moved_bytes(&self) -> Result<u64> {
        let mut seen = BTreeSet::new();
        let mut bytes = 0_u64;
        for (file, section, size) in self
            .functions
            .iter()
            .map(|function| (&function.file, &function.section, function.section_bytes))
            .chain(
                self.objects
                    .iter()
                    .map(|object| (&object.file, &object.section, object.section_bytes)),
            )
        {
            if seen.insert((file, section)) {
                bytes = bytes
                    .checked_add(size)
                    .ok_or("strict input section size overflow")?;
            }
        }
        Ok(bytes)
    }

    /// What the image linker placed, as the record holds it.
    pub fn linked(&self) -> oer_build_image_report::interrupts::Linked {
        use oer_build_image_report::interrupts::{
            Fill as Recorded, Linked, LinkedFunction, LinkedObject, Unplaced as Left,
        };
        Linked {
            functions: self
                .functions
                .iter()
                .map(|function| LinkedFunction {
                    name: function.name.clone(),
                    file: function.file.clone(),
                    section: function.section.clone(),
                    size: function.size,
                    section_bytes: function.section_bytes,
                    other_symbols: function.other_symbols.clone(),
                })
                .collect(),
            objects: self
                .objects
                .iter()
                .map(|object| LinkedObject {
                    section: object.section.clone(),
                    file: object.file.clone(),
                    fill: match object.fill {
                        Fill::ReadOnly => Recorded::ReadOnly,
                        Fill::Initialized => Recorded::Initialized,
                        Fill::Zero => Recorded::Zero,
                    },
                    section_bytes: object.section_bytes,
                    symbols: object.symbols.clone(),
                    reached_by: object.reached_by.clone(),
                })
                .collect(),
            unplaced: self
                .unplaced
                .iter()
                .map(|unplaced| Left {
                    address: unplaced.address,
                    reached_by: unplaced.reached_by.clone(),
                })
                .collect(),
        }
    }

    /// Relaxation after relocation can change the final function sizes:
    /// they are read from the final ELF's bytes `elf`.
    pub(crate) fn final_sizes(&mut self, elf: &[u8]) -> Result<()> {
        let elf = oer_analysis_elf::Executable::read(elf)?;
        let functions = oer_analysis_riscv_program::code::functions(&elf)?;
        for function in self.functions.iter_mut() {
            function.size = u64::from(
                functions
                    .iter()
                    .find(|candidate| candidate.names.contains(&function.symbol))
                    .ok_or_else(|| {
                        format!(
                            "relocated strict function {} is absent from the second ELF",
                            function.name
                        )
                    })?
                    .size
                    .get(),
            );
        }
        Ok(())
    }
}

pub(super) fn script_name(name: &str, function: &str, file: bool) -> Result<()> {
    if name.is_empty()
        || !name.bytes().all(|byte| {
            byte.is_ascii_alphanumeric()
                || b"_.$-".contains(&byte)
                || (file && b"/ :".contains(&byte))
        })
    {
        return Err(format!(
            "strict function {function}: `{name}` requires linker-script escaping"
        )
        .into());
    }
    Ok(())
}

/// Analyze the first ELF using the final check's implementation. A partial
/// stack is not a failed analysis and its known strict subset is still placed.
/// The first ELF's stack reports are written into `directory` (the image's
/// output) before the stacks are sized, so that a refusal leaves them for
/// whoever reads it.
pub(super) fn analyze(
    parent: oer_os_process::Parent,
    fs: &dyn oer_os_files::FileSystem,
    spec: &Spec,
    directory: &Path,
    output: &Path,
    sections: InputSections<'_>,
    inputs: &mut Inputs,
) -> Result<Placement> {
    let Some((image, profile, policy)) = spec.image(parent, fs, output, inputs)? else {
        if !spec.stacks.is_empty() {
            return Err("the image declares stack sizes, but its chip has no memory map and interrupt contract".into());
        }
        return Ok(Placement::default());
    };
    let stacks = interrupt_stacks_of(&image)?;
    let placement = InterruptPlacement::of(&image, &stacks, &profile)?;
    let requested = stacks
        .code_placement
        .strict_cached()
        .map(|(address, size)| {
            let function = image
                .functions
                .iter()
                .find(|function| function.address == address)
                .ok_or_else(|| {
                    format!("strict cached function at {address:#x} has no image symbol")
                })?;
            Ok(Requested {
                name: image
                    .names
                    .label(address)
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("{address:#x}")),
                symbols: function.names.clone(),
                size,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    // The task stacks' audit holds the frame coverage both kinds of stack
    // read: a bound that reaches a function of unknown frame is not proven.
    let reviews = crate::stack::CoveragePolicy::of_image(&profile.facts.id, &spec.stack_reviews)?;
    let audit = StackAudit::of(&reviews, &image, &policy, &policy.runtime_stacks())?;
    let isr_stacks = super::isr_stacks::report_and_select(
        fs,
        directory,
        &stacks,
        &spec.isr_stacks,
        &audit.coverage.unreviewed_at,
    )?;
    let free = free_after_stacks(&stacks, placement.free_sram(), &isr_stacks)?;
    let mut placement = Placement::select(&requested, sections.code, free)?;
    let selection = data_selection(&image, &stacks, sections.data)?;
    placement.objects = selection.objects;
    placement.unplaced = selection.unplaced;
    let moved = placement.moved_bytes()?;
    if moved > free {
        return Err(format!(
            "strict code and the data it reaches need {moved} bytes of input sections; \
             only {free} bytes of SRAM are free (short by {} bytes)",
            moved - free
        )
        .into());
    }
    placement.isr_stacks = isr_stacks;
    placement.stacks =
        super::stack::report_and_select(fs, directory, &audit, &policy, &spec.stacks)?;
    Ok(placement)
}

/// The SRAM left for strict code once each interrupt stack takes its
/// selected size: the first link's free SRAM with the placeholder stacks it
/// placed given back. The placeholder cancels out, so the result does not
/// depend on it; the stacks not fitting SRAM is an error with figures.
pub(super) fn free_after_stacks(
    stacks: &InterruptStacks,
    free_sram: u64,
    selected: &[super::isr_stacks::Allocation],
) -> Result<u64> {
    let mut placeholders = 0_u64;
    let mut sized = 0_u64;
    for stack in selected {
        placeholders += u64::from(stacks.allocated_bytes(stack.hart)?.get());
        sized += u64::from(stack.bytes);
    }
    (free_sram + placeholders)
        .checked_sub(sized)
        .ok_or_else(|| {
            format!(
                "the interrupt stacks need {sized} bytes of SRAM, {} more than it has",
                sized - (free_sram + placeholders)
            )
            .into()
        })
}

/// The data the strict code of hardware handlers and of the terminal path
/// reaches in `image`, by the input sections of `data` that hold it.
fn data_selection(
    image: &Image,
    stacks: &InterruptStacks,
    data: &[InputSection],
) -> Result<data::Selection> {
    let mut reached: BTreeMap<Address<Space>, BTreeSet<String>> = BTreeMap::new();
    for &(function, _, address) in &stacks.terminal_data {
        reached.entry(address).or_default().insert(
            image
                .names
                .label(function)
                .map(str::to_owned)
                .unwrap_or_else(|| format!("{function:#x}")),
        );
    }
    let reached: Vec<_> = reached
        .into_iter()
        .map(|(address, functions)| data::Reached { address, functions })
        .collect();
    let symbols = data::linked_symbols(&image.elf)?;
    data::select(&reached, &symbols, data)
}

/// The second link is final: verify its bounds and linked allocations
/// before fingerprinting, and that it is the fixed point of the placement:
/// no strict function lies in cached memory, and its strict code reaches
/// no cached data that an input section holds: what it reaches there is
/// only what no section holds, which is the record's.
pub(super) fn verify(
    parent: oer_os_process::Parent,
    fs: &dyn oer_os_files::FileSystem,
    spec: &Spec,
    output: &Path,
    placement: &mut Placement,
    data: &[InputSection],
    inputs: &mut Inputs,
) -> Result<()> {
    let Some((image, profile, policy)) = spec.image(parent, fs, output, inputs)? else {
        return Ok(());
    };
    let stacks = interrupt_stacks_of(&image)?;
    if let Some((address, _)) = stacks.code_placement.strict_cached().next() {
        return Err(format!(
            "the second link leaves strict code in cached memory at {address:#x}: \
             the placement is not its own fixed point"
        )
        .into());
    }
    // The moved data lies in SRAM in the second link: what its strict code
    // still reaches in cached memory is only what no input section holds.
    let second = data_selection(&image, &stacks, data)?;
    if !second.objects.is_empty() {
        return Err(format!(
            "the second link's strict code reaches cached data in input sections the \
             first did not move: the placement is not its own fixed point ({:?})",
            second
                .objects
                .iter()
                .map(|object| &object.section)
                .collect::<Vec<_>>()
        )
        .into());
    }
    placement.unplaced = second.unplaced;
    super::isr_stacks::verify(&stacks, &placement.isr_stacks)?;
    if !placement.stacks.is_empty() {
        let reviews =
            crate::stack::CoveragePolicy::of_image(&profile.facts.id, &spec.stack_reviews)?;
        let audit = StackAudit::of(&reviews, &image, &policy, &policy.runtime_stacks())?;
        super::stack::verify(&audit, &placement.stacks)?;
    }
    Ok(())
}

/// Finish the selection record after at most one additional link.
pub(super) fn save(
    fs: &dyn oer_os_files::FileSystem,
    mut placement: Placement,
    directory: &Path,
    output: &Path,
    inputs: Inputs,
) -> Result<()> {
    if !placement.functions.is_empty() {
        placement.final_sizes(&fs.read(output)?)?;
    }
    placement.fingerprint = Some(Fingerprint::capture(
        fs,
        output,
        &std::env::current_exe()?,
        inputs,
    )?);
    crate::write_over(
        fs,
        directory.join(PLACEMENT),
        toml::to_string(&placement)?.as_bytes(),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests;
