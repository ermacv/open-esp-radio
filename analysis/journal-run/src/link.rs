//! An archive linked over a base image by the pinned toolchain's `rust-lld`
//! and a script this crate writes.
//!
//! The archive's outside names are the base image's, by its ELF's own
//! symbol table, and those the caller gives that neither holds, each at an
//! address no segment holds: a call there is the bus's to take, or stops
//! the run at the name. Where both files define a name the archive's wins,
//! but for the names a script of the base image assigns ([`assigned`]):
//! those are the base image's, as in every link that takes the script. Its sections lie from the base the caller gives,
//! the input families the caller gives beside the toolchain's, and a
//! section the script does not place fails the link.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    process::Command,
};

use oer_analysis_elf::{Executable, LinkedSymbol as Symbol, SymbolKind};
use oer_analysis_riscv_decode::{Base, Extensions, Instruction, Reg, decode};
use oer_portable_values_address_space::{Address, Image};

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

/// A name a linker script assigns, with its address.
type Assignment = (String, u32);

/// The names `script`, a linker script of a base image, assigns outright,
/// each with its address: `name = 0x…;`. A `PROVIDE` yields to an archive's
/// definition and is not among them.
///
/// # Errors
///
/// A statement that is neither.
fn assignments(script: &str) -> Result<Vec<Assignment>, LinkError> {
    let mut code = String::new();
    let mut rest = script;
    while let Some((before, comment)) = rest.split_once("/*") {
        code.push_str(before);
        rest = comment.split_once("*/").map_or("", |(_, after)| after);
    }
    code.push_str(rest);
    // A line's comment, by which the vendor leaves out a name its library
    // patches.
    let code: String = code
        .lines()
        .map(|line| line.split_once("//").map_or(line, |(before, _)| before))
        .collect::<Vec<_>>()
        .join("\n");
    code.split(';')
        .map(str::trim)
        .filter(|statement| !statement.is_empty() && !statement.starts_with("PROVIDE"))
        .map(|statement| {
            statement
                .split_once('=')
                .and_then(|(name, address)| {
                    let digits = address.trim().strip_prefix("0x")?;
                    Some((
                        name.trim().to_owned(),
                        u32::from_str_radix(digits, 16).ok()?,
                    ))
                })
                .filter(|(name, _)| plain(name))
                .ok_or_else(|| LinkError::Statement(statement.to_owned()))
        })
        .collect()
}

/// Whether `address` is `target`'s, or that of a slot whose one
/// instruction, a jump that links nothing, leads there; `code` gives the
/// bytes at an address.
fn leads(address: u32, target: u64, code: impl Fn(u64) -> Option<[u8; 4]>) -> bool {
    u64::from(address) == target
        || code(u64::from(address))
            .and_then(|bytes| decode(&bytes, Extensions::EMPTY).ok())
            .and_then(|decoded| match decoded.instruction() {
                Instruction::I(Base::Jal { offset, dest }) if dest == Reg::ZERO => {
                    Some(address.wrapping_add_signed(offset.as_i32()))
                }
                _ => None,
            })
            .is_some_and(|led| u64::from(led) == target)
}

/// The base image as a script's names are bound to it.
struct Bound<'b, C> {
    /// Its globals, each at its address.
    globals: BTreeMap<&'b str, u64>,
    /// The addresses of its data objects.
    objects: BTreeSet<u64>,
    /// The bytes of its code at an address.
    code: C,
}

impl<C: Fn(u64) -> Option<[u8; 4]>> Bound<'_, C> {
    /// Where `name`, which a script gives `address`, lies in the image: at its global of
    /// that name, if the address leads there; and if it has none, at the data object
    /// that lies at exactly that address, for the vendor renames a pointer in his
    /// scripts and the ROM keeps its old name. A function without its name is none: a
    /// call of it would run code nobody has named.
    fn place(&self, name: &str, address: u32) -> Option<u64> {
        match self.globals.get(name) {
            Some(&target) => leads(address, target, &self.code).then_some(target),
            None => Some(u64::from(address)).filter(|address| self.objects.contains(address)),
        }
    }
}

