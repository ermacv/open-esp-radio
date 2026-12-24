//! A base image as the evaluator's memory, laid out from its ELF by
//! sections, as a startup that copies its data lays it: its code, its
//! constants, and its RAM (each `.data` section's bytes copied to its RAM
//! address, the rest of its RAM zeroed), with the tool's stack below the
//! base image's RAM.
//!
//! An image whose program headers give its RAM data a file size of zero
//! keeps the bytes in the sections, whose flags need not say which are
//! loaded (a `.data` section may carry no `ALLOC`). So each section is placed by
//! its name's family (the toolchain's, and the RAM families the caller
//! gives), and every section that is not placed is named in
//! [`Image::skipped`].
//!
//! An archive linked over the base image (`link`) is laid out the same way, its
//! sections at the addresses its script gave them; the evaluator refuses
//! a layout where two files share an address.

use std::{collections::BTreeMap, fmt};

use oer_analysis_elf::{SectionKind, SymbolKind};
use oer_analysis_riscv_execute::{Contents, Layout, Memory, Segment};
use oer_portable_values_address_space::{Address, Image as Space, Offset};

/// The tool's stack: 64 KiB, eight times a stack of 8 KiB that a base
/// image's own code may assume.
pub const STACK_BYTES: Offset = Offset::new(0x1_0000);

/// One function of a symbol table.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Function {
    pub start: Address<Space>,
    pub end: Address<Space>,
    pub name: String,
}

/// The files laid out: the base image, and the archive linked over it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum File {
    Base,
    Linked,
}

/// Why a RAM image could not be made of a file's RAM sections.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RamError {
    /// The file has no RAM section.
    None,
    /// A section ends past RV32's addresses.
    PastAddresses,
    /// Two sections give the byte at `address` two values.
    TwoValues { address: Address<Space> },
    /// A section's bytes run past its size, from `address`.
    PastSize { address: Address<Space> },
}

/// Why the image could not be laid out.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LoadError {
    /// The file is no RV32 executable.
    Elf {
        file: File,
        error: oer_analysis_elf::Error,
    },
    /// A section's address or size lies past RV32's addresses.
    PastAddresses { file: File, section: String },
    /// The file's RAM sections make no image.
    Ram { file: File, error: RamError },
    /// A file's RAM lies outside the RAM the caller gives.
    OutsideRam {
        file: File,
        base: Address<Space>,
        end: Address<Space>,
    },
    /// The RAM the caller gives has no room for the stack below the base
    /// image's RAM.
    NoRoomForStack,
    /// The segments the evaluator refuses: two files' sections share an
    /// address, or one runs past the address space.
    Layout(Layout),
}

impl fmt::Display for File {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Base => "the base image",
            Self::Linked => "the linked archive",
        })
    }
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Elf { file, error } => write!(f, "{file}: {error}"),
            Self::PastAddresses { file, section } => {
                write!(f, "{file}: {section} lies past RV32's addresses")
            }
            Self::Ram { file, error } => match error {
                RamError::None => write!(f, "{file} has no RAM section"),
                RamError::PastAddresses => {
                    write!(f, "{file}: a RAM section ends past RV32's addresses")
                }
                RamError::TwoValues { address } => {
                    write!(
                        f,
                        "{file}: two RAM sections give {address:#010x} two values"
                    )
                }
                RamError::PastSize { address } => {
                    write!(
                        f,
                        "{file}: a RAM section's bytes pass its size at {address:#010x}"
                    )
                }
            },
            Self::OutsideRam { file, base, end } => write!(
                f,
                "{file}'s RAM {base:#010x}..{end:#010x} lies outside the RAM given"
            ),
            Self::NoRoomForStack => f.write_str("no room for the stack below the base image's RAM"),
            Self::Layout(Layout::Empty { base }) => {
                write!(f, "a section of no bytes at {base:#010x}")
            }
            Self::Layout(Layout::PastAddressSpace { base }) => {
                write!(f, "the section at {base:#010x} runs past the address space")
            }
            Self::Layout(Layout::Overlap { first, second }) => write!(
                f,
                "the sections at {first:#010x} and {second:#010x} share an address"
            ),
        }
    }
}

