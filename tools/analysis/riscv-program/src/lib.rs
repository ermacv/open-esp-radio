//! Borrowed RV32 static ELF image. No loading, relocation or environment models.
#![cfg_attr(
    not(test),
    expect(
        clippy::wildcard_imports,
        reason = "host tool: the rule covers the code an image reaches"
    )
)]
#![cfg_attr(
    test,
    expect(
        clippy::unwrap_in_result,
        reason = "host tool: the rule covers the code an image reaches"
    )
)]
#![cfg_attr(
    test,
    expect(
        elided_lifetimes_in_paths,
        reason = "host tool: the rule covers the code an image reaches"
    )
)]
#![expect(
    clippy::cast_possible_truncation,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]
#![expect(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    reason = "host tool: the ban covers the code an image reaches"
)]
pub mod facts;
pub mod mapping;
pub mod tables;
use oer_tools_analysis_elf::{ProgramHeaderKind, SectionKind, rv32};
use oer_tools_analysis_riscv_model::*;

/// `PF_X` of an [`ImageSegment`]'s raw ELF permissions.
const PF_X: u32 = 1;

/// The memory of a static RV32 image as its sections lay it out: every
/// allocated section with file contents, as a firmware packer loads it. A
/// section's own flags say whether it is code or writable data, whatever the
/// flags of the load segment holding it; a reservation without contents
/// (`NOBITS`) is no memory, so it may overlap code.
pub struct ProgramView<'a> {
    bytes: &'a [u8],
    capture_id: u64,
    /// Loaded sections, by address; none overlaps another.
    regions: Vec<Region>,
    _capacity: MemoryReservation<'a>,
}
/// One loaded section of a [`ProgramView`].
#[derive(Clone, Copy)]
struct Region {
    address: u64,
    file_offset: u64,
    size: u64,
    executable: bool,
    writable: bool,
    /// Whether the section holds constants: neither executable nor
    /// writable, or writable inside a read-only window covering all of it.
    constant: bool,
}
impl Region {
    /// Whether `[address, address + length)` lies inside this section.
    fn holds(&self, address: u64, length: u64) -> bool {
        address >= self.address
            && address
                .checked_add(length)
                .is_some_and(|end| end <= self.address + self.size)
    }
}
fn bad(message: impl Into<String>) -> Error {
    Error::new(ErrorCode::LinkBlocked, message)
}
/// The ELF-declared floating-point calling convention of an RV32 image.
pub fn abi(file: &oer_tools_analysis_elf::Elf<'_>) -> Result<RiscvAbi> {
    let flags = rv32::header_flags(file.header_flags());
    if flags.rve {
        return Err(bad("RV32E is outside the RV32 integer-register profile"));
    }
    match flags.float_abi {
        rv32::FloatAbi::Soft => Ok(RiscvAbi::Ilp32),
        rv32::FloatAbi::Single => Ok(RiscvAbi::Ilp32f),
        rv32::FloatAbi::Double => Ok(RiscvAbi::Ilp32d),
        rv32::FloatAbi::Quad => Err(bad("unsupported ELF floating-point ABI")),
    }
}
fn invalid(message: &str) -> Error {
    Error::new(ErrorCode::Integrity, message)
}
impl<'a> ProgramView<'a> {
    pub fn executable_bytes(
        &self,
        address: u32,
        length: u8,
        c: &mut dyn RunControl,
    ) -> Result<&'a [u8]> {
        if !matches!(length, 2 | 4) || address & 1 != 0 {
            return Err(invalid("invalid instruction prefix"));
        }
        let region = self
            .region(u64::from(address), u64::from(length), c)?
            .filter(|region| region.executable)
            .ok_or_else(|| invalid("instruction outside executable captured mapping"))?;
        let start = (region.file_offset + u64::from(address) - region.address) as usize;
        self.bytes
            .get(start..start + usize::from(length))
            .ok_or_else(|| invalid("instruction outside captured image"))
    }

    /// The loaded section holding all of `[address, address + length)`.
    fn region(&self, address: u64, length: u64, c: &mut dyn RunControl) -> Result<Option<Region>> {
        c.checkpoint(1)?;
        let at = self
            .regions
            .partition_point(|region| region.address <= address);
        Ok(at
            .checked_sub(1)
            .map(|at| self.regions[at])
            .filter(|region| region.holds(address, length)))
    }

    /// The image of `bytes` that `file` parses, with the caller's
    /// `read_only` windows: a writable section all of whose bytes lie in one
    /// holds constants. Dynamic loading, runtime relocations and
    /// writable code are outside its profile; thread-local templates are
    /// ordinary data, thread-local storage itself is never memory.
    pub fn new(
        bytes: &'a [u8],
        file: &oer_tools_analysis_elf::Elf<'_>,
        read_only: &[ReadOnlyWindow],
        memory: &'a WorkingMemory,
        c: &mut dyn RunControl,
    ) -> Result<Self> {
        for header in file.program_headers() {
            c.checkpoint(1)?;
            if matches!(
                header.kind,
                ProgramHeaderKind::Dynamic | ProgramHeaderKind::Interpreter
            ) {
                return Err(Error::new(
                    ErrorCode::Incompatible,
                    "dynamic loading is outside the static image profile",
                ));
            }
        }
        abi(file).map_err(|e| Error::new(ErrorCode::Incompatible, e.message))?;
        let sections = file.sections().count();
        let capacity = memory.reserve(
            (sections as u64).saturating_mul(std::mem::size_of::<Region>() as u64),
            c.position(),
        )?;
        let mut regions: Vec<Region> = Vec::new();
        regions.try_reserve_exact(sections).map_err(|_| {
            Error::new(
                ErrorCode::ResourceLimited,
                "image region allocation refused",
            )
        })?;
        for section in file.sections() {
            c.checkpoint(1)?;
            if section.kind == SectionKind::Dynamic {
                return Err(Error::new(
                    ErrorCode::Incompatible,
                    "dynamic loading is outside the static image profile",
                ));
            }
            if section.allocated && matches!(section.kind, SectionKind::Rel | SectionKind::Rela) {
                return Err(Error::new(
                    ErrorCode::Incompatible,
                    "runtime relocation sections are outside the static image profile",
                ));
            }
            if !section.allocated || section.nobits || section.size == 0 {
                continue;
            }
            if section
                .file_offset
                .checked_add(section.size)
                .is_none_or(|end| end > bytes.len() as u64)
                || section
                    .address
                    .checked_add(section.size)
                    .is_none_or(|end| end > 1u64 << 32)
            {
                return Err(invalid("invalid section bounds"));
            }
            if section.writable && section.executable {
                return Err(invalid("writable code"));
            }
            regions.push(Region {
                address: section.address,
                file_offset: section.file_offset,
                size: section.size,
                executable: section.executable,
                writable: section.writable,
                constant: !section.executable
                    && (!section.writable
                        || ReadOnlyWindow::cover(read_only, section.address, section.size)),
            });
        }
        if regions.is_empty() {
            return Err(invalid("image has no loaded sections"));
        }
        // A section is analyzed only as the bytes a load segment carries at
        // its address, and code only from an executable segment, whatever
        // other segments overlap it.
        let segments: Vec<_> = file
            .program_headers()
            .into_iter()
            .filter(|header| header.kind == ProgramHeaderKind::Load)
            .collect();
        for region in &regions {
            let loaded = segments.iter().any(|segment| {
                region.address >= segment.address
                    && region.address + region.size <= segment.address + segment.file_size
                    && segment
                        .file_offset
                        .checked_add(region.address - segment.address)
                        == Some(region.file_offset)
                    && (!region.executable || segment.flags & PF_X != 0)
            });
            c.checkpoint(segments.len() as u64)?;
            if !loaded {
                return Err(invalid("section is not the bytes a load segment carries"));
            }
        }
        regions.sort_unstable_by_key(|region| region.address);
        for pair in regions.windows(2) {
            c.checkpoint(1)?;
            if pair[1].address < pair[0].address + pair[0].size {
                return Err(invalid("overlapping loaded sections"));
            }
        }
        Ok(Self {
            bytes,
            capture_id: file.capture_id(),
            regions,
            _capacity: capacity,
        })
    }
    /// Verify that a section's captured bytes are the file-backed bytes
    /// loaded at its VMA; whether they may change at run time.
    pub fn data_range(
        &self,
        address: u64,
        file_offset: u64,
        length: u64,
        c: &mut dyn RunControl,
    ) -> Result<bool> {
        let region = self
            .region(address, length.max(1), c)?
            .ok_or_else(|| invalid("data range has no loaded section"))?;
        if region.file_offset.checked_add(address - region.address) != Some(file_offset) {
            return Err(invalid("section data differs from its loaded bytes"));
        }
        Ok(!region.constant && region.writable)
    }
    pub fn code(&self, address: u64, code: &[u8], c: &mut dyn RunControl) -> Result<()> {
        let region = self
            .region(address, code.len() as u64, c)?
            .filter(|region| region.executable)
            .ok_or_else(|| invalid("function has no executable file-backed load range"))?;
        c.checkpoint(code.len() as u64)?;
        let start = (region.file_offset + address - region.address) as usize;
        if self.bytes[start..start + code.len()] == *code {
            return Ok(());
        }
        Err(invalid("section code differs from loaded section bytes"))
    }
}
impl ImageMemory for ProgramView<'_> {
    fn capture_id(&self) -> Option<u64> {
        Some(self.capture_id)
    }
    fn read_constant(
        &self,
        address: u32,
        bytes: &mut [u8],
        c: &mut dyn RunControl,
    ) -> Result<bool> {
        let (address, length) = (u64::from(address), bytes.len() as u64);
        // Only data that is not written at run time holds constants: a
        // section neither writable nor executable, or a writable one a
        // window the caller asserts read-only covers whole. Code loaded into
        // RAM may carry tables the program rewrites, such as a vector table
        // in an `AX` section, whose file bytes are only the initial contents.
        let Some(region) = self
            .region(address, length, c)?
            .filter(|region| region.constant)
        else {
            return Ok(false);
        };
        let start = (region.file_offset + address - region.address) as usize;
        let length = bytes.len();
        for (to, from) in bytes
            .chunks_mut(4096)
            .zip(self.bytes[start..start + length].chunks(4096))
        {
            c.checkpoint(1)?;
            to.copy_from_slice(from);
        }
        Ok(true)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    fn put16(b: &mut Vec<u8>, v: u16) {
        b.extend_from_slice(&v.to_le_bytes());
    }
    fn put32(b: &mut Vec<u8>, v: u32) {
        b.extend_from_slice(&v.to_le_bytes());
    }
    /// `PF_W` and `PF_R` of a segment's raw ELF permissions.
    pub(crate) const PF_W: u32 = 2;
    pub(crate) const PF_R: u32 = 4;
    /// `SHF_WRITE`, `SHF_ALLOC`, `SHF_EXECINSTR` and `SHF_TLS`.
    pub(crate) const W: u32 = 1;
    pub(crate) const A: u32 = 2;
    pub(crate) const X: u32 = 4;
    pub(crate) const T: u32 = 0x400;
    /// One load segment: address, file offset, file size, memory size and
    /// flags.
    pub(crate) type Load = (u32, u32, u32, u32, u32);
    /// One section: type, flags, address, file offset and size.
    pub(crate) type Part = (u32, u32, u32, u32, u32);
    /// An ELF32 RV32 executable of `payload` from file offset 0x200, with
    /// `loads` and a `PT_TLS` header when `tls`, and `parts` (offsets
    /// relative to the payload) after a null section and before a string
    /// table.
    pub(crate) fn image(
        loads: &[Load],
        tls: Option<Load>,
        parts: &[Part],
        payload: &[u8],
    ) -> Vec<u8> {
        const BASE: u32 = 0x200;
        let headers = loads.len() + usize::from(tls.is_some());
        let mut b = vec![0x7f, b'E', b'L', b'F', 1, 1, 1, 0];
        b.resize(16, 0);
        put16(&mut b, 2); // ET_EXEC
        put16(&mut b, 243); // EM_RISCV
        put32(&mut b, 1);
        put32(&mut b, loads[0].0); // entry
        put32(&mut b, 52); // phoff
        let shoff = BASE + payload.len() as u32;
        put32(&mut b, shoff);
        put32(&mut b, 0); // flags: soft-float RV32
        put16(&mut b, 52);
        put16(&mut b, 32);
        put16(&mut b, headers as u16);
        put16(&mut b, 40);
        put16(&mut b, parts.len() as u16 + 2);
        put16(&mut b, parts.len() as u16 + 1);
        let segments = loads
            .iter()
            .map(|&load| (1, load))
            .chain(tls.map(|load| (7, load)));
        for (kind, (address, offset, file, memory, flags)) in segments {
            for v in [
                kind,
                BASE + offset,
                address,
                address,
                file,
                memory,
                flags,
                4,
            ] {
                put32(&mut b, v);
            }
        }
        b.resize(BASE as usize, 0);
        b.extend_from_slice(payload);
        b.extend_from_slice(&[0; 40]);
        for &(kind, flags, address, offset, size) in parts {
            for v in [0, kind, flags, address, BASE + offset, size, 0, 0, 4, 0] {
                put32(&mut b, v);
            }
        }
        let names = b.len() as u32 + 40;
        for v in [0, 3, 0, 0, names, 1, 0, 0, 1, 0] {
            put32(&mut b, v);
        }
        b.push(0);
        b
    }
    fn view(bytes: &[u8], read_only: &[ReadOnlyWindow]) -> Result<Option<[u8; 4]>> {
        let file = oer_tools_analysis_elf::Elf::parse(bytes).unwrap();
        let memory = WorkingMemory::new(1 << 20).unwrap();
        let view = ProgramView::new(bytes, &file, read_only, &memory, &mut || Ok(()))?;
        let mut word = [0; 4];
        let known = view.read_constant(0x3000, &mut word, &mut || Ok(()))?;
        Ok(known.then_some(word))
    }
    const WORD: [u8; 4] = [0x11, 0x22, 0x33, 0x44];
    #[test]
    fn constants_come_only_from_sections_neither_writable_nor_executable() {
        let constant = |flags, segment, read_only: &[ReadOnlyWindow]| {
            let bytes = image(
                &[(0x3000, 0, 4, 4, segment)],
                None,
                &[(1, flags, 0x3000, 0, 4)],
                &WORD,
            );
            view(&bytes, read_only).unwrap()
        };
        let (r, w, x) = (PF_R, PF_W, PF_X);
        assert_eq!(constant(A, r, &[]), Some(WORD));
        // The section's flags decide, whatever its segment's flags say.
        assert_eq!(constant(A, r | w, &[]), Some(WORD));
        assert_eq!(constant(A | W, r, &[]), None);
        // A vector table in RAM code: the program rewrites what the file
        // carries as its initial contents.
        assert_eq!(constant(A | X, r | x, &[]), None);
        // A writable section inside a window the caller asserts read-only.
        let window = ReadOnlyWindow {
            start: 0x3000,
            length: 0x1000,
        };
        assert_eq!(constant(A | W, r | w, &[window]), Some(WORD));
        let short = ReadOnlyWindow {
            start: 0x3000,
            length: 2,
        };
        assert_eq!(constant(A | W, r | w, &[short]), None);
        assert_eq!(constant(A | X, r | x, &[window]), None);
        // A window covering only the word read, not the whole section,
        // leaves the section writable, as `ImageFacts` reads it.
        let wide = image(
            &[(0x3000, 0, 8, 8, r | w)],
            None,
            &[(1, A | W, 0x3000, 0, 8)],
            &[0x11, 0x22, 0x33, 0x44, 0, 0, 0, 0],
        );
        let word = ReadOnlyWindow {
            start: 0x3000,
            length: 4,
        };
        assert_eq!(view(&wide, &[word]).unwrap(), None);
    }
    #[test]
    fn an_esp_idf_layout_loads_by_its_sections() {
        // Code at 0x2000 and data at 0x3000 in one RWE segment; flash code
        // at 0x4000 and a rodata segment from the same address, whose
        // reservation (NOBITS) covers the code; a thread-local template and
        // its zero-initialized part.
        let mut payload = vec![0; 0x1110];
        let mut put = |at: usize, word: [u8; 4]| payload[at..at + 4].copy_from_slice(&word);
        put(0, [0x13, 0, 0, 0]); // nop at 0x2000
        put(0x1000, WORD); // .data at 0x3000
        put(0x1004, [0x13, 0, 0, 0]); // flash nop at 0x4000
        put(0x1108, WORD); // .rodata (WA) at 0x4100
        put(0x110c, [1, 0, 0, 0]); // .tdata at 0x4104
        let bytes = image(
            &[
                (0x2000, 0, 0x1004, 0x1004, PF_R | PF_W | PF_X),
                (0x4000, 0x1004, 4, 4, PF_R | PF_X),
                (0x4000, 0x1008, 0x108, 0x10c, PF_R | PF_W),
            ],
            Some((0x4104, 0x110c, 4, 8, PF_R)),
            &[
                (1, A | X, 0x2000, 0, 4),
                (1, A | W, 0x3000, 0x1000, 4),
                (1, A | X, 0x4000, 0x1004, 4),
                (8, A | W, 0x4000, 0x1008, 0x100),
                (1, A | W, 0x4100, 0x1108, 4),
                (1, A | W | T, 0x4104, 0x110c, 4),
                (8, A | W | T, 0x4108, 0x1110, 4),
            ],
            &payload,
        );
        // The RWE segment's data loads, but stays writable.
        assert_eq!(view(&bytes, &[]).unwrap(), None);
        let file = oer_tools_analysis_elf::Elf::parse(bytes.as_slice()).unwrap();
        let memory = WorkingMemory::new(1 << 20).unwrap();
        let window = [ReadOnlyWindow {
            start: 0x4000,
            length: 0x1000,
        }];
        let view = ProgramView::new(&bytes, &file, &window, &memory, &mut || Ok(())).unwrap();
        let fetch = |at| {
            view.executable_bytes(at, 4, &mut || Ok(()))
                .map(<[u8]>::to_vec)
        };
        assert_eq!(fetch(0x2000).unwrap(), [0x13, 0, 0, 0]);
        assert_eq!(fetch(0x4000).unwrap(), [0x13, 0, 0, 0]);
        let mut word = [0; 4];
        assert!(
            view.read_constant(0x4100, &mut word, &mut || Ok(()))
                .unwrap()
        );
        assert_eq!(word, WORD);
        // Thread-local storage is never memory.
        assert!(
            !view
                .read_constant(0x4108, &mut word, &mut || Ok(()))
                .unwrap()
        );
    }
    #[test]
    fn a_section_must_be_the_bytes_a_load_segment_carries() {
        // Data whose segment carries other file bytes.
        let moved = image(
            &[(0x3000, 4, 4, 4, PF_R)],
            None,
            &[(1, A, 0x3000, 0, 4)],
            &[0; 8],
        );
        assert_eq!(
            view(&moved, &[]).unwrap_err().message,
            "section is not the bytes a load segment carries"
        );
        // Code in a segment that does not execute.
        let code = image(
            &[(0x3000, 0, 4, 4, PF_R)],
            None,
            &[(1, A | X, 0x3000, 0, 4)],
            &WORD,
        );
        assert_eq!(
            view(&code, &[]).unwrap_err().message,
            "section is not the bytes a load segment carries"
        );
        // Two loaded sections at one address.
        let overlap = image(
            &[(0x3000, 0, 8, 8, PF_R)],
            None,
            &[(1, A, 0x3000, 0, 8), (1, A, 0x3004, 4, 4)],
            &[0; 8],
        );
        assert_eq!(
            view(&overlap, &[]).unwrap_err().message,
            "overlapping loaded sections"
        );
        let writable_code = image(
            &[(0x3000, 0, 4, 4, PF_R | PF_W | PF_X)],
            None,
            &[(1, A | W | X, 0x3000, 0, 4)],
            &WORD,
        );
        assert_eq!(
            view(&writable_code, &[]).unwrap_err().message,
            "writable code"
        );
    }
}