/// The names the linker `scripts` of the image `base` assign, each at its address in
/// `base`: `base`'s own, whatever an archive linked over it defines. Each is checked:
/// the address a script gives is the global's of that name in `base`, or a slot that
/// jumps to it, or, for a name `base` lacks, that of a data object of `base`. So
/// [`script`] may bind the name to the global itself.
///
/// # Errors
///
/// A statement of a script that cannot be read; a name whose address leads elsewhere,
/// or that `base` does not define and gives no data object at: the script is of another
/// image.
pub fn assigned(
    base: &Executable<'_>,
    scripts: &[&str],
) -> Result<BTreeMap<String, u64>, LinkError> {
    let sections: Vec<_> = base.sections().collect();
    let bound = Bound {
        globals: defined(base).collect(),
        objects: base
            .symbols()
            .filter(|symbol| symbol.defined && symbol.kind == SymbolKind::Data)
            .map(|symbol| symbol.address)
            .collect(),
        code: |address: u64| {
            sections
                .iter()
                .filter(|section| section.executable)
                .find_map(|section| section.word(address))
                .map(u32::to_le_bytes)
        },
    };
    let mut names = BTreeMap::new();
    for script in scripts {
        for (name, address) in assignments(script)? {
            let Some(place) = bound.place(&name, address) else {
                return Err(LinkError::Elsewhere { name, address });
            };
            names.insert(name, place);
        }
    }
    Ok(names)
}

/// The script that links the archive over the base image's global `names` at
/// `base`, kept alive by `entry`: each name of `assigned` ([`assigned`]) at
/// its address whatever the archive defines, those `names` lacks among them, each
/// other name provided at its address where the archive defines none, each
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
    assigned: &BTreeMap<String, u64>,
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
            None if assigned.contains_key(name) => {
                out.push_str(&format!("{name} = {address:#010x};\n"));
            }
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
    // The names that only the image's scripts know; one given from outside is the
    // caller's.
    for (name, address) in assigned {
        let given = given.contains_key(name.as_str());
        if !given && !outside.iter().any(|(outside, _)| outside == name) {
            out.push_str(&format!("{name} = {address:#010x};\n"));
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
    /// A script of the base image holds a statement that assigns no name.
    Statement(String),
    /// A script of the base image assigns a name an address that is not, and
    /// does not lead to, the image's global of that name.
    Elsewhere { name: String, address: u32 },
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
            Self::Statement(statement) => {
                write!(
                    f,
                    "a script of the base image: `{statement}` assigns no name"
                )
            }
            Self::Elsewhere { name, address } => write!(
                f,
                "a script of the base image assigns `{name}` {address:#010x}, which is not the image's `{name}` and does not lead to it"
            ),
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

/// Link `library` by `script`, its `missing` names taken so, and return the linked file's bytes.
/// The link is made in a directory of this process inside `directory`, which lies under the
/// checkout's `target/`, so that runs at the same time do not write one file. The finished script
/// and image are then moved to `directory`, where the last run's stay for a reader.
pub fn link(
    library: &Path,
    script: &str,
    directory: &Path,
    missing: Missing,
) -> Result<Vec<u8>, LinkError> {
    let own = directory.join(std::process::id().to_string());
    std::fs::create_dir_all(&own).map_err(|error| LinkError::File(own.clone(), error))?;
    let linked = link_in(&own, library, script, missing);
    // A refused link has a script and no image.
    for name in [SCRIPT, IMAGE] {
        match std::fs::rename(own.join(name), directory.join(name)) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(LinkError::File(directory.join(name), error));
            }
            Ok(()) | Err(_) => {}
        }
    }
    std::fs::remove_dir(&own).map_err(|error| LinkError::File(own, error))?;
    linked
}

/// The files of a link, by name.
const SCRIPT: &str = "link.ld";
const IMAGE: &str = "library.elf";

