//! A blocked function is the function's: its own facts are reported with
//! their reason and the run goes on; any other fault ends the run.
use super::*;
use object::write::{Object, Relocation, SectionId, Symbol, SymbolSection};
use object::{
    Architecture, BinaryFormat, Endianness, FileFlags, Object as _, ObjectSection as _,
    RelocationFlags, SectionKind, SymbolFlags, SymbolKind, SymbolScope,
};

/// `ret`.
const RET: u32 = 0x0000_8067;
/// `EF_RISCV_RVE`.
const RVE: u32 = 0x8;

/// A relocatable RV32 object whose `.text` holds `code` and the function
/// symbols `(name, offset, size)`, with `flags` as its ELF header flags, and
/// its `.text` section.
fn object(
    code: &[u32],
    functions: &[(&[u8], u64, u64)],
    flags: u32,
) -> (Object<'static>, SectionId) {
    let mut object = Object::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
    object.flags = FileFlags::Elf {
        os_abi: object::elf::OsAbi(0),
        abi_version: 0,
        e_flags: object::elf::FileFlags(flags),
    };
    let text = object.add_section(Vec::new(), b".text".to_vec(), SectionKind::Text);
    let bytes: Vec<u8> = code.iter().flat_map(|word| word.to_le_bytes()).collect();
    object.append_section_data(text, &bytes, 4);
    for &(name, value, size) in functions {
        object.add_symbol(Symbol {
            name: name.to_vec(),
            value,
            size,
            kind: SymbolKind::Text,
            scope: SymbolScope::Linkage,
            weak: false,
            section: SymbolSection::Section(text),
            flags: SymbolFlags::None,
        });
    }
    (object, text)
}

/// Each function's name and its block, if it is blocked.
type Seen = Vec<(Vec<u8>, Option<FunctionBlock>)>;

/// Every outcome of the analysis of `inputs`, by function name, and its result.
fn outcomes(inputs: &[Executable], call_summaries: bool) -> (Result<AnalysisLimited>, Seen) {
    let mut seen = Vec::new();
    let result = analyze_library(
        inputs,
        Assumptions {
            call_summaries,
            undeclared: crate::sets::read_as_every(),
            ..Assumptions::default()
        },
        &crate::sets::Riscv,
        &mut Work::new(u64::MAX),
        &mut |outcome, _| {
            match outcome {
                LibraryOutcome::Analyzed(analyzed) => {
                    seen.push((analyzed.function.name.clone().unwrap_or_default(), None));
                }
                LibraryOutcome::Blocked {
                    function, reason, ..
                } => seen.push((function.name.clone().unwrap_or_default(), Some(reason))),
                LibraryOutcome::Gap { .. } => {}
            }
            Ok(())
        },
    );
    seen.sort_by(|a, b| a.0.cmp(&b.0));
    (result, seen)
}

#[test]
fn a_functions_own_block_is_reported_with_its_reason_and_the_run_goes_on() {
    let bytes = object(&[RET, RET], &[(b"unsized", 0, 0), (b"sized", 4, 4)], 0)
        .0
        .write()
        .unwrap();
    for call_summaries in [false, true] {
        let (result, seen) = outcomes(&[Executable::new(bytes.clone())], call_summaries);
        result.expect("the run goes on");
        assert_eq!(
            seen,
            [
                (b"sized".to_vec(), None),
                (b"unsized".to_vec(), Some(FunctionBlock::UnknownExtent)),
            ],
            "call summaries {call_summaries}"
        );
    }
}

#[test]
fn an_object_outside_the_profile_blocks_each_function_with_its_reason() {
    let bytes = object(&[RET, RET], &[(b"first", 0, 4), (b"second", 4, 4)], RVE)
        .0
        .write()
        .unwrap();
    for call_summaries in [false, true] {
        let (result, seen) = outcomes(&[Executable::new(bytes.clone())], call_summaries);
        result.expect("the run goes on");
        let rv32e = Some(FunctionBlock::Object(OutsideProfile::Rv32e));
        assert_eq!(
            seen,
            [(b"first".to_vec(), rv32e), (b"second".to_vec(), rv32e)],
            "call summaries {call_summaries}"
        );
    }
}

