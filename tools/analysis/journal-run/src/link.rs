//! An archive linked over a base image by the pinned toolchain's `rust-lld`
//! and a script this crate writes.
//!
//! The archive's outside names are the base image's, by its ELF's own
//! symbol table, and those the caller gives that neither holds, each at an
//! address no segment holds: a call there is the bus's to take, or stops
//! the run at the name. Its sections lie from the base the caller gives,
//! the input families the caller gives beside the toolchain's, and a
//! section the script does not place fails the link.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Command,
};

use oer_portable_address_space::{Address, Image};
use oer_tools_analysis_elf::{Executable, LinkedSymbol as Symbol, SymbolKind};

/// The input section families the script places beside the toolchain's,
/// each as `name name.*`: into the code, and into the data.
#[derive(Clone, Copy, Debug)]
pub struct Families<'f> {
    pub code: &'f [&'f str],
    pub data: &'f [&'f str],
}

/// The input patterns of `families`, each after a space.
fn patterns(families: &[&str]) -> String {
    families
        .iter()
        .map(|family| format!(" {family} {family}.*"))
        .collect()
}

/// Whether `name` can stand in a linker script unquoted.
fn plain(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// A base image's global names and their addresses: an archive's outside
/// name binds to a global, never to a file's static.
pub fn defined<'e>(base: &'e Executable<'_>) -> impl Iterator<Item = (&'e str, u64)> + 'e {
    provided(base.symbols())
}

/// Of `symbols`, the names a script provides: defined, global, and
/// neither a section's nor a file's.
fn provided<'s>(symbols: impl Iterator<Item = Symbol<'s>>) -> impl Iterator<Item = (&'s str, u64)> {
    symbols
        .filter(|symbol| {
            symbol.defined
                && symbol.global
                && !matches!(symbol.kind, SymbolKind::Section | SymbolKind::File)
        })
        .map(|symbol| (symbol.name, symbol.address))
}

/// The script that links the archive over the base image's global `names` at
/// `base`, kept alive by `entry`: each name provided at its address, each
/// of `outside` provided after them, the library's code, constants and
/// data placed from `base` in that order (with `families` beside the
/// toolchain's), and its comments, unwind tables, GNU property notes and
/// RISC-V attributes discarded.
///
/// # Errors
///
/// A name given at two addresses, which the script could bind only by a
/// choice; a name a script cannot hold unquoted.
pub fn script<'n>(
    names: impl Iterator<Item = (&'n str, u64)>,
    outside: &[(&str, Address<Image>)],
    base: Address<Image>,
    entry: &str,
    families: Families<'_>,
) -> Result<String, LinkError> {
    let mut out =
        String::from("/* Written by journal-run: an archive linked over a base image. */\n");
    out.push_str(&format!("ENTRY({entry})\n"));
    let mut given = BTreeMap::new();
    for (name, address) in names {
        if !plain(name) {
            return Err(LinkError::Unscriptable(name.to_owned()));
        }
        match given.insert(name, address) {
            None => out.push_str(&format!("PROVIDE({name} = {address:#010x});\n")),
            Some(earlier) if earlier == address => {}
            Some(earlier) => {
                return Err(LinkError::TwoAddresses {
                    name: name.to_owned(),
                    first: earlier,
                    second: address,
                });
            }
        }
    }
    for &(name, address) in outside {
        out.push_str(&format!("PROVIDE({name} = {address:#010x});\n"));
    }
    let code = patterns(families.code);
    let data = patterns(families.data);
    out.push_str(&format!(
        "SECTIONS {{
  . = {base:#010x};
  .text : {{ *(.text .text.*{code}) }}
  .rodata : {{ *(.rodata .rodata.* .srodata .srodata.*) }}
  .data : {{ *(.data .data.* .sdata .sdata.*{data}) }}
  .bss : {{ *(.bss .bss.* .sbss .sbss.* COMMON) }}
  .symtab 0 : {{ *(.symtab) }}
  .strtab 0 : {{ *(.strtab) }}
  .shstrtab 0 : {{ *(.shstrtab) }}
  /DISCARD/ : {{ *(.comment) *(.eh_frame) *(.note.gnu.property) *(.riscv.attributes) }}
}}\n"
    ));
    Ok(out)
}

