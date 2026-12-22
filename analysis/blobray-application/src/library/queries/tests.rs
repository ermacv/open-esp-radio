use super::*;
use object::{
    Architecture, BinaryFormat, Endianness, SectionKind, SymbolFlags, SymbolKind, SymbolScope,
    write::{Object, Symbol, SymbolSection},
};

fn object(instruction: u32, size: u64) -> Executable {
    let mut object = Object::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
    let text = object.add_section(Vec::new(), b".text.entry".to_vec(), SectionKind::Text);
    object.append_section_data(text, &instruction.to_le_bytes(), 4);
    object.add_symbol(Symbol {
        name: b"entry".to_vec(),
        value: 0,
        size,
        kind: SymbolKind::Text,
        scope: SymbolScope::Linkage,
        weak: false,
        section: SymbolSection::Section(text),
        flags: SymbolFlags::None,
    });
    crate::sets::synthetic(object.write().unwrap())
}

#[test]
fn operation_work_failure_returns_no_resource_marked_report() {
    let mut control = Work::new(0);
    let mut emitted = 0;
    let error = register_accesses(
        &[object(0x0000_8067, 4)],
        Assumptions {
            ..Assumptions::default()
        },
        &[],
        &crate::sets::Riscv,
        &mut control,
        &mut |_, _| {
            emitted += 1;
            Ok(())
        },
    )
    .expect_err("operation work guard");
    assert_eq!(error.code, ErrorCode::ResourceLimited);
    assert_eq!(emitted, 0);
}

#[test]
fn all_three_queries_count_blocked_functions_gaps_and_partial_causes_identically() {
    let inputs = [
        object(0x0000_8067, 4),                                // ret: complete
        object(0, 4),                                          // undecodable instruction: partial
        object(0x0000_8067, 0),                                // no extent: blocked
        crate::sets::synthetic(b"unsupported input".to_vec()), // explicit container/object gaps
    ];
    let symbols = ["missing".into()];
    for call_summaries in [false, true] {
        let assumptions = Assumptions {
            call_summaries,
            ..Assumptions::default()
        };
        let mut blocks = [0; 3];
        let field = field_accesses(
            &inputs,
            assumptions,
            oer_portable_values_address_space::Displacement::new(148),
            Some(oer_analysis_riscv_decode::Width::Byte),
            &crate::sets::Riscv,
            &mut Work::new(u64::MAX),
            &mut |result, _| {
                if matches!(
                    result,
                    FunctionResult::Blocked {
                        reason: FunctionBlock::UnknownExtent,
                        ..
                    }
                ) {
                    blocks[0] += 1;
                }
                Ok(())
            },
        )
        .unwrap();
        let arguments = call_arguments(
            &inputs,
            assumptions,
            &symbols,
            &crate::sets::Riscv,
            &mut Work::new(u64::MAX),
            &mut |result, _| {
                if matches!(
                    result,
                    FunctionResult::Blocked {
                        reason: FunctionBlock::UnknownExtent,
                        ..
                    }
                ) {
                    blocks[1] += 1;
                }
                Ok(())
            },
        )
        .unwrap();
        let references = callers(
            &inputs,
            assumptions,
            &symbols,
            &crate::sets::Riscv,
            &mut Work::new(u64::MAX),
            &mut |result, _| {
                if matches!(
                    result,
                    CallerResult::Function(FunctionResult::Blocked {
                        reason: FunctionBlock::UnknownExtent,
                        ..
                    })
                ) {
                    blocks[2] += 1;
                }
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(field.analysis, arguments);
        assert_eq!(arguments, references.analysis);
        assert_eq!(
            (
                arguments.functions,
                arguments.partial,
                arguments.blocked,
                arguments.gaps
            ),
            (2, 1, 1, 3)
        );
        assert_eq!(arguments.partial_causes.decoding, 1);
        assert_eq!(blocks, [1; 3]);
    }
}
