use super::*;
use oer_portable_address_space::Offset;
use oer_tools_analysis_riscv_model::UnknownCallBehavior;

/// The image address of a test's word.
pub(crate) const fn at(address: u32) -> Address<Image> {
    Address::new(address)
}

#[path = "recursion_tests.rs"]
mod recursion;

#[path = "dispatch_tests.rs"]
mod dispatches;

#[path = "task_poll_tests.rs"]
mod task_polls;

#[path = "reached_cut_tests.rs"]
mod reached_cut;

#[path = "budget_sweep_tests.rs"]
mod budget_sweep;

/// Run `body` over the facts of `elf`, read without a work budget.
pub(crate) fn with_facts<R>(
    elf: &[u8],
    body: impl FnOnce(&ImageFacts<'_>) -> Result<R>,
) -> Result<R> {
    let facts = ImageFacts::new(elf, &[], &mut Work::new(u64::MAX))?;
    body(&facts)
}

/// [`crate::read_debug`] of `elf` without a work budget.
pub(crate) fn debug(elf: &[u8]) -> (Dwarf, TypeFacts) {
    crate::read_debug(&std::sync::Arc::from(elf), &mut Work::new(u64::MAX)).unwrap()
}

/// [`debug`] with the typed locations that the instruction pass of `elf`
/// (no companions) asks for, read as the image pipeline reads them.
pub(crate) fn typed_debug(elf: &[u8]) -> (Dwarf, TypeFacts) {
    let (dwarf, mut types) = debug(elf);
    with_facts(elf, |image| {
        let queries = crate::location_queries(image, &mut Work::new(u64::MAX))?;
        crate::read_locations(&mut types, &queries, &mut Work::new(u64::MAX))
    })
    .unwrap();
    (dwarf, types)
}

/// [`debug`] with the locations every PC of `elf`'s functions can ask for:
/// the reference a filtered read must answer like.
pub(crate) fn every_pc_debug(elf: &[u8]) -> (Dwarf, TypeFacts) {
    let (dwarf, mut types) = debug(elf);
    with_facts(elf, |image| {
        let mut queries = crate::LocationQueries::default();
        for function in image.functions() {
            for pc in function.address.get()..function.address.get() + function.size.get() {
                queries.point(at(pc));
            }
        }
        queries.finish(&mut Work::new(u64::MAX))?;
        crate::read_locations(&mut types, &queries, &mut Work::new(u64::MAX))
    })
    .unwrap();
    (dwarf, types)
}

/// [`crate::analyze`] of `elf` and its `companions` under `memory` and `control`.
fn analyze_within(
    elf: &[u8],
    companions: &[&[u8]],
    summaries: &[Summary],
    control: &mut Work,
) -> Result<Analysis> {
    let image = ImageFacts::new(elf, &[], control)?;
    let companions = companions
        .iter()
        .map(|companion| ImageFacts::new(companion, &[], control))
        .collect::<Result<Vec<_>>>()?;
    let companions: Vec<&ImageFacts<'_>> = companions.iter().collect();
    let (dwarf, _) = crate::read_debug(&std::sync::Arc::from(elf), control)?;
    crate::analyze(&image, &companions, summaries, &dwarf, control)
}

/// [`crate::analyze`] of `elf`, its facts and its debug information read
/// under one limit of `limit` units: the analysis or its refusal, and the
/// units spent. The budget sweep (`budget_sweep_tests.rs`) reaches the
/// analysis through this alone.
pub(crate) fn analyze_limited(elf: &[u8], limit: u64) -> (Result<Analysis>, u64) {
    let mut control = Work::new(limit);
    let analysis = analyze_within(elf, &[], &[], &mut control);
    (analysis, control.spent())
}

/// The trap proof of `elf` for the harts' `entries` and the analysis it
/// admits: the facts, the debug information, the analysis at `Unknown`,
/// [`crate::prove_traps`] and [`crate::analyze_with_traps`] at the proven
/// semantics, all under one limit of `limit` units. The fact and the
/// analysis or the refusal, and the units spent. The budget sweep
/// (`budget_sweep_tests.rs`) reaches the proof through this alone.
pub(crate) fn prove_and_analyze_limited(
    elf: &[u8],
    entries: &[(u32, Option<u32>)],
    limit: u64,
) -> (Result<(TrapFact, Analysis)>, u64) {
    let mut control = Work::new(limit);
    let proved = (|| {
        let control = &mut control;
        let image = ImageFacts::new(elf, &[], control)?;
        let (dwarf, _) = crate::read_debug(&std::sync::Arc::from(elf), control)?;
        let unknown = crate::analyze(&image, &[], &[], &dwarf, control)?;
        let entries: Vec<(u32, Option<Address<Image>>)> = entries
            .iter()
            .map(|&(hart, entry)| (hart, entry.map(at)))
            .collect();
        let fact = crate::prove_traps(&image, &unknown, &entries, &dwarf, control)?;
        let analysis =
            crate::analyze_with_traps(&image, &[], &[], &dwarf, fact.semantics, control)?;
        Ok((fact, analysis))
    })();
    (proved, control.spent())
}

/// [`crate::analyze`] without a work budget.
pub(crate) fn analyze(elf: &[u8], companions: &[&[u8]], summaries: &[Summary]) -> Result<Analysis> {
    analyze_within(elf, companions, summaries, &mut Work::new(u64::MAX))
}

fn functions(elf: &[u8]) -> Result<Vec<Function>> {
    with_facts(elf, |facts| Ok(facts.functions().to_vec()))
}

fn stack_sizes(elf: &[u8]) -> Result<BTreeMap<u32, u64>> {
    with_facts(elf, |facts| {
        Ok(crate::stack_sizes(facts, &mut Work::new(u64::MAX))?
            .into_iter()
            .map(|(address, size)| (address.get(), u64::from(size.get())))
            .collect())
    })
}

fn taken_addresses(elf: &[u8]) -> Result<BTreeSet<u32>> {
    with_facts(elf, |facts| {
        Ok(crate::taken_addresses(facts, &mut Work::new(u64::MAX))?
            .into_iter()
            .map(Address::get)
            .collect())
    })
}

fn address_taken(elf: &[u8], function: u32) -> Result<bool> {
    Ok(taken_addresses(elf)?.contains(&function))
}

fn vector_table(elf: &[u8], symbol: &str) -> Result<Vec<Option<u32>>> {
    with_facts(elf, |facts| {
        Ok(
            crate::vector_table(facts, symbol, &mut Work::new(u64::MAX))?
                .into_iter()
                .map(|slot| slot.map(Address::get))
                .collect(),
        )
    })
}

fn trap_entry(elf: &[u8], entry: u32) -> Result<TrapEntry> {
    with_facts(elf, |facts| {
        crate::trap_entry(facts, at(entry), &mut Work::new(u64::MAX))
    })
}

fn interrupt_table(elf: &[u8], symbol: &str, layout: &TableLayout) -> Result<Vec<TableEntry>> {
    with_facts(elf, |facts| {
        crate::interrupt_table(facts, symbol, layout, &mut Work::new(u64::MAX))
    })
}

fn swept(elf: &[u8]) -> Result<sweep::Swept> {
    with_facts(elf, |facts| {
        sweep::transfers(facts, &facts.functions()[0], &mut Work::new(u64::MAX))
    })
}

pub(crate) const SP_DOWN_16: u32 = 0xff01_0113; // addi sp, sp, -16
pub(crate) const SAVE_RA: u32 = 0x0011_2623; // sw ra, 12(sp)
pub(crate) const LOAD_RA: u32 = 0x00c1_2083; // lw ra, 12(sp)
pub(crate) const SP_UP_16: u32 = 0x0101_0113; // addi sp, sp, 16
pub(crate) const SP_DOWN_32: u32 = 0xfe01_0113; // addi sp, sp, -32
pub(crate) const SP_UP_32: u32 = 0x0201_0113; // addi sp, sp, 32
pub(crate) const RET: u32 = 0x0000_8067; // jalr zero, 0(ra)
const LOAD_SLOT: u32 = 0x0001_2783; // lw a5, 0(sp)
const CALL_A5: u32 = 0x0007_80e7; // jalr ra, 0(a5)
pub(crate) const TEXT: u32 = 0x1000;
const BRANCH_NEXT: u32 = 0x0000_0263; // beq zero, zero, 4

mod compiled_frames;
mod external_branches;
mod irq_paths;

/// `c.jal`: a call of 16 bits, as the linker's relaxation writes `call`.
const C_JAL: u32 = 0b001;
/// `c.j`: a jump of 16 bits, as the linker's relaxation writes `tail`.
const C_J: u32 = 0b101;

/// The compressed jump `funct3` (`C_JAL` or `C_J`) at `site` to `target`,
/// followed by `c.nop`, so that the words after it stay aligned.
fn compressed_jump(funct3: u32, site: u32, target: u32) -> u32 {
    let offset = target.wrapping_sub(site);
    let bit = |from: u32, to: u32| (offset >> from & 1) << to;
    let half = funct3 << 13
        | bit(11, 12)
        | bit(4, 11)
        | bit(9, 10)
        | bit(8, 9)
        | bit(10, 8)
        | bit(6, 7)
        | bit(7, 6)
        | bit(3, 5)
        | bit(2, 4)
        | bit(1, 3)
        | bit(5, 2)
        | 0b01;
    half | 0x0001 << 16
}

/// `jal ra, target` at `site`.
pub(crate) fn call(site: u32, target: u32) -> u32 {
    let offset = target.wrapping_sub(site);
    ((offset >> 20 & 1) << 31)
        | ((offset >> 1 & 0x3ff) << 21)
        | ((offset >> 11 & 1) << 20)
        | ((offset >> 12 & 0xff) << 12)
        | (1 << 7)
        | 0x6f
}

pub(crate) struct Symbol {
    pub(crate) name: &'static str,
    pub(crate) words: Vec<u32>,
    /// `.stack_sizes` record, if any.
    pub(crate) frame: Option<u8>,
}

const RODATA: u32 = 0x2000;

/// The set the tests' images declare: the one their code was decoded by
/// before images were read by the set they declare.
pub(crate) const DECLARED: &str = "rv32imafc_zicsr_zifencei_zba_zbb_zbs_zcb_zcmp_zcmt";

/// The decoder of a file that declares [`DECLARED`].
pub(crate) fn declared_decoder() -> oer_tools_analysis_riscv_lift::RiscvDecoder {
    let declared = oer_tools_analysis_riscv_decode::FileSet::read(Some(DECLARED))
        .expect("the tests' string declares a set");
    oer_tools_analysis_riscv_lift::RiscvDecoder::new(
        crate::set::of(declared).expect("the tests' string declares a set"),
    )
}

/// The bytes of a `.riscv.attributes` section declaring `isa`
/// (`Tag_RISCV_arch`), as LLVM writes it: the format's version `A`, the
/// vendor sub-section's length and `riscv`, then `Tag_File` with its length
/// and the tag.
pub(crate) fn attributes(isa: &str) -> Vec<u8> {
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

/// A static RV32 executable with one loaded `.text` holding the symbols in
/// order from `TEXT`, a symbol table and `.stack_sizes`.
pub(crate) fn executable(symbols: &[Symbol]) -> Vec<u8> {
    image(symbols, &[], false)
}

/// [`executable`] with `rodata` words in a `.rodata` at `RODATA`, covered by
/// a sized `table` data symbol when `sized`.
fn image(symbols: &[Symbol], rodata: &[u32], sized: bool) -> Vec<u8> {
    placed(TEXT, symbols, rodata, sized, false)
}

/// [`image`] whose `.rodata` is a compiler jump table: a `.LJTI0_0` label and
/// an `R_RISCV_32` relocation for each word, as `--emit-relocs` keeps them.
fn labelled(symbols: &[Symbol], rodata: &[u32]) -> Vec<u8> {
    placed(TEXT, symbols, rodata, false, true)
}

/// [`image`] with its `.text` at `text` instead of `TEXT`, and a labelled
/// jump table when `labelled`.
fn placed(
    text_base: u32,
    symbols: &[Symbol],
    rodata_words: &[u32],
    sized: bool,
    labelled: bool,
) -> Vec<u8> {
    placed_declaring(
        text_base,
        symbols,
        rodata_words,
        sized,
        labelled,
        Some(DECLARED),
    )
}

/// [`executable`] declaring `isa`, or none: its attributes section is then
/// of another type, which declares nothing.
fn declaring(isa: Option<&str>, symbols: &[Symbol]) -> Vec<u8> {
    placed_declaring(TEXT, symbols, &[], false, false, isa)
}

/// [`placed`] declaring `isa`, or none.
fn placed_declaring(
    text_base: u32,
    symbols: &[Symbol],
    rodata_words: &[u32],
    sized: bool,
    labelled: bool,
    isa: Option<&str>,
) -> Vec<u8> {
    let mut objects = Vec::new();
    if labelled {
        objects.push((".LJTI0_0", 0, 0));
    }
    if sized {
        objects.push(("table", 0, 4 * rodata_words.len() as u32));
    }
    let relocated: Vec<usize> = if labelled {
        (0..rodata_words.len()).collect()
    } else {
        Vec::new()
    };
    recorded(
        text_base,
        symbols,
        &Rodata {
            words: rodata_words,
            relocated: &relocated,
            objects: &objects,
        },
        None,
        isa,
    )
}

/// `.rodata` words at `RODATA`: which of them carry an `R_RISCV_32`
/// relocation (by index), and its symbols as (name, byte offset, size); a
/// size of zero is a label.
struct Rodata<'a> {
    words: &'a [u32],
    relocated: &'a [usize],
    objects: &'a [(&'static str, u32, u32)],
}

/// An executable of `symbols` at `text_base` and `rodata`.
fn built(text_base: u32, symbols: &[Symbol], rodata: &Rodata<'_>) -> Vec<u8> {
    recorded(text_base, symbols, rodata, None, Some(DECLARED))
}

/// [`built`] whose `.stack_sizes` holds `records` instead of the symbols'
/// frames, when given, declaring `isa`, or none.
fn recorded(
    text_base: u32,
    symbols: &[Symbol],
    rodata: &Rodata<'_>,
    records: Option<&[u8]>,
    isa: Option<&str>,
) -> Vec<u8> {
    let rodata_words = rodata.words;
    let objects = rodata.objects;
    let relocated = rodata.relocated;
    let rodata: Vec<u8> = rodata_words
        .iter()
        .flat_map(|word| word.to_le_bytes())
        .collect();
    let mut text = Vec::new();
    let mut entries = Vec::new();
    let mut sizes = Vec::new();
    for symbol in symbols {
        let address = text_base + text.len() as u32;
        for word in &symbol.words {
            text.extend_from_slice(&word.to_le_bytes());
        }
        entries.push((symbol.name, address, 4 * symbol.words.len() as u32));
        if let Some(frame) = symbol.frame {
            sizes.extend_from_slice(&address.to_le_bytes());
            sizes.push(frame);
        }
    }
    if let Some(records) = records {
        sizes = records.to_vec();
    }
    let mut strtab = vec![0u8];
    let mut symtab = vec![0u8; 16];
    let code_symbols = entries.len();
    for &(name, offset, size) in objects {
        entries.push((name, RODATA + offset, size));
    }
    // Relocations with no symbol: the addend is the address.
    let mut rela = Vec::new();
    for &i in relocated {
        rela.extend_from_slice(&(RODATA + 4 * i as u32).to_le_bytes());
        rela.extend_from_slice(&1u32.to_le_bytes()); // R_RISCV_32
        rela.extend_from_slice(&rodata_words[i].to_le_bytes());
    }
    for (index, (name, address, size)) in entries.iter().enumerate() {
        let offset = strtab.len() as u32;
        strtab.extend_from_slice(name.as_bytes());
        strtab.push(0);
        symtab.extend_from_slice(&offset.to_le_bytes());
        symtab.extend_from_slice(&address.to_le_bytes());
        symtab.extend_from_slice(&size.to_le_bytes());
        let data = index >= code_symbols;
        // STB_GLOBAL with STT_NOTYPE for a label, STT_OBJECT or STT_FUNC.
        symtab.push(match (*size, data) {
            (0, true) => 0x10,
            (_, true) => 0x11,
            _ => 0x12,
        });
        symtab.push(0);
        symtab.extend_from_slice(&(if data { 6u16 } else { 1 }).to_le_bytes()); // .rodata or .text
    }
    let shstrtab =
        b"\0.text\0.stack_sizes\0.symtab\0.strtab\0.shstrtab\0.rodata\0.rela.rodata\0.riscv.attributes\0";
    let attributes = attributes(isa.unwrap_or_default());
    // SHT_RISCV_ATTRIBUTES where the image declares a set, SHT_PROGBITS
    // where it declares none.
    let attributes_type = if isa.is_some() { 0x7000_0003 } else { 1 };
    // Layout: ELF header, one program header, then the section contents.
    let mut out = vec![0u8; 52 + 2 * 32];
    let place = |out: &mut Vec<u8>, bytes: &[u8]| {
        while !out.len().is_multiple_of(4) {
            out.push(0);
        }
        let offset = out.len() as u32;
        out.extend_from_slice(bytes);
        offset
    };
    let text_offset = place(&mut out, &text);
    let sizes_offset = place(&mut out, &sizes);
    let symtab_offset = place(&mut out, &symtab);
    let strtab_offset = place(&mut out, &strtab);
    let shstrtab_offset = place(&mut out, shstrtab);
    let rodata_offset = place(&mut out, &rodata);
    let rela_offset = place(&mut out, &rela);
    let attributes_offset = place(&mut out, &attributes);
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
    let sections = out.len() as u32;
    let header = |name: u32,
                  kind: u32,
                  flags: u32,
                  address: u32,
                  offset: u32,
                  size: u32,
                  link: u32,
                  info: u32,
                  align: u32,
                  entry: u32| {
        [
            name, kind, flags, address, offset, size, link, info, align, entry,
        ]
    };
    let headers = [
        [0; 10],
        header(
            1,
            1,
            6,
            text_base,
            text_offset,
            text.len() as u32,
            0,
            0,
            4,
            0,
        ),
        header(7, 1, 0, 0, sizes_offset, sizes.len() as u32, 0, 0, 1, 0),
        header(20, 2, 0, 0, symtab_offset, symtab.len() as u32, 4, 1, 4, 16),
        header(28, 3, 0, 0, strtab_offset, strtab.len() as u32, 0, 0, 1, 0),
        header(
            36,
            3,
            0,
            0,
            shstrtab_offset,
            shstrtab.len() as u32,
            0,
            0,
            1,
            0,
        ),
        header(
            46,
            1,
            2,
            RODATA,
            rodata_offset,
            rodata.len() as u32,
            0,
            0,
            4,
            0,
        ),
        // SHT_RELA with SHF_INFO_LINK for .rodata (6), symbols in .symtab (3).
        header(54, 4, 0x40, 0, rela_offset, rela.len() as u32, 3, 6, 4, 12),
        // SHT_RISCV_ATTRIBUTES: the set the image declares.
        header(
            67,
            attributes_type,
            0,
            0,
            attributes_offset,
            attributes.len() as u32,
            0,
            0,
            1,
            0,
        ),
    ];
    for fields in headers {
        for field in fields {
            out.extend_from_slice(&field.to_le_bytes());
        }
    }
    // ELF header: ELFCLASS32, little endian, ET_EXEC, EM_RISCV, soft float.
    let mut elf = Vec::new();
    elf.extend_from_slice(b"\x7fELF\x01\x01\x01\0\0\0\0\0\0\0\0\0");
    elf.extend_from_slice(&2u16.to_le_bytes());
    elf.extend_from_slice(&243u16.to_le_bytes());
    for word in [1u32, text_base, 52, sections, 0] {
        elf.extend_from_slice(&word.to_le_bytes());
    }
    for half in [52u16, 32, 2, 40, 9, 5] {
        elf.extend_from_slice(&half.to_le_bytes());
    }
    // PT_LOAD of .text, readable and executable.
    for word in [
        1u32,
        text_offset,
        text_base,
        text_base,
        text.len() as u32,
        text.len() as u32,
        5,
        4,
    ] {
        elf.extend_from_slice(&word.to_le_bytes());
    }
    // PT_LOAD of .rodata, readable.
    for word in [
        1u32,
        rodata_offset,
        RODATA,
        RODATA,
        rodata.len() as u32,
        rodata.len() as u32,
        4,
        4,
    ] {
        elf.extend_from_slice(&word.to_le_bytes());
    }
    out[..116].copy_from_slice(&elf);
    out
}

