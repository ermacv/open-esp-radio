//! Each Blobray operation that takes a run control, run under a limit of
//! work: what it answered or refused, and what it spent. The control, the
//! working memory and the operations' signatures are this file's; the
//! budget sweep (`tests/budget_sweep.rs`) names none of them.

use std::num::NonZeroUsize;

use oer_portable_time_virtual::{START, VirtualClock};
use oer_tools_analysis_blobray_application::{
    captured,
    data::{self, DataExport},
    in_process::{Executable, Limits},
    library::{self, Assumptions},
    mmio_diff,
    names::{self, Named},
    symbols::{self, ImageFunctions, StringRow, StringSections},
};
use oer_tools_analysis_blobray_domain::{
    ArtifactInventory, DataRequest, ImageRegion, SectionRecord,
};
use oer_tools_analysis_riscv_model::{Error, ObjectId, WorkingMemory};

/// What one run of an operation ended with, and the work it spent.
pub struct Ran<T> {
    pub answer: Result<T, Error>,
    pub spent: u64,
}

/// Working memory no fixture comes near: only work limits a sweep's run.
const MEMORY: u64 = 1 << 30;

/// `operation` run under `limit` units of work.
fn ran<T>(
    limit: u64,
    operation: impl FnOnce(&WorkingMemory, &mut Limits<VirtualClock<1>>) -> Result<T, Error>,
) -> Ran<T> {
    let memory = match WorkingMemory::new(MEMORY) {
        Ok(memory) => memory,
        // No working memory, no run: the sweep reads the refusal.
        Err(answer) => {
            return Ran {
                answer: Err(answer),
                spent: 0,
            };
        }
    };
    // Virtual time stands still: a deadline at its start never passes.
    let mut control = Limits::new(limit, VirtualClock::<1>::new(), START);
    let answer = operation(&memory, &mut control);
    Ran {
        answer,
        spent: control.used(),
    }
}

/// The decoder every library operation is given.
const DECODER: &oer_tools_analysis_riscv_lift::RiscvDecoder =
    &oer_tools_analysis_riscv_lift::RiscvDecoder;

pub fn inventory(executable: &Executable, limit: u64) -> Ran<ArtifactInventory> {
    ran(limit, |memory, control| {
        captured::inventory(executable, memory, control)
    })
}

pub fn export(request: &DataRequest, executables: &[Executable], limit: u64) -> Ran<DataExport> {
    ran(limit, |memory, control| {
        data::export(request, executables, memory, control)
    })
}

pub fn image_symbols(executable: &Executable, limit: u64) -> Ran<Option<ImageFunctions>> {
    ran(limit, |memory, control| {
        symbols::image_symbols(executable, memory, control)
    })
}

pub fn string_sections(
    executables: &[Executable],
    functions: &[String],
    limit: u64,
) -> Ran<StringSections> {
    ran(limit, |memory, control| {
        symbols::string_sections(executables, functions, memory, control)
    })
}

pub fn section_bytes(
    object: &ObjectId,
    section: &SectionRecord,
    executables: &[Executable],
    limit: u64,
) -> Ran<Vec<u8>> {
    ran(limit, |memory, control| {
        symbols::section_bytes(object, section, executables, memory, control)
    })
}

pub fn string_rows(
    executables: &[Executable],
    member: Option<&str>,
    minimum: NonZeroUsize,
    limit: u64,
) -> Ran<Vec<StringRow>> {
    ran(limit, |memory, control| {
        symbols::string_rows(executables, member, minimum, memory, control)
    })
}

pub fn refuse_absent(inputs: &[Executable], options: &[Named], limit: u64) -> Ran<()> {
    ran(limit, |memory, control| {
        names::refuse_absent(inputs, options, memory, control)
    })
}

