//! The functions without a body of ours, read in the toolchain's own
//! archives (the taken sidecars' `sysroot_crates`) by their symbols: the
//! inputs of the image's rules on the prebuilt part (rules 2 and 3).
//!
//! A jump, a call or a return is the decoder's answer
//! (`Instruction::flow`), as for the image's sweep; a call or tail call
//! whose `auipc` a relocation names is its transfer. For each function the reading reaches, from the
//! symbols asked for and through the transfers of what it reads, it
//! records:
//! - its indirect sites: a call or jump through a register no relocated
//!   `auipc` set (a table's dispatch among them: no structural check reads
//!   an archive's tables);
//! - its exits: a return through `ra` or through `t0`, the alternate link
//!   register (`ret`, `jr t0`, or `cm.popret`), an indirect jump with its
//!   register, and a tail transfer with its symbol;
//! - whether any of its instructions writes `t0`;
//! - where it returns through `t0` (rule 3's case), every transfer into it
//!   in the archives, with the register the transfer links in (`ra`, `t0`,
//!   or `zero` for a tail);
//! - the offsets the decoder cannot read, from which the function is
//!   unread;
//! - the symbols its transfers lead to, and the functions whose addresses
//!   it makes.
//!
//! A symbol asked for that no archive defines as a function is listed.
//!
//! Of the archives' data it reads the vtables ([`Prebuilt::methods`]): which
//! functions an image holds in them, with the trait method each answers.

use std::collections::{BTreeMap, BTreeSet};

use oer_analysis_elf::{File, Place, Reason, SymbolKind, Target};
use oer_analysis_riscv_decode::{
    Computation, Extensions, Flow, Input, Instruction, Link, Reg, Register, Target as Jump, Value,
    decode,
};
use oer_analysis_riscv_program::rv32::{self, Role};
use serde::{Deserialize, Serialize};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// An indirect jump or call: its offset in the function, its text, the
/// register it jumps through and the one it links in.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct Site {
    pub offset: u64,
    pub text: String,
    pub base: u8,
    pub link: u8,
}

/// A way out of a function.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Exit {
    /// Through `ra`, or `t0` (rule 3 decides whether that is a return).
    Return { offset: u64, register: u8 },
    /// Through another register.
    Jump { offset: u64, register: u8 },
    /// To another function, linking nothing.
    Tail { offset: u64, symbol: String },
}

/// A transfer into a function: the function it leaves and the register it
/// links in.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct Entry {
    pub caller: String,
    pub link: u8,
}

/// One function read in an archive.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Read {
    pub symbol: String,
    pub archive: String,
    pub member: String,
    pub instructions: usize,
    pub indirect: Vec<Site>,
    pub exits: Vec<Exit>,
    pub writes_t0: bool,
    /// Every transfer into it, read where it returns through `t0`.
    pub entries: Vec<Entry>,
    pub transfers: Vec<String>,
    pub addresses: Vec<String>,
    /// Offsets the decoder could not read.
    pub undecoded: Vec<u64>,
}

/// The reading of the archives.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct Prebuilt {
    pub read: Vec<Read>,
    /// Symbols asked for that no archive defines as a function.
    pub missing: Vec<String>,
    /// The functions the archives' data holds in vtables alone.
    pub methods: Vec<Method>,
}

/// A function an archive's vtable holds, and the trait method its symbol
/// names, which is what a call through the vtable calls.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct Method {
    pub symbol: String,
    /// The trait's path and the method's name: `core::fmt::Write::write_str`.
    pub method: String,
}