/// The image laid out for a run.
#[derive(Clone, Debug)]
pub struct Image {
    /// Its code, constants and RAM, and the tool's stack.
    pub memory: Memory,
    /// The top of the tool's stack: the entry's `sp`.
    pub stack_top: Address<Space>,
    /// Each function by its first address.
    functions: BTreeMap<Address<Space>, Function>,
    /// Each data object's first address, by its name.
    objects: BTreeMap<String, Address<Space>>,
    /// The first address of each function the linked archive defines weakly:
    /// another link may give its name another definition.
    weak: Vec<Address<Space>>,
    /// The sections not placed, by name.
    pub skipped: Vec<String>,
}

/// Where a section goes.
enum Place {
    Code,
    ReadOnly,
    Ram,
    Skipped,
}

/// Where section `name` goes: by its flags, the toolchain's families, and
/// the RAM families `ram_families` the caller gives (each a prefix of a
/// section's name).
fn place(name: &str, executable: bool, kind: SectionKind, ram_families: &[&str]) -> Place {
    match kind {
        SectionKind::Program | SectionKind::NoBits if executable => Place::Code,
        SectionKind::Program if name.starts_with(".rodata") || name.starts_with(".srodata") => {
            Place::ReadOnly
        }
        SectionKind::Program | SectionKind::NoBits
            if name.starts_with(".data")
                || name.starts_with(".sdata")
                || name.starts_with(".bss")
                || name.starts_with(".sbss")
                || ram_families.iter().any(|family| name.starts_with(family)) =>
        {
            Place::Ram
        }
        _ => Place::Skipped,
    }
}

/// One file's part of the image.
struct Placed {
    segments: Vec<Segment>,
    /// The first address of each function it defines weakly.
    weak: Vec<Address<Space>>,
    /// Its RAM's base and end.
    ram: (Address<Space>, Address<Space>),
}

/// Lay out `file`'s sections, its RAM within `ram`; its functions go to
/// `functions`, its data objects to `objects`, its sections not placed to
/// `skipped`.
fn lay_out(
    file: File,
    bytes: &[u8],
    ram: (Address<Space>, Address<Space>),
    ram_families: &[&str],
    functions: &mut BTreeMap<Address<Space>, Function>,
    objects: &mut BTreeMap<String, Address<Space>>,
    skipped: &mut Vec<String>,
) -> Result<Placed, LoadError> {
    let elf = oer_analysis_riscv_program::rv32::executable(bytes)
        .map_err(|error| LoadError::Elf { file, error })?;
    let mut segments = Vec::new();
    let mut sections: Vec<Ram<'_>> = Vec::new();
    for section in elf.sections() {
        if section.size == 0 {
            continue;
        }
        let past = || LoadError::PastAddresses {
            file,
            section: section.name.to_owned(),
        };
        // The file's fields, one step inside: the section's first address
        // and its size.
        let base = Address::of_field("section address", section.address).map_err(|_| past())?;
        let size = Offset::of_field("section size", section.size).map_err(|_| past())?;
        match place(section.name, section.executable, section.kind, ram_families) {
            Place::Code => {
                segments.push(Segment::new(base, Contents::Code(section.data.to_vec())));
            }
            Place::ReadOnly => segments.push(Segment::new(
                base,
                Contents::ReadOnly(section.data.to_vec()),
            )),
            Place::Ram => sections.push(
                Ram::of(
                    base,
                    size,
                    (section.kind == SectionKind::Program).then_some(section.data),
                )
                .ok_or(LoadError::Ram {
                    file,
                    error: RamError::PastAddresses,
                })?,
            ),
            Place::Skipped => skipped.push(section.name.to_owned()),
        }
    }
    let RamImage {
        base: ram_base,
        end: ram_end,
        bytes: ram_bytes,
    } = ram_image(&sections).map_err(|error| LoadError::Ram { file, error })?;
    if ram_base < ram.0 || ram_end > ram.1 {
        return Err(LoadError::OutsideRam {
            file,
            base: ram_base,
            end: ram_end,
        });
    }
    segments.push(Segment::new(ram_base, Contents::Data(ram_bytes)));
    let weak = elf
        .symbols()
        .filter(|symbol| symbol.kind == SymbolKind::Text && symbol.defined && symbol.weak)
        .filter_map(|symbol| Address::of_field("symbol address", symbol.address).ok())
        .collect();
    functions.extend(
        elf.symbols()
            .filter(|symbol| symbol.kind == SymbolKind::Text && symbol.defined && symbol.size > 0)
            .filter_map(|symbol| {
                let start = Address::of_field("symbol address", symbol.address).ok()?;
                let end = start.checked_add(Offset::of_field("symbol size", symbol.size).ok()?)?;
                Some((
                    start,
                    Function {
                        start,
                        end,
                        name: symbol.name.to_owned(),
                    },
                ))
            }),
    );
    objects.extend(
        elf.symbols()
            .filter(|symbol| symbol.kind == SymbolKind::Data && symbol.defined && symbol.size > 0)
            .filter_map(|symbol| {
                Some((
                    symbol.name.to_owned(),
                    Address::of_field("symbol address", symbol.address).ok()?,
                ))
            }),
    );
    Ok(Placed {
        segments,
        weak,
        ram: (ram_base, ram_end),
    })
}

