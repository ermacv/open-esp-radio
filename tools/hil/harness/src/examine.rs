//! What the harness records of a device that stopped answering: whether a
//! console opened anew reaches it, and when it does not, the stand's
//! examination of the board by its JTAG (`Operation::Examine`), each
//! hart's `pc` and `mepc` named by the function of the run's image that
//! holds it.

use oer_tools_analysis_riscv_decode::{Address, Image as Space};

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
            oer_tools_analysis_elf::Executable::read(bytes).map_err(|error| error.to_string())?;
        let functions = executable
            .symbols()
            .filter(|symbol| {
                symbol.defined
                    && symbol.size > 0
                    && symbol.kind == oer_tools_analysis_elf::SymbolKind::Text
            })
            .map(|symbol| {
                Ok(Function {
                    start: Address::of_field("symbol address", symbol.address)?,
                    size: symbol.size,
                    name: symbol.demangled(),
                })
            })
            .collect::<Result<_, oer_tools_analysis_riscv_decode::Wider>>()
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

#[cfg(test)]
mod tests {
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
}
