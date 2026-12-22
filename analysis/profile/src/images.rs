//! The functions of the ELF files a hart ran, by address.

use oer_analysis_elf::{Executable, Result, SymbolKind, dwarf::Symbolizer};
use oer_portable_values_address_space::{Address, Image};

use crate::{Code, Site};

/// A function the linker placed.
struct Function {
    start: u64,
    /// Its end; for a symbol without a size the next symbol's start.
    end: u64,
    name: String,
}

/// One ELF file.
struct Linked {
    /// By their start.
    functions: Vec<Function>,
    debug: Symbolizer,
    /// Prefixed to its functions' names: which of several images they are of.
    of: String,
}

/// The ELF files a hart ran: an image, its loader, the chip's ROM.
#[derive(Default)]
pub struct Images(Vec<Linked>);

/// An ELF file to read.
#[derive(Clone, Copy, Debug)]
pub struct NamedImage<'a> {
    /// What its functions are marked with; empty for the image the reader
    /// asks about.
    pub name: &'a str,
    pub elf: &'a [u8],
}

impl Images {
    /// Read `files`. Where two hold an address, the earlier names it.
    ///
    /// # Errors
    ///
    /// A file is no static executable, or its debug information is broken.
    pub fn read(files: &[NamedImage<'_>]) -> Result<Self> {
        files
            .iter()
            .map(|file| {
                Ok(Linked {
                    functions: functions(&Executable::read(file.elf)?),
                    debug: Symbolizer::new(file.elf)?,
                    of: file.name.to_owned(),
                })
            })
            .collect::<Result<_>>()
            .map(Self)
    }
}

fn functions(elf: &Executable<'_>) -> Vec<Function> {
    let mut functions: Vec<_> = elf
        .symbols()
        .filter(|symbol| symbol.defined && symbol.kind == SymbolKind::Text)
        .map(|symbol| Function {
            start: symbol.address,
            end: symbol.address.saturating_add(symbol.size),
            name: symbol.demangled(),
        })
        .collect();
    // Of several names of one address the longest extent stands first, and of
    // equal ones the first name: one address has one function.
    functions.sort_by(|a, b| {
        (a.start, core::cmp::Reverse(a.end), &a.name).cmp(&(
            b.start,
            core::cmp::Reverse(b.end),
            &b.name,
        ))
    });
    functions.dedup_by_key(|function| function.start);
    // Assembly without a size lasts to the next symbol.
    let starts: Vec<_> = functions.iter().skip(1).map(|next| next.start).collect();
    for (function, next) in functions.iter_mut().zip(starts) {
        if function.end == function.start {
            function.end = next;
        }
    }
    functions
}

impl Linked {
    fn function(&self, address: u64) -> Option<&Function> {
        let after = self
            .functions
            .partition_point(|function| function.start <= address);
        self.functions
            .get(after.checked_sub(1)?)
            .filter(|function| address < function.end)
    }
}

impl Code for Images {
    fn at(&self, address: Address<Image>) -> Result<Option<Site>> {
        for image in &self.0 {
            let Some(function) = image.function(u64::from(address.get())) else {
                continue;
            };
            // The innermost first and the function itself last, which the
            // symbol names as the linker does.
            let mut inlined: Vec<_> = image
                .debug
                .frames(address)?
                .into_iter()
                .filter_map(|frame| frame.function)
                .collect();
            inlined.pop();
            inlined.reverse();
            let function = if image.of.is_empty() {
                function.name.clone()
            } else {
                format!("[{}] {}", image.of, function.name)
            };
            return Ok(Some(Site { function, inlined }));
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests;
