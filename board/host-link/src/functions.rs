//! Which function of an image holds an address of its code: the one place on the host where it is
//! looked up.

use oer_analysis_elf::{Executable, SymbolKind};
use oer_portable_values_address_space::{Address, Image, Offset, Wider};
use oer_protocols_host_link_line::Code;

use crate::chain::Instructions;

/// One function of an image: its start, its size and its name, demangled.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Function {
    pub start: Address<Image>,
    pub size: Offset,
    pub name: String,
}

/// The functions of one ELF file, by the name that a reader knows it by (`runtime`, `bootstrap`).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Functions {
    pub label: &'static str,
    pub functions: Vec<Function>,
    /// By which the chain of an exception's calls is told; none where they are not read.
    pub instructions: Option<Instructions>,
}

/// A function that holds an address, and which image has it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Holder<'f> {
    pub label: &'static str,
    pub function: &'f Function,
    /// How far behind the function's start the address lies.
    into: u32,
}

impl std::fmt::Display for Holder<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self {
            label,
            function,
            into,
        } = self;
        write!(formatter, "{label} {}+{into:#x}", function.name)
    }
}

impl Functions {
    /// The functions of the static executable `bytes`: every defined text
    /// symbol with a size.
    ///
    /// # Errors
    ///
    /// The bytes are no executable of 32 bits.
    pub fn of_elf(label: &'static str, bytes: &[u8]) -> Result<Self, String> {
        let executable = Executable::read(bytes).map_err(|error| error.to_string())?;
        let functions = executable
            .symbols()
            .filter(|symbol| symbol.defined && symbol.size > 0 && symbol.kind == SymbolKind::Text)
            .map(|symbol| {
                Ok(Function {
                    start: Address::of_field("symbol address", symbol.address)?,
                    size: Offset::of_field("symbol size", symbol.size)?,
                    name: symbol.demangled(),
                })
            })
            .collect::<Result<_, Wider>>()
            .map_err(|error| error.to_string())?;
        Ok(Self {
            label,
            functions,
            instructions: Instructions::of(&executable),
        })
    }

    pub(crate) fn at(&self, address: Address<Image>) -> Option<&Function> {
        self.functions.iter().find(|function| {
            address
                .checked_sub(function.start)
                .is_some_and(|into| into < function.size)
        })
    }
}

/// The function that holds `code`, of the first of `images` that has one there.
///
/// Where a call returns to is looked up by the octet before it: a call that never returns is the last
/// of its function, and what lies behind it is the next one's.
pub fn holder(images: &[Functions], code: Code) -> Option<Holder<'_>> {
    let (address, within) = match code {
        Code::At(at) => (at, at),
        Code::Return(to) => (to, to.wrapping_sub(1)),
    };
    images.iter().find_map(|image| {
        let function = image.at(Address::new(within))?;
        Some(Holder {
            label: image.label,
            function,
            into: address.wrapping_sub(function.start.get()),
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn function(start: u32, name: &str) -> Function {
        Function {
            start: Address::new(start),
            size: Offset::new(0x40),
            name: name.to_owned(),
        }
    }

    #[test]
    fn a_function_holds_its_octets_and_the_return_of_its_last_call() {
        let images = [
            Functions {
                label: "bootstrap",
                functions: vec![function(0x2f00_0000, "boot::go")],
                instructions: None,
            },
            Functions {
                label: "runtime",
                functions: vec![
                    function(0x4200_0000, "app::main"),
                    function(0x4200_0040, "app::wait"),
                ],
                instructions: None,
            },
        ];
        let held = |code| holder(&images, code).map(|holder| holder.to_string());
        let some = |text: &str| Some(text.to_owned());
        assert_eq!(held(Code::At(0x4200_003f)), some("runtime app::main+0x3f"));
        assert_eq!(held(Code::At(0x4200_0040)), some("runtime app::wait+0x0"));
        assert_eq!(
            held(Code::Return(0x4200_0040)),
            some("runtime app::main+0x40")
        );
        assert_eq!(
            held(Code::Return(0x4200_0080)),
            some("runtime app::wait+0x40")
        );
        assert_eq!(held(Code::At(0x4200_0080)), None);
        assert_eq!(held(Code::At(0x2f00_0004)), some("bootstrap boot::go+0x4"));
        assert_eq!(held(Code::Return(0)), None);
    }
}