/// [`link`] in `own`, which no other process writes.
fn link_in(
    own: &Path,
    library: &Path,
    script: &str,
    missing: Missing,
) -> Result<Vec<u8>, LinkError> {
    let script_path = own.join(SCRIPT);
    std::fs::write(&script_path, script)
        .map_err(|error| LinkError::File(script_path.clone(), error))?;
    let image = own.join(IMAGE);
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
            index: oer_analysis_elf::SymbolIndex::new(0),
            name,
            address: 0x4000_0000,
            size: 0,
            kind,
            defined,
            global,
            weak: false,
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
            &BTreeMap::new(),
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

    /// A name a script of the base image assigns is bound outright: an
    /// archive's own definition does not take it. Every other global yields.
    #[test]
    fn a_name_the_base_s_script_assigns_does_not_yield_to_the_archive() {
        let script = script(
            [("rom_leaf", 0x2f80_1000), ("patched", 0x2f80_2000)].into_iter(),
            &[("rom_leaf".to_owned(), 0x2f80_1000)].into(),
            &[],
            Address::new(0x2f00_0000),
            "entry",
            NONE,
        )
        .unwrap();
        assert!(script.contains("\nrom_leaf = 0x2f801000;\n"), "{script}");
        assert!(
            script.contains("\nPROVIDE(patched = 0x2f802000);\n"),
            "{script}"
        );
    }

    #[test]
    fn a_script_s_assignments_are_read_and_what_yields_or_is_commented_out_is_not() {
        let read = assignments(
            "/* Functions */\nleaf = 0x2f801000;\n/* patched = 0x2f801004; */\n\
             //patched_too = 0x2f801006;\n\
             PROVIDE( given = 0x2f801008 );\ntable = 0x2f07fc3c;\n",
        )
        .unwrap();
        assert_eq!(
            read,
            [
                ("leaf".to_owned(), 0x2f80_1000),
                ("table".to_owned(), 0x2f07_fc3c)
            ]
        );
        for bad in ["leaf = other;", "leaf;", "leaf = 0x10 + 4;", "a.b = 0x10;"] {
            assert!(
                matches!(assignments(bad), Err(LinkError::Statement(_))),
                "{bad}"
            );
        }
    }

    #[test]
    fn an_assigned_address_is_the_global_s_or_a_slot_that_jumps_to_it() {
        // `j +0x10` at 0x1000, `jal ra, +0x10` at 0x1004.
        let code = |address| match address {
            0x1000 => Some(0x0100_006f_u32.to_le_bytes()),
            0x1004 => Some(0x0100_00ef_u32.to_le_bytes()),
            _ => None,
        };
        assert!(leads(0x1000, 0x1010, code));
        assert!(!leads(0x1000, 0x1014, code));
        // A call returns to the slot: no slot's jump.
        assert!(!leads(0x1004, 0x1014, code));
        // Data: the address itself.
        assert!(leads(0x2000, 0x2000, code));
        assert!(!leads(0x2000, 0x2004, code));
    }

    /// The vendor renames a pointer in his scripts, and the ROM keeps its old name.
    #[test]
    fn a_name_the_image_lacks_is_a_data_object_s_at_its_address_and_no_function_s() {
        let image = Bound {
            globals: BTreeMap::from([("old_ptr", 0x2f07_fef8), ("run", 0x2f80_0000)]),
            objects: BTreeSet::from([0x2f07_fef8]),
            code: |_| None,
        };
        assert_eq!(image.place("new_ptr", 0x2f07_fef8), Some(0x2f07_fef8));
        // Beside the object, and at a function.
        assert_eq!(image.place("new_ptr", 0x2f07_fefc), None);
        assert_eq!(image.place("renamed_run", 0x2f80_0000), None);
        // A name the image has is held to its own address, a data object there or not.
        assert_eq!(image.place("run", 0x2f07_fef8), None);
        let assigned = BTreeMap::from([("new_ptr".to_owned(), 0x2f07_fef8)]);
        let script = script(
            [("old_ptr", 0x2f07_fef8)].into_iter(),
            &assigned,
            &[],
            Address::new(0),
            "f",
            NONE,
        )
        .unwrap();
        assert!(
            script.contains("PROVIDE(old_ptr = 0x2f07fef8);\n"),
            "{script}"
        );
        assert!(script.contains("\nnew_ptr = 0x2f07fef8;\n"), "{script}");
        // A name the caller gives stays the caller's.
        let script = super::script(
            core::iter::empty(),
            &assigned,
            &[("new_ptr", Address::new(0xfffe_0000))],
            Address::new(0),
            "f",
            NONE,
        )
        .unwrap();
        assert!(!script.contains("0x2f07fef8"), "{script}");
    }

    #[test]
    fn a_global_at_two_addresses_or_one_a_script_cannot_hold_refuses_the_link() {
        let two = script(
            [("f", 0x10), ("g", 0x20), ("f", 0x14)].into_iter(),
            &BTreeMap::new(),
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
            &BTreeMap::new(),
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
        let with = script(
            core::iter::empty(),
            &BTreeMap::new(),
            &[],
            Address::new(0),
            "f",
            given,
        )
        .unwrap();
        assert!(with.contains("  .text : { *(.text .text.* .iram1 .iram1.*) }\n"));
        assert!(with.contains("  .data : { *(.data .data.* .sdata .sdata.* .dram1 .dram1.*) }\n"));
        let without = script(
            core::iter::empty(),
            &BTreeMap::new(),
            &[],
            Address::new(0),
            "f",
            NONE,
        )
        .unwrap();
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
