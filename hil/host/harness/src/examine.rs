//! What the harness records of a device that stopped answering: whether a
//! console opened anew reaches it, and when it does not, the stand's
//! examination of the board by its JTAG (`Operation::Examine`), each
//! hart's `pc` and `mepc` named by the function of the run's image that
//! holds it. The same functions name the addresses that a boot tells of the
//! one before it ([`told_by`]), its
//! instructions the calls that an exception ended ([`chain`]), and the texts of the image the step that refused in its
//! bootstrap ([`refused_by`]).

use oer_board_host_link::{ChainEnd, Functions, Kept, Trapped, holder};
use oer_build_image_bundle::texts::Texts;
use oer_portable_values_address_space::{Address, Offset};
use oer_protocols_hil_protocol::{
    BootEvidence, CRASH_ADDRESSES, CrashStack, End, FoundAddress, Stood,
};
use oer_protocols_host_link_line::{Code, Entry};

/// The registers of a hart named after the function that holds them.
const NAMED: [&str; 2] = ["pc", "mepc"];

/// `examination` (`Operation::Examine`'s result) with, beside each
/// examined hart's registers, `functions`: for `pc` and `mepc`, the image
/// and function that hold the address, or `null` when no image of `images`
/// does.
pub(crate) fn named(mut examination: serde_json::Value, images: &[Functions]) -> serde_json::Value {
    let Some(harts) = examination
        .get_mut("harts")
        .and_then(serde_json::Value::as_array_mut)
    else {
        return examination;
    };
    for hart in harts {
        let Some(registers) = hart.get("registers").cloned() else {
            continue;
        };
        let functions = NAMED
            .iter()
            .filter_map(|register| {
                let address = registers.get(*register)?.as_u64()?;
                // A value past 32 bits lies in no image's function.
                let held = u32::try_from(address)
                    .ok()
                    .and_then(|address| holder(images, Code::At(address)))
                    .map(|held| {
                        serde_json::json!({ "image": held.label, "function": held.function.name })
                    });
                Some((
                    (*register).to_owned(),
                    held.unwrap_or(serde_json::Value::Null),
                ))
            })
            .collect::<serde_json::Map<_, _>>();
        if let Some(hart) = hart.as_object_mut() {
            hart.insert("functions".to_owned(), functions.into());
        }
    }
    examination
}

/// The addresses of code in `evidence`, each by its name there.
fn addresses(evidence: &BootEvidence) -> Vec<(String, Code)> {
    let mut told = Vec::new();
    match &evidence.end {
        End::Exception(fault) => {
            let trap = &fault.trap;
            if let Some(access) = trap.failed_access {
                told.push(("the refused access".to_owned(), Code::At(access)));
            }
            told.push(("mepc".to_owned(), Code::At(trap.mepc)));
            told.push(("ra".to_owned(), Code::Return(trap.ra)));
        }
        End::Panic(panic) => {
            let interrupted = panic.interrupted_pc.map(Code::At);
            told.extend(interrupted.map(|at| ("the interrupted pc".to_owned(), at)));
        }
        End::Unrecorded
        | End::Bootstrap { .. }
        | End::InvalidHart { .. }
        | End::Fault { .. }
        | End::Refused { .. }
        | End::Program { .. }
        | End::Restart => {}
    }
    for (hart, stood) in evidence.stood.iter().enumerate() {
        match stood {
            Stood::Held | Stood::Untold => {}
            Stood::At(at) => told.push((format!("hart {hart} stood at"), Code::At(*at))),
            Stood::Locked { first, later } => {
                told.push((format!("hart {hart}'s first mepc"), Code::At(first.mepc)));
                told.push((format!("hart {hart}'s later mepc"), Code::At(later.mepc)));
            }
        }
    }
    told
}

/// Which functions of `images` hold the addresses of code that `evidence` tells, a line each: the
/// name, the image and the distance from the function's start. An address that no image holds says so.
pub(crate) fn told_by(evidence: &BootEvidence, images: &[Functions]) -> Vec<String> {
    let lines = addresses(evidence).into_iter().map(|(name, code)| {
        let held = holder(images, code).map_or_else(
            || "no function of the image".to_owned(),
            |held| held.to_string(),
        );
        format!("{name} {:#010x}: {held}", code.address())
    });
    lines.collect()
}

