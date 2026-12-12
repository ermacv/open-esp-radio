//! Placement selected by the interrupt analysis after the first link.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::Result;
use crate::interrupts::{InterruptPlacement, InterruptStacks, interrupt_stacks_of};
use crate::stack::{Image, StackAudit};
use oer_tools_chip_profile::policy::StackPolicy;
use oer_tools_os_durable::inputs::Inputs;

mod fingerprint;
pub use fingerprint::Fingerprint;

/// An analysis specification; only links using the runtime script consume it.
pub const SPEC_ENV: &str = "OER_IMAGE_INTERRUPTS";
pub const SPEC_FILE: &str = "image-linker.toml";
pub const FRAGMENT: &str = "strict-text.x";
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
    /// is not proven (`[package.metadata.open-radio] irq-stack`).
    #[serde(default)]
    pub irq_stacks: Vec<super::irq_stacks::DeclaredIrqStack>,
    /// The task-stack sizes the image declares for harts whose bound is
    /// not proven (`[package.metadata.open-radio] task-stack`).
    #[serde(default)]
    pub task_stacks: Vec<super::task_stack::DeclaredTaskStack>,
    /// The margin above a proven stack bound the image chose
    /// (`stack-margin-percent`); absent, the stack policy's.
    #[serde(default)]
    pub stack_margin_percent: Option<u32>,
    /// Whether the image places its interrupt stacks' guards
    /// (`irq-stack-guard`).
    #[serde(default)]
    pub irq_stack_guard: oer_tools_chip_profile::policy::StackGuard,
    /// Whether the image places its task stacks' guards
    /// (`task-stack-guard`).
    #[serde(default)]
    pub task_stack_guard: oer_tools_chip_profile::policy::StackGuard,
    /// The highest hot level the image takes (`hot`); absent, none.
    #[serde(default)]
    pub hot: Option<super::hot::Level>,
    /// The trap entries the image installs in place of the chip's
    /// (`installed-trap`).
    #[serde(default)]
    pub installed_traps: Vec<crate::roots::InstalledTrap>,
}

impl Spec {
    pub fn read(
        fs: &dyn oer_tools_os_durable::FileSystem,
        path: &Path,
        inputs: &mut Inputs,
    ) -> Result<Self> {
        Ok(toml::from_str(&inputs.read_to_string(fs, path)?)?)
    }

    fn image(
        &self,
        parent: oer_tools_os_process::Parent,
        fs: &dyn oer_tools_os_durable::FileSystem,
        elf: &Path,
        inputs: &mut Inputs,
    ) -> Result<Option<(Image, oer_tools_chip_profile::Profile, StackPolicy)>> {
        let profile =
            oer_tools_chip_profile::Profile::load_with_inputs(fs, &self.root, &self.chip, inputs)?;
        if profile.facts.memory.is_none() || profile.facts.interrupts.is_none() {
            return Ok(None);
        }
        let policy = oer_tools_chip_profile::policy::StackPolicy::load_with_inputs(
            fs,
            &self.stack_policy,
            inputs,
        )?
        .for_image(&self.harts)?
        .with_image_stack_margin(self.stack_margin_percent)
        .with_image_guards(self.irq_stack_guard, self.task_stack_guard);
        let profile = policy.runtime_profile(&profile)?;
        // Compiler facts are an input of the link: the list the wrapper
        // wrote beside this link's output names every crate's facts.
        let taken = oer_tools_image_stack::taken::assemble(
            &oer_tools_image_stack::taken::list_path(elf),
            &oer_tools_image_stack::taken::Host,
        )?;
        let mut image = Image::read_with_inputs(
            parent,
            fs,
            &self.root,
            &profile,
            elf,
            crate::stack::Link {
                stage: oer_chips_family_facts::generate::Stage::Runtime,
                taken: &taken,
                installed: &self.installed_traps,
            },
            inputs,
        )?;
        image.hold_irq_stacks_to(&policy)?;
        Ok(Some((image, profile, policy)))
    }
}

/// An executable input section and the symbols its object actually defines.
#[derive(Clone, Debug)]
pub(crate) struct InputSection {
    /// File, or `archive:member`, in LLD's input-file selector syntax.
    pub file: String,
    pub index: usize,
    pub name: String,
    pub size: u64,
    /// Zero-filled (`SHT_NOBITS`): it moves into `.critical.bss`.
    pub zero_filled: bool,
    pub symbols: Vec<String>,
}

/// A function to move into SRAM, by its symbols and its size.
#[derive(Debug)]
pub(crate) struct Requested {
    pub(crate) name: String,
    pub(crate) symbols: Vec<String>,
    pub(crate) size: u64,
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
    #[serde(default)]
    pub irq_stacks: Vec<super::irq_stacks::Allocation>,
    /// The per-hart task stacks, each sized from its proven bound or the
    /// image's declaration.
    #[serde(default)]
    pub task_stacks: Vec<super::task_stack::Allocation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<Fingerprint>,
}

