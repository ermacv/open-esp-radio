//! The names a command takes as a query, refused before its analysis when
//! no input holds them: an absent name is a question the inputs cannot
//! answer, never an empty answer.
use crate::captured::visit_members;
use crate::in_process::Executable;
use crate::*;
use oer_tools_analysis_elf::{SymbolKind, classify as elf};

#[cfg(test)]
mod tests;

/// What holding a name means for one option.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Held {
    /// A function symbol defined in a nonempty executable section: what the
    /// library analysis selects as a function.
    Function,
    /// Any symbol table entry, defined or referenced: what a call site or a
    /// call's result may name.
    Symbol,
}

/// The names one option of a command gives.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Named {
    /// The option as the command line spells it, such as `--function`.
    pub option: &'static str,
    pub held: Held,
    pub names: Vec<String>,
}

/// Refuse with `NotFound`, before any analysis, every name of `options`
/// that no object of `inputs` holds in the sense its option gives. One pass
/// reads the symbol tables of every object on `control`; without names it
/// reads nothing. The refusal names every absent name by its option, and
/// says how many objects could not be read whole, since a name may lie in
/// one of them.
pub fn refuse_absent(
    inputs: &[Executable],
    options: &[Named],
    memory: &WorkingMemory,
    control: &mut dyn RunControl,
) -> Result<()> {
    if options.iter().all(|option| option.names.is_empty()) {
        return Ok(());
    }
    let mut sink = Holdings {
        options,
        found: options
            .iter()
            .map(|option| vec![false; option.names.len()])
            .collect(),
        executable: Vec::new(),
        diagnosed: false,
        unread: 0,
    };
    for (index, input) in inputs.iter().enumerate() {
        control.set_position(RunPosition {
            phase: RunPhase::Members,
            input: Some(index as u64),
            ..Default::default()
        });
        let container = visit_members(input, memory, control, &mut |member, c| {
            sink.executable.clear();
            sink.diagnosed = false;
            match member.bytes {
                Ok(bytes) => {
                    inspect_source(bytes, &member.id, memory, c, &mut sink)?;
                    if sink.diagnosed {
                        sink.unread += 1;
                    }
                }
                Err(_) => sink.unread += 1,
            }
            Ok(())
        })?;
        if container.framing.is_some() {
            sink.unread += 1;
        }
    }
    let absent: Vec<String> = options
        .iter()
        .zip(&sink.found)
        .filter_map(|(option, found)| {
            let names: Vec<&str> = option
                .names
                .iter()
                .zip(found)
                .filter(|(_, found)| !**found)
                .map(|(name, _)| name.as_str())
                .collect();
            (!names.is_empty()).then(|| format!("{} {}", option.option, names.join(", ")))
        })
        .collect();
    if absent.is_empty() {
        return Ok(());
    }
    let unread = match sink.unread {
        0 => String::new(),
        count => format!("; {count} objects or archive tails could not be read whole"),
    };
    Err(Error::new(
        ErrorCode::NotFound,
        format!("{}: no input holds these names{unread}", absent.join("; ")),
    ))
}

/// The names found so far, from one object's tables at a time.
struct Holdings<'a> {
    options: &'a [Named],
    found: Vec<Vec<bool>>,
    /// The object's nonempty executable sections, sorted.
    executable: Vec<u32>,
    /// Whether the object's tables gave a diagnostic: some of its names may
    /// not have been read.
    diagnosed: bool,
    /// Objects whose bytes or tables are not all read, and archives whose
    /// enumeration stopped.
    unread: u64,
}

impl ElfSink for Holdings<'_> {
    fn section(&mut self, record: &SectionRecord, control: &mut dyn RunControl) -> Result<()> {
        if elf::SectionFlags(record.flags).executable()
            && record.size != 0
            && let Err(at) = self.executable.binary_search(&record.index)
        {
            self.executable.insert(at, record.index);
        }
        control.checkpoint(1)
    }
    fn symbol(&mut self, record: &SymbolRecord, control: &mut dyn RunControl) -> Result<()> {
        let Some(name) = record.name.as_deref().filter(|name| !name.is_empty()) else {
            return Ok(());
        };
        let section = elf::symbol_section(record.raw_section, record.extended_section).index();
        let function = SymbolKind::of_type(record.symbol_type) == SymbolKind::Text
            && section.is_some_and(|section| self.executable.binary_search(&section).is_ok());
        for (option, found) in self.options.iter().zip(&mut self.found) {
            if option.held == Held::Function && !function {
                continue;
            }
            for (wanted, found) in option.names.iter().zip(found.iter_mut()) {
                if wanted.as_bytes() == name {
                    *found = true;
                }
            }
        }
        control.checkpoint(1)
    }
    fn relocation(&mut self, _: &RelocationRecord, _: &mut dyn RunControl) -> Result<()> {
        Ok(())
    }
    fn diagnostic(&mut self, _: &Diagnostic, _: &mut dyn RunControl) -> Result<()> {
        self.diagnosed = true;
        Ok(())
    }
}