fn leaf(frame: Option<u8>) -> Symbol {
    Symbol {
        name: "leaf",
        words: vec![SP_DOWN_32, SP_UP_32, RET],
        frame,
    }
}

#[test]
fn a_callee_runs_below_its_call_site_depth() {
    // root: 16 bytes, calls leaf (32 bytes) at depth 16.
    let leaf_address = TEXT + 24;
    let image = executable(&[
        Symbol {
            name: "root",
            words: vec![
                SP_DOWN_16,
                SAVE_RA,
                call(TEXT + 8, leaf_address),
                LOAD_RA,
                SP_UP_16,
                RET,
            ],
            frame: Some(16),
        },
        leaf(Some(32)),
    ]);
    let analysis = analyze(&image, &[], &[]).unwrap();
    let root = &analysis.functions[&at(TEXT)];
    assert_eq!(root.frame, Some(Offset::new(16)));
    assert_eq!(root.source, Some(FrameSource::StackSizes));
    assert_eq!(root.observed, Some(Offset::new(16)));
    let bound = analysis.bound(at(TEXT)).unwrap();
    assert_eq!(bound.bytes, Some(Offset::new(48)));
    assert!(bound.unresolved.is_empty());
    assert_eq!(
        bound.path,
        [
            (at(TEXT), Offset::new(16)),
            (at(leaf_address), Offset::new(32))
        ]
    );
    // A direct call is no indirect site.
    assert!(bound.sites.is_empty());
}

/// `root` (16 bytes) calls `leaf` (32 bytes) through `call_word` at
/// `TEXT + 8`.
fn calling_root(call_word: u32) -> Vec<u8> {
    executable(&[
        Symbol {
            name: "root",
            words: vec![SP_DOWN_16, SAVE_RA, call_word, LOAD_RA, SP_UP_16, RET],
            frame: Some(16),
        },
        leaf(Some(32)),
    ])
}

/// What the sweep and the bound make of `elf`'s first function.
fn transfers_and_bound(elf: &[u8]) -> (Vec<(u32, Option<u32>, TransferKind)>, Bound) {
    // The tests' words, each address's.
    let transfers = swept(elf)
        .unwrap()
        .transfers
        .iter()
        .map(|transfer| {
            (
                transfer.site.get(),
                transfer.target.map(Address::get),
                transfer.kind,
            )
        })
        .collect();
    (
        transfers,
        analyze(elf, &[], &[]).unwrap().bound(at(TEXT)).unwrap(),
    )
}

#[test]
fn a_compressed_call_is_a_call_as_a_jal_is() {
    let leaf_address = TEXT + 24;
    let jal = calling_root(call(TEXT + 8, leaf_address));
    let compressed = calling_root(compressed_jump(C_JAL, TEXT + 8, leaf_address));
    let (transfers, bound) = transfers_and_bound(&compressed);
    assert_eq!(
        transfers,
        [(TEXT + 8, Some(leaf_address), TransferKind::Call)]
    );
    assert_eq!(bound.bytes, Some(Offset::new(48)));
    assert_eq!(
        bound.path,
        [
            (at(TEXT), Offset::new(16)),
            (at(leaf_address), Offset::new(32))
        ]
    );
    assert_eq!((transfers, bound), transfers_and_bound(&jal));
}

#[test]
fn a_compressed_jump_out_of_the_function_is_a_tail_as_a_jal_zero_is() {
    // `root` (no frame) jumps to `leaf` at `TEXT + 8`.
    let leaf_address = TEXT + 8;
    let tail = |jump: u32| {
        executable(&[
            Symbol {
                name: "root",
                words: vec![jump, RET],
                frame: Some(0),
            },
            leaf(Some(32)),
        ])
    };
    let jal_zero = tail(call(TEXT, leaf_address) - (1 << 7));
    let compressed = tail(compressed_jump(C_J, TEXT, leaf_address));
    let (transfers, bound) = transfers_and_bound(&compressed);
    assert_eq!(transfers, [(TEXT, Some(leaf_address), TransferKind::Tail)]);
    assert_eq!(bound.bytes, Some(Offset::new(32)));
    assert_eq!((transfers, bound), transfers_and_bound(&jal_zero));
}

#[test]
fn an_unresolved_call_leaves_the_bound_unknown_with_its_reason() {
    // root loads a pointer from its stack slot and calls through it.
    let image = executable(&[Symbol {
        name: "root",
        words: vec![
            SP_DOWN_16, SAVE_RA, LOAD_SLOT, CALL_A5, LOAD_RA, SP_UP_16, RET,
        ],
        frame: Some(16),
    }]);
    let bound = analyze(&image, &[], &[]).unwrap().bound(at(TEXT)).unwrap();
    assert_eq!(bound.bytes, None);
    assert_eq!(
        bound.unresolved,
        [(Place::Site(at(TEXT + 12)), Reason::StackSlotCall)]
    );
    assert_eq!(
        bound.reasons(),
        BTreeMap::from([(Reason::StackSlotCall, 1)])
    );
}

#[test]
fn every_reason_names_the_proof_it_needs_and_promises_no_stage() {
    let reasons = [
        Reason::StackSlotCall,
        Reason::LoadedCall,
        Reason::RegisterCall,
        Reason::IndirectJump,
        Reason::OutsideImage,
        Reason::IntoFunction,
        Reason::OutsideFunctions,
        Reason::Unframed,
        Reason::Recursion,
        Reason::NoCandidate,
        Reason::Undecoded,
        Reason::SummaryOmits,
        Reason::UnpreservedCall,
    ];
    let hints: BTreeSet<&str> = reasons.iter().map(|reason| reason.needs()).collect();
    // Each reason has its own hint.
    assert_eq!(hints.len(), reasons.len());
    for hint in hints {
        assert!(!hint.is_empty());
        for promise in ["MIR", "stage", "closed by", "review"] {
            assert!(!hint.contains(promise), "{hint}");
        }
    }
}

#[test]
fn a_declared_exit_ends_the_path_of_a_resolved_transfer_and_any_other_target_stays_a_hole() {
    let root = Symbol {
        name: "root",
        words: vec![
            SP_DOWN_16, SAVE_RA, LOAD_SLOT, CALL_A5, LOAD_RA, SP_UP_16, RET,
        ],
        frame: Some(16),
    };
    let analysis = analyze(&executable(&[root]), &[], &[]).unwrap();
    let site = TEXT + 12;
    let exit = 0x5000_0000;
    let bound = |resolutions: &Resolutions| analysis.bound_with(at(TEXT), resolutions).unwrap();
    let mut resolutions = Resolutions::new();
    resolutions.add(at(site), Fact::StageTwoEntry, [at(exit)]);
    // The resolved target lies outside the image: a hole, until declared.
    assert_eq!(
        bound(&resolutions).unresolved,
        [(Place::Site(at(site)), Reason::OutsideImage)]
    );
    resolutions.add_exit(at(exit));
    let ended = bound(&resolutions);
    assert_eq!(
        (ended.bytes, ended.unresolved.len()),
        (Some(Offset::new(16)), 0)
    );
    // Only the declared address ends a path.
    let mut other = Resolutions::new();
    other.add(at(site), Fact::StageTwoEntry, [exit + 4].map(at));
    other.add_exit(at(exit));
    assert_eq!(
        bound(&other).unresolved,
        [(Place::Site(at(site)), Reason::OutsideImage)]
    );
}

#[test]
fn a_resolution_gives_an_unresolved_site_each_of_its_targets() {
    // root: frame 16, an indirect call through a5 at offset 8.
    let root = Symbol {
        name: "root",
        words: vec![
            SP_DOWN_16, SAVE_RA, LOAD_SLOT, CALL_A5, LOAD_RA, SP_UP_16, RET,
        ],
        frame: Some(16),
    };
    let small = Symbol {
        name: "small",
        words: vec![SP_DOWN_16, SP_UP_16, RET],
        frame: Some(16),
    };
    let large = Symbol {
        name: "large",
        words: vec![SP_DOWN_32, SP_UP_32, RET],
        frame: Some(32),
    };
    let elf = executable(&[root, small, large]);
    let analysis = analyze(&elf, &[], &[]).unwrap();
    let site = TEXT + 12;
    let small = TEXT + 7 * 4;
    let large = small + 3 * 4;
    assert_eq!(analysis.bound(at(TEXT)).unwrap().bytes, None);
    let mut resolutions = Resolutions::new();
    resolutions.add(at(site), Fact::FieldType, [small, large].map(at));
    let bound = analysis.bound_with(at(TEXT), &resolutions).unwrap();
    assert_eq!(bound.bytes, Some(Offset::new(16 + 32)));
    assert_eq!(bound.path.last(), Some(&(at(large), Offset::new(32))));
    // The bound records the site it took, its fact and that fact's assumption.
    let taken = TakenSite {
        targets: 2,
        source: SiteSource::Facts(BTreeSet::from([Fact::FieldType])),
    };
    assert_eq!(bound.sites, BTreeMap::from([(at(site), taken.clone())]));
    assert_eq!(
        taken.source.assumptions(),
        BTreeSet::from([Assumption::ExecutorInvariant])
    );
    assert_eq!(bound.assumptions, taken.source.assumptions());
    // A site the analysis resolved keeps its own target.
    let mut only_small = Resolutions::new();
    only_small.add(at(site), Fact::FieldType, [small].map(at));
    assert_eq!(
        analysis.bound_with(at(TEXT), &only_small).unwrap().bytes,
        Some(Offset::new(32))
    );
}

/// An empty set never resolves a site: the site is a hole, and the bound
/// keeps the resolved part as `partial + ?`.
#[test]
fn an_empty_candidate_set_is_a_hole() {
    let root = Symbol {
        name: "root",
        words: vec![
            SP_DOWN_16, SAVE_RA, LOAD_SLOT, CALL_A5, LOAD_RA, SP_UP_16, RET,
        ],
        frame: Some(16),
    };
    let elf = executable(&[root]);
    let analysis = analyze(&elf, &[], &[]).unwrap();
    let site = TEXT + 12;
    let mut found = Resolutions::new();
    found.add(at(site), Fact::FieldType, []);
    let hole = analysis.bound_with(at(TEXT), &found).unwrap();
    assert_eq!(hole.bytes, None);
    assert_eq!(hole.partial, Offset::new(16));
    assert_eq!(
        hole.unresolved,
        [(Place::Site(at(site)), Reason::NoCandidate)]
    );
    // Facts unite: a class's member joins a found-empty field set.
    found.add(at(site), Fact::Classes, [TEXT].map(at));
    assert_eq!(
        found.get(at(site)).unwrap().targets,
        BTreeSet::from([TEXT].map(at))
    );
}

#[test]
fn a_refusal_is_a_hole_of_every_bound_its_scope_reaches() {
    let root = Symbol {
        name: "root",
        words: vec![
            SP_DOWN_16, SAVE_RA, LOAD_SLOT, CALL_A5, LOAD_RA, SP_UP_16, RET,
        ],
        frame: Some(16),
    };
    let small = Symbol {
        name: "small",
        words: vec![SP_DOWN_16, SP_UP_16, RET],
        frame: Some(16),
    };
    let alone = Symbol {
        name: "alone",
        words: vec![SP_DOWN_16, SP_UP_16, RET],
        frame: Some(16),
    };
    let analysis = analyze(&executable(&[root, small, alone]), &[], &[]).unwrap();
    let site = TEXT + 12;
    let small = TEXT + 7 * 4;
    let alone = small + 3 * 4;
    let mut resolutions = Resolutions::new();
    resolutions.add(at(site), Fact::Classes, [small].map(at));
    assert_eq!(
        analysis.bound_with(at(TEXT), &resolutions).unwrap().bytes,
        Some(Offset::new(32))
    );
    // A refused site is a hole whatever another fact gives it.
    let mut site_refused = resolutions.clone();
    site_refused.refuse_site(at(site), Reason::NoClassMember, String::new());
    let bound = analysis.bound_with(at(TEXT), &site_refused).unwrap();
    assert_eq!(bound.bytes, None);
    assert_eq!(
        bound.unresolved,
        [(Place::Site(at(site)), Reason::NoClassMember)]
    );
    // A refused function is a hole of the bounds that reach it, only.
    let mut function_refused = resolutions.clone();
    function_refused.refuse_function(at(small), Reason::PrebuiltSite, String::new());
    assert_eq!(
        analysis
            .bound_with(at(TEXT), &function_refused)
            .unwrap()
            .unresolved,
        [(Place::Function(at(small)), Reason::PrebuiltSite)]
    );
    assert_eq!(
        analysis
            .bound_with(at(alone), &function_refused)
            .unwrap()
            .bytes,
        Some(Offset::new(16))
    );
    // A refusal of the facts is a hole of every bound that reaches a site
    // the machine code leaves unresolved, whatever facts give it, and of no
    // other.
    let mut facts_refused = resolutions.clone();
    facts_refused.refuse_facts(Reason::FactsMissing, String::new());
    let bound = analysis.bound_with(at(TEXT), &facts_refused).unwrap();
    assert_eq!(bound.bytes, None);
    assert_eq!(bound.unresolved, [(Place::Image, Reason::FactsMissing)]);
    assert_eq!(
        analysis
            .bound_with(at(alone), &facts_refused)
            .unwrap()
            .bytes,
        Some(Offset::new(16))
    );
    // A refusal of every bound reaches a bound with no site too.
    let mut every_bound = resolutions;
    every_bound.refuse_held(at(0x9000), Reason::Unexplained, String::new());
    for root in [TEXT, alone] {
        let bound = analysis.bound_with(at(root), &every_bound).unwrap();
        assert_eq!(bound.bytes, None);
        assert!(
            bound
                .unresolved
                .contains(&(Place::Held(at(0x9000)), Reason::Unexplained)),
            "{:?}",
            bound.unresolved
        );
    }
}

#[test]
fn a_trap_return_closes_the_local_graph_as_a_return() {
    const MRET: u32 = 0x3020_0073;
    // A frame of 16 bytes, given back, then `mret`; and one left as it is:
    // either way the graph is complete and the frame observed.
    for words in [vec![SP_DOWN_16, SP_UP_16, MRET], vec![SP_DOWN_16, MRET]] {
        let analysis = analyze(
            &executable(&[Symbol {
                name: "entry",
                words,
                frame: None,
            }]),
            &[],
            &[],
        )
        .unwrap();
        let facts = &analysis.functions[&at(TEXT)];
        assert!(facts.complete);
        assert_eq!(facts.frame, Some(Offset::new(16)));
        // The trap return is the function's level drop, and no hole.
        assert_eq!(facts.level_drops.len(), 1);
        assert!(facts.holes.is_empty());
        assert_eq!(
            analysis.bound(at(TEXT)).unwrap().bytes,
            Some(Offset::new(16))
        );
    }
}

#[test]
fn a_load_of_sp_followed_only_by_an_exit_hands_the_stack_back() {
    const LW_SP_T0: u32 = 0x0002_a103; // lw sp, 0(t0)
    const CSRRW_T0: u32 = 0x3402_92f3; // csrrw t0, mscratch, t0
    const MRET: u32 = 0x3020_0073;
    const SW_T1_SP: u32 = 0x0061_2023; // sw t1, 0(sp)
    const JALR_RA_T1: u32 = 0x0003_00e7; // jalr ra, 0(t1)
    let frame = |words: Vec<u32>| {
        let analysis = analyze(
            &executable(&[Symbol {
                name: "entry",
                words,
                frame: None,
            }]),
            &[],
            &[],
        )
        .unwrap();
        let facts = &analysis.functions[&at(TEXT)];
        (facts.complete, facts.frame)
    };
    // 16 bytes used, then `sp` loaded from memory, then only a CSR access
    // and the trap return: the depth is what was used before the load.
    assert_eq!(
        frame(vec![SP_DOWN_16, LW_SP_T0, CSRRW_T0, MRET]),
        (true, Some(Offset::new(16)))
    );
    // The load may read through `sp` itself: its own frame.
    const LW_SP_SP: u32 = 0x0001_2103; // lw sp, 0(sp)
    assert_eq!(
        frame(vec![SP_DOWN_16, LW_SP_SP, MRET]),
        (true, Some(Offset::new(16)))
    );
    // After the load, `sp`'s value given to a CSR or stored through another
    // base touches no stack of the function's.
    const CSRW_MSCRATCH_SP: u32 = 0x3401_1073; // csrw mscratch, sp
    const SW_SP_T0: u32 = 0x0022_a023; // sw sp, 0(t0)
    for after in [CSRW_MSCRATCH_SP, SW_SP_T0] {
        assert_eq!(
            frame(vec![SP_DOWN_16, LW_SP_T0, after, MRET]),
            (true, Some(Offset::new(16))),
            "{after:#010x}"
        );
    }
    // A return through `ra` that touches no memory hands it back too.
    assert_eq!(
        frame(vec![SP_DOWN_16, LW_SP_T0, RET]),
        (true, Some(Offset::new(16)))
    );
    // A returning pop loads through the stack the load handed over: no.
    const POPRET_NOP: u32 = 0x0001_be42; // cm.popret {ra}, 16; c.nop
    assert_eq!(frame(vec![SP_DOWN_16, LW_SP_T0, POPRET_NOP]), (false, None));
    // A jump through `ra` at a displacement is no return.
    const JALR_ZERO_4_RA: u32 = 0x0040_8067; // jalr zero, 4(ra)
    assert_eq!(
        frame(vec![SP_DOWN_16, LW_SP_T0, JALR_ZERO_4_RA]),
        (false, None)
    );
    // After the load: arithmetic over `sp`, an access through it, a call.
    for after in [SP_UP_16, SW_T1_SP, JALR_RA_T1] {
        assert_eq!(
            frame(vec![SP_DOWN_16, LW_SP_T0, after, MRET]),
            (false, None),
            "{after:#010x}"
        );
    }
}

