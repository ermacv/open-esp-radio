//! The facts of one static RV32 executable that more than one analysis
//! reads: its functions, executable ranges, read-only words, sized data
//! objects, the address uses an `--emit-relocs` link kept and the
//! compiler's jump-table labels. One parse reads them all under the caller's
//! working memory and run control; lookups never parse again.
use crate::code::Function;
use crate::rv32::{self, Role};
use oer_tools_analysis_elf::SymbolKind;
use oer_tools_analysis_riscv_decode::{Address, Image, Offset};
use oer_tools_analysis_riscv_model::*;

pub mod addresses;
use addresses::{AddressUse, FunctionLookup};

pub struct ImageFacts<'a> {
    bytes: &'a [u8],
    file: oer_tools_analysis_elf::Executable<'a>,
    /// The set the file declares it was built for (`Tag_RISCV_arch`), read
    /// once when it is opened, or that it declares none.
    declared: oer_tools_analysis_riscv_decode::FileSet<'a>,
    functions: Vec<Function>,
    executable: Vec<(Address<Image>, Address<Image>)>,
    /// Allocated sections with file contents, neither executable nor
    /// writable unless a read-only window covers them: address, size and
    /// bytes.
    read_only: Vec<(u64, u64, &'a [u8])>,
    /// Sized data objects whose size is a multiple of a word: the first
    /// symbol at each address, by address.
    objects: Vec<(u64, u64)>,
    /// Relocated address words of allocated data: address and the address
    /// it holds, by address.
    words: Vec<(u32, u32)>,
    /// Relocation-visible address uses, in section/relocation order. Each
    /// identity and function relation belongs to this ELF alone.
    address_uses: Vec<AddressUse<'a>>,
    /// Starts of the compiler's jump tables (`.LJTI*` labels) and the next
    /// symbol of their section or its end, by start.
    jump_tables: Vec<(u32, u32)>,
}

fn invalid(message: impl Into<String>) -> Error {
    Error::new(ErrorCode::Integrity, message)
}

/// Keep the last entry of each run of equal keys in `values`, sorted stably
/// by key: a later fact replaces an earlier one at the same address.
fn last_by_key<K: Ord + Copy, T: Copy>(values: &mut Vec<T>, key: impl Fn(&T) -> K) {
    values.sort_by_key(&key);
    let mut kept = 0;
    for at in 0..values.len() {
        if kept > 0 && key(&values[kept - 1]) == key(&values[at]) {
            values[kept - 1] = values[at];
        } else {
            values[kept] = values[at];
            kept += 1;
        }
    }
    values.truncate(kept);
}

/// The set `file` declares in its build attributes, or that it declares
/// none: what an executable is read by, read where it is opened.
///
/// # Errors
///
/// The attributes do not parse, or their string is no RV32I ISA string:
/// the file breaks what it declares.
pub fn declared_set<'a>(
    file: &oer_tools_analysis_elf::Contents<'a>,
) -> Result<oer_tools_analysis_riscv_decode::FileSet<'a>> {
    let string = match crate::attributes::architecture(file) {
        Ok(crate::attributes::Architecture::Declared(string)) => Some(string),
        Ok(crate::attributes::Architecture::Undeclared) => None,
        Err(error) => {
            return Err(Error::new(
                ErrorCode::Integrity,
                format!("its build attributes: {error}"),
            ));
        }
    };
    oer_tools_analysis_riscv_decode::FileSet::read(string).map_err(|error| {
        Error::new(
            ErrorCode::Integrity,
            format!("its declared architecture {string:?}: {error:?}"),
        )
    })
}

impl<'a> ImageFacts<'a> {
    /// Read the facts of the static little-endian RV32 executable `bytes`,
    /// whose sections inside the caller's `read_only` windows hold constants
    /// whatever their flags say.
    pub fn new(bytes: &'a [u8], read_only: &[ReadOnlyWindow], c: &mut Work) -> Result<Self> {
        c.bytes(bytes.len())?;
        let file = rv32::executable(bytes)
            .map_err(|_| invalid("a static little-endian RV32 executable is required"))?;
        // One step a symbol: `functions` grows by at most one entry and one
        // name each.
        for _ in file.symbols() {
            c.checkpoint(1)?;
        }
        let functions =
            crate::code::functions(&file).map_err(|error| invalid(error.to_string()))?;
        let declared = declared_set(file.contents())?;
        let mut facts = Self {
            declared,
            functions,
            executable: Vec::new(),
            read_only: Vec::new(),
            objects: Vec::new(),
            words: Vec::new(),
            address_uses: Vec::new(),
            jump_tables: Vec::new(),
            bytes,
            file,
        };
        facts.sections(read_only, c)?;
        facts.symbols(c)?;
        Ok(facts)
    }