impl Image {
    /// The image of `base`, with the archive linked over it (`linked`)
    /// where one is given, its RAM within `ram` (origin and end), sections
    /// of `ram_families` laid out as RAM beside the toolchain's; the stack
    /// lies below the base image's RAM.
    ///
    /// # Errors
    ///
    /// The refusal names its file and what it found.
    pub fn load(
        base: &[u8],
        linked: Option<&[u8]>,
        ram: (Address<Space>, Address<Space>),
        ram_families: &[&str],
    ) -> Result<Self, LoadError> {
        let mut functions = BTreeMap::new();
        let mut objects = BTreeMap::new();
        let mut skipped = Vec::new();
        let placed = lay_out(
            File::Base,
            base,
            ram,
            ram_families,
            &mut functions,
            &mut objects,
            &mut skipped,
        )?;
        let mut segments = placed.segments;
        let (ram_base, _) = placed.ram;
        // The stack's base: the base image's RAM less the stack's bytes,
        // the tool's own placement, refused below the RAM given.
        let stack_base = ram_base
            .checked_sub_offset(STACK_BYTES)
            .filter(|&base| base >= ram.0)
            .ok_or(LoadError::NoRoomForStack)?;
        segments.push(Segment::stack(stack_base, STACK_BYTES));
        let mut weak = Vec::new();
        if let Some(linked) = linked {
            let placed = lay_out(
                File::Linked,
                linked,
                ram,
                ram_families,
                &mut functions,
                &mut objects,
                &mut skipped,
            )?;
            segments.extend(placed.segments);
            weak = placed.weak;
        }
        let memory = Memory::new(segments).map_err(LoadError::Layout)?;
        Ok(Self {
            memory,
            stack_top: ram_base,
            functions,
            objects,
            weak,
            skipped,
        })
    }

    /// The image with `segment` beside its own: what a run is given, such
    /// as a table its arguments point to.
    ///
    /// # Errors
    ///
    /// The segment shares an address with the image or runs past the
    /// address space.
    pub fn give(&mut self, segment: Segment) -> Result<(), LoadError> {
        let mut segments = self.memory.segments().to_vec();
        segments.push(segment);
        self.memory = Memory::new(segments).map_err(LoadError::Layout)?;
        Ok(())
    }

    /// The image with `octet` in every octet of its stack that nothing wrote.
    /// A run of code that loads such an octet and uses none of it goes on then;
    /// that it uses none is shown by a second run with another octet and the
    /// same steps. An image as it is loaded stops there.
    #[must_use]
    pub fn with_unwritten_stack(mut self, octet: u8) -> Self {
        self.memory = self.memory.with_unwritten(octet);
        self
    }

    /// An image of `memory` alone, its stack's top at `stack_top` and no
    /// function named: a test's hand-built image.
    #[cfg(test)]
    pub(crate) fn of(memory: Memory, stack_top: Address<Space>) -> Self {
        Self {
            memory,
            stack_top,
            functions: BTreeMap::new(),
            objects: BTreeMap::new(),
            weak: Vec::new(),
            skipped: Vec::new(),
        }
    }