#[test]
fn an_installed_trap_entrys_depth_joins_every_bound() {
    let root = Symbol {
        name: "root",
        words: vec![SP_DOWN_16, SP_UP_16, RET],
        frame: Some(16),
    };
    let entry = Symbol {
        name: "entry",
        words: vec![SP_DOWN_32, SP_UP_32, RET],
        frame: Some(32),
    };
    let analysis = analyze(&executable(&[root, entry]), &[], &[]).unwrap();
    let entry = TEXT + 3 * 4;
    let mut resolutions = Resolutions::new();
    assert_eq!(
        analysis.bound_with(at(TEXT), &resolutions).unwrap().bytes,
        Some(Offset::new(16))
    );
    resolutions.add_installed_entry(at(entry));
    // The root's own 16 bytes and the entry's 32 on top.
    assert_eq!(
        analysis.bound_with(at(TEXT), &resolutions).unwrap().bytes,
        Some(Offset::new(48))
    );
    // An entry that is no function start refuses.
    let mut wrong = Resolutions::new();
    wrong.add_installed_entry(at(entry + 4));
    assert!(analysis.bound_with(at(TEXT), &wrong).is_err());
}

const MRET_WORD: u32 = 0x3020_0073;

/// The bound of `root` (a frame of 16 bytes) with `entry`, of
/// `entry_words`, installed, and a `callee` of `callee_words` after it.
fn installed_bound(entry_words: Vec<u32>, callee_words: Option<Vec<u32>>) -> Result<Bound> {
    let mut symbols = vec![
        Symbol {
            name: "root",
            words: vec![SP_DOWN_16, SP_UP_16, RET],
            frame: Some(16),
        },
        Symbol {
            name: "entry",
            words: entry_words,
            frame: None,
        },
    ];
    if let Some(words) = callee_words {
        symbols.push(Symbol {
            name: "callee",
            words,
            frame: None,
        });
    }
    let analysis = analyze(&executable(&symbols), &[], &[]).unwrap();
    let mut resolutions = Resolutions::new();
    resolutions.add_installed_entry(at(TEXT + 3 * 4));
    analysis.bound_with(at(TEXT), &resolutions)
}

#[test]
fn an_installed_entrys_own_trap_return_is_no_level_drop_of_the_bounds_it_joins() {
    // Its own `mret` ends its own trap: no drop of the root's bound.
    let own = installed_bound(vec![MRET_WORD], None).unwrap();
    assert_eq!(own.bytes, Some(Offset::new(16)));
    assert!(own.level_drops.is_empty(), "{:?}", own.level_drops);
    // A drop in a function it calls stays.
    let entry = TEXT + 3 * 4;
    let callee = entry + 2 * 4;
    let called =
        installed_bound(vec![call(entry, callee), MRET_WORD], Some(vec![MRET_WORD])).unwrap();
    assert_eq!(called.level_drops, [(at(callee), LevelDrop::Return)]);
}

#[test]
fn an_installed_entry_that_writes_mcause_is_refused_by_name() {
    // csrw mcause, t1
    let error = installed_bound(vec![0x3423_1073, MRET_WORD], None)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("entry") && error.contains("0x342"),
        "{error}"
    );
}

#[test]
fn an_installed_entry_whose_callee_writes_mcause_is_refused_by_name() {
    let entry = TEXT + 3 * 4;
    let callee = entry + 2 * 4;
    // csrw mcause, t1 in the function the entry calls.
    let error = installed_bound(
        vec![call(entry, callee), MRET_WORD],
        Some(vec![0x3423_1073, RET]),
    )
    .unwrap_err()
    .to_string();
    assert!(
        error.contains("callee") && error.contains("0x342"),
        "{error}"
    );
}

#[test]
fn an_installed_entry_that_writes_the_threshold_is_refused_by_name() {
    // csrw mintthresh, t1
    let error = installed_bound(vec![0x3473_1073, MRET_WORD], None)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("entry") && error.contains("0x347"),
        "{error}"
    );
}

#[test]
fn recursion_leaves_the_bound_unknown() {
    let image = executable(&[Symbol {
        name: "root",
        words: vec![
            SP_DOWN_16,
            SAVE_RA,
            call(TEXT + 8, TEXT),
            LOAD_RA,
            SP_UP_16,
            RET,
        ],
        frame: Some(16),
    }]);
    let bound = analyze(&image, &[], &[]).unwrap().bound(at(TEXT)).unwrap();
    assert_eq!(bound.bytes, None);
    assert_eq!(bound.reasons(), BTreeMap::from([(Reason::Recursion, 1)]));
}

#[test]
fn an_observed_depth_beyond_the_frame_record_fails() {
    let image = executable(&[leaf(Some(16))]);
    let error = analyze(&image, &[], &[]).unwrap_err();
    assert_eq!(error.code, ErrorCode::Integrity);
}

#[test]
fn a_complete_graph_without_a_record_gives_the_observed_frame() {
    let analysis = analyze(&executable(&[leaf(None)]), &[], &[]).unwrap();
    let facts = &analysis.functions[&at(TEXT)];
    assert_eq!(
        (facts.frame, facts.source),
        (Some(Offset::new(32)), Some(FrameSource::Observed))
    );
    assert_eq!(
        analysis.bound(at(TEXT)).unwrap().bytes,
        Some(Offset::new(32))
    );
}

#[test]
fn a_resolved_external_tail_closes_an_unframed_trampoline() {
    let image = executable(&[
        Symbol {
            name: "wrapper",
            words: vec![0x0000_0317, 0x0083_0067], // auipc t1, 0; jalr zero, 8(t1)
            frame: None,
        },
        leaf(None),
    ]);
    let analysis = analyze(&image, &[], &[]).unwrap();
    let facts = &analysis.functions[&at(TEXT)];
    assert_eq!(
        (facts.frame, facts.source),
        (Some(Offset::new(0)), Some(FrameSource::Observed))
    );
    let bound = analysis.bound(at(TEXT)).unwrap();
    assert_eq!(bound.bytes, Some(Offset::new(32)));
    assert_eq!(
        bound.path,
        [(at(TEXT), Offset::new(0)), (at(TEXT + 8), Offset::new(32))]
    );
    assert!(bound.assumptions.is_empty());
}

#[test]
fn an_external_tail_does_not_hide_unknown_targets_stack_writes_or_decode_gaps() {
    for words in [
        vec![0x0005_0067],                           // jalr zero, 0(a0): unknown target
        vec![0x0005_0113, 0x0000_0317, 0x0083_0067], // mv sp, a0; known tail
        vec![0xffff_ffff, 0x0000_0317, 0x0083_0067], // undecodable; known tail
    ] {
        let image = executable(&[
            Symbol {
                name: "wrapper",
                words,
                frame: None,
            },
            leaf(None),
        ]);
        let analysis = analyze(&image, &[], &[]).unwrap();
        assert_eq!(analysis.functions[&at(TEXT)].frame, None);
        let bound = analysis.bound(at(TEXT)).unwrap();
        assert_eq!(bound.bytes, None);
        assert!(bound.reasons().contains_key(&Reason::Unframed));
    }
}

/// `cm.jalt 32`, a Zcmt call through the jump-vector table the decoder
/// names and does not decode, then `c.nop`.
const CM_JALT_NOP: u32 = 0x0001_a082;
/// `cm.jt 5`, a Zcmt jump through the same table, then `c.nop`.
const CM_JT_NOP: u32 = 0x0001_a016;
/// A word of the custom-0 major opcode.
const CUSTOM_0: u32 = 0x0000_000b;
const WFI: u32 = 0x1050_0073;
const FENCE_I: u32 = 0x0000_100f;

/// `root` with a 16-byte record and `word` between its prologue and epilogue.
fn holding(word: u32) -> Vec<u8> {
    executable(&[Symbol {
        name: "root",
        words: vec![SP_DOWN_16, SAVE_RA, word, LOAD_RA, SP_UP_16, RET],
        frame: Some(16),
    }])
}

#[test]
fn an_undecoded_encoding_leaves_a_recorded_function_s_bound_partial() {
    // The first byte of a 48-bit encoding (`011111`): nothing after it is
    // read, and its hole stands for the rest.
    const LONGER_THAN_32_BITS: u32 = 0x0000_001f;
    for word in [CUSTOM_0, LONGER_THAN_32_BITS] {
        let analysis = analyze(&holding(word), &[], &[]).unwrap();
        assert_eq!(analysis.functions[&at(TEXT)].frame, Some(Offset::new(16)));
        let bound = analysis.bound(at(TEXT)).unwrap();
        assert_eq!(bound.bytes, None, "{word:#010x}");
        assert_eq!(bound.partial, Offset::new(16));
        assert_eq!(
            bound.unresolved,
            [(Place::Site(at(TEXT + 8)), Reason::Undecoded)]
        );
    }
    // Decoded words that transfer no control keep the number: `wfi` is the
    // decoder's, as `fence.i` and `mret` are.
    for word in [WFI, FENCE_I, MRET] {
        let bound = analyze(&holding(word), &[], &[])
            .unwrap()
            .bound(at(TEXT))
            .unwrap();
        assert_eq!(bound.bytes, Some(Offset::new(16)), "{word:#010x}");
    }
}

#[test]
fn a_frame_set_by_a_shift_add_of_a_constant_is_observed() {
    // A frame of more than 4 KiB: `li a0, -0x31a; shNadd sp, a0, sp`, and
    // `li a0, 0x31a; shNadd sp, a0, sp` gives it back.
    const LI_DOWN: u32 = 0xce60_0513; // li a0, -0x31a
    const LI_UP: u32 = 0x31a0_0513; // li a0, 0x31a
    for (shift_add, frame) in [
        (0x2025_2133, 0x31a << 1), // sh1add sp, a0, sp
        (0x2025_4133, 0x31a << 2), // sh2add sp, a0, sp
        (0x2025_6133, 0x31a << 3), // sh3add sp, a0, sp
    ] {
        let image = executable(&[Symbol {
            name: "root",
            words: vec![LI_DOWN, shift_add, LI_UP, shift_add, RET],
            frame: None,
        }]);
        let analysis = analyze(&image, &[], &[]).unwrap();
        let facts = &analysis.functions[&at(TEXT)];
        assert!(facts.complete, "{shift_add:#x}");
        assert_eq!(facts.observed, Some(Offset::new(frame)), "{shift_add:#x}");
        assert_eq!(
            analysis.bound(at(TEXT)).unwrap().bytes,
            Some(Offset::new(frame))
        );
    }
}

#[test]
fn a_frame_is_observed_across_fence_i_without_a_record() {
    // Zifencei is decoded: `fence.i` is no gap of the local graph, so the
    // frame a function without a `.stack_sizes` record observes bounds it.
    let image = executable(&[Symbol {
        name: "root",
        words: vec![SP_DOWN_16, SAVE_RA, FENCE_I, LOAD_RA, SP_UP_16, RET],
        frame: None,
    }]);
    let analysis = analyze(&image, &[], &[]).unwrap();
    assert_eq!(
        analysis.functions[&at(TEXT)].observed,
        Some(Offset::new(16))
    );
    let bound = analysis.bound(at(TEXT)).unwrap();
    assert_eq!(bound.bytes, Some(Offset::new(16)));
    assert!(bound.unresolved.is_empty());
}

#[test]
fn a_table_jump_in_a_function_s_code_refuses_the_analysis() {
    for (word, name) in [(CM_JALT_NOP, "cm.jalt 32"), (CM_JT_NOP, "cm.jt 5")] {
        let error = analyze(&holding(word), &[], &[]).unwrap_err();
        assert_eq!(error.code, ErrorCode::Incompatible, "{name}");
        assert!(
            error
                .message
                .starts_with(&format!("{name} at {:#010x}:", TEXT + 8)),
            "{}",
            error.message
        );
    }
}

#[test]
fn a_table_jump_s_bytes_in_a_data_object_refuse_nothing() {
    // The same bytes as words of a sized address table: not code.
    let elf = image(&[leaf(Some(32))], &[CM_JALT_NOP, CM_JT_NOP], true);
    assert_eq!(
        analyze(&elf, &[], &[])
            .unwrap()
            .bound(at(TEXT))
            .unwrap()
            .bytes,
        Some(Offset::new(32))
    );
}

#[test]
fn frame_records_decode_with_uleb128_sizes() {
    let image = executable(&[leaf(Some(32))]);
    assert_eq!(stack_sizes(&image).unwrap(), BTreeMap::from([(TEXT, 32)]));
}

/// An executable of `leaf` whose `.stack_sizes` is one record of `leaf`'s
/// address and the ULEB128 bytes `size`.
fn leaf_recorded(size: &[u8]) -> Vec<u8> {
    let mut records = TEXT.to_le_bytes().to_vec();
    records.extend_from_slice(size);
    let rodata = Rodata {
        words: &[],
        relocated: &[],
        objects: &[],
    };
    recorded(TEXT, &[leaf(None)], &rodata, Some(&records), Some(DECLARED))
}

#[test]
fn a_frame_record_wider_than_32_bits_is_refused() {
    // Five bytes: the largest frame an RV32 image has, 2^32 - 1.
    assert_eq!(
        stack_sizes(&leaf_recorded(&[0xff, 0xff, 0xff, 0xff, 0x0f])).unwrap(),
        BTreeMap::from([(TEXT, u64::from(u32::MAX))])
    );
    // 2^32 is a record the analysis cannot hold as an extent.
    let error = stack_sizes(&leaf_recorded(&[0x80, 0x80, 0x80, 0x80, 0x10])).unwrap_err();
    assert_eq!(error.code, ErrorCode::Integrity);
    // Ten bytes: nine with every low bit set, then the tenth's bit 0 (bit
    // 63 of the value): a record that reads, refused as an extent.
    let mut widest = vec![0xff; 9];
    widest.push(0x01);
    let error = stack_sizes(&leaf_recorded(&widest)).unwrap_err();
    assert_eq!(error.code, ErrorCode::Integrity);
    // Its bit 1 would be bit 64: dropped, the value would read 2^63 - 1.
    let mut wider = vec![0xff; 9];
    wider.push(0x02);
    let error = stack_sizes(&leaf_recorded(&wider)).unwrap_err();
    assert_eq!(error.code, ErrorCode::Integrity);
    // A value whose continuation runs past the section is truncated.
    let error = stack_sizes(&leaf_recorded(&[0x80])).unwrap_err();
    assert_eq!(error.code, ErrorCode::Integrity);
}

/// `slli a0, a0, 2; lui a2, %hi(RODATA); addi a2, a2, 0; add a0, a0, a2;
/// lw a0, 0(a0); jr a0`, then two returns as the table's arms; `bounded`
/// first checks the index: `li a1, 1; bltu a1, a0, <first arm>`.
fn dispatch(bounded: bool) -> Symbol {
    indexed_dispatch(bounded, SCALED_ADD)
}

/// `slli a0, a0, 2` then `add a0, a0, a2`: the base set's word index.
const SCALED_ADD: [u32; 2] = [0x0025_1513, 0x00c5_0533];

/// `nop` then Zba `sh2add a0, a0, a2`: the same word index in one
/// instruction, the arms at the same addresses.
const SHIFT_ADD_2: [u32; 2] = [0x0000_0013, 0x20c5_4533];

/// [`dispatch`] with its index formed by `index`: the instruction in place
/// of `slli` and the one in place of `add`.
fn indexed_dispatch(bounded: bool, index: [u32; 2]) -> Symbol {
    let check: &[u32] = if bounded {
        &[0x0010_0593, 0x00a5_ee63]
    } else {
        &[]
    };
    let mut words = check.to_vec();
    words.extend([
        index[0],
        0x0000_2637,
        0x0006_0613,
        index[1],
        0x0005_2503,
        0x0005_0067,
        RET,
        RET,
    ]);
    Symbol {
        name: "dispatch",
        words,
        frame: Some(0),
    }
}

#[test]
fn a_bounded_jump_table_reads_exactly_its_entries() {
    // Two arms; the word after the table is not an entry.
    let image = image(&[dispatch(true)], &[TEXT + 32, TEXT + 36, 0x5000], false);
    assert_eq!(swept(&image).unwrap().transfers, []);
    assert_eq!(
        analyze(&image, &[], &[])
            .unwrap()
            .bound(at(TEXT))
            .unwrap()
            .bytes,
        Some(Offset::new(0))
    );
}

#[test]
fn a_bounded_table_entry_out_of_the_function_is_a_jump() {
    let image = image(&[dispatch(true)], &[TEXT + 32, 0x5000], false);
    let transfers: Vec<_> = swept(&image)
        .unwrap()
        .transfers
        .iter()
        .map(|t| (t.site, t.target, t.kind))
        .collect();
    assert_eq!(
        transfers,
        [(at(TEXT + 28), Some(at(0x5000)), TransferKind::Tail)]
    );
    let bound = analyze(&image, &[], &[]).unwrap().bound(at(TEXT)).unwrap();
    assert_eq!(bound.reasons(), BTreeMap::from([(Reason::OutsideImage, 1)]));
}

#[test]
fn a_table_base_set_before_an_exit_is_found_by_its_dispatch_record() {
    // `lui s4, %hi(RODATA)`, a branch around an early return, then a
    // bounded dispatch through `s4`, as the ROM's `spi_slave_download`
    // does: the linear sweep forgets `s4` at the return, the value analysis
    // follows the branch, so only its `Dispatch` record locates the table.
    let arm = [LOAD_RA, SP_UP_16, RET];
    let mut words = vec![
        SP_DOWN_16,
        SAVE_RA,
        0x0000_2a37, // lui s4, 0x2
        0x0005_1863, // bnez a0, <the dispatch>
    ];
    words.extend(arm);
    words.extend([
        0x0010_0593, // li a1, 1
        0x00a5_ea63, // bltu a1, a0, <first arm>
        0x0025_1513, // slli a0, a0, 2
        0x0145_0533, // add a0, a0, s4
        0x0005_2503, // lw a0, 0(a0)
        0x0005_0067, // jr a0
    ]);
    words.extend(arm);
    words.extend(arm);
    let image = image(
        &[Symbol {
            name: "root",
            words,
            frame: Some(16),
        }],
        &[TEXT + 52, TEXT + 64],
        false,
    );
    assert!(swept(&image).unwrap().jumps.is_empty());
    let analysis = analyze(&image, &[], &[]).unwrap();
    assert!(analysis.functions[&at(TEXT)].complete);
    assert_eq!(
        analysis.bound(at(TEXT)).unwrap().bytes,
        Some(Offset::new(16))
    );
}

#[test]
fn a_shift_add_jump_table_reads_exactly_its_entries() {
    let image = image(
        &[indexed_dispatch(true, SHIFT_ADD_2)],
        &[TEXT + 32, TEXT + 36, 0x5000],
        false,
    );
    let swept = swept(&image).unwrap();
    assert_eq!(swept.transfers, []);
    assert_eq!(
        swept.jumps,
        [(at(TEXT + 28), vec![at(TEXT + 32), at(TEXT + 36)])]
    );
    let bound = analyze(&image, &[], &[]).unwrap().bound(at(TEXT)).unwrap();
    assert_eq!(bound.bytes, Some(Offset::new(0)));
}

