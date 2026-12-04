//! The human form of an `mmio-diff` report.
use oer_tools_analysis_blobray_application::mmio_diff::displayed;
use oer_tools_analysis_blobray_domain::{
    MmioAccess, MmioBuild, MmioCounterparts, MmioDiff, MmioFunction, MmioLocation, MmioOperation,
    MmioStoredBits, MmioStoredSource, RegisterMaskKind,
};
use oer_tools_analysis_function_identity::correspond::Evidence;
use std::fmt::Write as _;

fn location(location: &MmioLocation) -> String {
    match location {
        MmioLocation::At { address } => format!("{address:#010x}"),
        MmioLocation::Indexed { progression } => format!(
            "{:#010x}{:+}*i{}",
            progression.base,
            progression.stride,
            progression
                .count
                .map_or(String::new(), |count| format!(" (i<{count})"))
        ),
    }
}

fn run(bits: &MmioStoredBits) -> String {
    let source = match &bits.source {
        MmioStoredSource::Constant {
            value,
            symbol: None,
        } => format!("{value:#x}"),
        MmioStoredSource::Constant {
            value,
            symbol: Some(symbol),
        } => format!("{value:#x}(&{}+{:#x})", symbol.name, symbol.offset),
        MmioStoredSource::EntryRegister { register, low } => format!("x{register}[{low}..]"),
        MmioStoredSource::Load {
            address,
            width,
            low,
            same_word,
        } => match (address, same_word) {
            (_, true) => "kept".to_owned(),
            (Some(address), false) => format!("load{width}({address:#010x})[{low}..]"),
            (None, false) => format!("load{width}(data)[{low}..]"),
        },
        MmioStoredSource::Unknown => "?".to_owned(),
    };
    format!("[{}..{}]={source}", bits.low, bits.low + bits.width)
}

fn operation(operation: MmioOperation) -> &'static str {
    match operation {
        MmioOperation::Load => "load",
        MmioOperation::Store => "store",
        MmioOperation::LoadReserved => "load-reserved",
        MmioOperation::StoreConditional => "store-conditional",
        MmioOperation::Atomic => "atomic",
        MmioOperation::FloatLoad => "float-load",
        MmioOperation::FloatStore => "float-store",
    }
}

/// One access on one line: `0x20109c18 store w4 [0..2]=0x0 [2..32]=kept`, or
/// `0x20109c18 load w4 reads[used=... preserved=... unknown=... unused=...]`.
pub fn access(access: &MmioAccess) -> String {
    let mut out = format!(
        "{:<18} {}",
        location(&access.location),
        operation(access.operation)
    );
    if let Some(width) = access.width {
        let _ = write!(out, " w{width}");
    }
    if let Some(mask) = access.mask {
        let _ = match mask.kind {
            RegisterMaskKind::WriteReplacement => write!(out, " replaces {:#010x}", mask.bits),
        };
    }
    if let Some(reads) = access.reads {
        let _ = write!(
            out,
            " reads[used={:#010x} preserved={:#010x} unknown={:#010x} unused={:#010x}]",
            reads.used, reads.preserved, reads.unknown, reads.unused
        );
    }
    if !access.stored.is_empty() {
        let runs: Vec<_> = access.stored.iter().map(run).collect();
        let _ = write!(out, " {}", runs.join(" "));
    }
    out
}

/// A function as `member::name`, demangled: `member::<unnamed symbol N>`
/// for one without a name, and the member left out of a standalone ELF's.
pub fn function(function: &MmioFunction) -> String {
    let name = if function.name.is_empty() {
        format!("<unnamed symbol {}>", function.symbol.index)
    } else {
        displayed(function)
    };
    if function.member.is_empty() {
        name
    } else {
        format!("{}::{name}", function.member)
    }
}

/// How a pair was established, where it is not the same symbol name.
fn evidence(evidence: Evidence) -> Option<String> {
    // Parts per million as a fraction of two decimals, truncated.
    let ppm = |ppm: u32| format!("{}.{:02}", ppm / 1_000_000, ppm % 1_000_000 / 10_000);
    match evidence {
        Evidence::SameName | Evidence::SameMemberName => None,
        Evidence::SameDemangledName => Some("same demangled name".to_owned()),
        Evidence::ExactBody => Some("same body".to_owned()),
        Evidence::CallGraph => Some("call graph".to_owned()),
        Evidence::Similar { ppm: score } => Some(format!("similar {}", ppm(score))),
        Evidence::Dominant {
            ppm: score,
            runner_up_ppm,
        } => Some(format!(
            "similar {} over {}",
            ppm(score),
            ppm(runner_up_ppm)
        )),
        Evidence::Neighbourhood {
            support,
            ppm: score,
        } => Some(format!(
            "neighbourhood of {support}, similar {}",
            ppm(score)
        )),
    }
}