impl Placement {
    /// No selection metadata means this image did not use automatic placement.
    /// The record is read in `fs`.
    pub fn read(fs: &dyn oer_tools_os_durable::FileSystem, directory: &Path) -> Result<Self> {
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
                        .any(|symbol| section.symbols.contains(symbol))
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
                .find(|symbol| section.symbols.contains(symbol))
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
                    .checked_add(section.size)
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
                section_index: section.index,
                size: function.size,
                section_bytes,
                other_symbols: group
                    .iter()
                    .flat_map(|section| &section.symbols)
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
            irq_stacks: Vec::new(),
            task_stacks: Vec::new(),
            fingerprint: None,
        })
    }

    /// Empty when the first link needs no relocation. Exact file and section
    /// selectors cannot collect a similarly named section from another object.
    pub fn fragment(&self) -> String {
        selectors(&self.functions)
    }

    pub fn summary(&self) -> String {
        format!(
            "strict code placed by the image linker: {} functions, {} bytes\n",
            self.functions.len(),
            self.functions
                .iter()
                .map(|function| function.size)
                .sum::<u64>()
        )
    }

    pub fn render(&self) -> String {
        let mut text = self.summary();
        text.push_str("\nStrict code placed by the image linker (whole input sections)\nname\tinput file\tinput section\tsize\tsection bytes before relaxation\tother symbols of the section\n");
        for function in &self.functions {
            let _ = writeln!(
                text,
                "{}\t{}\t{}\t{}\t{}\t{}",
                function.name,
                function.file,
                function.section,
                function.size,
                function.section_bytes,
                function.other_symbols.join(", ")
            );
        }
        text
    }

    /// Relaxation after relocation can change the final function sizes:
    /// they are read from the final ELF's bytes `elf`.
    pub(crate) fn final_sizes(&mut self, elf: &[u8]) -> Result<()> {
        let elf = oer_tools_analysis_elf::Executable::read(elf)?;
        let functions = oer_tools_analysis_riscv_program::code::functions(&elf)?;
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
                    .size,
            );
        }
        Ok(())
    }
}

/// One exact file and section selector per moved input section.
fn selectors(functions: &[PlacedFunction]) -> String {
    let sections: BTreeSet<_> = functions
        .iter()
        .map(|function| (&function.file, &function.section))
        .collect();
    let mut text = String::new();
    for (file, section) in sections {
        let _ = writeln!(text, "\"{file}\"(\"{section}\");");
    }
    text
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
    parent: oer_tools_os_process::Parent,
    fs: &dyn oer_tools_os_durable::FileSystem,
    spec: &Spec,
    directory: &Path,
    output: &Path,
    sections: &[InputSection],
    inputs: &mut Inputs,
) -> Result<Placement> {
    let Some((image, profile, policy)) = spec.image(parent, fs, output, inputs)? else {
        if !spec.task_stacks.is_empty() {
            return Err("the image declares task-stack sizes, but its chip has no memory map and interrupt contract".into());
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
                size: u64::from(size),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    // The task stacks' audit holds the frame coverage both kinds of stack
    // read: a bound that reaches a function of unknown frame is not proven.
    let audit = StackAudit::of(fs, &image, &policy, &policy.runtime_task_stacks())?;
    let irq_stacks = super::irq_stacks::report_and_select(
        fs,
        directory,
        &stacks,
        &spec.irq_stacks,
        &audit.coverage.unreviewed_at,
    )?;
    let free = free_after_stacks(&stacks, placement.free_sram(), &irq_stacks)?;
    let mut placement = Placement::select(&requested, sections, free)?;
    placement.irq_stacks = irq_stacks;
    placement.task_stacks =
        super::task_stack::report_and_select(fs, directory, &audit, &policy, &spec.task_stacks)?;
    Ok(placement)
}

/// The SRAM left for strict code once each interrupt stack takes its
/// selected size: the first link's free SRAM with the placeholder stacks it
/// placed given back. The placeholder cancels out, so the result does not
/// depend on it; the stacks not fitting SRAM is an error with figures.
pub(super) fn free_after_stacks(
    stacks: &InterruptStacks,
    free_sram: u64,
    selected: &[super::irq_stacks::Allocation],
) -> Result<u64> {
    let mut placeholders = 0_u64;
    let mut sized = 0_u64;
    for stack in selected {
        placeholders += u64::from(stacks.allocated_bytes(stack.hart)?);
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

/// The second link is final: verify its bounds and linked allocations before fingerprinting.
pub(super) fn verify(
    parent: oer_tools_os_process::Parent,
    fs: &dyn oer_tools_os_durable::FileSystem,
    spec: &Spec,
    output: &Path,
    placement: &Placement,
    inputs: &mut Inputs,
) -> Result<()> {
    let Some((image, _, policy)) = spec.image(parent, fs, output, inputs)? else {
        return Ok(());
    };
    super::irq_stacks::verify(&interrupt_stacks_of(&image)?, &placement.irq_stacks)?;
    if !placement.task_stacks.is_empty() {
        let audit = StackAudit::of(fs, &image, &policy, &policy.runtime_task_stacks())?;
        super::task_stack::verify(&audit, &placement.task_stacks)?;
    }
    Ok(())
}

/// Finish the selection record after at most one additional link.
pub(super) fn save(
    fs: &dyn oer_tools_os_durable::FileSystem,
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