#[test]
fn a_shift_add_jump_table_without_a_bound_stays_unknown() {
    let image = image(
        &[indexed_dispatch(false, SHIFT_ADD_2)],
        &[TEXT + 24, TEXT + 28],
        false,
    );
    let bound = analyze(&image, &[], &[]).unwrap().bound(at(TEXT)).unwrap();
    assert_eq!(bound.bytes, None);
    assert_eq!(
        bound.unresolved,
        [(Place::Site(at(TEXT + 20)), Reason::IndirectJump)]
    );
}

#[test]
fn a_labelled_table_indexed_by_shift_add_is_read_from_its_relocations() {
    // The compiler's table at any index, as `hil-aes` built with Zba
    // indexes `adoption::Error::name`'s.
    let image = labelled(
        &[indexed_dispatch(false, SHIFT_ADD_2)],
        &[TEXT + 24, TEXT + 28],
    );
    let swept = swept(&image).unwrap();
    assert_eq!(swept.transfers, []);
    assert_eq!(
        swept.jumps,
        [(at(TEXT + 20), vec![at(TEXT + 24), at(TEXT + 28)])]
    );
    let bound = analyze(&image, &[], &[]).unwrap().bound(at(TEXT)).unwrap();
    assert_eq!(bound.bytes, Some(Offset::new(0)));
}

#[test]
fn only_a_word_scaled_shift_add_indexes_a_table() {
    // `sh1add a0, a0, a2` and `sh3add a0, a0, a2` scale by a halfword and a
    // doubleword: the sweep selects no word entry by them.
    for index in [[0x0000_0013, 0x20c5_2533], [0x0000_0013, 0x20c5_6533]] {
        let image = image(
            &[indexed_dispatch(true, index)],
            &[TEXT + 32, TEXT + 36, 0x5000],
            false,
        );
        assert!(swept(&image).unwrap().jumps.is_empty());
    }
}

/// A word table indexed through `a3` and bounded by `bound`: `bound`;
/// `lui a2, %hi(RODATA)`; `addi a2, a2, 0`; `sh2add a3, a3, a2`;
/// `lw a3, 0(a3)`; `jr a3`, then two returns as the table's arms.
fn byte_dispatch(bound: u32) -> Symbol {
    Symbol {
        name: "dispatch",
        words: vec![
            bound,
            0x0000_2637,
            0x0006_0613,
            0x20c6_c6b3,
            0x0006_a683,
            0x0006_8067,
            RET,
            RET,
        ],
        frame: Some(0),
    }
}

#[test]
fn a_byte_zero_extension_bounds_a_table_by_256_entries() {
    // `93 f6 f6 0f` is `andi a3, a3, 255` (`zext.b`); `e1 9e 01 00` is Zcb
    // `c.zext.b a3` then `c.nop`, which the decoder gives as the same `andi`.
    let table: Vec<u32> = (0..256).map(|i| TEXT + 24 + 4 * (i % 2)).collect();
    for bound in [0x0ff6_f693, 0x0001_9ee1] {
        let image = image(&[byte_dispatch(bound)], &table, false);
        let swept = swept(&image).unwrap();
        assert_eq!(swept.jumps.len(), 1, "{bound:#010x}");
        assert_eq!(swept.jumps[0].1.len(), 256, "{bound:#010x}");
        let bound = analyze(&image, &[], &[]).unwrap().bound(at(TEXT)).unwrap();
        assert_eq!(bound.bytes, Some(Offset::new(0)));
    }
}

#[test]
fn an_unbounded_jump_table_stays_unknown() {
    // Without a bound or a sized table object, entries past the readable
    // ones could leave the function.
    let image = image(&[dispatch(false)], &[TEXT + 24, TEXT + 28], false);
    let bound = analyze(&image, &[], &[]).unwrap().bound(at(TEXT)).unwrap();
    assert_eq!(bound.bytes, None);
    assert_eq!(
        bound.unresolved,
        [(Place::Site(at(TEXT + 20)), Reason::IndirectJump)]
    );
}

#[test]
fn a_jump_through_a_sized_table_object_keeps_only_entries_out_of_the_function() {
    let image = image(&[dispatch(false)], &[TEXT + 24, 0x5000], true);
    let analysis = analyze(&image, &[], &[]).unwrap();
    let jumps: Vec<_> = analysis.functions[&at(TEXT)]
        .transfers
        .iter()
        .map(|t| (t.site, t.target))
        .collect();
    assert_eq!(jumps, [(at(TEXT + 20), Some(at(0x5000)))]);
}

#[test]
fn a_call_through_a_constant_table_object_reaches_every_entry() {
    // root: lui s11, %hi(RODATA); addi s11, s11, 0; then, past a merge
    // where the sweep forgets the constant but the value analysis keeps it,
    // slli a0, a0, 2; add a0, a0, s11; lw a0, 0(a0); jalr a0, at depth 16.
    let (small, large) = (TEXT + 52, TEXT + 64);
    let image = image(
        &[
            Symbol {
                name: "root",
                words: vec![
                    SP_DOWN_16,
                    SAVE_RA,
                    0x0000_2db7,
                    0x000d_8d93,
                    BRANCH_NEXT,
                    0x0025_1513,
                    0x01b5_0533,
                    0x0005_2503,
                    0x0005_00e7,
                    LOAD_RA,
                    SP_UP_16,
                    RET,
                    RET,
                ],
                frame: Some(16),
            },
            Symbol {
                name: "small",
                words: vec![SP_DOWN_16, SP_UP_16, RET],
                frame: Some(16),
            },
            Symbol {
                name: "large",
                words: vec![SP_DOWN_32, SP_UP_32, RET],
                frame: Some(32),
            },
        ],
        &[small, large, small],
        true,
    );
    let analysis = analyze(&image, &[], &[]).unwrap();
    let calls: Vec<_> = analysis.functions[&at(TEXT)]
        .transfers
        .iter()
        .map(|t| (t.site, t.target))
        .collect();
    assert_eq!(
        calls,
        [
            (at(TEXT + 32), Some(at(small))),
            (at(TEXT + 32), Some(at(large)))
        ]
    );
    let bound = analysis.bound(at(TEXT)).unwrap();
    assert_eq!(bound.bytes, Some(Offset::new(48)));
    assert_eq!(
        bound.path,
        [(at(TEXT), Offset::new(16)), (at(large), Offset::new(32))]
    );
    // The machine code's own table resolves the site, on no assumption.
    let taken = TakenSite {
        targets: 2,
        source: SiteSource::Code(CodeFact::JumpTable),
    };
    assert_eq!(bound.sites, BTreeMap::from([(at(TEXT + 32), taken)]));
    assert!(bound.assumptions.is_empty());
}

#[test]
fn a_table_base_rewritten_before_the_call_stays_unresolved() {
    // As above, but `addi s11, s11, 4` after the indexing `add`.
    let image = image(
        &[Symbol {
            name: "root",
            words: vec![
                SP_DOWN_16,
                SAVE_RA,
                0x0000_2db7,
                0x000d_8d93,
                BRANCH_NEXT,
                0x0025_1513,
                0x01b5_0533,
                0x004d_8d93,
                0x0005_2503,
                0x0005_00e7,
                LOAD_RA,
                SP_UP_16,
                RET,
            ],
            frame: Some(16),
        }],
        &[TEXT, TEXT],
        true,
    );
    let bound = analyze(&image, &[], &[]).unwrap().bound(at(TEXT)).unwrap();
    assert_eq!(bound.bytes, None);
    assert_eq!(bound.reasons(), BTreeMap::from([(Reason::LoadedCall, 1)]));
}

#[test]
fn analysed_jump_targets_inside_the_function_are_not_transfers() {
    // li a0, 0; beqz a1, 1f; li a0, 1; 1: slli a0, a0, 2; lui a2,
    // %hi(RODATA); addi a2, a2, 0; add a0, a0, a2; lw a0, 0(a0); jr a0;
    // ret. The value analysis knows the index is 0 or 1: entry 0 is the
    // local `ret`, entry 1 the function `leaf`.
    let leaf_address = TEXT + 40;
    let image = image(
        &[
            Symbol {
                name: "dispatch",
                words: vec![
                    0x0000_0513,
                    0x0005_8463,
                    0x0010_0513,
                    0x0025_1513,
                    0x0000_2637,
                    0x0006_0613,
                    0x00c5_0533,
                    0x0005_2503,
                    0x0005_0067,
                    RET,
                ],
                frame: Some(0),
            },
            leaf(Some(32)),
        ],
        &[TEXT + 36, leaf_address],
        false,
    );
    let analysis = analyze(&image, &[], &[]).unwrap();
    let jumps: Vec<_> = analysis.functions[&at(TEXT)]
        .transfers
        .iter()
        .map(|t| (t.site, t.target, t.kind))
        .collect();
    assert_eq!(
        jumps,
        [(at(TEXT + 32), Some(at(leaf_address)), TransferKind::Tail)]
    );
    assert_eq!(
        analysis.bound(at(TEXT)).unwrap().bytes,
        Some(Offset::new(32))
    );
}

#[test]
fn a_call_into_a_companion_runs_below_its_site() {
    // root calls a function of a ROM-like companion ELF at 0x9000, which
    // has no .stack_sizes: its frame is the observed one.
    let rom = 0x9000;
    let image = image(
        &[Symbol {
            name: "root",
            words: vec![
                SP_DOWN_16,
                SAVE_RA,
                call(TEXT + 8, rom),
                LOAD_RA,
                SP_UP_16,
                RET,
            ],
            frame: Some(16),
        }],
        &[],
        false,
    );
    let companion = placed(rom, &[leaf(None)], &[], false, false);
    let alone = analyze(&image, &[], &[]).unwrap().bound(at(TEXT)).unwrap();
    assert_eq!(alone.reasons(), BTreeMap::from([(Reason::OutsideImage, 1)]));
    let with_rom = analyze(&image, &[&companion], &[]).unwrap();
    assert_eq!(
        with_rom.functions[&at(rom)].source,
        Some(FrameSource::Observed)
    );
    let bound = with_rom.bound(at(TEXT)).unwrap();
    assert_eq!(bound.bytes, Some(Offset::new(48)));
    assert_eq!(
        bound.path,
        [(at(TEXT), Offset::new(16)), (at(rom), Offset::new(32))]
    );
}

#[test]
fn companions_may_not_overlap() {
    let image = executable(&[leaf(Some(32))]);
    let error = analyze(&image, &[&image], &[]).unwrap_err();
    assert_eq!(error.code, ErrorCode::Integrity);
}

#[test]
fn a_zero_table_entry_is_an_empty_slot_not_a_call() {
    // The sized table holds `leaf` and an empty `Option<fn>` slot.
    let leaf_address = TEXT + 48 + 4;
    let image = image(
        &[
            Symbol {
                name: "root",
                words: vec![
                    SP_DOWN_16,
                    SAVE_RA,
                    0x0000_2db7,
                    0x000d_8d93,
                    BRANCH_NEXT,
                    0x0025_1513,
                    0x01b5_0533,
                    0x0005_2503,
                    0x0005_00e7,
                    LOAD_RA,
                    SP_UP_16,
                    RET,
                    RET,
                ],
                frame: Some(16),
            },
            leaf(Some(32)),
        ],
        &[leaf_address, 0],
        true,
    );
    let analysis = analyze(&image, &[], &[]).unwrap();
    let calls: Vec<_> = analysis.functions[&at(TEXT)]
        .transfers
        .iter()
        .map(|t| (t.site, t.target))
        .collect();
    assert_eq!(calls, [(at(TEXT + 32), Some(at(leaf_address)))]);
    assert_eq!(
        analysis.bound(at(TEXT)).unwrap().bytes,
        Some(Offset::new(48))
    );
}

#[test]
fn a_global_untyped_code_label_is_a_function() {
    // A companion whose only symbol is an untyped global label, as the ROM's
    // `__call_*` trampolines are, reached by `j` to the real function.
    let rom = 0x9000;
    let mut companion = placed(rom, &[leaf(None)], &[], false, false);
    // Turn the symbol `leaf` into STB_GLOBAL, STT_NOTYPE with no size.
    let mut record = rom.to_le_bytes().to_vec();
    record.extend_from_slice(&12u32.to_le_bytes());
    record.push(0x12);
    let symtab = companion
        .windows(record.len())
        .position(|w| w == record)
        .expect("leaf's symbol entry");
    companion[symtab + 4..symtab + 8].copy_from_slice(&0u32.to_le_bytes());
    companion[symtab + 8] = 0x10;
    let functions = functions(&companion).unwrap();
    assert_eq!(functions.len(), 1);
    assert_eq!(
        (functions[0].address.get(), functions[0].size.get()),
        (rom, 12)
    );
}

#[test]
fn a_labelled_jump_table_is_read_from_its_relocations() {
    // No bounds check: the relocations alone name the table's entries.
    let image = labelled(&[dispatch(false)], &[TEXT + 24, TEXT + 28]);
    let swept = swept(&image).unwrap();
    assert_eq!(swept.transfers, []);
    assert_eq!(
        swept.jumps,
        [(at(TEXT + 20), vec![at(TEXT + 24), at(TEXT + 28)])]
    );
    let bound = analyze(&image, &[], &[]).unwrap().bound(at(TEXT)).unwrap();
    assert_eq!(bound.bytes, Some(Offset::new(0)));
}

#[test]
fn a_labelled_dispatch_at_a_constant_names_its_table() {
    // `lui/addi a2` make the table's address; `jr` at `TEXT + 20`
    // dispatches through it.
    let table = [TEXT + 24, TEXT + 28];
    let dispatch_of = TableDispatch {
        site: at(TEXT + 20),
        table: at(RODATA),
    };
    let labelled = labelled(&[dispatch(false)], &table);
    assert_eq!(swept(&labelled).unwrap().compiler_tables, [dispatch_of]);
    let analysis = analyze(&labelled, &[], &[]).unwrap();
    assert_eq!(analysis.functions[&at(TEXT)].jump_tables, [dispatch_of]);
    // An unlabelled table of known length is no compiler's jump table.
    let bounded = image(&[dispatch(true)], &[TEXT + 32, TEXT + 36], false);
    assert_eq!(swept(&bounded).unwrap().compiler_tables, []);
}

/// A labelled dispatch whose entry's address the code makes once and
/// carries through a stack slot to the load, as a compiler that hoists it
/// out of a loop does, the index unknown.
fn spilled_dispatch() -> Symbol {
    Symbol {
        name: "spilled",
        frame: Some(16),
        words: vec![
            SP_DOWN_16,
            0x0025_1513, // slli a0, a0, 2
            0x0000_2637, // lui a2, 2
            0x0006_0613, // addi a2, a2, 0: the labelled table
            0x00c5_0533, // add a0, a0, a2
            0x00a1_2023, // sw a0, 0(sp)
            0x0001_2503, // lw a0, 0(sp)
            0x0005_2503, // lw a0, 0(a0)
            SP_UP_16,
            0x0005_0067, // jr a0
            RET,
            RET,
        ],
    }
}

#[test]
fn a_table_dispatched_through_a_stack_slot_is_its_unresolved_jump_s_hole_alone() {
    let image = labelled(&[spilled_dispatch()], &[TEXT + 40, TEXT + 44]);
    let analysis = analyze(&image, &[], &[]).unwrap();
    // Neither the sweep nor the value analysis knows the base: the jump
    // stays unresolved, through the word it loaded.
    let unresolved: Vec<_> = analysis.functions[&at(TEXT)]
        .transfers
        .iter()
        .map(|transfer| (transfer.site, transfer.target, transfer.source))
        .collect();
    assert_eq!(
        unresolved,
        [(at(TEXT + 36), None, Some(TargetSource::Memory))]
    );
    assert_eq!(analysis.functions[&at(TEXT)].jump_tables, []);
    // The table's structure is no reason against every bound.
    let resolutions = with_facts(&image, |facts| {
        let view = jump_tables::view(facts, &mut Work::new(u64::MAX))?;
        Ok(jump_tables::resolutions(&view, &analysis))
    })
    .unwrap();
    assert_eq!(resolutions, Resolutions::new());
    // The jump is a hole: no bound of the function.
    assert_eq!(analysis.bound(at(TEXT)).unwrap().bytes, None);
}

#[test]
fn a_relocation_that_disagrees_with_its_word_fails() {
    let mut image = labelled(&[dispatch(false)], &[TEXT + 24, TEXT + 28]);
    let mut entry = RODATA.to_le_bytes().to_vec();
    entry.extend_from_slice(&1u32.to_le_bytes());
    entry.extend_from_slice(&(TEXT + 24).to_le_bytes());
    let at = image
        .windows(entry.len())
        .position(|w| w == entry)
        .expect("the first entry's relocation");
    image[at + 8..at + 12].copy_from_slice(&(TEXT + 20).to_le_bytes());
    let error = analyze(&image, &[], &[]).unwrap_err();
    assert_eq!(error.code, ErrorCode::Integrity);
}

#[test]
fn a_labelled_table_completes_the_control_flow_graph() {
    // The table's entries become edges of the value analysis's graph, so its
    // arms are analysed; without them the graph stops at the jump.
    let table = [TEXT + 24, TEXT + 28];
    let known = analyze(&labelled(&[dispatch(false)], &table), &[], &[]).unwrap();
    assert!(known.functions[&at(TEXT)].complete);
    let unknown = analyze(&image(&[dispatch(false)], &table, false), &[], &[]).unwrap();
    assert!(!unknown.functions[&at(TEXT)].complete);
}

/// An image whose `root` calls the companion's function at `ROM`, which
/// jumps through an unlabelled table it cannot bound.
const ROM: u32 = 0x9000;

fn calls_rom() -> Vec<u8> {
    image(
        &[Symbol {
            name: "root",
            words: vec![
                SP_DOWN_16,
                SAVE_RA,
                call(TEXT + 8, ROM),
                LOAD_RA,
                SP_UP_16,
                RET,
            ],
            frame: Some(16),
        }],
        &[],
        false,
    )
}

fn summary(name: &str, address: u32, frame: u64) -> Summary {
    Summary {
        name: name.into(),
        address: at(address),
        frame,
        calls: Vec::new(),
    }
}

#[test]
fn a_summary_stands_for_a_companion_function_the_code_does_not_bound() {
    let rom = placed(ROM, &[dispatch(false)], &[], false, false);
    let image = calls_rom();
    let alone = analyze(&image, &[&rom], &[])
        .unwrap()
        .bound(at(TEXT))
        .unwrap();
    assert_eq!(alone.bytes, None);
    let analysis = analyze(&image, &[&rom], &[summary("dispatch", ROM, 0)]).unwrap();
    assert_eq!(
        analysis.functions[&at(ROM)].source,
        Some(FrameSource::Summary)
    );
    assert_eq!(analysis.summaries, BTreeSet::from(["dispatch".to_owned()]));
    assert_eq!(
        analysis.bound(at(TEXT)).unwrap().bytes,
        Some(Offset::new(16))
    );
}