/// One outcome of a library analysis as printed: every field but the
/// summaries' port, which has no printed form.
fn printed(outcome: &library::LibraryOutcome<'_>) -> String {
    match outcome {
        library::LibraryOutcome::Analyzed(analyzed) => format!(
            "analyzed {:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?}",
            analyzed.limits,
            analyzed.function,
            analyzed.member,
            analyzed.records,
            analyzed.coverage,
            analyzed.semantics,
            analyzed.jump_tables,
            analyzed.conflicts,
            analyzed.rom_signature_diagnostics,
            analyzed.summary_outcome,
            analyzed.rom_signature_summary_outcome,
            analyzed.signature_audit_outcome,
        ),
        library::LibraryOutcome::Blocked {
            function,
            member,
            reason,
        } => format!("blocked {function:?} {member:?} {reason:?}"),
        library::LibraryOutcome::Gap {
            input,
            object,
            reason,
        } => format!("gap {input} {object:?} {reason}"),
    }
}

/// The library's outcomes, each as printed, and its answer.
pub fn analyze_library(
    inputs: &[Executable],
    assumptions: Assumptions<'_>,
    limit: u64,
) -> Ran<(Vec<String>, String)> {
    ran(limit, |memory, control| {
        let mut outcomes = Vec::new();
        let limited = library::analyze_library(
            inputs,
            assumptions,
            DECODER,
            memory,
            control,
            &mut |outcome, _| {
                outcomes.push(printed(&outcome));
                Ok(())
            },
        )?;
        Ok((outcomes, format!("{limited:?}")))
    })
}

/// The accesses, each as printed, and the summary.
pub fn register_accesses(
    inputs: &[Executable],
    assumptions: Assumptions<'_>,
    ranges: &[ImageRegion],
    limit: u64,
) -> Ran<(Vec<String>, String)> {
    ran(limit, |memory, control| {
        let mut accesses = Vec::new();
        let summary = library::register_accesses(
            inputs,
            assumptions,
            ranges,
            DECODER,
            memory,
            control,
            &mut |access, _| {
                accesses.push(format!("{access:?}"));
                Ok(())
            },
        )?;
        Ok((accesses, format!("{summary:?}")))
    })
}

pub fn field_accesses(
    inputs: &[Executable],
    assumptions: Assumptions<'_>,
    offset: i64,
    width: Option<u8>,
    limit: u64,
) -> Ran<(Vec<String>, String)> {
    ran(limit, |memory, control| {
        let mut functions = Vec::new();
        let summary = library::field_accesses(
            inputs,
            assumptions,
            offset,
            width,
            DECODER,
            memory,
            control,
            &mut |function, _| {
                functions.push(format!("{function:?}"));
                Ok(())
            },
        )?;
        Ok((functions, format!("{summary:?}")))
    })
}

pub fn call_arguments(
    inputs: &[Executable],
    assumptions: Assumptions<'_>,
    callees: &[String],
    limit: u64,
) -> Ran<(Vec<String>, String)> {
    ran(limit, |memory, control| {
        let mut functions = Vec::new();
        let summary = library::call_arguments(
            inputs,
            assumptions,
            callees,
            DECODER,
            memory,
            control,
            &mut |function, _| {
                functions.push(format!("{function:?}"));
                Ok(())
            },
        )?;
        Ok((functions, format!("{summary:?}")))
    })
}

pub fn callers(
    inputs: &[Executable],
    assumptions: Assumptions<'_>,
    callees: &[String],
    limit: u64,
) -> Ran<(Vec<String>, String)> {
    ran(limit, |memory, control| {
        let mut callers = Vec::new();
        let summary = library::callers(
            inputs,
            assumptions,
            callees,
            DECODER,
            memory,
            control,
            &mut |caller, _| {
                callers.push(format!("{caller:?}"));
                Ok(())
            },
        )?;
        Ok((callers, format!("{summary:?}")))
    })
}

pub fn mmio_diff(
    old: &[Executable],
    new: &[Executable],
    assumptions: Assumptions<'_>,
    ranges: &[ImageRegion],
    limit: u64,
) -> Ran<String> {
    ran(limit, |memory, control| {
        let diff = mmio_diff::mmio_diff(old, new, assumptions, ranges, DECODER, memory, control)?;
        Ok(format!("{diff:?}"))
    })
}