/// Which functions an entry is about: one name, or `old -> new`, with the
/// evidence of a pair that is not the same symbol name.
fn counterparts(counterparts: &MmioCounterparts) -> String {
    match counterparts {
        MmioCounterparts::Pair {
            old,
            new,
            evidence: how,
        } => {
            let (old, new) = (function(old), function(new));
            let names = if old == new {
                old
            } else {
                format!("{old} -> {new}")
            };
            match evidence(*how) {
                Some(how) => format!("{names} (paired by {how})"),
                None => names,
            }
        }
        MmioCounterparts::Old { function: one } | MmioCounterparts::New { function: one } => {
            function(one)
        }
    }
}

/// The whole report.
pub fn render(diff: &MmioDiff) -> String {
    let mut out = format!(
        "MMIO functions: {} old, {} new; {} changed; {} not shown unchanged; {} ambiguous; blocked {} old, {} new\n",
        diff.functions[0],
        diff.functions[1],
        diff.changes.len(),
        diff.uncertain.len(),
        diff.ambiguous.len(),
        diff.blocked[0],
        diff.blocked[1]
    );
    for (build, gaps) in ["old", "new"].iter().zip(&diff.gaps) {
        for gap in gaps {
            let object = match &gap.object {
                Some(object) => match object.location {
                    oer_tools_analysis_riscv_model::ObjectLocation::ArchiveMember { ordinal } => {
                        format!(" member {ordinal}")
                    }
                    oer_tools_analysis_riscv_model::ObjectLocation::Standalone => String::new(),
                },
                None => String::new(),
            };
            let _ = writeln!(
                out,
                "{build} build input {}{object} not analyzed: {}",
                gap.input, gap.reason
            );
        }
    }
    for change in &diff.changes {
        use oer_tools_analysis_blobray_domain::MmioFunctionState::{Absent, Analyzed, Blocked};
        let presence = match change.state {
            [Analyzed, Absent] => " (old only)",
            [Absent, Analyzed] => " (new only)",
            [Blocked, Blocked] => " (blocked in both)",
            [Blocked, _] => " (blocked in old: its old accesses are unknown)",
            [_, Blocked] => " (blocked in new: its new accesses are unknown)",
            _ => "",
        };
        let partial = match change.complete {
            [true, true] => "",
            [false, true] => " (partial in old)",
            [true, false] => " (partial in new)",
            [false, false] => " (partial in both)",
        };
        let _ = writeln!(
            out,
            "{}{presence}{partial}",
            counterparts(&change.counterparts)
        );
        if change.unresolved[0] != change.unresolved[1] {
            let _ = writeln!(
                out,
                "  unresolved accesses {} -> {}",
                change.unresolved[0], change.unresolved[1]
            );
        }
        for removed in &change.removed {
            let _ = writeln!(out, "  - {}", access(removed));
        }
        for added in &change.added {
            let _ = writeln!(out, "  + {}", access(added));
        }
    }
    for entry in &diff.ambiguous {
        let build = match entry.build {
            MmioBuild::Old => "old",
            MmioBuild::New => "new",
        };
        let candidates: Vec<String> = entry.candidates.iter().map(function).collect();
        let _ = writeln!(
            out,
            "{} ({build} build, ambiguous: candidates {})",
            function(&entry.function),
            candidates.join(", ")
        );
        if entry.unresolved != 0 {
            let _ = writeln!(out, "  unresolved accesses {}", entry.unresolved);
        }
        for each in &entry.accesses {
            let _ = writeln!(out, "  * {}", access(each));
        }
    }
    out
}

