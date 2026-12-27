//! What the harness records of a device that stopped answering: whether a
//! console opened anew reaches it, and when it does not, the stand's
//! examination of the board by its JTAG (`Operation::Examine`), each
//! hart's `pc` and `mepc` named by the function of the run's image that
//! holds it. The same functions name the addresses that a boot tells of the
//! one before it ([`told_by`]).

use oer_portable_values_address_space::{Address, Image as Space};
use oer_protocols_hil_protocol::{BootEvidence, End, Stood};

/// One function of an image: its start, its size and its name, demangled.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Function {
    pub start: Address<Space>,
    pub size: u64,
    pub name: String,
}

/// The functions of one image the run wrote, named for a record
/// (`runtime`, `bootstrap`).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Image {
    pub label: &'static str,
    pub functions: Vec<Function>,
}

impl Image {
    /// The functions of the static executable `bytes`: every defined text
    /// symbol with a size.
    pub(crate) fn of_elf(label: &'static str, bytes: &[u8]) -> Result<Self, String> {
        let executable =
            oer_analysis_elf::Executable::read(bytes).map_err(|error| error.to_string())?;
        let functions = executable
            .symbols()
            .filter(|symbol| {
                symbol.defined
                    && symbol.size > 0
                    && symbol.kind == oer_analysis_elf::SymbolKind::Text
            })
            .map(|symbol| {
                Ok(Function {
                    start: Address::of_field("symbol address", symbol.address)?,
                    size: symbol.size,
                    name: symbol.demangled(),
                })
            })
            .collect::<Result<_, oer_portable_values_address_space::Wider>>()
            .map_err(|error| error.to_string())?;
        Ok(Self { label, functions })
    }

    /// The function holding `address`, if this image has one there.
    pub(crate) fn function_at(&self, address: Address<Space>) -> Option<&Function> {
        self.functions.iter().find(|function| {
            address
                .checked_sub(function.start)
                .is_some_and(|into| u64::from(into.get()) < function.size)
        })
    }
}

/// The registers of a hart named after the function that holds them.
const NAMED: [&str; 2] = ["pc", "mepc"];

/// `examination` (`Operation::Examine`'s result) with, beside each
/// examined hart's registers, `functions`: for `pc` and `mepc`, the image
/// and function that hold the address, or `null` when no image of `images`
/// does.
pub(crate) fn named(mut examination: serde_json::Value, images: &[Image]) -> serde_json::Value {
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
                let held = Address::of_field("register", address)
                    .ok()
                    .and_then(|address| {
                        images.iter().find_map(|image| {
                            image.function_at(address).map(|function| {
                                serde_json::json!({ "image": image.label, "function": function.name })
                            })
                        })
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

/// An address of code that a boot tells of the one before it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Told {
    /// Of an instruction.
    At(u32),
    /// Where a call returns to: the instruction behind the call, which a call that never returns has
    /// in the next function.
    Return(u32),
}

/// The addresses of code in `evidence`, each by its name there.
fn addresses(evidence: &BootEvidence) -> Vec<(String, Told)> {
    let mut told = Vec::new();
    match &evidence.end {
        End::Exception(fault) => {
            let trap = &fault.trap;
            if let Some(access) = trap.failed_access {
                told.push(("the refused access".to_owned(), Told::At(access)));
            }
            told.push(("mepc".to_owned(), Told::At(trap.mepc)));
            told.push(("ra".to_owned(), Told::Return(trap.ra)));
        }
        End::Panic(panic) => {
            let interrupted = panic.interrupted_pc.map(Told::At);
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
            Stood::At(at) => told.push((format!("hart {hart} stood at"), Told::At(*at))),
            Stood::Locked { first, later } => {
                told.push((format!("hart {hart}'s first mepc"), Told::At(first.mepc)));
                told.push((format!("hart {hart}'s later mepc"), Told::At(later.mepc)));
            }
        }
    }
    told
}

/// Which functions of `images` hold the addresses of code that `evidence` tells, a line each: the
/// name, the image and the distance from the function's start. An address that no image holds says so.
pub(crate) fn told_by(evidence: &BootEvidence, images: &[Image]) -> Vec<String> {
    let lines = addresses(evidence).into_iter().map(|(name, told)| {
        let (address, within) = match told {
            Told::At(at) => (at, at),
            Told::Return(to) => (to, to.wrapping_sub(1)),
        };
        let held = images.iter().find_map(|image| {
            let function = image.function_at(Address::new(within))?;
            let into = address.wrapping_sub(function.start.get());
            Some(format!("{} {}+{into:#x}", image.label, function.name))
        });
        let held = held.unwrap_or_else(|| "no function of the image".to_owned());
        format!("{name} {address:#010x}: {held}")
    });
    lines.collect()
}

#[cfg(test)]
mod tests {
    use oer_protocols_hil_protocol::{ExceptionFault, LockupException, TrapState};

    use super::*;

    fn image() -> Image {
        Image {
            label: "runtime",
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

    #[test]
    fn an_address_at_a_function_s_end_belongs_to_the_next() {
        let image = image();
        assert_eq!(
            image
                .function_at(Address::new(0x4200_0040))
                .map(|function| function.name.as_str()),
            Some("app::wait")
        );
        assert_eq!(image.function_at(Address::new(0x4200_0080)), None);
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
}