/// Why the link could not be made.
#[derive(Debug)]
pub enum LinkError {
    /// The base image gives a global name at two addresses.
    TwoAddresses {
        name: String,
        first: u64,
        second: u64,
    },
    /// The base image gives a global name a linker script cannot hold
    /// unquoted.
    Unscriptable(String),
    /// The pinned toolchain's linker could not be found or started.
    Toolchain(String),
    /// The linker refused, with its own words.
    Refused(String),
    /// A file could not be written or read.
    File(PathBuf, std::io::Error),
}

impl std::fmt::Display for LinkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TwoAddresses {
                name,
                first,
                second,
            } => write!(
                f,
                "the base image gives the global `{name}` two addresses, {first:#010x} and {second:#010x}"
            ),
            Self::Unscriptable(name) => {
                write!(
                    f,
                    "the base image's global `{name}` cannot stand in a linker script"
                )
            }
            Self::Toolchain(why) => write!(f, "the pinned toolchain's rust-lld: {why}"),
            Self::Refused(words) => write!(f, "rust-lld refused the link:\n{words}"),
            Self::File(path, error) => write!(f, "{}: {error}", path.display()),
        }
    }
}

/// The pinned toolchain's `rust-lld`: `rustc`'s sysroot, its host's
/// `bin`.
fn lld() -> Result<PathBuf, LinkError> {
    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let ask = |arguments: &[&str]| -> Result<String, LinkError> {
        let output = Command::new(&rustc)
            .args(arguments)
            .output()
            .map_err(|error| LinkError::Toolchain(error.to_string()))?;
        String::from_utf8(output.stdout)
            .map_err(|error| LinkError::Toolchain(error.to_string()))
            .map(|text| text.trim().to_owned())
    };
    let sysroot = ask(&["--print", "sysroot"])?;
    let version = ask(&["-vV"])?;
    let host = version
        .lines()
        .find_map(|line| line.strip_prefix("host: "))
        .ok_or_else(|| LinkError::Toolchain("rustc names no host".to_owned()))?;
    Ok(PathBuf::from(sysroot)
        .join("lib/rustlib")
        .join(host)
        .join("bin/rust-lld"))
}

/// What a link does with a name neither the archive, nor the base image, nor
/// the caller gives.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Missing {
    /// The link is refused at it.
    Refused,
    /// It stands at address zero, which no segment holds: an access or a call
    /// there stops the run. For a function that reaches no such name, of an
    /// archive whose other functions do.
    AtZero,
}