    /// The first address of each function the linked archive defines weakly:
    /// another link may give its name another definition.
    pub fn weak(&self) -> &[Address<Space>] {
        &self.weak
    }

    /// The data object named `name`'s first address.
    pub fn object(&self, name: &str) -> Option<Address<Space>> {
        self.objects.get(name).copied()
    }

    /// The function named `name`'s first address.
    pub fn function(&self, name: &str) -> Option<Address<Space>> {
        self.functions
            .values()
            .find(|function| function.name == name)
            .map(|function| function.start)
    }

    /// The function whose code holds `address`.
    pub fn function_at(&self, address: Address<Space>) -> Option<&Function> {
        self.functions
            .range(..=address)
            .next_back()
            .map(|(_, function)| function)
            .filter(|function| address < function.end)
    }
}

/// One RAM section: its first address, the one past its end, and its
/// bytes where the file gives them.
#[derive(Clone, Copy)]
struct Ram<'b> {
    base: Address<Space>,
    end: Address<Space>,
    data: Option<&'b [u8]>,
}

impl<'b> Ram<'b> {
    /// The section of `size` bytes at `base`: none where it ends past
    /// RV32's addresses.
    fn of(base: Address<Space>, size: Offset, data: Option<&'b [u8]>) -> Option<Self> {
        Some(Self {
            base,
            end: base.checked_add(size)?,
            data,
        })
    }
}

/// One RAM image over every RAM section: its base, the address past its
/// end and its bytes.
struct RamImage {
    base: Address<Space>,
    end: Address<Space>,
    bytes: Vec<u8>,
}