/// A companion at `ROM` whose `dispatch` calls `leaf` (at `ROM + 32`) and
/// its own `ret` at `ROM + 28`, then jumps through `a0`, which nothing
/// resolves.
fn rom_calling_leaf() -> Vec<u8> {
    let dispatch = Symbol {
        name: "dispatch",
        words: vec![
            SP_DOWN_16,
            SAVE_RA,
            call(ROM + 8, ROM + 32),
            call(ROM + 12, ROM + 28),
            LOAD_RA,
            SP_UP_16,
            0x0005_0067, // jalr zero, 0(a0)
            RET,
        ],
        frame: None,
    };
    placed(ROM, &[dispatch, leaf(None)], &[], false, false)
}

#[test]
fn a_summary_that_leaves_out_a_resolved_callee_is_refused() {
    let rom = rom_calling_leaf();
    let image = calls_rom();
    let refused = analyze(&image, &[&rom], &[summary("dispatch", ROM, 16)]).unwrap();
    assert!(refused.summaries.is_empty());
    let facts = &refused.functions[&at(ROM)];
    assert_ne!(facts.source, Some(FrameSource::Summary));
    // The call of `leaf` is the hole; the call of the function's own code
    // is not.
    assert_eq!(facts.holes, [(at(ROM + 8), Reason::SummaryOmits)]);
    let bound = refused.bound(at(TEXT)).unwrap();
    assert_eq!(bound.bytes, None);
    assert!(
        bound
            .unresolved
            .contains(&(Place::Site(at(ROM + 8)), Reason::SummaryOmits))
    );
    // Naming the callee admits the summary: root's 16 bytes, the summary's
    // 16, then `leaf`'s 32 below the summary's frame.
    let mut naming = summary("dispatch", ROM, 16);
    naming.calls = vec!["leaf".into()];
    let applied = analyze(&image, &[&rom], &[naming]).unwrap();
    assert_eq!(applied.summaries, BTreeSet::from(["dispatch".to_owned()]));
    assert!(applied.functions[&at(ROM)].holes.is_empty());
    let bound = applied.bound(at(TEXT)).unwrap();
    assert_eq!(bound.bytes, Some(Offset::new(64)));
}

/// `jal t0, target` at `site`: a call linking the alternate link register.
fn call_t0(site: u32, target: u32) -> u32 {
    call(site, target) & !(31 << 7) | (5 << 7)
}

/// `jalr zero, 0(t0)`: the return of a callee linked through `t0`.
const RETURN_T0: u32 = 0x0002_8067;

/// `root` (16-byte record) calls `callee` (at `TEXT + 28`) through `t0`,
/// then `leaf` through `ra`.
fn calls_through_t0(callee: Symbol) -> Vec<u8> {
    let callee_address = TEXT + 28;
    let leaf_address = callee_address + 4 * callee.words.len() as u32;
    executable(&[
        Symbol {
            name: "root",
            words: vec![
                SP_DOWN_16,
                SAVE_RA,
                call_t0(TEXT + 8, callee_address),
                call(TEXT + 12, leaf_address),
                LOAD_RA,
                SP_UP_16,
                RET,
            ],
            frame: Some(16),
        },
        callee,
        leaf(Some(32)),
    ])
}

#[test]
fn a_call_through_t0_is_unresolved_unless_its_callee_keeps_sp() {
    // Millicode's shape: the callee lowers `sp` and returns through `t0`
    // with it lowered, so every later depth of the caller is short.
    let save = Symbol {
        name: "save",
        words: vec![SP_DOWN_16, RETURN_T0],
        frame: None,
    };
    let analysis = analyze(&calls_through_t0(save), &[], &[]).unwrap();
    assert!(!analysis.functions[&at(TEXT + 28)].keeps_sp);
    let bound = analysis.bound(at(TEXT)).unwrap();
    assert_eq!(bound.bytes, None);
    assert_eq!(
        bound.unresolved,
        [(Place::Site(at(TEXT + 8)), Reason::UnpreservedCall)]
    );
    // An outlined body's shape: it never moves `sp`, so the contract holds.
    let outlined = Symbol {
        name: "outlined",
        words: vec![0x0006_8793, RETURN_T0], // mv a5, a3
        frame: None,
    };
    let analysis = analyze(&calls_through_t0(outlined), &[], &[]).unwrap();
    assert!(analysis.functions[&at(TEXT + 28)].keeps_sp);
    let bound = analysis.bound(at(TEXT)).unwrap();
    assert_eq!(bound.bytes, Some(Offset::new(48)));
}

/// Rule 3 in the image's own code: a jump through `t0` is a return only
/// where every entry links `t0`, the function does not write `t0` and the
/// jump is its only way out; otherwise it is an indirect jump, a hole.
#[test]
fn a_jump_through_t0_is_a_return_only_by_rule_3() {
    const MV_A5_A3: u32 = 0x0006_8793;
    const LI_T0_1: u32 = 0x0010_0293; // addi t0, zero, 1
    let callee = TEXT + 28;
    let outlined = |words: Vec<u32>| Symbol {
        name: "outlined",
        words,
        frame: None,
    };
    // Every condition holds: the jump returns, the bound stands.
    let analysis = analyze(
        &calls_through_t0(outlined(vec![MV_A5_A3, RETURN_T0])),
        &[],
        &[],
    )
    .unwrap();
    assert!(analysis.functions[&at(callee)].holes.is_empty());
    assert_eq!(
        analysis.bound(at(TEXT)).unwrap().bytes,
        Some(Offset::new(48))
    );
    // It writes `t0`.
    let analysis = analyze(
        &calls_through_t0(outlined(vec![LI_T0_1, RETURN_T0])),
        &[],
        &[],
    )
    .unwrap();
    let bound = analysis.bound(at(TEXT)).unwrap();
    assert_eq!(bound.bytes, None);
    assert!(
        bound
            .unresolved
            .contains(&(Place::Site(at(callee + 4)), Reason::IndirectJump)),
        "{bound:?}"
    );
    // It has another way out.
    let analysis = analyze(&calls_through_t0(outlined(vec![RETURN_T0, RET])), &[], &[]).unwrap();
    let bound = analysis.bound(at(TEXT)).unwrap();
    assert!(
        bound
            .unresolved
            .contains(&(Place::Site(at(callee)), Reason::IndirectJump)),
        "{bound:?}"
    );
    // Another entry links `ra`, or links nothing (a tail jump).
    for second in [
        call(TEXT + 12, callee),
        call(TEXT + 12, callee) & !(31 << 7),
    ] {
        let elf = executable(&[
            Symbol {
                name: "root",
                words: vec![
                    SP_DOWN_16,
                    SAVE_RA,
                    call_t0(TEXT + 8, callee),
                    second,
                    LOAD_RA,
                    SP_UP_16,
                    RET,
                ],
                frame: Some(16),
            },
            outlined(vec![MV_A5_A3, RETURN_T0]),
        ]);
        let analysis = analyze(&elf, &[], &[]).unwrap();
        assert_eq!(
            analysis.functions[&at(callee)].holes,
            [(at(callee + 4), Reason::IndirectJump)],
            "{second:#010x}"
        );
    }
}

/// A function only `jal t0` enters, whose address a relocated word in data
/// makes: an indirect transfer may enter there, linking no `t0`, so its
/// jump through `t0` is an indirect jump.
#[test]
fn a_jump_through_t0_of_a_function_whose_address_is_made_is_no_return() {
    let callee = TEXT + 28;
    let root = || Symbol {
        name: "root",
        words: vec![
            SP_DOWN_16,
            SAVE_RA,
            call_t0(TEXT + 8, callee),
            BRANCH_NEXT,
            LOAD_RA,
            SP_UP_16,
            RET,
        ],
        frame: Some(16),
    };
    let outlined = || Symbol {
        name: "outlined",
        words: vec![0x0006_8793, RETURN_T0], // mv a5, a3
        frame: None,
    };
    let held = built(
        TEXT,
        &[root(), outlined()],
        &Rodata {
            words: &[callee],
            relocated: &[0],
            objects: &[("holder", 0, 4)],
        },
    );
    let analysis = analyze(&held, &[], &[]).unwrap();
    assert_eq!(
        analysis.functions[&at(callee)].holes,
        [(at(callee + 4), Reason::IndirectJump)]
    );
    // The same word without its relocation makes no address.
    let unheld = built(
        TEXT,
        &[root(), outlined()],
        &Rodata {
            words: &[callee],
            relocated: &[],
            objects: &[("holder", 0, 4)],
        },
    );
    let analysis = analyze(&unheld, &[], &[]).unwrap();
    assert!(analysis.functions[&at(callee)].holes.is_empty());
}

#[test]
fn rule_3_needs_an_entry_and_one_way_out() {
    let t0 = oer_tools_analysis_riscv_decode::Reg::T0.number();
    let ra = oer_tools_analysis_riscv_decode::Reg::RA.number();
    assert!(crate::sweep::alternate_return([t0, t0], false, 1));
    assert!(!crate::sweep::alternate_return([], false, 1));
    assert!(!crate::sweep::alternate_return([t0, ra], false, 1));
    assert!(!crate::sweep::alternate_return([t0], true, 1));
    assert!(!crate::sweep::alternate_return([t0], false, 2));
}

/// A companion at `ROM` whose `saving` starts with `jal t0, save`, as
/// `__riscv_save_N` callers of the ROM do, then calls `leaf` and returns.
fn rom_saving() -> Vec<u8> {
    let saving = Symbol {
        name: "saving",
        words: vec![call_t0(ROM, ROM + 12), call(ROM + 4, ROM + 20), RET],
        frame: None,
    };
    let save = Symbol {
        name: "save",
        words: vec![SP_DOWN_16, RETURN_T0],
        frame: None,
    };
    placed(ROM, &[saving, save, leaf(None)], &[], false, false)
}

#[test]
fn a_summary_s_calls_run_below_its_frame_whatever_depth_its_entry_measured() {
    let rom = rom_saving();
    let image = calls_rom();
    let alone = analyze(&image, &[&rom], &[]).unwrap();
    // The value analysis measures 0 at the entry's `jal t0`, the summary's
    // site, and keeps `sp` there across it.
    assert_eq!(
        alone.functions[&at(ROM)].site_depths.get(&at(ROM)),
        Some(&Offset::new(0))
    );
    let bound = alone.bound(at(TEXT)).unwrap();
    assert!(
        bound
            .unresolved
            .contains(&(Place::Site(at(ROM)), Reason::UnpreservedCall))
    );
    let mut reviewed = summary("saving", ROM, 16);
    reviewed.calls = vec!["save".into(), "leaf".into()];
    let analysis = analyze(&image, &[&rom], &[reviewed]).unwrap();
    assert_eq!(
        analysis.functions[&at(ROM)].source,
        Some(FrameSource::Summary)
    );
    // root's 16 bytes, the summary's 16, then `leaf`'s 32 below them.
    let bound = analysis.bound(at(TEXT)).unwrap();
    assert_eq!(bound.bytes, Some(Offset::new(64)));
}

#[test]
fn a_summary_stands_for_an_undecoded_encoding() {
    let rom = placed(
        ROM,
        &[Symbol {
            name: "opaque",
            words: vec![CUSTOM_0, RET],
            // A record bounds the frame, yet the hole keeps the machine
            // code from bounding the function.
            frame: Some(8),
        }],
        &[],
        false,
        false,
    );
    let analysis = analyze(&calls_rom(), &[&rom], &[summary("opaque", ROM, 8)]).unwrap();
    assert!(analysis.functions[&at(ROM)].holes.is_empty());
    let bound = analysis.bound(at(TEXT)).unwrap();
    assert_eq!(bound.bytes, Some(Offset::new(24)));
}

#[test]
fn a_summary_must_agree_with_code_the_analysis_bounds() {
    let rom = placed(ROM, &[leaf(None)], &[], false, false);
    let image = calls_rom();
    assert!(analyze(&image, &[&rom], &[summary("leaf", ROM, 32)]).is_ok());
    let error = analyze(&image, &[&rom], &[summary("leaf", ROM, 16)]).unwrap_err();
    assert_eq!(error.code, ErrorCode::Integrity);
}

#[test]
fn a_summary_must_name_its_function_s_address() {
    let rom = placed(ROM, &[leaf(None)], &[], false, false);
    let image = calls_rom();
    for wrong in [summary("leaf", ROM + 4, 32), summary("other", ROM, 32)] {
        let error = analyze(&image, &[&rom], &[wrong]).unwrap_err();
        assert_eq!(error.code, ErrorCode::Integrity);
    }
}

#[test]
fn a_summary_the_image_does_not_reach_is_unused() {
    // Another image of the platform may reach it; the platform's audit
    // fails on a summary no image uses.
    let rom = placed(ROM, &[leaf(None)], &[], false, false);
    let image = executable(&[leaf(Some(32))]);
    let analysis = analyze(&image, &[&rom], &[summary("leaf", ROM, 32)]).unwrap();
    assert!(analysis.summaries.is_empty());
    assert_eq!(
        analysis.functions[&at(ROM)].source,
        Some(FrameSource::Observed)
    );
}

#[test]
fn the_platform_rom_summaries_parse() {
    let sources = [include_str!(
        "../../../../chips/esp32s31/facts/rom-functions.toml"
    )];
    assert!(!sources.is_empty());
    for text in sources {
        assert!(
            parse_summaries(text)
                .unwrap()
                .iter()
                .any(|s| s.name == "memset")
        );
    }
}

#[test]
fn only_data_neither_writable_nor_executable_reads_as_constant() {
    let elf = image(
        &[Symbol {
            name: "f",
            words: vec![RET],
            frame: Some(0),
        }],
        &[0x1234_5678],
        true,
    );
    let words = with_facts(&elf, |facts| {
        Ok([
            facts.read_only_word(oer_portable_address_space::Address::new(RODATA)),
            facts.read_only_word(oer_portable_address_space::Address::new(TEXT)),
        ])
    })
    .unwrap();
    // Code loaded into RAM may hold a table the program rewrites.
    assert_eq!(words, [Some(0x1234_5678), None]);
}

/// The platform's interrupt entry up to its handler call
/// (the staged runtime's `PSRAM_TRAP_ENTER`).
const PLATFORM_ENTRY: [u32; 35] = [
    0x3401_1173,
    0x3402_92f3,
    0x0251_6063,
    0x0051_4133,
    0x0051_42b3,
    0x0051_4133,
    0xfb01_0113,
    0x0061_2423,
    0x0401_2023,
    0x0140_006f,
    0xfb01_0113,
    0x0061_2423,
    0x0010_0313,
    0x0461_2023,
    0x0011_2023,
    0x3400_2373,
    0x0061_2223,
    0x0071_2623,
    0x01c1_2823,
    0x01d1_2a23,
    0x01e1_2c23,
    0x01f1_2e23,
    0x02a1_2023,
    0x02b1_2223,
    0x02c1_2423,
    0x02d1_2623,
    0x02e1_2823,
    0x02f1_2a23,
    0x0301_2c23,
    0x0311_2e23,
    0x3000_2373,
    0x0461_2223,
    0x0000_6337,
    0x3003_3073,
    0x3402_9073,
];

/// `entry` words, then `la a0, handler; j dispatch`, a `dispatch` that
/// calls `a0` and a `handler` that returns.
fn trap_image(entry: &[u32]) -> (Vec<u8>, u32) {
    let auipc = TEXT + 4 * entry.len() as u32;
    let dispatch = auipc + 12;
    let handler = dispatch + 4;
    let mut words = entry.to_vec();
    words.push(0x0000_0517); // auipc a0, 0
    words.push(((handler - auipc) << 20) | (10 << 15) | (10 << 7) | 0x13); // addi a0, a0
    words.push(call(auipc + 8, dispatch) - (1 << 7)); // jal zero, dispatch
    let elf = executable(&[
        Symbol {
            name: "entry",
            words,
            frame: None,
        },
        Symbol {
            name: "dispatch",
            words: vec![0x0005_00e7], // jalr ra, 0(a0)
            frame: None,
        },
        Symbol {
            name: "handler",
            words: vec![RET],
            frame: Some(0),
        },
    ]);
    (elf, handler)
}

#[test]
fn the_platform_trap_entry_keeps_its_frame_on_the_interrupt_stack() {
    let (elf, handler) = trap_image(&PLATFORM_ENTRY);
    assert_eq!(
        trap_entry(&elf, TEXT).unwrap(),
        TrapEntry {
            entry: at(TEXT),
            frame: Offset::new(80),
            handler: at(handler),
        }
    );
}

#[test]
fn a_trap_entry_must_move_sp_before_its_first_memory_access() {
    let mut entry = vec![0x0011_2023]; // sw ra, 0(sp)
    entry.extend(PLATFORM_ENTRY);
    let (elf, _) = trap_image(&entry);
    let error = trap_entry(&elf, TEXT).unwrap_err();
    assert!(error.message.contains("outside its frame"), "{error:?}");
}

#[test]
fn a_trap_entry_learns_the_interrupt_stack_only_from_comparing_both_stacks() {
    // csrrw sp, mscratch, sp; addi sp, sp, -16; sw ra, 0(sp): mscratch may
    // hold the interrupted task's sp in a nested trap.
    let (elf, _) = trap_image(&[0x3401_1173, SP_DOWN_16, 0x0011_2023]);
    assert!(trap_entry(&elf, TEXT).is_err());
}

#[test]
fn a_vector_table_names_its_entries_by_relocations() {
    let elf = placed(
        TEXT,
        &[Symbol {
            name: "f",
            words: vec![RET],
            frame: Some(0),
        }],
        &[TEXT, TEXT],
        true,
        true,
    );
    assert_eq!(
        vector_table(&elf, "table").unwrap(),
        [Some(TEXT), Some(TEXT)]
    );
    assert!(vector_table(&elf, "missing").is_err());
}

fn binding(source: u16, line: u8, level: u8, class: u8, hart: u8) -> [u32; 2] {
    [
        u32::from(source) | u32::from(line) << 16 | u32::from(level) << 24,
        u32::from(class) | u32::from(hart) << 8,
    ]
}

/// One binding of a test table: source, line, level, class, hart, and the
/// handler's address or none.
type TableBinding = (u16, u8, u8, u8, u8, Option<u32>);

/// An image whose `__OER_INTERRUPT_TABLE` lists `entries` in the interrupt
/// table's binding layout.
fn table_image(entries: &[TableBinding], relocate_handlers: bool) -> Vec<u8> {
    let handler = Symbol {
        name: "handler",
        words: vec![SP_DOWN_16, SP_UP_16, RET],
        frame: Some(16),
    };
    let mut words = vec![RODATA + 8, entries.len() as u32];
    let mut relocated = vec![0];
    for &(source, line, level, class, hart, target) in entries {
        words.extend(binding(source, line, level, class, hart));
        if target.is_some() && relocate_handlers {
            relocated.push(words.len());
        }
        words.push(target.unwrap_or(0));
    }
    built(
        TEXT,
        &[handler],
        &Rodata {
            words: &words,
            relocated: &relocated,
            objects: &[
                ("__OER_INTERRUPT_TABLE", 0, 8),
                ("entries", 8, 12 * entries.len() as u32),
            ],
        },
    )
}