/// The trait method the symbol of an implementation names
/// (`<T as Trait>::method`), the trait without its arguments; none for any
/// other symbol, a closure's shim among them.
fn trait_method(symbol: &str) -> Option<String> {
    let name = oer_analysis_elf::demangle(symbol);
    let inner = name.strip_prefix('<')?;
    let (mut depth, mut implemented, mut previous) = (0_usize, None, ' ');
    for (at, letter) in inner.char_indices() {
        match letter {
            '<' | '(' | '[' => depth = depth.checked_add(1)?,
            // The arrow of a function's type closes nothing.
            '>' if previous == '-' => {}
            '>' if depth == 0 => {
                let method = inner.get(at..)?.strip_prefix(">::")?;
                let path = inner.get(implemented?..at)?.split('<').next()?;
                let plain = |name: &str| {
                    !name.is_empty()
                        && name
                            .chars()
                            .all(|letter| letter.is_alphanumeric() || letter == '_')
                };
                return (plain(method) && path.split("::").all(plain))
                    .then(|| format!("{path}::{method}"));
            }
            '>' | ')' | ']' => depth = depth.checked_sub(1)?,
            ' ' if depth == 0 && inner.get(at..)?.starts_with(" as ") => {
                implemented = at.checked_add(" as ".len());
            }
            _ => {}
        }
        previous = letter;
    }
    None
}

/// The words before a vtable's methods: its drop glue, size and alignment.
const VTABLE_HEADER_WORDS: usize = 3;

/// A relocation of a code section: where it patches, its type and the
/// symbol it names.
struct Relocation {
    at: u64,
    r_type: u32,
    symbol: String,
}

/// A function of an object: its section, start and size.
struct Function {
    section: oer_analysis_elf::SectionIndex,
    start: u64,
    size: u64,
}

/// One object of an archive, read once.
struct Object<'data> {
    /// The set the object declares it was built for, its code read by it;
    /// none where it declares none, and then no instruction of it is read.
    declared: Option<Extensions>,
    archive: String,
    member: String,
    elf: oer_analysis_elf::Object<'data>,
    functions: BTreeMap<String, Function>,
    /// Each code section's relocations, in offset order.
    relocations: BTreeMap<oer_analysis_elf::SectionIndex, Vec<Relocation>>,
    /// The functions its data holds, by whether a vtable's method holds them.
    held: Vec<(String, Holder)>,
}

/// What holds a function's address in an object's data.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Holder {
    /// A method's word of a vtable.
    Vtable,
    /// Any other word: its call's class is not known.
    Word,
}

/// The functions a section of data holds, whose contents are `bytes`. The
/// compiler gives each constant a section of its own: one is a vtable where
/// its words are a drop glue or none, a size and an alignment, which name
/// nothing, and then its methods.
fn held(bytes: &[u8], relocations: &[Relocation]) -> Vec<(String, Holder)> {
    let word = |index: usize| -> Option<u32> {
        let at = index.checked_mul(4)?;
        let bytes = bytes.get(at..at.checked_add(4)?)?;
        Some(u32::from_le_bytes(bytes.try_into().ok()?))
    };
    let header = u64::try_from(VTABLE_HEADER_WORDS * 4).unwrap_or(u64::MAX);
    let vtable = relocations
        .iter()
        .all(|relocation| relocation.at == 0 || relocation.at >= header)
        && word(2).is_some_and(u32::is_power_of_two)
        && bytes.len().is_multiple_of(4);
    relocations
        .iter()
        .filter(|relocation| rv32::kind(relocation.r_type).role == Role::Word)
        .map(|relocation| {
            let holder = if vtable && relocation.at >= header {
                Holder::Vtable
            } else {
                Holder::Word
            };
            (relocation.symbol.clone(), holder)
        })
        .collect()
}

/// A relocation of a call (`auipc`+`jalr`).
fn is_call(r_type: u32) -> bool {
    rv32::kind(r_type).role == Role::Call
}

/// A relocation of a call, a jump or a branch.
fn is_transfer(r_type: u32) -> bool {
    matches!(
        rv32::kind(r_type).role,
        Role::Call | Role::Jump | Role::Branch
    )
}

/// A relocation that makes an address: an upper part, absolute or
/// PC-relative, or a data word.
fn is_address(r_type: u32) -> bool {
    matches!(
        rv32::kind(r_type).role,
        Role::AbsoluteHigh | Role::PcRelativeHigh | Role::Word
    )
}

