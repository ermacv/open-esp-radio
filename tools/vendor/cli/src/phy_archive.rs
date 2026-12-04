//! The source-only PHY archive's policy over its compiled symbols, run as a
//! process (`cargo vendor-check phy-archive RLIB`). ELF is read natively; LLVM bitcode members
//! use the llvm-nm shipped with the active Rust toolchain.
#![forbid(unsafe_code)]

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
use oer_tools_analysis_elf::{NotObject, Reason};
use oer_tools_os_process as process;
use oer_tools_repository_checkout::Checkout;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

#[cfg(test)]
mod tests;

#[derive(Default)]
struct Symbols {
    defined: BTreeSet<String>,
    undefined: BTreeSet<String>,
}

/// Audit the PHY archive at `path`, whose source-only code may call into
/// the crates `sources` (by crate name); fails naming the first symbol
/// outside the policy. `llvm-nm` starts under `parent`.
pub fn audit_phy(
    parent: oer_tools_os_process::Parent,
    ctx: &Checkout,
    path: &Path,
    sources: &[String],
) -> Result<()> {
    let bytes = std::fs::read(path)
        .map_err(|error| format!("cannot read PHY archive {}: {error}", path.display()))?;
    let symbols = archive_symbols(parent, ctx, &bytes)?;
    check_symbols(&symbols, sources)?;
    println!("source-only PHY archive symbols passed: {}", path.display());
    Ok(())
}

fn archive_symbols(
    parent: oer_tools_os_process::Parent,
    ctx: &Checkout,
    bytes: &[u8],
) -> Result<Symbols> {
    let members = oer_tools_analysis_elf::objects(bytes)
        .map_err(|error| format!("PHY archive must contain its own members: {error}"))?;
    let mut symbols = Symbols::default();
    let mut code_members = 0;
    let mut llvm_nm = None;
    let temporary = tempfile::tempdir()?;
    for member in members {
        let (index, metadata) = match &member {
            Ok(object) => (object.index, is_metadata(&object.member)),
            Err(not) => (not.index, is_metadata(&not.member)),
        };
        match member {
            Ok(object) => elf_symbols(&object.elf, &mut symbols, !metadata)
                .map_err(|error| format!("invalid ELF member {}: {error}", object.member))?,
            Err(not) => {
                let data = bitcode(&not)?;
                let tool = match &llvm_nm {
                    Some(tool) => tool,
                    None => llvm_nm.insert(matched_llvm_nm(parent)?),
                };
                // Never interpret archive names as extraction paths.
                let input = temporary.path().join(format!("member-{index}.bc"));
                std::fs::write(&input, data)?;
                bitcode_symbols(parent, ctx, tool, &input, &mut symbols).map_err(|error| {
                    format!("cannot inspect bitcode member {}: {error}", not.member)
                })?;
            }
        }
        if !metadata {
            code_members += 1;
        }
    }
    if code_members == 0 {
        return Err("PHY archive contains no compiled code members".into());
    }
    Ok(symbols)
}

/// Whether the member `name` is the rlib's Rust metadata, which needs no
/// symbol table.
fn is_metadata(name: &str) -> bool {
    matches!(name, "lib.rmeta" | "lib.rmeta-link")
}

/// What the audit does with a member that is no ELF object: a bitcode
/// member's bytes go to `llvm-nm`; every other member is refused by name,
/// since no symbol of it is assumed absent.
fn bitcode<'data>(not: &NotObject<'data>) -> std::result::Result<&'data [u8], String> {
    match not.reason {
        Reason::Bitcode(data) => Ok(data),
        Reason::NotElf | Reason::Thin | Reason::Malformed(_) | Reason::Unreadable(_) => Err(
            format!("PHY archive member {not}; no symbols were assumed absent"),
        ),
    }
}

fn elf_symbols(
    file: &oer_tools_analysis_elf::Elf<'_>,
    symbols: &mut Symbols,
    require_table: bool,
) -> Result<()> {
    if !file.is_relocatable() {
        return Err("expected a relocatable ELF archive member".into());
    }
    if require_table && !file.has_symbol_table() {
        return Err(
            "compiled ELF member has no symbol table; external references cannot be audited".into(),
        );
    }
    for symbol in file.symbols() {
        if matches!(
            symbol.kind,
            oer_tools_analysis_elf::SymbolKind::File | oer_tools_analysis_elf::SymbolKind::Section
        ) || symbol.name.is_empty()
        {
            continue;
        }
        if symbol.defined {
            symbols.defined.insert(symbol.name.to_owned());
        } else {
            symbols.undefined.insert(symbol.name.to_owned());
        }
    }
    Ok(())
}

