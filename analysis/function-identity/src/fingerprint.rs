//! Relocation-normalized fingerprints of RV32 functions.
//!
//! Relocatable objects leave every relocated field unresolved, so identical
//! source produces identical bytes except inside those fields. A function's
//! fingerprint covers its code bytes with exactly the bits each relocation
//! patches cleared ([`oer_analysis_riscv_program::rv32::mask`], the one relocation table),
//! followed by each relocation's type and, for a target inside the
//! function's own section, its offset from the function start. Opcodes,
//! registers and the relocation shape stay significant.
//!
//! External target names enter only the [`Function::named`] fingerprint, so
//! a function whose code is unchanged but whose obfuscated callees were
//! renamed keeps its [`Function::code`] fingerprint.
//!
//! Instructions are split by the RISC-V length encoding (two bytes unless
//! the low two bits are set). Each gives one token of its masked bytes and
//! relocations; the token sequence is the similarity feature of changed
//! functions ([`similarity_ppm`]).
//!
//! A data object ([`Object`]) has the same two fingerprints, over its size, its bytes
//! with the relocated bits cleared, and its relocations: a function's fingerprint holds
//! no constant that the function reads from a table.

use oer_analysis_riscv_program::code::{self, Code, Reference, Site};
use oer_analysis_riscv_program::rv32;
use oer_portable_values_address_space::{Offset, Wider};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

/// Similarity prefilters use runs of this many instruction tokens.
const SHINGLE: usize = 4;

/// One defined function of an archive member or ELF.
#[derive(Clone, Debug)]
pub struct Function {
    /// Archive member, or empty for a standalone ELF.
    pub member: String,
    /// Index of its symbol in the member's static symbol table.
    pub symbol: oer_analysis_elf::SymbolIndex,
    pub name: String,
    /// Its code's extent.
    pub size: Offset,
    /// Code fingerprint: masked bytes and the name-free relocation shape.
    pub code: String,
    /// Code fingerprint plus external relocation target names.
    pub named: String,
    /// One token per instruction, for similarity.
    pub tokens: Vec<u64>,
    /// Named targets of the relocations that may enter another function
    /// (`call`, `jal`, `c.jal`, `c.j`), in body order.
    pub calls: Vec<String>,
}

impl Function {
    /// The fingerprints of one relocatable function.
    ///
    /// # Errors
    ///
    /// [`Wider`]: its code passes the RV32 address space.
    pub fn of(code: &Code<'_>) -> Result<Self, Wider> {
        let size = Offset::of_field("code size", code.bytes.len() as u64)?;
        let mut bytes = code.bytes.to_vec();
        for site in &code.sites {
            rv32::mask(&mut bytes, site.offset, site.r_type);
        }
        // The sites by the byte of the body they stand at.
        let mut by_offset: BTreeMap<usize, Vec<&Site>> = BTreeMap::new();
        for site in &code.sites {
            if let Ok(at) = usize::try_from(site.offset.get()) {
                by_offset.entry(at).or_default().push(site);
            }
        }
        let (mut code_hash, mut named_hash) = (Sha256::new(), Sha256::new());
        let mut tokens = vec![];
        // The offsets of the bytes not yet cut into an instruction.
        let mut offsets = 0..bytes.len();
        let mut rest = bytes.as_slice();
        while let Some(first) = rest.first() {
            let width = if first & 3 == 3 { 4 } else { 2 };
            // A body that ends inside an instruction leaves what it holds of
            // it, which is the last token.
            let (instruction, after) = rest.split_at_checked(width).unwrap_or((rest, &[]));
            // The relocations at this instruction's bytes; most bytes have none.
            let here: Vec<&Site> = offsets
                .by_ref()
                .take(instruction.len())
                .filter_map(|at| by_offset.get(&at))
                .flatten()
                .copied()
                .collect();
            let anonymous = token(instruction, &here, false);
            code_hash.update(anonymous.to_le_bytes());
            named_hash.update(token(instruction, &here, true).to_le_bytes());
            tokens.push(anonymous);
            rest = after;
        }
        let calls = code
            .sites
            .iter()
            .filter(|site| rv32::enters(site.r_type))
            .filter_map(|site| match &site.reference {
                Reference::Symbol(name) => Some(name.clone()),
                _ => None,
            })
            .collect();
        Ok(Self {
            member: code.member.clone(),
            symbol: code.symbol,
            name: code.name.to_owned(),
            size,
            code: hex(code_hash.finalize()),
            named: hex(named_hash.finalize()),
            tokens,
            calls,
        })
    }