#[test]
fn an_input_fault_inside_a_function_ends_the_run_and_blocks_nothing() {
    // `call callee` (`auipc ra, 0`; `jalr ra`) and `ret`.
    let (mut object, text) = object(&[0x0000_0097, 0x0000_80e7, RET], &[(b"caller", 0, 12)], 0);
    let callee = object.add_symbol(Symbol {
        name: b"callee".to_vec(),
        value: 0,
        size: 0,
        kind: SymbolKind::Text,
        scope: SymbolScope::Linkage,
        weak: false,
        section: SymbolSection::Undefined,
        flags: SymbolFlags::None,
    });
    object
        .add_relocation(
            text,
            Relocation {
                offset: 0,
                symbol: callee,
                addend: 0,
                // R_RISCV_CALL_PLT
                flags: RelocationFlags::Elf {
                    r_type: object::elf::RelocationType(19),
                },
            },
        )
        .unwrap();
    let mut bytes = object.write().unwrap();
    // Point the relocation's symbol index past the symbol table: the bytes
    // break the ELF format they declare.
    let file = object::File::parse(bytes.as_slice()).unwrap();
    let (offset, _) = file
        .section_by_name(".rela.text")
        .and_then(|section| section.file_range())
        .expect("relocation section");
    let info = usize::try_from(offset).unwrap() + 4;
    let r_type = bytes[info];
    bytes[info..info + 4].copy_from_slice(&((0xffff << 8) | u32::from(r_type)).to_le_bytes());
    for call_summaries in [false, true] {
        let (result, seen) = outcomes(&[Executable::new(bytes.clone())], call_summaries);
        let error = result.expect_err("the input's fault ends the run");
        assert_eq!(error.code, ErrorCode::Integrity, "{error:?}");
        assert_eq!(error.message, "relocation target outside symbol table");
        assert!(
            seen.iter().all(|(_, block)| block.is_none()),
            "no function is blocked: {seen:?}"
        );
    }
}

#[test]
fn a_shared_object_is_a_gap_and_the_run_goes_on() {
    let mut bytes = object(&[RET, RET], &[(b"first", 0, 4), (b"second", 4, 4)], 0)
        .0
        .write()
        .unwrap();
    // `e_type` 3: a shared object, which the reading refuses: its
    // inventory is one diagnostic and no records, so no function of it is
    // selected.
    bytes[16..18].copy_from_slice(&3_u16.to_le_bytes());
    let other = object(&[RET], &[(b"third", 0, 4)], 0).0.write().unwrap();
    let inputs = [Executable::new(bytes), Executable::new(other)];
    for call_summaries in [false, true] {
        let (result, seen) = outcomes(&inputs, call_summaries);
        result.expect("the run goes on");
        assert_eq!(
            seen,
            [(b"third".to_vec(), None)],
            "call summaries {call_summaries}"
        );
        let mut gaps = Vec::new();
        analyze_library(
            &inputs,
            Assumptions {
                call_summaries,
                undeclared: crate::sets::read_as_every(),
                ..Assumptions::default()
            },
            &crate::sets::Riscv,
            &mut Work::new(u64::MAX),
            &mut |outcome, _| {
                if let LibraryOutcome::Gap { input, reason, .. } = outcome {
                    gaps.push((input, reason.to_owned()));
                }
                Ok(())
            },
        )
        .expect("the run goes on");
        assert!(
            gaps.iter()
                .any(|(input, reason)| *input == 0 && reason.contains("type 3")),
            "{gaps:?}"
        );
    }
}

#[test]
fn a_function_below_its_section_blocks_itself_and_the_run_goes_on() {
    // `.text` at 0x1000; `below`, a sized function whose value 0x10 lies
    // below it, and `f` in it.
    let bytes = crate::references::tests::image(
        0x1000,
        &[RET, RET],
        &[("below", 0x10, 4, 2, 1), ("f", 0x1004, 4, 2, 1)],
        false,
    );
    for call_summaries in [false, true] {
        let (result, seen) = outcomes(&[Executable::new(bytes.clone())], call_summaries);
        result.expect("the run goes on");
        assert_eq!(
            seen,
            [
                (b"below".to_vec(), Some(FunctionBlock::ExtentOutsideSection)),
                (b"f".to_vec(), None),
            ],
            "call summaries {call_summaries}"
        );
    }
}
