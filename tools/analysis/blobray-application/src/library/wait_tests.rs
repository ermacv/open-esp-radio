//! A wait for an interrupt (`wfi`) in the value analysis: memory a handler
//! may change is forgotten across it, the registers are kept.
use super::*;
use object::{
    Architecture, BinaryFormat, Endianness, SectionKind, SymbolFlags, SymbolKind, SymbolScope,
    write::{Object, Symbol, SymbolSection},
};

/// `li a0, 5`.
const LI_A0_5: u32 = 0x0050_0513;
/// `sw a0, 0(sp)`.
const SW_A0_SP: u32 = 0x00a1_2023;
/// `wfi`.
const WFI: u32 = 0x1050_0073;
/// `lw a1, 0(sp)`.
const LW_A1_SP: u32 = 0x0001_2583;
/// `ret`.
const RET: u32 = 0x0000_8067;

/// An object whose one function `f` is `words`.
fn object(words: &[u32]) -> Executable {
    let mut object = Object::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
    let text = object.add_section(Vec::new(), b".text".to_vec(), SectionKind::Text);
    let bytes: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
    object.append_section_data(text, &bytes, 4);
    object.add_symbol(Symbol {
        name: b"f".to_vec(),
        value: 0,
        size: bytes.len() as u64,
        kind: SymbolKind::Text,
        scope: SymbolScope::Linkage,
        weak: false,
        section: SymbolSection::Section(text),
        flags: SymbolFlags::None,
    });
    crate::sets::synthetic(object.write().unwrap())
}

/// The records of `f` in `input`.
fn records(input: Executable) -> Vec<FunctionRecord> {
    let mut found = Vec::new();
    analyze_library(
        &[input],
        Assumptions {
            abi: Some(oer_tools_analysis_riscv_model::CallAbi::RiscvInteger),
            ..Assumptions::default()
        },
        &crate::sets::Riscv,
        &mut Work::new(u64::MAX),
        &mut |outcome, _| {
            match outcome {
                LibraryOutcome::Analyzed(analyzed) => found = analyzed.records.to_vec(),
                LibraryOutcome::Blocked { reason, .. } => panic!("blocked: {reason}"),
                LibraryOutcome::Gap { reason, .. } => panic!("gap: {reason}"),
            }
            Ok(())
        },
    )
    .unwrap();
    found
}

/// The value the instruction at `offset` gives `register`.
fn loaded(records: &[FunctionRecord], offset: u64, register: u8) -> AbstractValue {
    records
        .iter()
        .find_map(|record| match record {
            FunctionRecord::Value {
                offset: at,
                register: written,
                value,
                ..
            } if *at == offset && *written == register => Some(value.clone()),
            _ => None,
        })
        .unwrap_or(AbstractValue::Unknown)
}

/// The value `f` returns in `a0`.
fn returned(records: &[FunctionRecord]) -> Option<AbstractValue> {
    records.iter().find_map(|record| match record {
        FunctionRecord::ReturnValue { low, .. } => Some(low.clone()),
        _ => None,
    })
}

#[test]
fn a_word_stored_before_a_wait_is_unknown_after_it_and_the_register_kept() {
    let five = AbstractValue::Constant { value: 5 };
    // Without the wait the stored word is read back.
    let plain = records(object(&[LI_A0_5, SW_A0_SP, LW_A1_SP, RET]));
    assert_eq!(loaded(&plain, 8, 11), five);
    // Across it, the word is no longer the one stored (the load reads
    // memory afresh) and the wait is named; `a0` is kept.
    let waited = records(object(&[LI_A0_5, SW_A0_SP, WFI, LW_A1_SP, RET]));
    assert!(
        !matches!(loaded(&waited, 12, 11), AbstractValue::Constant { .. }),
        "{:?}",
        loaded(&waited, 12, 11)
    );
    assert!(waited.iter().any(|record| matches!(
        record,
        FunctionRecord::SemanticGap {
            offset: 8,
            reason: SemanticGapReason::WaitMemory,
        }
    )));
    assert_eq!(returned(&waited), Some(five));
}