impl<'data> Object<'data> {
    fn of(archive: &str, member: String, elf: oer_analysis_elf::Object<'data>) -> Result<Self> {
        let contents = elf.contents();
        // The object's own declaration: the link's check holds it within
        // the harts' set (`build/image/checks`, `linker`).
        let declared = match crate::set::declared_set(contents)
            .map_err(|error| format!("{archive}({member}): {error}"))?
        {
            oer_analysis_riscv_decode::FileSet::Declared(declared) => Some(declared.set),
            oer_analysis_riscv_decode::FileSet::Undeclared => None,
        };
        let executable: BTreeSet<oer_analysis_elf::SectionIndex> = contents
            .sections()
            .filter(|section| section.executable)
            .map(|section| section.index)
            .collect();
        let mut functions = BTreeMap::new();
        for symbol in contents.symbols() {
            if let Place::InSection { section, offset } = symbol.place
                && symbol.kind == SymbolKind::Text
                && executable.contains(&section)
            {
                functions.insert(
                    symbol.name.to_owned(),
                    Function {
                        section,
                        start: offset,
                        size: symbol.size,
                    },
                );
            }
        }
        let mut relocations = BTreeMap::new();
        let mut in_data = Vec::new();
        for section in contents.sections().filter(|section| section.allocated) {
            let mut list = Vec::new();
            for relocation in contents.relocations(section.index)? {
                let Target::Symbol(index) = relocation.target else {
                    continue;
                };
                let symbol = contents.symbol_at(index)?;
                let mut name = symbol.name;
                // A section's symbol and an offset name what lies there.
                if name.is_empty()
                    && let Place::InSection { section, offset } = symbol.place
                    && let Some(offset) = offset.checked_add_signed(relocation.addend)
                    && let Some((function, _)) = functions.iter().find(|(_, function)| {
                        function.section == section && function.start == offset
                    })
                {
                    name = function;
                }
                list.push(Relocation {
                    at: relocation.offset,
                    r_type: relocation.r_type,
                    symbol: name.to_owned(),
                });
            }
            list.sort_by_key(|relocation| relocation.at);
            if section.executable {
                relocations.insert(section.index, list);
            } else {
                in_data.extend(held(section.data, &list));
            }
        }
        in_data.retain(|(symbol, _)| !symbol.is_empty());
        Ok(Self {
            declared,
            archive: archive.to_owned(),
            member,
            elf,
            functions,
            relocations,
            held: in_data,
        })
    }

    /// The decoded instruction at `offset` of `section`.
    fn instruction(
        &self,
        section: oer_analysis_elf::SectionIndex,
        offset: u64,
    ) -> Option<(Instruction, u64)> {
        let data = self.elf.contents().section(section).ok()?.data;
        let bytes = data.get(usize::try_from(offset).ok()?..)?;
        let decoded = decode(bytes, self.declared?).ok()?;
        Some((
            decoded.instruction(),
            u64::try_from(decoded.length().bytes()).ok()?,
        ))
    }

    /// The function of `section` that holds `offset`.
    fn containing(&self, section: oer_analysis_elf::SectionIndex, offset: u64) -> Option<&str> {
        self.functions
            .iter()
            .find(|(_, function)| {
                function.section == section
                    && function.start <= offset
                    && offset < function.start.saturating_add(function.size.max(1))
            })
            .map(|(name, _)| name.as_str())
    }

    /// Every transfer of this object into `symbol`, with its link register.
    fn entries(&self, symbol: &str) -> Vec<Entry> {
        let mut entries = Vec::new();
        for (&section, relocations) in &self.relocations {
            for relocation in relocations {
                if relocation.symbol != symbol || !is_transfer(relocation.r_type) {
                    continue;
                }
                // A call pair links in its `jalr`, the instruction after the
                // relocated `auipc`; a jump links in itself.
                let linking = if is_call(relocation.r_type) {
                    relocation.at.checked_add(4)
                } else {
                    Some(relocation.at)
                };
                let link = linking.and_then(|at| self.instruction(section, at)).map_or(
                    u8::MAX,
                    |(instruction, _)| match instruction.flow() {
                        Flow::Jump { link, .. } => link.written().unwrap_or(Reg::ZERO).number(),
                        // A branch, a return links nothing.
                        _ => Reg::ZERO.number(),
                    },
                );
                entries.push(Entry {
                    caller: self
                        .containing(section, relocation.at)
                        .unwrap_or_default()
                        .to_owned(),
                    link,
                });
            }
        }
        entries
    }