/// Bit classes of one load, with every sink and stopping reason retained.
pub fn reads(reads: &oer_tools_analysis_blobray_domain::ReadUses) -> String {
    use oer_tools_analysis_blobray_domain::{ReadLimitKind, ReadPrecision, ReadSink};
    let mut parts = Vec::new();
    for usage in &reads.uses {
        let sink = match &usage.sink {
            ReadSink::Branch { site } => format!("branch@+{site:x}"),
            ReadSink::Dispatch { site } => format!("dispatch@+{site:x}"),
            ReadSink::IndirectTarget { site } => format!("indirect-target@+{site:x}"),
            ReadSink::Address { site } => format!("address@+{site:x}"),
            ReadSink::Return { register } => format!("return-x{register}"),
            ReadSink::CallArgument {
                site,
                register,
                callee,
                shift,
            } => {
                let target = callee
                    .as_ref()
                    .map(|target| {
                        let address = target.address.map(|address| format!("{address:#010x}"));
                        match (&target.name, address) {
                            (Some(name), Some(address)) => format!("{name}@{address}"),
                            (Some(name), None) => name.clone(),
                            (None, Some(address)) => address,
                            (None, None) => "?".to_owned(),
                        }
                    })
                    .unwrap_or_else(|| "?".to_owned());
                let wiring = shift
                    .map(|shift| format!(",shift={shift}"))
                    .unwrap_or_default();
                format!("call@+{site:x}-x{register}({target}{wiring})")
            }
            ReadSink::Store {
                site,
                address,
                same_word,
            } => format!(
                "store@+{site:x}({}{})",
                address
                    .map(|address| format!("{address:#010x}"))
                    .unwrap_or_else(|| "unresolved".to_owned()),
                if *same_word { ",same-word" } else { "" }
            ),
        };
        let precision = match usage.precision {
            ReadPrecision::Exact => "exact",
            ReadPrecision::May => "may",
        };
        parts.push(format!("used={:#010x}:{sink}:{precision}", usage.bits));
    }
    for limit in &reads.unknown {
        let reason = match limit.limit {
            ReadLimitKind::PartialFunction => "partial-function",
            ReadLimitKind::StackSpill => "stack-spill",
            ReadLimitKind::UnsupportedOperation => "unsupported-operation",
            ReadLimitKind::WorkLimit => "work-limit",
        };
        parts.push(format!("unknown={:#010x}:{reason}", limit.bits));
    }
    parts.push(format!("preserved={:#010x}", reads.preserved));
    parts.push(format!("unused={:#010x}", reads.unused));
    format!("reads[{}]", parts.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_tools_analysis_blobray_domain::{
        MmioAmbiguousFunction, MmioFunctionChange, MmioFunctionState,
    };
    use oer_tools_analysis_riscv_model::{
        ArtifactId, ObjectId, ObjectLocation, SymbolId, SymbolTableKind,
    };

    fn at(member: &str, index: u64, name: &str) -> MmioFunction {
        MmioFunction {
            input: 0,
            member: member.to_owned(),
            symbol: SymbolId {
                object: ObjectId {
                    artifact: ArtifactId::of_bytes(member.as_bytes()),
                    location: ObjectLocation::Standalone,
                },
                table: SymbolTableKind::Static,
                table_section: 1,
                index,
            },
            name: name.to_owned(),
        }
    }

    #[test]
    fn every_entry_names_its_functions_by_place_and_a_pair_its_evidence() {
        let diff = MmioDiff {
            ranges: vec![],
            functions: [2, 1],
            changes: vec![MmioFunctionChange {
                counterparts: MmioCounterparts::Pair {
                    old: at("a.o", 1, "_ZN3foo4init17h0123456789abcdefE"),
                    new: at("a.o", 2, "_ZN3foo4init17hfedcba9876543210E"),
                    evidence: Evidence::SameDemangledName,
                },
                state: [MmioFunctionState::Analyzed; 2],
                complete: [true, true],
                removed: vec![],
                added: vec![],
                unresolved: [0, 1],
            }],
            uncertain: vec![],
            ambiguous: vec![MmioAmbiguousFunction {
                function: at("b.o", 3, ""),
                build: MmioBuild::Old,
                state: MmioFunctionState::Analyzed,
                complete: true,
                accesses: vec![],
                unresolved: 0,
                candidates: vec![at("", 4, "init"), at("c.o", 5, "init")],
            }],
            blocked: [0, 0],
            gaps: [vec![], vec![]],
        };
        assert_eq!(
            render(&diff),
            "MMIO functions: 2 old, 1 new; 1 changed; 0 not shown unchanged; 1 ambiguous; \
             blocked 0 old, 0 new\n\
             a.o::foo::init (paired by same demangled name)\n  \
             unresolved accesses 0 -> 1\n\
             b.o::<unnamed symbol 3> (old build, ambiguous: candidates init, c.o::init)\n"
        );
    }

    #[test]
    fn a_similarity_is_two_decimals_of_its_parts_per_million() {
        assert_eq!(
            evidence(Evidence::Dominant {
                ppm: 833_333,
                runner_up_ppm: 50_000
            })
            .unwrap(),
            "similar 0.83 over 0.05"
        );
        assert_eq!(evidence(Evidence::SameName), None);
    }
}