    /// Hashed runs of instruction tokens, a cheap similarity prefilter: in
    /// ascending order, each once.
    pub fn shingles(&self) -> Vec<u64> {
        let mut shingles: Vec<u64> = self
            .tokens
            .windows(SHINGLE)
            .map(|window| {
                window
                    .iter()
                    .fold(0xcbf2_9ce4_8422_2325_u64, |hash, token| {
                        (hash ^ token).wrapping_mul(0x0000_0100_0000_01b3)
                    })
            })
            .collect();
        shingles.sort_unstable();
        shingles.dedup();
        shingles
    }
}

/// One defined data object of an archive member or ELF: a table, a constant, a variable.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Object {
    /// Archive member, or empty for a standalone ELF.
    pub member: String,
    pub name: String,
    pub size: Offset,
    /// Its size, its masked bytes and the name-free shape of its relocations.
    pub content: String,
    /// The same, and the names its relocations refer to.
    pub named: String,
}

impl Object {
    /// The fingerprints of one data object. A pointer into the object itself is told by
    /// its offset. One to elsewhere in the section is told as every outside one is: the
    /// objects before it move it.
    pub fn of(object: &code::Object<'_>) -> Self {
        let mut bytes = object.bytes.to_vec();
        for site in &object.sites {
            rv32::mask(&mut bytes, site.offset, site.r_type);
        }
        let print = |named: bool| {
            let mut hash = Sha256::new();
            hash.update(b"object");
            hash.update(object.size.get().to_le_bytes());
            hash.update((bytes.len() as u64).to_le_bytes());
            hash.update(&bytes);
            for site in &object.sites {
                hash.update(site.offset.get().to_le_bytes());
                hash.update(site.r_type.to_le_bytes());
                match &site.reference {
                    Reference::Local(at) if (0..i64::from(object.size.get())).contains(at) => {
                        hash.update(b"own");
                        hash.update(at.to_le_bytes());
                    }
                    Reference::Symbol(name) if named => {
                        hash.update(b"name");
                        hash.update((name.len() as u64).to_le_bytes());
                        hash.update(name.as_bytes());
                    }
                    Reference::Local(_)
                    | Reference::Symbol(_)
                    | Reference::Anonymous
                    | Reference::Other => hash.update(b"external"),
                }
            }
            hex(hash.finalize())
        };
        Self {
            member: object.member.clone(),
            name: object.name.to_owned(),
            size: object.size,
            content: print(false),
            named: print(true),
        }
    }
}

fn hex(digest: impl AsRef<[u8]>) -> String {
    hex::encode(digest)
}

fn token(bytes: &[u8], sites: &[&Site], named: bool) -> u64 {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    for site in sites {
        hasher.update(site.r_type.to_le_bytes());
        match &site.reference {
            Reference::Local(offset) => hasher.update(offset.to_le_bytes()),
            // Every target outside the section is external; only its name,
            // empty for a section or non-symbol target, tells them apart.
            Reference::Symbol(name) if named => hasher.update(name.as_bytes()),
            Reference::Anonymous | Reference::Other if named => {}
            Reference::Symbol(_) | Reference::Anonymous | Reference::Other => {
                hasher.update(b"external")
            }
        }
    }
    let digest: [u8; 32] = hasher.finalize().into();
    let [b0, b1, b2, b3, b4, b5, b6, b7, ..] = digest;
    u64::from_le_bytes([b0, b1, b2, b3, b4, b5, b6, b7])
}

/// Every defined function of an archive's ELF members, or of one ELF.
pub fn functions(bytes: &[u8]) -> oer_analysis_elf::Result<Vec<Function>> {
    Ok(functions_and_symbols(bytes)?.0)
}