    /// Read `symbol`, a function of this object.
    fn read(&self, symbol: &str, function: &Function) -> Read {
        let end = function.start.saturating_add(function.size);
        let relocations: Vec<&Relocation> = self
            .relocations
            .get(&function.section)
            .map(|list| {
                list.iter()
                    .filter(|relocation| function.start <= relocation.at && relocation.at < end)
                    .collect()
            })
            .unwrap_or_default();
        let at = |offset: u64| {
            relocations
                .iter()
                .filter(move |relocation| relocation.at == offset)
        };
        let mut read = Read {
            symbol: symbol.to_owned(),
            archive: self.archive.clone(),
            member: self.member.clone(),
            instructions: 0,
            indirect: Vec::new(),
            exits: Vec::new(),
            writes_t0: false,
            entries: Vec::new(),
            transfers: Vec::new(),
            addresses: Vec::new(),
            undecoded: Vec::new(),
        };
        let mut offset = function.start;
        // The `auipc` a relocated call pair begins with: its register.
        let mut pair: Option<Reg> = None;
        while offset < end {
            let Some((instruction, length)) = self.instruction(function.section, offset) else {
                read.undecoded.push(offset - function.start);
                break;
            };
            read.instructions += 1;
            if instruction.writes().contains(Register::Integer(Reg::T0)) {
                read.writes_t0 = true;
            }
            let local = offset - function.start;
            let named = |kind: fn(u32) -> bool| {
                at(offset)
                    .find(|relocation| kind(relocation.r_type))
                    .map(|relocation| relocation.symbol.clone())
            };
            // The register a jump through a register reads, with what it
            // links: a return links nothing. A `jalr` reads its base before
            // it writes its link; a returning `cm.popret` loads `ra` first,
            // so no earlier value of it is its target.
            let flow = instruction.flow();
            let through = match flow {
                Flow::Return { through }
                    if !instruction.writes().contains(Register::Integer(through)) =>
                {
                    Some((through, Link::Nothing))
                }
                Flow::Jump {
                    target: Jump::Indirect { base, .. },
                    link,
                } => Some((base, link)),
                _ => None,
            };
            match through {
                // A relocated call pair's `jalr`: its transfer is the
                // `auipc`'s.
                Some((base, link)) if pair == Some(base) => {
                    if link == Link::Nothing {
                        let symbol = relocations
                            .iter()
                            .rev()
                            .find(|relocation| relocation.at < offset)
                            .map(|relocation| relocation.symbol.clone())
                            .unwrap_or_default();
                        read.exits.push(Exit::Tail {
                            offset: local,
                            symbol,
                        });
                    }
                }
                _ => match flow {
                    Flow::Return { through } => read.exits.push(Exit::Return {
                        offset: local,
                        register: through.number(),
                    }),
                    Flow::Jump {
                        target: Jump::Indirect { base, .. },
                        link,
                    } => {
                        read.indirect.push(Site {
                            offset: local,
                            text: instruction.to_string(),
                            base: base.number(),
                            link: link.written().unwrap_or(Reg::ZERO).number(),
                        });
                        if link == Link::Nothing {
                            read.exits.push(Exit::Jump {
                                offset: local,
                                register: base.number(),
                            });
                        }
                    }
                    Flow::Jump {
                        target: Jump::Direct { .. },
                        link: Link::Nothing,
                    } => {
                        if let Some(symbol) = named(is_transfer)
                            && symbol != read.symbol
                        {
                            read.exits.push(Exit::Tail {
                                offset: local,
                                symbol,
                            });
                        }
                    }
                    Flow::Next
                    | Flow::Branch { .. }
                    | Flow::Jump {
                        target: Jump::Direct { .. },
                        ..
                    }
                    | Flow::TrapReturn(_)
                    | Flow::Trap(_) => {}
                },
            }
            // The `auipc` of a relocated call pair: its register, for the
            // next instruction alone.
            pair = match instruction.value() {
                Value::One(Computation {
                    dest,
                    left: Input::Pc,
                    ..
                }) => at(offset)
                    .any(|relocation| is_call(relocation.r_type))
                    .then_some(dest),
                Value::None | Value::One(_) | Value::Two(..) => None,
            };
            offset = offset.saturating_add(length);
        }
        let mut transfers = BTreeSet::new();
        let mut addresses = BTreeSet::new();
        for relocation in &relocations {
            if relocation.symbol.starts_with(".L") || relocation.symbol == read.symbol {
                continue;
            }
            if is_transfer(relocation.r_type) {
                transfers.insert(relocation.symbol.clone());
            } else if is_address(relocation.r_type) {
                addresses.insert(relocation.symbol.clone());
            } else {
                // A low part, a difference or a hint names no new target.
            }
        }
        read.transfers = transfers.into_iter().collect();
        read.addresses = addresses.into_iter().collect();
        read
    }
}