/// The calls that an exception ended inside an interrupt, as the start behind it tells them.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CrashChain {
    /// The chain is told to the entry of the interrupt that began the stack.
    pub whole: bool,
    /// A line each call, from the function that trapped outwards, and one of how the chain ends.
    pub lines: Vec<String>,
}

/// The chain of calls of the exception in `evidence`, by the addresses that its start kept of its
/// `stack` and by the first of `images` whose interrupt stack that was. None of another end, or of
/// an exception that left no address: one in a task.
pub(crate) fn chain(
    evidence: &BootEvidence,
    stack: &CrashStack,
    images: &[Functions],
) -> Option<CrashChain> {
    let End::Exception(fault) = &evidence.end else {
        return None;
    };
    if stack.found.is_empty() {
        return None;
    }
    let trapped = Trapped {
        mepc: Address::new(fault.trap.mepc),
        ra: Address::new(fault.trap.ra),
        sp: Address::new(fault.trap.sp),
    };
    let kept: Vec<_> = stack
        .found
        .iter()
        .map(|FoundAddress { words, address }| Kept {
            above: Offset::new(u32::from(*words).saturating_mul(4)),
            address: Address::new(*address),
        })
        .collect();
    images.iter().find_map(|image| {
        let chain = image.chain(trapped, &kept, CRASH_ADDRESSES)?;
        Some(CrashChain {
            whole: chain.end == ChainEnd::Whole,
            lines: image.told(&chain),
        })
    })
}

/// The step that refused the start before `evidence`'s and why, in the words of `texts`; the
/// numbers where another image said them. None where no step did.
pub(crate) fn refused_by(evidence: &BootEvidence, texts: Option<&Texts>) -> Option<String> {
    let End::Bootstrap {
        refused: Some(why), ..
    } = &evidence.end
    else {
        return None;
    };
    let tables = texts.and_then(|texts| texts.tables().ok());
    let table = tables
        .iter()
        .flatten()
        .find(|(name, _)| name.0 == why.table);
    let word = |number: u32| {
        table
            .and_then(|(_, texts)| {
                texts.iter().find_map(|(text, entry)| match entry {
                    Entry::Word(word) if text.number() == number => Some((*word).to_owned()),
                    Entry::Word(_) | Entry::Line(_) => None,
                })
            })
            .unwrap_or_else(|| format!("text {number} of the table {:08x}", why.table))
    };
    Some(format!(
        "its bootstrap refused at {}: {}",
        word(why.step),
        word(why.reason)
    ))
}

#[cfg(test)]
mod tests {
    use oer_protocols_hil_protocol::{ExceptionFault, LockupException, RefusedStep, TrapState};

    use oer_board_host_link::Function;
    use oer_portable_values_address_space::Address;

    use super::*;

    fn image() -> Functions {
        Functions {
            label: "runtime",
            instructions: None,
            functions: vec![
                Function {
                    start: Address::new(0x4200_0000),
                    size: 0x40,
                    name: String::from("app::main"),
                },
                Function {
                    start: Address::new(0x4200_0040),
                    size: 0x40,
                    name: String::from("app::wait"),
                },
            ],
        }
    }

    #[test]
    fn each_examined_hart_s_pc_and_mepc_are_named_by_the_function_that_holds_them() {
        let examination = serde_json::json!({
            "harts": [
                {"target": "chip.cpu0", "registers": {"pc": 0x4200_0044_u32, "mcause": 7, "mepc": 0x4200_0000_u32, "mtval": null}},
                {"target": "chip.cpu1", "registers": {"pc": 0x2f00_c204_u32, "mcause": 0, "mepc": null, "mtval": 0}},
                {"target": "chip.cpu2", "unexamined": "Target not examined yet"},
            ],
            "reset_cause": 3,
        });
        let named = named(examination, &[image()]);
        assert_eq!(
            named["harts"][0]["functions"],
            serde_json::json!({
                "pc": {"image": "runtime", "function": "app::wait"},
                "mepc": {"image": "runtime", "function": "app::main"},
            })
        );
        // An address outside every image's functions (here the ROM) is
        // named by none; a register not read is left out.
        assert_eq!(
            named["harts"][1]["functions"],
            serde_json::json!({ "pc": null })
        );
        // A hart not examined keeps its reason and gains nothing.
        assert!(named["harts"][2].get("functions").is_none());
        assert_eq!(named["reset_cause"], 3);
    }