/// `oer_chips_family_platform_interrupt_table::Binding`, as the chips' contracts give it.
const TABLE: TableLayout = TableLayout {
    entry: Offset::new(12),
    source: Field {
        offset: Offset::new(0),
        size: Offset::new(2),
    },
    line: Field {
        offset: Offset::new(2),
        size: Offset::new(1),
    },
    level: Field {
        offset: Offset::new(3),
        size: Offset::new(1),
    },
    class: Field {
        offset: Offset::new(4),
        size: Offset::new(1),
    },
    core: Field {
        offset: Offset::new(5),
        size: Offset::new(1),
    },
    handler: Offset::new(8),
};

#[test]
fn the_interrupt_table_reads_each_binding_and_its_relocated_handler() {
    let elf = table_image(
        &[(25, 16, 1, 0, 0, Some(TEXT)), (67, 20, 8, 1, 1, None)],
        true,
    );
    let entries = interrupt_table(&elf, "__OER_INTERRUPT_TABLE", &TABLE).unwrap();
    assert_eq!(
        entries,
        [
            TableEntry {
                kind: Kind::Routed {
                    source: 25,
                    class: Class::Hardware
                },
                line: 16,
                level: 1,
                core: 0,
                handler: Some(at(TEXT))
            },
            TableEntry {
                kind: Kind::Routed {
                    source: 67,
                    class: Class::Executor
                },
                line: 20,
                level: 8,
                core: 1,
                handler: None
            },
        ]
    );
}

#[test]
fn a_class_byte_the_table_does_not_name_is_refused() {
    // No class of the table has the bytes 2 and 3.
    for class in [2, 3] {
        let elf = table_image(&[(68, 21, 8, class, 1, None)], true);
        let error = interrupt_table(&elf, "__OER_INTERRUPT_TABLE", &TABLE).unwrap_err();
        assert!(
            error
                .to_string()
                .contains(&format!("has no handler class {class}")),
            "{error}"
        );
    }
}

/// An image whose `__OER_LEVEL_TASK_TABLE` lists `tasks` (line, level,
/// hart, handler symbol index or none) in the level task's layout.
fn task_image(tasks: &[(u8, u8, u8, Option<u32>)]) -> Vec<u8> {
    let handler = Symbol {
        name: "handler",
        words: vec![SP_DOWN_16, SP_UP_16, RET],
        frame: Some(16),
    };
    let mut words = vec![RODATA + 8, tasks.len() as u32];
    let mut relocated = vec![0];
    for &(line, level, hart, target) in tasks {
        words.push(u32::from(line) | u32::from(level) << 8 | u32::from(hart) << 16);
        if target.is_some() {
            relocated.push(words.len());
        }
        words.push(target.unwrap_or(0));
    }
    built(
        TEXT,
        &[handler],
        &Rodata {
            words: &words,
            relocated: &relocated,
            objects: &[
                ("__OER_LEVEL_TASK_TABLE", 0, 8),
                ("tasks", 8, 8 * tasks.len() as u32),
            ],
        },
    )
}

/// `oer_chips_family_platform_interrupt_table::TaskBinding`, as the chips' contracts give it.
const TASKS: TaskLayout = TaskLayout {
    entry: Offset::new(8),
    line: Field {
        offset: Offset::new(0),
        size: Offset::new(1),
    },
    level: Field {
        offset: Offset::new(1),
        size: Offset::new(1),
    },
    core: Field {
        offset: Offset::new(2),
        size: Offset::new(1),
    },
    handler: Offset::new(4),
};

#[test]
fn the_level_task_table_reads_each_task_with_no_source_and_its_relocated_handler() {
    let elf = task_image(&[(34, 3, 0, Some(TEXT)), (35, 3, 1, None)]);
    let tasks = with_facts(&elf, |facts| {
        crate::level_task_table(
            facts,
            "__OER_LEVEL_TASK_TABLE",
            &TASKS,
            &mut Work::new(1000),
        )
    })
    .unwrap();
    assert_eq!(
        tasks,
        [
            TableEntry {
                kind: Kind::Task,
                line: 34,
                level: 3,
                core: 0,
                handler: Some(at(TEXT))
            },
            TableEntry {
                kind: Kind::Task,
                line: 35,
                level: 3,
                core: 1,
                handler: None
            },
        ]
    );
    assert_eq!(tasks[0].class(), Class::LevelTask);
    assert_eq!(tasks[0].to_string(), "the level task of line 34");
}

#[test]
fn an_unknown_handler_class_fails_the_table() {
    let elf = table_image(&[(25, 16, 1, 5, 0, Some(TEXT))], true);
    let error = interrupt_table(&elf, "__OER_INTERRUPT_TABLE", &TABLE).unwrap_err();
    assert_eq!(error.code, ErrorCode::Integrity, "{error:?}");
    assert!(error.to_string().contains("no handler class 5"), "{error}");
}

#[test]
fn a_source_table_element_of_the_level_task_class_fails_the_table() {
    let elf = table_image(&[(25, 34, 3, 4, 0, Some(TEXT))], true);
    let error = interrupt_table(&elf, "__OER_INTERRUPT_TABLE", &TABLE).unwrap_err();
    assert_eq!(error.code, ErrorCode::Integrity, "{error:?}");
    assert!(
        error.to_string().contains("carries the level task's class"),
        "{error}"
    );
}

#[test]
fn an_empty_table_needs_no_pointer_relocation() {
    let elf = built(
        TEXT,
        &[Symbol {
            name: "handler",
            words: vec![SP_DOWN_16, SP_UP_16, RET],
            frame: Some(16),
        }],
        &Rodata {
            words: &[4, 0],
            relocated: &[],
            objects: &[("__OER_INTERRUPT_TABLE", 0, 8)],
        },
    );
    assert_eq!(
        interrupt_table(&elf, "__OER_INTERRUPT_TABLE", &TABLE).unwrap(),
        []
    );
    // A table with entries still needs its pointer relocated.
    let mut words = vec![RODATA + 8, 1];
    words.extend(binding(25, 16, 1, 0, 0));
    words.push(0);
    let elf = built(
        TEXT,
        &[],
        &Rodata {
            words: &words,
            relocated: &[],
            objects: &[("__OER_INTERRUPT_TABLE", 0, 8), ("entries", 8, 12)],
        },
    );
    assert!(interrupt_table(&elf, "__OER_INTERRUPT_TABLE", &TABLE).is_err());
}

#[test]
fn a_corrupt_table_length_fails_on_the_table_not_the_budget() {
    let mut elf = table_image(&[(25, 16, 1, 0, 0, Some(TEXT))], true);
    let at = {
        let file = oer_tools_analysis_elf::Executable::read(&elf).unwrap();
        let table = file.symbol("__OER_INTERRUPT_TABLE").unwrap();
        let section = file.section(table.section.unwrap()).unwrap();
        (section.file_offset + table.address + 4 - section.address) as usize
    };
    elf[at..at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    let error = with_facts(&elf, |facts| {
        crate::interrupt_table(facts, "__OER_INTERRUPT_TABLE", &TABLE, &mut Work::new(1000))
    })
    .unwrap_err();
    assert_eq!(error.code, ErrorCode::Integrity, "{error:?}");
}

#[test]
fn a_handler_word_without_its_relocation_fails() {
    let elf = table_image(&[(25, 16, 1, 0, 0, Some(TEXT))], false);
    assert!(interrupt_table(&elf, "__OER_INTERRUPT_TABLE", &TABLE).is_err());
    assert!(interrupt_table(&elf, "__MISSING", &TABLE).is_err());
}

/// `lui a1, upper` then `addi a1, a1, lower`: `a1 = value`.
fn load_a1(value: u32) -> [u32; 2] {
    let lower = value & 0xfff;
    let upper = value.wrapping_add(0x800) & 0xffff_f000;
    [
        upper | (11 << 7) | 0x37,
        (lower << 20) | (11 << 15) | (11 << 7) | 0x13,
    ]
}

#[test]
fn constant_arguments_collect_a_register_at_every_direct_call() {
    let callee = TEXT + 4 * 12;
    let [lui, addi] = load_a1(0x1234);
    let [lui2, addi2] = load_a1(0x5678);
    let caller = Symbol {
        name: "caller",
        words: vec![
            SP_DOWN_16,
            SAVE_RA,
            lui,
            addi,
            call(TEXT + 16, callee),
            lui2,
            addi2,
            call(TEXT + 28, callee),
            LOAD_RA,
            SP_UP_16,
            RET,
            BRANCH_NEXT,
        ],
        frame: Some(16),
    };
    let elf = executable(&[
        caller,
        Symbol {
            name: "callee",
            words: vec![RET],
            frame: Some(0),
        },
    ]);
    let analysis = analyze(&elf, &[], &[]).unwrap();
    assert_eq!(
        analysis.constant_arguments(at(callee), 1).unwrap(),
        BTreeSet::from([0x1234, 0x5678])
    );
    // a2 is never set: not exact.
    assert!(analysis.constant_arguments(at(callee), 2).is_err());
    assert!(!address_taken(&elf, callee).unwrap());
}

#[test]
fn a_relocated_data_word_takes_a_function_s_address() {
    let elf = labelled(&[leaf(Some(32))], &[TEXT]);
    assert!(address_taken(&elf, TEXT).unwrap());
    assert!(!address_taken(&elf, TEXT + 4).unwrap());
}

/// The committed fixtures (`fixtures/README.md`), which
/// `tests/fixtures.rs` rebuilds.
#[expect(
    dead_code,
    reason = "a fixture's build and sources are tests/fixtures.rs's, which rebuilds it"
)]
#[path = "../fixtures/catalog.rs"]
mod catalog;

/// The committed fixture `name` (`fixtures/README.md`): a program the
/// pinned toolchain built for RV32 with debug information and the link's
/// relocations kept, as images are.
pub(crate) fn fixture(name: &str) -> Vec<u8> {
    catalog::FIXTURES
        .iter()
        .find(|fixture| fixture.name == name)
        .unwrap_or_else(|| panic!("no fixture `{name}`"))
        .elf
        .to_vec()
}

/// The soundness of matching Rust-ABI fields by type name rests on rustc
/// naming one type identically in every crate and codegen unit: a field
/// typed in one crate reaches a function of another crate and one of
/// another unit.
#[test]
fn a_type_named_in_another_crate_or_unit_still_matches() {
    let elf = fixture("shared-library");
    let analysis = analyze(&elf, &[], &[]).unwrap();
    let (_, types) = debug(&elf);
    let named = |name: &str| {
        functions(&elf)
            .unwrap()
            .into_iter()
            .find(|function| {
                function
                    .names
                    .iter()
                    .any(|candidate| candidate.contains(name))
            })
            .unwrap()
            .address
            .get()
    };
    let (start, consume, replace) = (named("_start"), named("consume"), named("replace"));
    let resolutions = with_facts(&elf, |image| {
        let audit = audit_function_addresses(image, &analysis, &types, &mut Work::new(u64::MAX))?;
        crate::function_pointer_resolutions(&audit, &mut Work::new(u64::MAX))
    })
    .unwrap();
    let site = analysis.functions[&at(start)]
        .transfers
        .iter()
        .find(|transfer| transfer.target.is_none())
        .unwrap()
        .site;
    let candidates = resolutions
        .get(site)
        .map(|resolution| &resolution.targets)
        .expect("resolved");
    assert!(
        candidates.is_superset(&BTreeSet::from([consume, replace].map(at))),
        "{resolutions:x?} consume={consume:#x} replace={replace:#x}"
    );
}

/// Function merging puts `step_signed` and `step_unsigned` at one address.
/// Auditing all aliases' storage uses preserves it for either field type.
#[test]
fn a_merged_function_of_another_type_stays_a_candidate() {
    let elf = fixture("merged");
    let analysis = analyze(&elf, &[], &[]).unwrap();
    let (_, types) = debug(&elf);
    let named = |name: &str| {
        functions(&elf)
            .unwrap()
            .into_iter()
            .find(|function| function.names.iter().any(|candidate| candidate == name))
            .unwrap()
    };
    let (start, signed) = (named("_start").address, named("step_signed"));
    // The precondition: the two bodies were merged into one address.
    assert!(
        signed.names.iter().any(|name| name == "step_unsigned"),
        "not merged: {:?}",
        signed.names
    );
    let resolutions = with_facts(&elf, |image| {
        let audit = audit_function_addresses(image, &analysis, &types, &mut Work::new(u64::MAX))?;
        crate::function_pointer_resolutions(&audit, &mut Work::new(u64::MAX))
    })
    .unwrap();
    let sites: Vec<Address<Image>> = analysis.functions[&start]
        .transfers
        .iter()
        .filter(|transfer| transfer.target.is_none())
        .map(|transfer| transfer.site)
        .collect();
    assert_eq!(sites.len(), 2, "{sites:x?}");
    for site in sites {
        assert!(
            resolutions
                .get(site)
                .map(|resolution| &resolution.targets)
                .is_some_and(|targets| targets.contains(&at(signed.address.get()))),
            "{site:#x}: {resolutions:x?}"
        );
    }
}

/// Limited DWARF cannot turn an unproven storage use into an exclusion.
#[test]
fn a_function_of_a_unit_without_types_stays_a_candidate() {
    let elf = fixture("limited-library");
    let analysis = analyze(&elf, &[], &[]).unwrap();
    let (_, types) = debug(&elf);
    let named = |name: &str| {
        functions(&elf)
            .unwrap()
            .into_iter()
            .find(|function| {
                function
                    .names
                    .iter()
                    .any(|candidate| candidate.contains(name))
            })
            .unwrap()
            .address
            .get()
    };
    let (start, limited) = (named("_start"), named("limited"));
    let resolutions = with_facts(&elf, |image| {
        let audit = audit_function_addresses(image, &analysis, &types, &mut Work::new(u64::MAX))?;
        crate::function_pointer_resolutions(&audit, &mut Work::new(u64::MAX))
    })
    .unwrap();
    let site = analysis.functions[&at(start)]
        .transfers
        .iter()
        .find(|transfer| transfer.target.is_none())
        .unwrap()
        .site;
    assert!(
        resolutions
            .get(site)
            .is_some_and(|resolution| resolution.targets.contains(&at(limited))),
        "{resolutions:x?} limited={limited:#x}"
    );
}

#[test]
fn the_census_finds_the_one_waker_vtable_and_charges_its_reads() {
    let elf = fixture("waker");
    let analysis = analyze(&elf, &[], &[]).unwrap();
    let (dwarf, types) = debug(&elf);
    census(&elf, &dwarf, &types, &analysis)
        .unwrap()
        .expect("the program builds one waker vtable");
    // Every address use it reads is charged to the work budget.
    let error = with_facts(&elf, |facts| {
        waker_vtable(facts, &dwarf, &types, &analysis, &mut Work::new(0))
    })
    .unwrap_err();
    assert_eq!(error.code, ErrorCode::ResourceLimited, "{error:?}");
}

/// [`waker_vtable`] of `elf` without a work budget.
fn census(
    elf: &[u8],
    dwarf: &Dwarf,
    types: &TypeFacts,
    analysis: &Analysis,
) -> Result<Option<[u32; 4]>> {
    with_facts(elf, |facts| {
        Ok(
            waker_vtable(facts, dwarf, types, analysis, &mut Work::new(u64::MAX))?
                .map(|vtable| vtable.map(Address::get)),
        )
    })
}

/// The census of the fixture `name`.
fn census_of(name: &str) -> Result<Option<[u32; 4]>> {
    let elf = fixture(name);
    let analysis = analyze(&elf, &[], &[]).unwrap();
    let (dwarf, types) = debug(&elf);
    census(&elf, &dwarf, &types, &analysis)
}

#[test]
fn a_second_waker_vtable_fails_the_image() {
    let error = census_of("second-vtable-keep-other").unwrap_err();
    assert_eq!(error.code, ErrorCode::Integrity, "{error:?}");
    assert!(
        error.message.contains("two waker vtables"),
        "{}",
        error.message
    );
    // The link discards the second one with `keep_other`: its DWARF location
    // is a tombstone outside every section, and the census counts one.
    assert!(census_of("second-vtable-keep").unwrap().is_some());
}

#[test]
fn a_waker_vtable_in_writable_data_is_counted() {
    // `VTABLE` is `static mut`.
    let elf = fixture("writable-vtable");
    let analysis = analyze(&elf, &[], &[]).unwrap();
    let (dwarf, types) = debug(&elf);
    let vtable = census(&elf, &dwarf, &types, &analysis)
        .unwrap()
        .expect("the census counts a vtable in writable data");
    with_facts(&elf, |facts| {
        let words: Vec<u32> = facts
            .words()
            .filter(|&(_, holds)| holds.get() & !1 == vtable[0])
            .map(|(address, _)| address.get())
            .collect();
        assert_eq!(words.len(), 1, "{words:x?}");
        assert_eq!(
            facts.read_only_word(oer_portable_address_space::Address::new(words[0])),
            None,
            "{words:x?}"
        );
        Ok(())
    })
    .unwrap();
    // A second one there still fails the image.
    let error = census_of("writable-vtable-second").unwrap_err();
    assert!(error.message.contains("two waker vtables"), "{error:?}");
}

#[test]
fn a_waker_clone_address_outside_a_vtable_fails_the_census() {
    // Code holding a clone function's address could build a vtable at run
    // time; so could a lone pointer to it in data.
    // `keep_clone` returns the clone function, or a pointer to a static
    // holding it.
    for name in [
        "clone-outside-vtable-function",
        "clone-outside-vtable-pointer",
    ] {
        let error = census_of(name).unwrap_err();
        assert_eq!(error.code, ErrorCode::Integrity, "{error:?}");
        assert!(
            error.message.contains("outside a waker vtable")
                && error.message.contains("cannot classify"),
            "{}",
            error.message
        );
    }
}

#[test]
fn a_typed_waker_vtable_without_its_layout_fails_the_census() {
    // A `RawWakerVTable` in `.bss` is written at run time.
    let error = census_of("vtable-without-layout").unwrap_err();
    assert_eq!(error.code, ErrorCode::Integrity, "{error:?}");
    assert!(
        error.message.contains("static `RawWakerVTable`"),
        "{}",
        error.message
    );
}

/// The census of the fixture `name`, a program linked with a library built
/// with line tables only, and whether the DWARF leaves the counted vtable's
/// clone function untyped.
fn untyped_census(name: &str) -> (Result<Option<[u32; 4]>>, bool) {
    let elf = fixture(name);
    let analysis = analyze(&elf, &[], &[]).unwrap();
    let (dwarf, types) = debug(&elf);
    let census = census(&elf, &dwarf, &types, &analysis);
    let untyped =
        matches!(&census, Ok(Some(vtable)) if dwarf.returned(at(vtable[0])) == Returned::Unknown);
    (census, untyped)
}