    /// Executable ranges, read-only sections, address uses and checked words.
    fn sections(&mut self, read_only: &[ReadOnlyWindow], c: &mut Work) -> Result<()> {
        let file = &self.file;
        let lookup = FunctionLookup::new(&self.functions, c)?;
        for section in file.sections() {
            c.checkpoint(1)?;
            if section.executable {
                let start = Address::of_field("section address", section.address)
                    .map_err(|_| invalid("section beyond RV32"))?;
                let end = Address::of_field("section end", section.address + section.size)
                    .map_err(|_| invalid("section beyond RV32"))?;
                self.executable.push((start, end));
            }
            if section.allocated
                && !section.executable
                && (!section.writable
                    || ReadOnlyWindow::cover(
                        read_only,
                        section.address,
                        Offset::of_field("section size", section.size)
                            .map_err(|_| invalid("section beyond RV32"))?,
                    ))
            {
                self.read_only
                    .push((section.address, section.size, section.data));
            }
            if !section.allocated {
                continue;
            }
            let relocations = file
                .relocations(section.index)
                .map_err(|error| invalid(error.to_string()))?;
            for relocation in relocations {
                c.checkpoint(1)?;
                let role = rv32::kind(relocation.r_type).role;
                if role == Role::Hint || rv32::transfers(relocation.r_type) {
                    continue;
                }
                let address_use = AddressUse::new(file, relocation, &lookup, c)?;
                let value = address_use.value;
                self.address_uses.push(address_use);
                if section.executable || section.data.is_empty() || role != Role::Word {
                    continue;
                }
                // Keep the existing relocated-word integrity contract. The
                // broader address-use index does not prove word contents.
                let target = value.elf_value()?;
                let target =
                    u32::try_from(target).map_err(|_| invalid("relocation target beyond RV32"))?;
                let address =
                    u32::try_from(relocation.at).map_err(|_| invalid("relocation beyond RV32"))?;
                let held = section.word(relocation.at).ok_or_else(|| {
                    invalid(format!("relocation at {address:#010x} outside its section"))
                })?;
                if held != target {
                    return Err(invalid(format!(
                        "relocation at {address:#010x} names {target:#010x}, the word holds {held:#010x}"
                    )));
                }
                self.words.push((address, target));
            }
        }
        c.checkpoint(self.words.len() as u64)?;
        last_by_key(&mut self.words, |&(address, _)| address);
        Ok(())
    }

    /// Sized data objects and jump-table labels.
    fn symbols(&mut self, c: &mut Work) -> Result<()> {
        let file = &self.file;
        // Every symbol address of each section, to find where a table ends.
        let mut addresses: Vec<(oer_tools_analysis_elf::SectionIndex, u64)> = Vec::new();
        for symbol in file.symbols() {
            c.checkpoint(1)?;
            if let Some(index) = symbol.section {
                addresses.push((index, symbol.address));
            }
            if symbol.kind == SymbolKind::Data && symbol.size > 0 && symbol.size % 4 == 0 {
                self.objects.push((symbol.address, symbol.size));
            }
        }
        c.checkpoint((addresses.len() + self.objects.len()) as u64)?;
        addresses.sort_unstable();
        // The first symbol at an address names its object.
        self.objects.sort_by_key(|&(address, _)| address);
        let mut kept = 0;
        for at in 0..self.objects.len() {
            if kept == 0 || self.objects[kept - 1].0 != self.objects[at].0 {
                self.objects[kept] = self.objects[at];
                kept += 1;
            }
        }
        self.objects.truncate(kept);
        for symbol in file.symbols() {
            c.checkpoint(1)?;
            if !symbol.name.starts_with(".LJTI") {
                continue;
            }
            let start = symbol.address;
            let Some(index) = symbol.section else {
                continue;
            };
            let Ok(section) = file.section(index) else {
                continue;
            };
            let after = addresses.partition_point(|&entry| entry <= (index, start));
            let next = addresses
                .get(after)
                .filter(|&&(other, _)| other == index)
                .map_or(section.address + section.size, |&(_, address)| address);
            let (Ok(start), Ok(next)) = (u32::try_from(start), u32::try_from(next)) else {
                continue;
            };
            self.jump_tables.push((start, next));
        }
        c.checkpoint(self.jump_tables.len() as u64)?;
        last_by_key(&mut self.jump_tables, |&(start, _)| start);
        Ok(())
    }