/// Link `library` by `script` into `directory`, its `missing` names taken so,
/// and return the linked file's bytes. The script and the image stay in `directory`, which lies
/// under the checkout's `target/`.
pub fn link(
    library: &Path,
    script: &str,
    directory: &Path,
    missing: Missing,
) -> Result<Vec<u8>, LinkError> {
    std::fs::create_dir_all(directory)
        .map_err(|error| LinkError::File(directory.to_owned(), error))?;
    let script_path = directory.join("link.ld");
    std::fs::write(&script_path, script)
        .map_err(|error| LinkError::File(script_path.clone(), error))?;
    let image = directory.join("library.elf");
    let output = Command::new(lld()?)
        .args(["-flavor", "gnu", "-m", "elf32lriscv", "--no-relax"])
        .arg("--orphan-handling=error")
        .args(match missing {
            Missing::Refused => None,
            Missing::AtZero => Some("--unresolved-symbols=ignore-all"),
        })
        .arg("-T")
        .arg(&script_path)
        .arg(library)
        .arg("-o")
        .arg(&image)
        .output()
        .map_err(|error| LinkError::Toolchain(error.to_string()))?;
    if !output.status.success() {
        return Err(LinkError::Refused(
            String::from_utf8_lossy(&output.stderr).into_owned(),
        ));
    }
    std::fs::read(&image).map_err(|error| LinkError::File(image, error))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn symbol(name: &str, kind: SymbolKind, defined: bool, global: bool) -> Symbol<'_> {
        Symbol {
            index: oer_tools_analysis_elf::SymbolIndex::new(0),
            name,
            address: 0x4000_0000,
            size: 0,
            kind,
            defined,
            global,
            section: None,
        }
    }

    #[test]
    fn only_a_defined_global_that_is_no_section_or_file_is_provided() {
        let symbols = [
            symbol("kept_text", SymbolKind::Text, true, true),
            symbol("kept_data", SymbolKind::Data, true, true),
            symbol("local", SymbolKind::Text, true, false),
            symbol("undefined", SymbolKind::Text, false, true),
            symbol("section", SymbolKind::Section, true, true),
            symbol("file", SymbolKind::File, true, true),
        ];
        let names: Vec<_> = provided(symbols.into_iter())
            .map(|(name, _)| name)
            .collect();
        assert_eq!(names, ["kept_text", "kept_data"]);
    }

    const NONE: Families<'static> = Families {
        code: &[],
        data: &[],
    };

    #[test]
    fn each_global_is_provided_at_its_address_and_the_outside_names_after() {
        let script = script(
            [
                ("hold_us", 0x2f80_36b8),
                ("hold_us", 0x2f80_36b8),
                ("table", 0x2f07_fc3c),
            ]
            .into_iter(),
            &[
                ("print", Address::new(0xfffe_0000)),
                ("format", Address::new(0xfffe_0010)),
                ("clock_get", Address::new(0xfffe_0020)),
            ],
            Address::new(0x2f00_0000),
            "entry",
            NONE,
        )
        .unwrap();
        let provided: Vec<&str> = script
            .lines()
            .filter(|line| line.starts_with("PROVIDE("))
            .collect();
        assert_eq!(
            provided,
            [
                "PROVIDE(hold_us = 0x2f8036b8);",
                "PROVIDE(table = 0x2f07fc3c);",
                "PROVIDE(print = 0xfffe0000);",
                "PROVIDE(format = 0xfffe0010);",
                "PROVIDE(clock_get = 0xfffe0020);",
            ]
        );
        assert!(script.contains("ENTRY(entry)\n"));
        // What the evaluator does not read is discarded, the GNU property
        // note among it: `--orphan-handling=error` refuses a section the
        // script does not name.
        assert!(
            script.contains("  /DISCARD/ : { *(.comment) *(.eh_frame) *(.note.gnu.property) *(.riscv.attributes) }\n")
        );
        assert!(script.contains("  . = 0x2f000000;\n  .text : "));
    }

    #[test]
    fn a_global_at_two_addresses_or_one_a_script_cannot_hold_refuses_the_link() {
        let two = script(
            [("f", 0x10), ("g", 0x20), ("f", 0x14)].into_iter(),
            &[],
            Address::new(0),
            "f",
            NONE,
        );
        assert!(matches!(
            two,
            Err(LinkError::TwoAddresses { name, first: 0x10, second: 0x14 }) if name == "f"
        ));
        let unscriptable = script(
            [("f", 0x10), (".Lanchor", 0x20)].into_iter(),
            &[],
            Address::new(0),
            "f",
            NONE,
        );
        assert!(matches!(
            unscriptable,
            Err(LinkError::Unscriptable(name)) if name == ".Lanchor"
        ));
    }

    #[test]
    fn the_families_given_are_placed_beside_the_toolchain_s_and_none_is_none() {
        let given = Families {
            code: &[".iram1"],
            data: &[".dram1"],
        };
        let with = script(core::iter::empty(), &[], Address::new(0), "f", given).unwrap();
        assert!(with.contains("  .text : { *(.text .text.* .iram1 .iram1.*) }\n"));
        assert!(with.contains("  .data : { *(.data .data.* .sdata .sdata.* .dram1 .dram1.*) }\n"));
        let without = script(core::iter::empty(), &[], Address::new(0), "f", NONE).unwrap();
        assert!(without.contains("  .text : { *(.text .text.*) }\n"));
        assert!(without.contains("  .data : { *(.data .data.* .sdata .sdata.*) }\n"));
        assert!(without.contains("  .bss : { *(.bss .bss.* .sbss .sbss.* COMMON) }\n"));
    }

    #[test]
    fn a_name_the_script_cannot_hold_is_not_plain() {
        assert!(plain("clear_register"));
        assert!(plain("_start"));
        assert!(!plain(".Lanchor"));
        assert!(!plain("a$b"));
        assert!(!plain("0x"));
        assert!(!plain(""));
    }
}
