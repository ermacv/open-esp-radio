//! The pinned library linked over the pinned ROM (`tasks/603`, "Q4": the
//! pinned toolchain's `rust-lld` and a script this tool writes).
//!
//! The library's outside names are the ROM's, by the ROM ELF's own symbol
//! table, and the three it calls that neither holds ([`OUTSIDE`]), each at
//! an address no segment holds: a call there is the bus's to take, or
//! stops the run at the name. Its sections lie in the internal SRAM from
//! the base the caller gives, and a section the script does not place
//! fails the link.

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    process::Command,
};

use oer_tools_analysis_elf::{Elf, SymbolKind};

/// The names the library calls that neither it nor the ROM defines, each
/// at an address no segment holds.
pub const OUTSIDE: [(&str, u32); 3] = [
    ("phy_printf", 0xfffe_0000),
    ("sprintf", 0xfffe_0010),
    ("rtc_clk_xtal_freq_get", 0xfffe_0020),
];

/// Whether `name` can stand in a linker script unquoted.
fn plain(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The ROM's defined names and their addresses: neither a section's nor
/// a file's.
pub fn defined<'e>(rom: &'e Elf<'_>) -> impl Iterator<Item = (&'e str, u64)> + 'e {
    rom.symbols()
        .filter(|symbol| {
            symbol.defined && !matches!(symbol.kind, SymbolKind::Section | SymbolKind::File)
        })
        .map(|symbol| (symbol.name, symbol.address))
}

/// The script that links the library over the ROM's `names` at `base`,
/// kept alive by `entry`: each name a script can hold provided at its
/// first address (a name given twice keeps its first), each of
/// [`OUTSIDE`] provided, the library's code, constants and data placed
/// from `base` in that order, and its notes and unwind tables discarded.
pub fn script<'n>(names: impl Iterator<Item = (&'n str, u64)>, base: u32, entry: &str) -> String {
    let mut out = String::from(
        "/* Written by cargo vendor-run: the pinned library over the pinned ROM. */\n",
    );
    out.push_str(&format!("ENTRY({entry})\n"));
    let mut given = BTreeSet::new();
    for (name, address) in names {
        if !plain(name) || !given.insert(name) {
            continue;
        }
        out.push_str(&format!("PROVIDE({name} = {address:#010x});\n"));
    }
    for (name, address) in OUTSIDE {
        out.push_str(&format!("PROVIDE({name} = {address:#010x});\n"));
    }
    out.push_str(&format!(
        "SECTIONS {{
  . = {base:#010x};
  .text : {{ *(.text .text.* .iram1 .iram1.*) }}
  .rodata : {{ *(.rodata .rodata.* .srodata .srodata.*) }}
  .data : {{ *(.data .data.* .sdata .sdata.* .dram1 .dram1.*) }}
  .bss : {{ *(.bss .bss.* .sbss .sbss.* COMMON) }}
  .symtab 0 : {{ *(.symtab) }}
  .strtab 0 : {{ *(.strtab) }}
  .shstrtab 0 : {{ *(.shstrtab) }}
  /DISCARD/ : {{ *(.comment) *(.eh_frame) }}
}}\n"
    ));
    out
}

/// Why the link could not be made.
#[derive(Debug)]
pub enum LinkError {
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

/// Link `library` by `script` into `directory` and return the linked
/// file's bytes. The script and the image stay in `directory`, which lies
/// under the checkout's `target/`.
pub fn link(library: &Path, script: &str, directory: &Path) -> Result<Vec<u8>, LinkError> {
    std::fs::create_dir_all(directory)
        .map_err(|error| LinkError::File(directory.to_owned(), error))?;
    let script_path = directory.join("link.ld");
    std::fs::write(&script_path, script)
        .map_err(|error| LinkError::File(script_path.clone(), error))?;
    let image = directory.join("library.elf");
    let output = Command::new(lld()?)
        .args(["-flavor", "gnu", "-m", "elf32lriscv", "--no-relax"])
        .arg("--orphan-handling=error")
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

    #[test]
    fn each_plain_name_is_provided_once_at_its_first_address_and_the_outside_names_after() {
        let script = script(
            [
                ("ets_delay_us", 0x2f80_36b8),
                (".Lanchor", 0x10),
                ("ets_delay_us", 0x2f80_0000),
                ("rom_phyFuns", 0x2f07_fc3c),
            ]
            .into_iter(),
            0x2f00_0000,
            "register_chipv7_phy",
        );
        let provided: Vec<&str> = script
            .lines()
            .filter(|line| line.starts_with("PROVIDE("))
            .collect();
        assert_eq!(
            provided,
            [
                "PROVIDE(ets_delay_us = 0x2f8036b8);",
                "PROVIDE(rom_phyFuns = 0x2f07fc3c);",
                "PROVIDE(phy_printf = 0xfffe0000);",
                "PROVIDE(sprintf = 0xfffe0010);",
                "PROVIDE(rtc_clk_xtal_freq_get = 0xfffe0020);",
            ]
        );
        assert!(script.contains("ENTRY(register_chipv7_phy)\n"));
        assert!(script.contains("  . = 0x2f000000;\n  .text : "));
    }

    #[test]
    fn a_name_the_script_cannot_hold_is_not_plain() {
        assert!(plain("phy_pbus_clear_reg"));
        assert!(plain("_start"));
        assert!(!plain(".Lanchor"));
        assert!(!plain("a$b"));
        assert!(!plain("0x"));
        assert!(!plain(""));
    }
}