#[test]
fn an_untyped_waker_clone_heading_its_vtable_is_counted_by_layout() {
    // The clone function the DWARF gives no return type takes its vtable's
    // address, as `core`'s `Waker::noop` clone does.
    let (census, untyped) = untyped_census("untyped-clone-heading");
    assert!(
        census.unwrap().is_some(),
        "the census counts the untyped vtable"
    );
    assert!(untyped, "the DWARF leaves its clone function untyped");
}

#[test]
fn an_untyped_row_of_function_pointers_its_head_does_not_name_fails_the_census() {
    let (census, _) = untyped_census("untyped-row");
    let error = census.unwrap_err();
    assert_eq!(error.code, ErrorCode::Integrity, "{error:?}");
    assert!(
        error.message.contains("does not state") && error.message.contains("cannot classify"),
        "{}",
        error.message
    );
}

#[test]
fn a_typed_and_an_untyped_waker_vtable_are_two() {
    // The program's `keep` also keeps the untyped library's waker.
    let (census, _) = untyped_census("typed-and-untyped-vtables");
    let error = census.unwrap_err();
    assert_eq!(error.code, ErrorCode::Integrity, "{error:?}");
    assert!(
        error.message.contains("two waker vtables"),
        "{}",
        error.message
    );
}

#[test]
fn a_hart_stacks_one_interrupt_per_level_and_an_exception() {
    let small = Symbol {
        name: "small",
        words: vec![SP_DOWN_16, SP_UP_16, RET],
        frame: Some(16),
    };
    let large = Symbol {
        name: "large",
        words: vec![SP_DOWN_32, SP_UP_32, RET],
        frame: Some(32),
    };
    let elf = executable(&[small, large]);
    let analysis = analyze(&elf, &[], &[]).unwrap();
    let (small, large) = (TEXT, TEXT + 12);
    let entry = |line, level, core, handler| TableEntry {
        kind: Kind::Routed {
            source: 0,
            class: Class::Hardware,
        },
        line,
        level,
        core,
        handler: Some(handler),
    };
    // One line, one handler: each line's vector calls its entry's handler.
    let vector = |hart, line, handler| Vector {
        hart,
        line,
        entry: TrapEntry {
            entry: at(0x100 + 4 * line),
            frame: Offset::new(96),
            handler,
        },
    };
    let table = [
        entry(16, 1, 0, at(small)),
        entry(17, 8, 0, at(large)),
        entry(16, 1, 1, at(small)),
    ];
    let vectors = [
        vector(0, 16, at(small)),
        vector(0, 17, at(large)),
        vector(1, 16, at(small)),
        // A line no entry binds costs no level.
        vector(0, 18, at(large)),
    ];
    let exception = TrapEntry {
        entry: at(0x200),
        frame: Offset::new(96),
        handler: at(small),
    };
    let stacks = |table: &[TableEntry], vectors: &[Vector], exception_copies| {
        interrupt_stacks(
            &analysis,
            &Stacks {
                table,
                cores: &[0, 1],
                vectors,
                exception,
                exception_copies,
                resolutions: &Resolutions::new(),
            },
        )
    };
    let harts = stacks(&table, &vectors, 1).unwrap();
    // Level 1: 96 + 16; level 8: 96 + 32; the exception 96 + 16.
    let levels = |hart: &HartStack| {
        hart.levels
            .iter()
            .map(|level| (level.level, level.bytes))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        levels(&harts[0]),
        [(1, Some(Offset::new(112))), (8, Some(Offset::new(128)))]
    );
    assert_eq!(harts[0].exception.bytes, Some(Offset::new(112)));
    // What is resolved of a level counts its entry's frame as its bound does.
    assert_eq!(harts[0].exception.partial, Offset::new(112));
    assert_eq!(harts[0].bytes, Some(Offset::new(112 + 128 + 112)));
    assert_eq!(harts[0].partial, Offset::new(112 + 128 + 112));
    // Hart 1 has no level-8 entry; its level 1 reaches the small handler only.
    assert_eq!(levels(&harts[1]), [(1, Some(Offset::new(112)))]);
    assert_eq!(harts[1].bytes, Some(Offset::new(112 + 112)));

    // The staged reset gate admits capture, reentry and one reset fault.
    let repeated = stacks(&table, &vectors, 3).unwrap();
    assert_eq!(repeated[0].bytes, Some(Offset::new(112 + 128 + 3 * 112)));
    assert_eq!(repeated[1].bytes, Some(Offset::new(112 + 3 * 112)));
    assert_eq!(repeated[0].exception_copies, 3);
    assert!(stacks(&table, &vectors, 0).is_err());

    // A line's vector that calls another handler than its entry's, or no
    // vector for an entry's line, refuses the stacks.
    let mut crossed = vectors;
    crossed[1] = vector(0, 17, at(small));
    let error = stacks(&table, &crossed, 1).unwrap_err();
    assert!(
        error.message.contains("the vector of line 17 on hart 0"),
        "{error:?}"
    );
    let error = stacks(&table, &vectors[..2], 1).unwrap_err();
    assert!(error.message.contains("no vector for line 16"), "{error:?}");

    // A level task's handler is its level's one member: its level adds to
    // its hart's sum as a routed entry's does, and its line's vector must
    // call it.
    let task = TableEntry {
        kind: Kind::Task,
        line: 34,
        level: 3,
        core: 0,
        handler: Some(at(large)),
    };
    let mut with_task = table.to_vec();
    with_task.push(task);
    let mut task_vectors = vectors.to_vec();
    task_vectors.push(vector(0, 34, at(large)));
    let harts = stacks(&with_task, &task_vectors, 1).unwrap();
    assert_eq!(
        levels(&harts[0]),
        [
            (1, Some(Offset::new(112))),
            (3, Some(Offset::new(128))),
            (8, Some(Offset::new(128)))
        ]
    );
    assert_eq!(harts[0].bytes, Some(Offset::new(112 + 128 + 128 + 112)));
    assert_eq!(levels(&harts[1]), [(1, Some(Offset::new(112)))]);
    let error = stacks(&with_task, &vectors, 1).unwrap_err();
    assert!(
        error
            .message
            .contains("no vector for line 34 of the level task of line 34"),
        "{error:?}"
    );
}

#[test]
fn a_call_through_a_static_preserves_functions_with_unknown_stores() {
    let elf = fixture("hook");
    let analysis = analyze(&elf, &[], &[]).unwrap();
    let (_, types) = debug(&elf);
    let named = |name: &str| {
        functions(&elf)
            .unwrap()
            .into_iter()
            .find(|function| {
                function
                    .names
                    .iter()
                    .any(|candidate| candidate.contains(name))
            })
            .unwrap()
            .address
            .get()
    };
    let (start, shallow, twice, negate, deep) = (
        named("_start"),
        named("shallow"),
        named("twice"),
        named("negate"),
        named("deep"),
    );
    let taken = taken_addresses(&elf).unwrap();
    assert!(taken.contains(&shallow) && taken.contains(&deep));
    assert_eq!(analysis.bound(at(start)).unwrap().bytes, None);
    let resolutions = with_facts(&elf, |image| {
        let audit = audit_function_addresses(image, &analysis, &types, &mut Work::new(u64::MAX))?;
        crate::function_pointer_resolutions(&audit, &mut Work::new(u64::MAX))
    })
    .unwrap();
    let site = analysis.functions[&at(start)]
        .transfers
        .iter()
        .find(|transfer| transfer.target.is_none())
        .unwrap()
        .site;
    // Stores without a proven typed destination retain the function even
    // when its declaration differs from the call field.
    let targets = &resolutions.get(site).unwrap().targets;
    assert_eq!(
        targets,
        &BTreeSet::from([shallow, twice, negate, named("halve"), deep].map(at)),
        "{resolutions:x?}"
    );
    let bound = analysis.bound_with(at(start), &resolutions).unwrap();
    assert!(bound.unresolved.is_empty(), "{bound:?}");
    assert!(bound.reached.contains(&at(deep)));
    assert_eq!(
        bound.bytes,
        Some(Offset::new(256)),
        "the newly retained deep function contributes its frame"
    );
}

const MRET: u32 = 0x3020_0073;
/// `csrrsi a0, mnxti, 8`: takes the next pending interrupt.
const TAKE_NEXT: u32 = 0x3454_6573;

#[test]
fn only_an_instruction_that_lowers_the_level_breaks_the_nesting_rule() {
    // The interrupt controller lets an interrupt preempt only above both the
    // threshold and the running level: lowering the threshold, setting MIE,
    // restoring mstatus after a critical section and reading mintstatus or
    // mnxti leave the running level.
    let benign = Symbol {
        name: "benign",
        words: vec![
            0x3470_1073, // csrw mintthresh, zero
            0x3004_6073, // csrsi mstatus, 8
            0x3005_1073, // csrw mstatus, a0
            0xfb10_2573, // csrr a0, mintstatus
            0x3450_2573, // csrr a0, mnxti
            RET,
        ],
        frame: Some(0),
    };
    let returns = Symbol {
        name: "returns",
        words: vec![MRET],
        frame: Some(0),
    };
    let next = Symbol {
        name: "next",
        words: vec![TAKE_NEXT, RET],
        frame: Some(0),
    };
    let (benign_at, returns_at, next_at) = (TEXT, TEXT + 24, TEXT + 28);
    let caller_at = TEXT + 36;
    let caller = Symbol {
        name: "caller",
        words: vec![
            SP_DOWN_16,
            SAVE_RA,
            call(caller_at + 8, returns_at),
            LOAD_RA,
            SP_UP_16,
            RET,
        ],
        frame: Some(16),
    };
    let elf = executable(&[benign, returns, next, caller]);
    let analysis = analyze(&elf, &[], &[]).unwrap();
    let drops = |root| analysis.bound(at(root)).unwrap().level_drops;
    assert_eq!(drops(benign_at), []);
    assert_eq!(drops(returns_at), [(at(returns_at), LevelDrop::Return)]);
    assert_eq!(drops(next_at), [(at(next_at), LevelDrop::NextInterrupt)]);
    // A handler reaches a drop through its calls.
    assert_eq!(drops(caller_at), [(at(returns_at), LevelDrop::Return)]);
}

#[test]
fn a_trap_entry_refuses_every_zcmp_form() {
    // Each 16-bit form in the low half of a word, `c.nop` in the high:
    // `cm.push {ra}, -16`, which stores, and `cm.mvsa01 s1, s0`, which only
    // copies two registers.
    for (half, form) in [(0xb842_u32, "cm.push"), (0xaca2, "cm.mvsa01")] {
        let mut entry = vec![0x0001_0000 | half];
        entry.extend(PLATFORM_ENTRY);
        let (elf, _) = trap_image(&entry);
        let error = trap_entry(&elf, TEXT).unwrap_err();
        assert!(
            error.message.contains("a Zcmp instruction in a trap entry"),
            "{form}: {error:?}"
        );
    }
}

#[test]
fn a_trap_entry_refuses_a_jump_that_links_a_register_other_than_ra() {
    // `jal t0, 8`; `lui a1, 0x42000; jalr a0, 0(a1)`: each target known.
    for (words, form) in [
        (vec![0x0080_02ef_u32], "jal t0"),
        (vec![0x4200_05b7, 0x0005_8567], "jalr a0"),
    ] {
        let mut entry = words;
        entry.extend(PLATFORM_ENTRY);
        let (elf, _) = trap_image(&entry);
        let error = trap_entry(&elf, TEXT).unwrap_err();
        assert!(
            error
                .message
                .contains("a jump that links a register other than ra"),
            "{form}: {error:?}"
        );
    }
}

#[test]
fn a_trap_entry_must_not_lower_the_level_before_its_handler() {
    let mut entry = PLATFORM_ENTRY.to_vec();
    entry.push(TAKE_NEXT);
    let (elf, _) = trap_image(&entry);
    let error = trap_entry(&elf, TEXT).unwrap_err();
    assert!(
        error.message.contains("lowers the interrupt level"),
        "{error:?}"
    );
}

#[test]
fn a_bound_assumes_what_the_resolutions_it_takes_assume() {
    // `caller` calls through a5; the site resolves to `callee`.
    let caller = Symbol {
        name: "caller",
        words: vec![SP_DOWN_16, SAVE_RA, CALL_A5, LOAD_RA, SP_UP_16, RET],
        frame: Some(16),
    };
    let callee = Symbol {
        name: "callee",
        words: vec![RET],
        frame: Some(0),
    };
    let elf = executable(&[caller, callee]);
    let analysis = analyze(&elf, &[], &[]).unwrap();
    let (caller, callee, site) = (TEXT, TEXT + 24, TEXT + 8);
    let assumed = |fact| {
        let mut resolutions = Resolutions::new();
        resolutions.add(at(site), fact, [callee].map(at));
        analysis
            .bound_with(at(caller), &resolutions)
            .unwrap()
            .assumptions
    };
    // The classes hold their premises by their refusals; a field's type
    // rests on the executor invariant.
    assert_eq!(assumed(Fact::Classes), BTreeSet::new());
    assert_eq!(
        assumed(Fact::FieldType),
        BTreeSet::from([Assumption::ExecutorInvariant])
    );
}

#[test]
fn every_inlined_copy_of_a_function_is_found_with_its_callers() {
    let elf = fixture("writer");
    let (dwarf, _) = debug(&elf);
    let reader = crate::Lines::of(&std::sync::Arc::from(&elf[..])).unwrap();
    let found = dwarf.instances(&["main::writer", "main::absent"]);
    assert!(found["main::absent"].is_empty());
    let callers: BTreeSet<String> = found["main::writer"]
        .iter()
        .map(|&start| {
            // The chain at a copy's start may begin inside what it inlines.
            let chain = reader.inline_chain(start).unwrap();
            let at = chain
                .iter()
                .position(|f| f == "main::writer")
                .expect("a copy");
            chain[at + 1].clone()
        })
        .collect();
    assert_eq!(
        callers,
        BTreeSet::from(["main::start_up".to_owned(), "main::elsewhere".to_owned()])
    );
}

#[test]
fn a_bound_names_what_it_reaches_and_each_function_its_floating_point() {
    // fadd.s fa0, fa0, fa1; frcsr a0 (csrr a0, fcsr).
    let float = Symbol {
        name: "float",
        words: vec![0x00b5_7553, 0x0030_2573, RET],
        frame: Some(0),
    };
    let caller_at = TEXT + 12;
    let caller = Symbol {
        name: "caller",
        words: vec![
            SP_DOWN_16,
            SAVE_RA,
            call(caller_at + 8, TEXT),
            LOAD_RA,
            SP_UP_16,
            RET,
        ],
        frame: Some(16),
    };
    let elf = executable(&[float, caller]);
    let analysis = analyze(&elf, &[], &[]).unwrap();
    assert_eq!(
        analysis.functions[&at(TEXT)].float_sites,
        [at(TEXT), at(TEXT + 4)]
    );
    assert!(analysis.functions[&at(caller_at)].float_sites.is_empty());
    assert_eq!(
        analysis.bound(at(caller_at)).unwrap().reached,
        BTreeSet::from([TEXT, caller_at].map(at))
    );
}

#[test]
fn the_work_budget_bounds_the_analysis() {
    let image = executable(&[leaf(None)]);
    let facts = ImageFacts::new(&image, &[], &mut Work::new(u64::MAX)).unwrap();
    let error =
        crate::analyze(&facts, &[], &[], &UnknownCallBehavior, &mut Work::new(1)).unwrap_err();
    assert_eq!(error.code, ErrorCode::ResourceLimited, "{error:?}");
    assert!(
        crate::analyze(
            &facts,
            &[],
            &[],
            &UnknownCallBehavior,
            &mut Work::new(u64::MAX)
        )
        .is_ok()
    );
}

#[test]
fn every_image_query_charges_its_reads_to_the_work_budget() {
    let limited = |error: Error| assert_eq!(error.code, ErrorCode::ResourceLimited, "{error:?}");
    let table = table_image(&[(25, 16, 1, 0, 0, Some(TEXT))], true);
    with_facts(&table, |facts| {
        limited(
            crate::interrupt_table(facts, "__OER_INTERRUPT_TABLE", &TABLE, &mut Work::new(0))
                .unwrap_err(),
        );
        limited(crate::taken_addresses(facts, &mut Work::new(0)).unwrap_err());
        Ok(())
    })
    .unwrap();
    let (trap, _) = trap_image(&PLATFORM_ENTRY);
    with_facts(&trap, |facts| {
        limited(crate::trap_entry(facts, at(TEXT), &mut Work::new(0)).unwrap_err());
        Ok(())
    })
    .unwrap();
    let vectors = placed(
        TEXT,
        &[Symbol {
            name: "f",
            words: vec![RET],
            frame: Some(0),
        }],
        &[TEXT, TEXT],
        true,
        true,
    );
    with_facts(&vectors, |facts| {
        limited(crate::vector_table(facts, "table", &mut Work::new(0)).unwrap_err());
        Ok(())
    })
    .unwrap();
    let records = executable(&[leaf(Some(32))]);
    with_facts(&records, |facts| {
        limited(crate::stack_sizes(facts, &mut Work::new(0)).unwrap_err());
        Ok(())
    })
    .unwrap();
    // A table's entries are charged before the analysis follows them.
    let jump_table = labelled(&[leaf(Some(32))], &[TEXT, TEXT]);
    with_facts(&jump_table, |facts| {
        assert_eq!(
            image::jump_table(facts, at(RODATA), &mut Work::new(2))?,
            Some(vec![TEXT, TEXT])
        );
        limited(image::jump_table(facts, at(RODATA), &mut Work::new(1)).unwrap_err());
        Ok(())
    })
    .unwrap();
    // A data object reaching past read-only data is no table, whatever its
    // size claims: the words past the data are never charged.
    let mut oversized = image(&[leaf(Some(32))], &[TEXT, TEXT], true);
    let size_at = {
        let file = oer_tools_analysis_elf::Executable::read(&oversized).unwrap();
        let table = file.symbol("table").unwrap();
        let symtab = file
            .section(file.contents().symbol_table_section().unwrap())
            .unwrap();
        // `st_size` of the table's ELF32 symbol entry.
        (symtab.file_offset + 16 * table.index.get() as u64 + 8) as usize
    };
    oversized[size_at..size_at + 4].copy_from_slice(&(1u32 << 31).to_le_bytes());
    with_facts(&oversized, |facts| {
        assert_eq!(image::table(facts, at(RODATA), &mut Work::new(3))?, None);
        Ok(())
    })
    .unwrap();
    let object = image(&[leaf(Some(32))], &[TEXT, TEXT], true);
    with_facts(&object, |facts| {
        assert_eq!(
            image::table(facts, at(RODATA), &mut Work::new(2))?,
            Some(vec![TEXT, TEXT])
        );
        limited(image::table(facts, at(RODATA), &mut Work::new(1)).unwrap_err());
        Ok(())
    })
    .unwrap();
}