/// Every defined data object of an archive's ELF members, or of one ELF.
pub fn objects(bytes: &[u8]) -> oer_analysis_elf::Result<Vec<Object>> {
    let mut found = vec![];
    each_member(bytes, |member, elf| {
        found.extend(code::objects(elf, member)?.iter().map(Object::of));
        Ok(())
    })?;
    Ok(found)
}

/// Every defined function and the name of every symbol the members define
/// (sections and files aside), in one pass over an archive's ELF members or
/// one ELF.
pub fn functions_and_symbols(
    bytes: &[u8],
) -> oer_analysis_elf::Result<(Vec<Function>, BTreeSet<String>)> {
    let mut functions = vec![];
    let mut symbols = BTreeSet::new();
    each_member(bytes, |member, elf| {
        for code in code::code(elf, member)? {
            functions.push(
                Function::of(&code)
                    .map_err(|wider| oer_analysis_elf::Error::new(wider.to_string()))?,
            );
        }
        symbols.extend(
            elf.symbols()
                .filter(|s| {
                    s.defined()
                        && !s.name.is_empty()
                        && !matches!(
                            s.kind,
                            oer_analysis_elf::SymbolKind::Section
                                | oer_analysis_elf::SymbolKind::File
                        )
                })
                .map(|s| s.name.to_owned()),
        );
        Ok(())
    })?;
    Ok((functions, symbols))
}

/// Read an archive's members, or the one file, whichever kind: a pinned ROM is an
/// executable whose symbols are read as an object's are, at their places in their
/// sections.
fn each_member(
    bytes: &[u8],
    mut read: impl FnMut(&str, &oer_analysis_elf::Contents<'_>) -> oer_analysis_elf::Result<()>,
) -> oer_analysis_elf::Result<()> {
    match oer_analysis_elf::File::read(bytes)? {
        oer_analysis_elf::File::Archive(archive) => {
            for member in archive.members() {
                let member = member?;
                read(&member.name, member.object.contents())?;
            }
        }
        oer_analysis_elf::File::Object(object) => read("", object.contents())?,
        oer_analysis_elf::File::Executable(image) => read("", image.contents())?,
    }
    Ok(())
}

/// Parts per million of the longest common token subsequence, relative to
/// both lengths (`2 * common / (left + right)`); one million when both are
/// empty.
pub fn similarity_ppm(left: &[u64], right: &[u64]) -> u32 {
    // One row of the table of common lengths, for the tokens of `left` read
    // so far against every prefix of `right`. A row never falls and rises by
    // one at a time, so it is kept as the columns where it rises: `rises[n]`
    // is the first column of `right` up to which `n` and one more tokens are
    // common. The row's last cell, the common length, is the number of
    // rises.
    let mut rises: Vec<usize> = Vec::new();
    for token in left {
        // The columns that hold this token, the last first: each moves the
        // rise it reaches to itself, and so extends a subsequence of the row
        // above, never one this token has already extended.
        let columns = right.iter().enumerate().rev();
        for (column, _) in columns.filter(|(_, other)| *other == token) {
            let reached = rises.partition_point(|rise| *rise < column);
            match rises.get_mut(reached) {
                Some(rise) => *rise = column,
                // Past every rise: the common length grows by this token.
                None => rises.push(column),
            }
        }
    }
    // In a width that holds the product. Two empty sequences have no
    // quotient: nothing differs, and they are alike.
    let wide = |count: usize| u128::try_from(count).ok();
    wide(rises.len())
        .and_then(|common| common.checked_mul(2_000_000))
        .zip(
            wide(left.len())
                .zip(wide(right.len()))
                .and_then(|(left, right)| left.checked_add(right)),
        )
        .and_then(|(common, total)| common.checked_div(total))
        .and_then(|ppm| u32::try_from(ppm).ok())
        .unwrap_or(1_000_000)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod library_tests {
    use super::*;
    #[test]
    fn fingerprints_keep_lowercase_byte_encoding() {
        assert_eq!(hex([0, 15, 128, 255]), "000f80ff");
    }
}