    fn evidence(end: End) -> BootEvidence {
        BootEvidence {
            reset_reason: oer_protocols_hil_protocol::ResetReason::Software,
            raw_reset_reason: 12,
            raw_reset_reason_hart1: 0,
            stood: [Stood::Held, Stood::Untold],
            end,
            starts: 1,
        }
    }

    #[test]
    fn a_crash_s_addresses_are_named_by_their_functions() {
        let trap = TrapState {
            hart: 0,
            mcause: 5,
            mepc: 0x4200_0044,
            mtval: 0,
            // Behind the last instruction of `main`, a call that never returns.
            ra: 0x4200_0040,
            sp: 0,
            mscratch: 0,
            failed_access: Some(0x4200_003c),
        };
        let crash = evidence(End::Exception(ExceptionFault {
            trap,
            observed: None,
        }));
        assert_eq!(
            told_by(&crash, &[image()]),
            [
                "the refused access 0x4200003c: runtime app::main+0x3c",
                "mepc 0x42000044: runtime app::wait+0x4",
                "ra 0x42000040: runtime app::main+0x40",
            ]
        );
    }

    #[test]
    fn where_each_hart_stood_is_named_and_an_address_of_no_image_says_so() {
        let exception = |mepc| LockupException {
            cause: 7,
            mtval: 0,
            mepc,
        };
        let mut locked = evidence(End::Unrecorded);
        locked.stood = [
            Stood::Locked {
                first: exception(0x4200_0000),
                later: exception(0x2f00_c204),
            },
            Stood::At(0x4200_0040),
        ];
        assert_eq!(
            told_by(&locked, &[image()]),
            [
                "hart 0's first mepc 0x42000000: runtime app::main+0x0",
                "hart 0's later mepc 0x2f00c204: no function of the image",
                "hart 1 stood at 0x42000040: runtime app::wait+0x0",
            ]
        );
        assert_eq!(told_by(&evidence(End::Restart), &[image()]), [""; 0]);
    }

    /// Only an exception that left addresses has a chain, and only an image that is read tells it.
    #[test]
    fn a_chain_is_of_an_exception_in_an_interrupt() {
        let trap = TrapState {
            hart: 0,
            mcause: 2,
            mepc: 0x4200_0044,
            mtval: 0,
            ra: 0x4200_0040,
            sp: 0x2f00_0000,
            mscratch: 0,
            failed_access: None,
        };
        let crash = evidence(End::Exception(ExceptionFault {
            trap,
            observed: None,
        }));
        let mut stack = CrashStack::default();
        assert_eq!(chain(&crash, &stack, &[image()]), None);
        let found = FoundAddress {
            words: 1,
            address: 0x4200_0040,
        };
        stack.found.push(found).expect("a place");
        assert_eq!(chain(&crash, &stack, &[image()]), None, "no instructions");
        assert_eq!(chain(&evidence(End::Restart), &stack, &[image()]), None);
    }

    #[test]
    fn a_refused_step_is_named_by_the_table_that_said_it() {
        let texts = |name: &str| -> Texts {
            serde_json::from_value(serde_json::json!({
                "bootstrap": { "name": name, "texts": {
                    "1": { "word": "flash" },
                    "9": { "word": "boot-wait-timeout" },
                } },
                "program": { "name": "00000008", "texts": { "1": { "word": "kept" } } },
            }))
            .expect("the tables of an image")
        };
        let ended = |refused| {
            evidence(End::Bootstrap {
                stage: "BROWNOUT".try_into().expect("a stage's name"),
                refused,
            })
        };
        let why = RefusedStep {
            table: 7,
            step: 1,
            reason: 9,
        };
        assert_eq!(
            refused_by(&ended(Some(why)), Some(&texts("00000007"))).as_deref(),
            Some("its bootstrap refused at flash: boot-wait-timeout")
        );
        for other in [Some(&texts("00000006")), None] {
            assert_eq!(
                refused_by(&ended(Some(why)), other).as_deref(),
                Some(
                    "its bootstrap refused at text 1 of the table 00000007: \
                     text 9 of the table 00000007"
                )
            );
        }
        assert_eq!(refused_by(&ended(None), None), None);
        assert_eq!(refused_by(&evidence(End::Restart), None), None);
    }
}