/// One RAM image over every RAM section: zero where no section gives a
/// byte, each section's bytes where it does.
fn ram_image(sections: &[Ram<'_>]) -> Result<RamImage, RamError> {
    let base = sections
        .iter()
        .map(|section| section.base)
        .min()
        .ok_or(RamError::None)?;
    let end = sections
        .iter()
        .map(|section| section.end)
        .fold(base, Address::max);
    let length = end
        .checked_sub(base)
        .and_then(|length| usize::try_from(length.get()).ok())
        .ok_or(RamError::PastAddresses)?;
    let mut bytes = vec![0_u8; length];
    let mut given: Vec<Option<u8>> = vec![None; length];
    for section in sections {
        let Some(data) = section.data else { continue };
        let size = section
            .end
            .checked_sub(section.base)
            .map_or(0, |size| size.get());
        if u32::try_from(data.len()).map_or(true, |length| length > size) {
            return Err(RamError::PastSize {
                address: section.base,
            });
        }
        // Each byte's address is the machine's word from the section's
        // base: the walk stays inside the section's size.
        for (word, &byte) in (section.base.get()..).zip(data.iter()) {
            let address = Address::new(word);
            let at = address
                .checked_sub(base)
                .and_then(|at| usize::try_from(at.get()).ok())
                .ok_or(RamError::PastAddresses)?;
            match given.get_mut(at) {
                Some(slot @ None) => *slot = Some(byte),
                Some(Some(earlier)) if *earlier == byte => {}
                Some(Some(_)) => return Err(RamError::TwoValues { address }),
                None => return Err(RamError::PastSize { address }),
            }
            if let Some(place) = bytes.get_mut(at) {
                *place = byte;
            }
        }
    }
    Ok(RamImage { base, end, bytes })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn size(bytes: u64) -> Offset {
        Offset::of_field("size", bytes).unwrap()
    }

    fn ram(base: u32, bytes: u64, data: Option<&[u8]>) -> Ram<'_> {
        Ram::of(Address::new(base), size(bytes), data).unwrap()
    }

    #[test]
    fn the_ram_is_zero_where_no_section_gives_a_byte() {
        let RamImage { base, end, bytes } = ram_image(&[
            ram(0x100, 4, None),
            ram(0x108, 2, Some(&[1, 2])),
            ram(0x104, 2, None),
        ])
        .unwrap();
        assert_eq!((base, end), (Address::new(0x100), Address::new(0x10a)));
        assert_eq!(bytes, [0, 0, 0, 0, 0, 0, 0, 0, 1, 2]);
    }

    #[test]
    fn two_sections_that_agree_on_a_byte_share_it_and_two_that_differ_are_refused() {
        assert!(ram_image(&[ram(0x100, 2, Some(&[1, 2])), ram(0x101, 1, Some(&[2]))]).is_ok());
        assert_eq!(
            ram_image(&[ram(0x100, 2, Some(&[1, 2])), ram(0x101, 1, Some(&[3]))]).map(|_| ()),
            Err(RamError::TwoValues {
                address: Address::new(0x101)
            })
        );
        assert_eq!(ram_image(&[]).map(|_| ()), Err(RamError::None));
        assert_eq!(
            ram_image(&[ram(0x100, 1, Some(&[1, 2]))]).map(|_| ()),
            Err(RamError::PastSize {
                address: Address::new(0x100)
            })
        );
        // A section that ends past RV32's addresses is no section.
        assert!(Ram::of(Address::new(0xffff_fff0), size(0x20), None).is_none());
        assert!(Ram::of(Address::new(0xffff_fff0), size(0x0f), None).is_some());
    }

    #[test]
    fn sections_are_placed_by_their_family() {
        assert!(matches!(
            place(".text", true, SectionKind::Program, &[]),
            Place::Code
        ));
        assert!(matches!(
            place(".rodata.interface", false, SectionKind::Program, &[]),
            Place::ReadOnly
        ));
        assert!(matches!(
            place(".data_shared", false, SectionKind::Program, &[]),
            Place::Ram
        ));
        assert!(matches!(
            place(".bss_shared_bufs", false, SectionKind::NoBits, &[]),
            Place::Ram
        ));
        // A family the caller gives is RAM, and only then.
        assert!(matches!(
            place(".stack_pro", false, SectionKind::NoBits, &[".stack"]),
            Place::Ram
        ));
        assert!(matches!(
            place(".stack_pro", false, SectionKind::NoBits, &[]),
            Place::Skipped
        ));
        assert!(matches!(
            place(".eh_frame", false, SectionKind::Program, &[]),
            Place::Skipped
        ));
        assert!(matches!(
            place(".symtab", false, SectionKind::SymbolTable, &[]),
            Place::Skipped
        ));
    }

    #[test]
    fn a_function_holds_its_code_from_its_first_address_to_before_its_end() {
        let memory = Memory::new(vec![Segment::new(
            Address::new(0x100),
            Contents::Data(vec![0; 4]),
        )])
        .unwrap();
        let mut image = Image::of(memory, Address::new(0x100));
        let function = Function {
            start: Address::new(0x4000),
            end: Address::new(0x4010),
            name: "f".to_owned(),
        };
        image.functions.insert(function.start, function);
        let name = |at| {
            image
                .function_at(Address::new(at))
                .map(|function| function.name.as_str())
        };
        assert_eq!(name(0x3fff), None);
        assert_eq!(name(0x4000), Some("f"));
        assert_eq!(name(0x400f), Some("f"));
        assert_eq!(name(0x4010), None);
        assert_eq!(image.function("f"), Some(Address::new(0x4000)));
    }

    #[test]
    fn a_segment_given_beside_the_image_is_read_and_one_over_it_is_refused() {
        let memory = Memory::new(vec![Segment::new(
            Address::new(0x100),
            Contents::Data(vec![0; 4]),
        )])
        .unwrap();
        let mut image = Image::of(memory, Address::new(0x100));
        image
            .give(Segment::new(
                Address::new(0x200),
                Contents::ReadOnly(vec![7, 8]),
            ))
            .unwrap();
        assert_eq!(
            image.memory.read(Address::new(0x200), Offset::new(2)),
            Some(vec![7, 8])
        );
        assert_eq!(
            image.memory.read(Address::new(0x100), Offset::new(1)),
            Some(vec![0])
        );
        assert_eq!(
            image.give(Segment::new(
                Address::new(0x102),
                Contents::Data(vec![1; 4])
            )),
            Err(LoadError::Layout(Layout::Overlap {
                first: Address::new(0x100),
                second: Address::new(0x102)
            }))
        );
        assert_eq!(image.memory.segments().len(), 2);
    }
}