/// The `llvm-nm` of the active Rust toolchain: an LLVM on `PATH` need not
/// read the compiler's bitcode.
fn matched_llvm_nm(parent: oer_tools_os_process::Parent) -> Result<PathBuf> {
    Ok(oer_tools_repository_toolchain::program(
        parent,
        oer_tools_repository_toolchain::Tool::LlvmNm,
    )?
    .into())
}

fn bitcode_symbols(
    parent: oer_tools_os_process::Parent,
    ctx: &Checkout,
    tool: &Path,
    input: &Path,
    symbols: &mut Symbols,
) -> Result<()> {
    for (mode, destination) in [
        ("--defined-only", &mut symbols.defined),
        ("--undefined-only", &mut symbols.undefined),
    ] {
        let output = process::capture(
            parent,
            ctx.command(tool)
                .args([mode, "--just-symbol-name", "--no-demangle"])
                .arg(input),
        )?;
        // llvm-nm can emit a diagnostic even with a successful status. Do not
        // accept incomplete observations or silently discard unknown warnings.
        if !output.stderr.is_empty() {
            return Err(format!(
                "llvm-nm reported: {}",
                String::from_utf8_lossy(&output.stderr)
            )
            .into());
        }
        parse_nm_names(&String::from_utf8(output.stdout)?, destination)?;
    }
    Ok(())
}

fn parse_nm_names(text: &str, destination: &mut BTreeSet<String>) -> Result<()> {
    for line in text.lines() {
        if line.is_empty() {
            continue;
        }
        if line.chars().any(char::is_whitespace) || line.ends_with(':') {
            return Err(format!("malformed llvm-nm symbol record: {line:?}").into());
        }
        destination.insert(line.to_owned());
    }
    Ok(())
}

fn check_symbols(symbols: &Symbols, sources: &[String]) -> Result<()> {
    for raw in symbols.defined.union(&symbols.undefined) {
        if forbidden_radio_symbol(raw) {
            return Err(
                format!("radio ROM/vendor ABI symbol survived source-only build: {raw}").into(),
            );
        }
    }
    for raw in symbols.undefined.difference(&symbols.defined) {
        let demangled = oer_tools_analysis_elf::demangle(raw);
        if !allowed_external(&demangled, sources) {
            return Err(format!(
                "unexpected external symbol in source-only radio rlib: {demangled}"
            )
            .into());
        }
    }
    Ok(())
}

/// Whether `symbol` lies in one of the `sources` crates or `core::fmt`.
fn source_namespace(symbol: &str, sources: &[String]) -> bool {
    symbol.starts_with("core::fmt::")
        || sources.iter().any(|source| {
            symbol
                .strip_prefix(source.as_str())
                .is_some_and(|rest| rest.starts_with("::"))
        })
}

fn allowed_external(symbol: &str, sources: &[String]) -> bool {
    if source_namespace(symbol, sources)
        || matches!(
            symbol,
            "__divdi3" | "__udivdi3" | "memcmp" | "memcpy" | "memmove" | "memset"
        )
    {
        return true;
    }
    if let Some(subject) = symbol.strip_prefix('<') {
        let subject = subject
            .split_once(">::")
            .map_or(subject, |(subject, _)| subject);
        let trait_name = subject
            .rsplit_once(" as ")
            .map_or(subject, |(_, name)| name);
        if source_namespace(subject, sources) || source_namespace(trait_name, sources) {
            return true;
        }
    }
    symbol.starts_with("core::")
        && symbol
            .rsplit("::")
            .next()
            .is_some_and(|leaf| leaf.starts_with("panic") || leaf.starts_with("len_mismatch_fail"))
}

fn forbidden_radio_symbol(symbol: &str) -> bool {
    matches!(
        symbol,
        "phy_wifi_get_tx_gain" | "register_chipv7_phy" | "g_phyFuns" | "phy_param"
    ) || ["esp_wifi_", "pp_", "net80211_"]
        .iter()
        .any(|prefix| symbol.starts_with(prefix))
}