    /// The file's bytes.
    /// The set the file declares, or that it declares none.
    pub const fn declared(&self) -> oer_tools_analysis_riscv_decode::FileSet<'a> {
        self.declared
    }

    pub fn bytes(&self) -> &'a [u8] {
        self.bytes
    }

    /// The parsed file.
    pub fn file(&self) -> &oer_tools_analysis_elf::Executable<'a> {
        &self.file
    }

    /// The defined code symbols as functions, ascending by address
    /// ([`oer_tools_analysis_elf::Elf::functions`]).
    pub fn functions(&self) -> &[Function] {
        &self.functions
    }

    /// Address ranges of the executable sections.
    pub fn executable_ranges(&self) -> &[(Address<Image>, Address<Image>)] {
        &self.executable
    }

    /// The little-endian word at `address` of an allocated section with file
    /// contents that is neither writable nor executable, such as `.rodata`,
    /// or writable and covered whole by a read-only window given to
    /// [`ImageFacts::new`], such as a flash window's constants a loader maps
    /// for reading: code loaded into
    /// RAM may hold tables the program rewrites, such as a vector table in an
    /// `AX` section.
    pub fn read_only_word(&self, address: Address<Image>) -> Option<u32> {
        let address = u64::from(address.get());
        self.read_only.iter().find_map(|&(start, size, data)| {
            if address < start || address + 4 > start + size {
                return None;
            }
            let at = usize::try_from(address - start).ok()?;
            let bytes = data.get(at..at + 4)?;
            Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
        })
    }

    /// The size of the sized data object at `address` whose size is a
    /// multiple of a word.
    pub fn data_object(&self, address: Address<Image>) -> Option<u64> {
        let address = u64::from(address.get());
        let at = self
            .objects
            .binary_search_by_key(&address, |&(start, _)| start)
            .ok()?;
        Some(self.objects[at].1)
    }

    /// Every relocated word: its address and the address it holds,
    /// ascending by address.
    pub fn words(&self) -> impl Iterator<Item = (Address<Image>, Address<Image>)> + '_ {
        self.words
            .iter()
            .map(|&(at, holds)| (Address::new(at), Address::new(holds)))
    }

    /// Every non-transfer, non-hint relocation in allocated code or data.
    /// Unknown roles, undefined symbols and unsupported targets stay visible.
    /// These structural observations alone prove neither type preservation
    /// nor completeness of a callback's provenance.
    pub fn address_uses(&self) -> &[AddressUse<'a>] {
        &self.address_uses
    }

    /// The address the relocated word at `address` holds, if a relocation
    /// names it.
    pub fn word(&self, address: Address<Image>) -> Option<u32> {
        let at = self
            .words
            .binary_search_by_key(&address.get(), |&(at, _)| at)
            .ok()?;
        Some(self.words[at].1)
    }

    /// The start of every jump table the compiler labelled.
    pub fn jump_table_starts(&self) -> impl Iterator<Item = Address<Image>> + '_ {
        self.jump_tables
            .iter()
            .map(|&(start, _)| Address::new(start))
    }

    /// Whether the compiler labelled a jump table at `base`.
    pub fn is_jump_table(&self, base: Address<Image>) -> bool {
        self.jump_tables
            .binary_search_by_key(&base.get(), |&(start, _)| start)
            .is_ok()
    }

    /// The entries of the jump table the compiler labelled at `base`: its
    /// relocated words up to the first word without one or the next symbol.
    pub fn jump_table(&self, start: Address<Image>) -> Option<impl Iterator<Item = u32> + '_> {
        let base = start.get();
        let at = self
            .jump_tables
            .binary_search_by_key(&base, |&(start, _)| start)
            .ok()?;
        let end = self.jump_tables[at].1;
        let first = self.words.partition_point(|&(address, _)| address < base);
        let entries = self.words[first..]
            .iter()
            .zip((base..end).step_by(4))
            .take_while(|&(&(address, _), expected)| address == expected)
            .map(|(&(_, holds), _)| holds);
        (self.word(start).is_some() && base < end).then_some(entries)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{A, PF_R, PF_W, W, image};

    /// The read-only word at 0x3000 of an image whose one data section
    /// there has `flags`, under `windows`.
    fn word(flags: u32, windows: &[ReadOnlyWindow]) -> Option<u32> {
        let bytes = image(
            &[(0x3000, 0, 8, 8, PF_R | PF_W)],
            None,
            &[(1, flags, 0x3000, 0, 8)],
            &[0x11, 0x22, 0x33, 0x44, 0, 0, 0, 0],
        );
        let facts = ImageFacts::new(&bytes, windows, &mut Work::new(u64::MAX)).unwrap();
        facts.read_only_word(Address::new(0x3000))
    }

    #[test]
    fn a_writable_section_is_read_only_only_inside_a_window_covering_it() {
        assert_eq!(word(A, &[]), Some(0x4433_2211));
        assert_eq!(word(A | W, &[]), None);
        let window = |length| ReadOnlyWindow {
            start: 0x3000,
            length,
        };
        assert_eq!(word(A | W, &[window(0x1000)]), Some(0x4433_2211));
        // A window covering part of the section leaves it writable.
        assert_eq!(word(A | W, &[window(4)]), None);
    }

    /// The bytes of an attributes section declaring `isa`, as LLVM writes
    /// it.
    fn attributes(isa: &str) -> Vec<u8> {
        let mut tags = vec![5];
        tags.extend_from_slice(isa.as_bytes());
        tags.push(0);
        let mut file = vec![1];
        file.extend_from_slice(&u32::try_from(tags.len() + 5).unwrap().to_le_bytes());
        file.extend_from_slice(&tags);
        let mut vendor = b"riscv\0".to_vec();
        vendor.extend_from_slice(&file);
        let mut data = vec![b'A'];
        data.extend_from_slice(&u32::try_from(vendor.len() + 4).unwrap().to_le_bytes());
        data.extend_from_slice(&vendor);
        data
    }

    /// An image with one data section, declaring `isa`, or none.
    fn declaring(isa: Option<&str>) -> Vec<u8> {
        let mut payload = vec![0x11, 0x22, 0x33, 0x44, 0, 0, 0, 0];
        let mut parts = vec![(1, A, 0x3000, 0, 8)];
        if let Some(isa) = isa {
            let section = attributes(isa);
            parts.push((0x7000_0003, 0, 0, 8, section.len() as u32));
            payload.extend(section);
        }
        image(&[(0x3000, 0, 8, 8, PF_R | PF_W)], None, &parts, &payload)
    }

    #[test]
    fn the_set_an_image_declares_is_read_when_it_is_opened() {
        fn open(bytes: &[u8]) -> Result<oer_tools_analysis_riscv_decode::FileSet<'_>> {
            ImageFacts::new(bytes, &[], &mut Work::new(u64::MAX)).map(|facts| facts.declared())
        }
        let declared = declaring(Some("rv32imc"));
        match open(&declared).unwrap() {
            oer_tools_analysis_riscv_decode::FileSet::Declared(declared) => {
                assert!(
                    declared
                        .set
                        .contains(oer_tools_analysis_riscv_decode::Extension::M)
                );
                assert!(
                    !declared
                        .set
                        .contains(oer_tools_analysis_riscv_decode::Extension::F)
                );
            }
            oer_tools_analysis_riscv_decode::FileSet::Undeclared => panic!("it declares a set"),
        }
        assert_eq!(
            open(&declaring(None)).unwrap(),
            oer_tools_analysis_riscv_decode::FileSet::Undeclared
        );
        // A string of another base breaks what the file declares.
        let error = open(&declaring(Some("rv64imc"))).unwrap_err();
        assert_eq!(error.code, ErrorCode::Integrity);
    }
}