#[test]
fn the_sweep_charges_each_table_entry_it_reads() {
    let sweep = |elf: &[u8], units: u64| {
        with_facts(elf, |facts| {
            sweep::transfers(facts, &facts.functions()[0], &mut Work::new(units))
        })
    };
    // Two entries of a labelled table, read from its relocations.
    let labelled = labelled(&[dispatch(false)], &[TEXT + 24, TEXT + 28]);
    assert_eq!(
        sweep(&labelled, 2).unwrap().jumps,
        [(at(TEXT + 20), vec![at(TEXT + 24), at(TEXT + 28)])]
    );
    let Err(error) = sweep(&labelled, 1) else {
        panic!("the sweep read past its budget");
    };
    assert_eq!(error.code, ErrorCode::ResourceLimited, "{error:?}");
    // Two entries a bounds check selects from an unlabelled table.
    let bounded = image(&[dispatch(true)], &[TEXT + 32, TEXT + 36, 0x5000], false);
    assert!(sweep(&bounded, 2).is_ok());
    let Err(error) = sweep(&bounded, 1) else {
        panic!("the sweep read past its budget");
    };
    assert_eq!(error.code, ErrorCode::ResourceLimited, "{error:?}");
}

#[test]
fn the_analysis_charges_each_table_entry_it_follows() {
    // An unresolved tail through the labelled table at `RODATA`.
    let transfer = Transfer {
        site: at(TEXT + 20),
        target: None,
        kind: TransferKind::Tail,
        source: None,
        table: Some(TableBase::Address(at(RODATA))),
        load: None,
    };
    let jump_table = labelled(&[dispatch(false)], &[TEXT + 24, TEXT + 28]);
    with_facts(&jump_table, |facts| {
        assert_eq!(
            table_entries(facts, &transfer, None, &mut Work::new(2))?,
            Some(vec![TEXT + 24, TEXT + 28])
        );
        let error = table_entries(facts, &transfer, None, &mut Work::new(1)).unwrap_err();
        assert_eq!(error.code, ErrorCode::ResourceLimited, "{error:?}");
        Ok(())
    })
    .unwrap();
}

#[test]
fn image_tables_read_a_labelled_table_a_sized_object_or_a_bounded_run() {
    use oer_tools_analysis_riscv_model::{AbstractValue, TableEntries, TableSource};
    use oer_tools_analysis_riscv_program::tables::ImageTables;
    let entries = |elf: &[u8], base: AbstractValue, count: Option<u32>| {
        with_facts(elf, |facts| {
            Ok(ImageTables { image: facts }
                .entries(&base, count, 0, &mut Work::new(u64::MAX))?
                .map(|words| (words.source, words.entries)))
        })
        .unwrap()
    };
    let at = |address| AbstractValue::Constant { value: address };
    let words = vec![u64::from(TEXT), u64::from(TEXT) + 4];
    // A compiler table: the relocated words from its label, bound or not.
    let labelled = labelled(&[leaf(Some(32))], &[TEXT, TEXT + 4]);
    assert_eq!(
        entries(&labelled, at(RODATA), None),
        Some((TableSource::Labelled, words.clone()))
    );
    assert_eq!(
        entries(&labelled, at(RODATA), Some(1)),
        Some((TableSource::Labelled, words[..1].to_vec()))
    );
    // A sized object: its words.
    let sized = image(&[leaf(Some(32))], &[TEXT, TEXT + 4], true);
    assert_eq!(
        entries(&sized, at(RODATA), None),
        Some((TableSource::DataObject, words.clone()))
    );
    // Neither: only a bound states the run of read-only words.
    let plain = image(&[leaf(Some(32))], &[TEXT, TEXT + 4], false);
    assert_eq!(entries(&plain, at(RODATA), None), None);
    assert_eq!(
        entries(&plain, at(RODATA), Some(2)),
        Some((TableSource::Bound, words))
    );
    // An object's symbol is no image address.
    assert_eq!(entries(&plain, AbstractValue::Unknown, Some(2)), None);
}

#[test]
fn shared_sections_give_the_inline_chain_copied_ones_give() {
    // The analysis's symbolizer reads its sections as ranges of the ELF's
    // bytes; the copying one reads each section's own copy.
    for name in ["waker", "writer"] {
        let elf = fixture(name);
        let reader = crate::Lines::of(&std::sync::Arc::from(&elf[..])).unwrap();
        let copied = oer_tools_analysis_elf::dwarf::Symbolizer::new(&elf).unwrap();
        let mut inlined = 0;
        for function in functions(&elf).unwrap() {
            for address in
                (function.address.get()..function.address.get() + function.size.get()).step_by(2)
            {
                let expected: Vec<String> = copied
                    .frames(oer_portable_address_space::Address::new(address))
                    .unwrap()
                    .into_iter()
                    .filter_map(|frame| frame.function)
                    .map(|name| crate::dwarf::plain(&name))
                    .collect();
                assert_eq!(
                    reader.inline_chain(at(address)).unwrap(),
                    expected,
                    "{address:#010x}"
                );
                inlined += usize::from(expected.len() > 1);
            }
        }
        assert!(inlined > 0, "the program inlines nothing");
    }
}

/// The ELF32 `elf` with its section `name` marked compressed
/// (`SHF_COMPRESSED`, ELF gABI "Section Compression"): its first bytes
/// become a compression header naming zlib and the section's size, and no
/// deflate stream follows. A reader that refuses compressed sections
/// refuses it by the mark and the header alone.
fn marked_compressed(elf: &[u8], name: &str) -> Vec<u8> {
    use object::{Object, ObjectSection};
    let file = object::read::elf::ElfFile32::<object::Endianness>::parse(elf).expect("ELF32");
    let section = file.section_by_name(name).expect("the section");
    let (offset, size) = section.file_range().expect("bytes in the file");
    let index = section.index().0;
    let word = |at: usize| u32::from_le_bytes(elf[at..at + 4].try_into().expect("four bytes"));
    let half = |at: usize| u16::from_le_bytes(elf[at..at + 2].try_into().expect("two bytes"));
    // Elf32_Ehdr: e_shoff at 32, e_shentsize at 46; Elf32_Shdr: sh_flags at 8.
    let header = word(32) as usize + index * usize::from(half(46));
    let mut marked = elf.to_vec();
    let flags =
        word(header + 8) | u32::try_from(object::elf::SHF_COMPRESSED.0).expect("a 32-bit flag");
    marked[header + 8..header + 12].copy_from_slice(&flags.to_le_bytes());
    // Elf32_Chdr: ch_type, ch_size, ch_addralign.
    let at = offset as usize;
    marked[at..at + 4].copy_from_slice(&object::elf::ELFCOMPRESS_ZLIB.0.to_le_bytes());
    marked[at + 4..at + 8].copy_from_slice(&(size as u32).to_le_bytes());
    marked[at + 8..at + 12].copy_from_slice(&1u32.to_le_bytes());
    marked
}

#[test]
fn a_compressed_debug_section_is_an_error_not_a_read() {
    // `oer-tools-analysis-elf` reads no compressed section; the analysis fails closed.
    let compressed = marked_compressed(&fixture("writer"), ".debug_info");
    let error = crate::read_debug(
        &std::sync::Arc::from(&compressed[..]),
        &mut Work::new(u64::MAX),
    )
    .err()
    .unwrap();
    assert_eq!(error.code, ErrorCode::Integrity, "{error:?}");
    assert!(
        error.message.contains("compressed debug section"),
        "{error:?}"
    );
    // The symbolizer, which reads sections as ranges of the bytes, never
    // hands addr2line compressed bytes as DWARF.
    let Err(error) =
        oer_tools_analysis_elf::dwarf::Symbolizer::shared(std::sync::Arc::from(&compressed[..]))
    else {
        panic!("the symbolizer read a compressed section");
    };
    assert!(
        error.to_string().contains("compressed debug section"),
        "{error}"
    );
}

#[test]
fn the_typed_storage_audit_takes_the_source_symbol_of_either_kind() {
    use crate::relocations::function_use;
    use oer_tools_analysis_elf::{Executable, SectionKind};
    let f = Symbol {
        name: "f",
        words: vec![RET],
        frame: Some(0),
    };
    let g = Symbol {
        name: "g",
        words: vec![RET],
        frame: Some(0),
    };
    let original = labelled(&[f, g], &[TEXT + 4]);
    let (info_at, symbol_at, symbol_index) = {
        let file = Executable::read(&original).unwrap();
        let relocation = file
            .sections()
            .find(|section| section.kind == SectionKind::Rela)
            .unwrap();
        let symbols = file
            .section(file.contents().symbol_table_section().unwrap())
            .unwrap();
        let f = file.symbol("f").unwrap();
        (
            relocation.file_offset as usize + 4,
            symbols.file_offset as usize + f.index.get() * 16,
            f.index,
        )
    };
    for text_symbol in [true, false] {
        let mut bytes = original.clone();
        let info = (symbol_index.get() as u32) << 8 | object::elf::R_RISCV_32.0;
        bytes[info_at..info_at + 4].copy_from_slice(&info.to_le_bytes());
        bytes[info_at + 4..info_at + 8].copy_from_slice(&4_i32.to_le_bytes());
        if !text_symbol {
            // A global untyped code entry remains a function, and the
            // typed-storage audit prefers this source identity over f+4.
            bytes[symbol_at + 12] = 0x10;
        }
        let analysis = analyze(&bytes, &[], &[]).unwrap();
        with_facts(&bytes, |image| {
            let use_ = &image.address_uses()[0];
            let typed = function_use(use_, &analysis)?.unwrap();
            assert_eq!(typed.function, Some(at(TEXT)));
            assert!(!typed.exact);
            assert_eq!(
                crate::taken_addresses(image, &mut Work::new(u64::MAX))?,
                BTreeSet::from([TEXT + 4].map(at))
            );
            Ok(())
        })
        .unwrap();
    }
}

#[test]
fn main_and_companion_address_uses_keep_independent_elf_identities() {
    let main = labelled(&[leaf(Some(32))], &[TEXT + 2]);
    let companion_base = 0x8000;
    let mut companion = placed(
        companion_base,
        &[leaf(Some(32))],
        &[companion_base + 1],
        false,
        true,
    );
    // Give the companion's code a different section identity by swapping
    // .text and .stack_sizes headers and updating the symbols/RELA metadata.
    let shoff = u32::from_le_bytes(companion[32..36].try_into().unwrap()) as usize;
    let old_text = companion[shoff + 40..shoff + 80].to_vec();
    let old_sizes = companion[shoff + 80..shoff + 120].to_vec();
    companion[shoff + 40..shoff + 80].copy_from_slice(&old_sizes);
    companion[shoff + 80..shoff + 120].copy_from_slice(&old_text);
    let symtab = oer_tools_analysis_elf::Executable::read(&companion)
        .unwrap()
        .section(oer_tools_analysis_elf::SectionIndex::new(3))
        .unwrap()
        .file_offset as usize;
    companion[symtab + 16 + 14..symtab + 16 + 16].copy_from_slice(&2_u16.to_le_bytes());
    let analysis = analyze(&main, &[&companion], &[]).unwrap();
    with_facts(&main, |main| {
        with_facts(&companion, |companion| {
            use crate::relocations::function_use;
            assert_ne!(
                main.functions()[0].section,
                companion.functions()[0].section
            );
            let a = &main.address_uses()[0];
            let b = &companion.address_uses()[0];
            assert_eq!(
                a.function.nearest.unwrap().entry,
                oer_portable_address_space::Address::new(TEXT)
            );
            assert_eq!(
                b.function.nearest.unwrap().entry,
                oer_portable_address_space::Address::new(companion_base)
            );
            assert_eq!(
                function_use(a, &analysis)?.unwrap().function,
                Some(at(TEXT))
            );
            assert_eq!(
                function_use(b, &analysis)?.unwrap().function,
                Some(at(companion_base))
            );
            assert_eq!(
                crate::taken_addresses(main, &mut Work::new(u64::MAX))?,
                BTreeSet::from([TEXT + 2].map(at))
            );
            assert_eq!(
                crate::taken_addresses(companion, &mut Work::new(u64::MAX))?,
                BTreeSet::from([companion_base].map(at))
            );
            Ok(())
        })
    })
    .unwrap();
}

#[test]
fn removing_unproven_declaration_exclusion_exposes_an_unresolved_callee() {
    // The hook program with `deep` exported, and calling a function
    // pointer it makes from its argument.
    let elf = fixture("hook-exposed-callee");
    let analysis = analyze(&elf, &[], &[]).unwrap();
    let (_, types) = debug(&elf);
    let named = |needle: &str| {
        analysis
            .functions
            .values()
            .find(|facts| {
                facts.function.names.iter().any(|name| {
                    let name = oer_tools_analysis_elf::demangle(name);
                    name == needle || name.ends_with(&format!("::{needle}"))
                })
            })
            .unwrap()
            .function
            .address
            .get()
    };
    let start = named("_start");
    let site = analysis.functions[&at(start)]
        .transfers
        .iter()
        .find(|t| t.target.is_none())
        .unwrap()
        .site;
    // The former declaration-only subset hid deep's unresolved transfer.
    let mut former = Resolutions::new();
    former.add(
        site,
        Fact::FieldType,
        [named("shallow"), named("twice")].map(at),
    );
    assert!(
        analysis
            .bound_with(at(start), &former)
            .unwrap()
            .unresolved
            .is_empty()
    );
    let resolutions = with_facts(&elf, |image| {
        let audit = audit_function_addresses(image, &analysis, &types, &mut Work::new(u64::MAX))?;
        crate::function_pointer_resolutions(&audit, &mut Work::new(u64::MAX))
    })
    .unwrap();
    assert!(
        resolutions
            .get(site)
            .unwrap()
            .targets
            .contains(&at(named("deep")))
    );
    let bound = analysis.bound_with(at(start), &resolutions).unwrap();
    assert!(!bound.unresolved.is_empty(), "{bound:?}");
    assert_eq!(bound.bytes, None);
    assert!(bound.reached.contains(&at(named("deep"))));
}

#[path = "trap_semantics_tests.rs"]
mod trap_semantics_tests;

#[test]
fn past_an_instruction_longer_than_32_bits_the_sweep_records_the_hole_and_no_call() {
    // The first byte of a 48-bit encoding (`011111`), then a call: where the
    // call begins is unknown, so the sweep records the hole and ends there.
    let image = executable(&[
        Symbol {
            name: "root",
            words: vec![0x0000_001f, call(TEXT + 4, TEXT + 12), RET],
            frame: None,
        },
        Symbol {
            name: "callee",
            words: vec![RET],
            frame: None,
        },
    ]);
    let swept = swept(&image).unwrap();
    assert_eq!(swept.undecoded, [at(TEXT)]);
    assert_eq!(
        swept
            .transfers
            .iter()
            .map(|transfer| transfer.site)
            .collect::<Vec<_>>(),
        Vec::<Address<Image>>::new()
    );
}

#[test]
fn a_zcmp_pop_writes_its_list_so_an_earlier_load_is_not_the_call_target() {
    // lw s0, 0(a0); cm.pop {ra, s0}, 16 and c.nop; jalr ra, 0(s0); ret.
    // The pop loads s0 from the frame: the call's target comes from a stack
    // slot, not from the earlier load through a0.
    let image = executable(&[Symbol {
        name: "root",
        words: vec![0x0005_2403, 0x0001_ba52, 0x0004_00e7, RET],
        frame: None,
    }]);
    let swept = swept(&image).unwrap();
    let call = swept
        .transfers
        .iter()
        .find(|transfer| transfer.site == at(TEXT + 8))
        .unwrap();
    assert_eq!(call.kind, sweep::TransferKind::Call);
    assert_eq!(call.target, None);
    assert_eq!(call.source, Some(sweep::TargetSource::StackSlot));
    assert_eq!(call.load, None);
}

#[test]
fn a_source_line_is_the_innermost_frame_s_file_and_line() {
    let elf = fixture("writer");
    let reader = crate::Lines::of(&std::sync::Arc::from(&elf[..])).unwrap();
    let copied = oer_tools_analysis_elf::dwarf::Symbolizer::new(&elf).unwrap();
    let mut lines = 0;
    for function in functions(&elf).unwrap() {
        for address in
            (function.address.get()..function.address.get() + function.size.get()).step_by(2)
        {
            let expected = copied
                .frames(oer_portable_address_space::Address::new(address))
                .unwrap()
                .into_iter()
                .find_map(|frame| match (frame.file, frame.line) {
                    (Some(file), Some(line)) => Some(format!("{file}:{line}")),
                    _ => None,
                });
            assert_eq!(
                reader.source_line(at(address)).unwrap(),
                expected,
                "{address:#010x}"
            );
            lines += usize::from(expected.is_some());
        }
    }
    assert!(lines > 0, "the fixture names lines");
    // No code at the address: no line.
    assert_eq!(reader.source_line(at(0xffff_fffc)).unwrap(), None);
}

/// `jalr zero, 0(a1)`: a jump through a register that is neither link
/// register.
const JUMP_A1: u32 = 0x0005_8067;

#[test]
fn a_jump_through_another_register_without_a_known_table_leaves_its_site_open() {
    // At displacement 0 and linking nothing, as a return would be; but
    // through `a1`, so a jump (`Flow::Jump`), not a return.
    let image = executable(&[Symbol {
        name: "root",
        words: vec![JUMP_A1],
        frame: Some(0),
    }]);
    let bound = analyze(&image, &[], &[]).unwrap().bound(at(TEXT)).unwrap();
    assert_eq!(bound.bytes, None);
    assert_eq!(
        bound.unresolved,
        [(Place::Site(at(TEXT)), Reason::IndirectJump)]
    );
}

#[test]
fn an_image_that_declares_no_set_is_refused() {
    let image = declaring(
        None,
        &[Symbol {
            name: "root",
            words: vec![SP_DOWN_16, SP_UP_16, RET],
            frame: Some(16),
        }],
    );
    let refused = analyze(&image, &[], &[]).expect_err("no set to decode it by");
    assert_eq!(refused.code, ErrorCode::Incompatible);
    assert_eq!(
        refused.message,
        crate::set::SetRefusal::Undeclared.to_string()
    );
}

#[test]
fn an_encoding_outside_the_declared_set_is_a_hole_of_its_own_with_what_it_needs() {
    // `mul a0, a0, a1`: M's, which an image of the base alone does not
    // declare.
    const MUL_A0_A0_A1: u32 = 0x02b5_0533;
    let root = || Symbol {
        name: "root",
        words: vec![SP_DOWN_16, SAVE_RA, MUL_A0_A0_A1, LOAD_RA, SP_UP_16, RET],
        frame: Some(16),
    };
    let analysis = analyze(&declaring(Some("rv32i"), &[root()]), &[], &[]).unwrap();
    let bound = analysis.bound(at(TEXT)).unwrap();
    assert_eq!(bound.bytes, None);
    assert_eq!(
        bound.unresolved,
        [(
            Place::Site(at(TEXT + 8)),
            Reason::OutsideSet {
                needs: oer_tools_analysis_riscv_decode::Extension::M.set()
            }
        )]
    );
    // Declared, the same code is no finding.
    let declared = analyze(&declaring(Some("rv32im"), &[root()]), &[], &[]).unwrap();
    assert_eq!(
        declared.bound(at(TEXT)).unwrap().bytes,
        Some(Offset::new(16))
    );
}