/// Read every function `wanted` names in `archives` (each `(crate, bytes)`),
/// and every function of the archives their transfers lead to.
pub fn read(archives: &[(String, Vec<u8>)], wanted: &BTreeSet<String>) -> Result<Prebuilt> {
    let mut objects_read = Vec::new();
    for (name, bytes) in archives {
        match File::read(bytes)? {
            File::Archive(archive) => {
                for member in archive.members() {
                    match member {
                        Ok(member) => {
                            objects_read.push(Object::of(name, member.name, member.object)?)
                        }
                        // A member of another kind is no prebuilt code: its
                        // addresses are no places in sections.
                        Err(
                            not @ oer_analysis_elf::NotObject {
                                reason: Reason::NotRelocatable(..),
                                ..
                            },
                        ) => {
                            return Err(oer_analysis_elf::Error::from(not).into());
                        }
                        // A member that is no object (the metadata) holds no
                        // code.
                        Err(_) => {}
                    }
                }
            }
            File::Object(object) => {
                objects_read.push(Object::of(name, String::new(), object)?);
            }
            File::Executable(_) => {
                return Err(format!(
                    "{name}: a linked executable, no archive or object of prebuilt code"
                )
                .into());
            }
        }
    }
    let mut prebuilt = Prebuilt::default();
    let mut seen: BTreeSet<String> = wanted.clone();
    let mut work: Vec<String> = wanted.iter().cloned().collect();
    while let Some(symbol) = work.pop() {
        let Some((object, function)) = objects_read.iter().find_map(|object| {
            object
                .functions
                .get(&symbol)
                .map(|function| (object, function))
        }) else {
            prebuilt.missing.push(symbol);
            continue;
        };
        let mut read = object.read(&symbol, function);
        // Rule 3 asks of a return through `t0` who enters the function.
        if read.exits.iter().any(
            |exit| matches!(exit, Exit::Return { register, .. } if *register == Reg::T0.number()),
        ) {
            read.entries = objects_read
                .iter()
                .flat_map(|object| object.entries(&symbol))
                .collect();
            read.entries.sort();
        }
        for transfer in &read.transfers {
            let defined = objects_read
                .iter()
                .any(|object| object.functions.contains_key(transfer));
            if defined && seen.insert(transfer.clone()) {
                work.push(transfer.clone());
            }
        }
        prebuilt.read.push(read);
    }
    prebuilt.methods = methods(&objects_read);
    prebuilt.read.sort_by(|a, b| a.symbol.cmp(&b.symbol));
    prebuilt.missing.sort();
    Ok(prebuilt)
}

/// The functions the `objects`' data holds in vtables and in no other word.
fn methods(objects: &[Object<'_>]) -> Vec<Method> {
    let functions = |holder: Holder| -> BTreeSet<&str> {
        objects
            .iter()
            .flat_map(|object| &object.held)
            .filter(|(_, held)| *held == holder)
            .map(|(symbol, _)| symbol.as_str())
            .collect()
    };
    functions(Holder::Vtable)
        .difference(&functions(Holder::Word))
        .filter_map(|&symbol| {
            Some(Method {
                symbol: symbol.to_owned(),
                method: trait_method(symbol)?,
            })
        })
        .collect()
}

#[cfg(test)]
pub mod tests;
