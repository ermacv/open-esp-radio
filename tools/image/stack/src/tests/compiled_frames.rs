//! What the compiler's frame records say of frames whose size the code
//! decides at run time, on programs built by the pinned toolchain
//! (`fixtures/README.md`).
use super::*;

/// The address of the function `name` in `analysis`.
fn address(analysis: &Analysis, name: &str) -> u32 {
    analysis
        .functions
        .values()
        .find(|facts| facts.function.names.iter().any(|n| n == name))
        .unwrap()
        .function
        .address
        .get()
}

#[test]
fn a_dynamic_frame_has_no_record_and_stays_unframed() {
    // LLVM IR whose `dynamic` allocates `n` bytes on its stack, compiled by
    // the pinned `llc` with frame records.
    let elf = fixture("dynamic-frame");
    let analysis = analyze(&elf, &[], &[]).unwrap();
    let (dynamic, sink) = (address(&analysis, "dynamic"), address(&analysis, "sink"));
    // LLVM records the fixed frame and leaves the dynamic one out: never a
    // record of its fixed part alone.
    let records = stack_sizes(&elf).unwrap();
    assert_eq!(records.get(&sink), Some(&0));
    assert!(!records.contains_key(&dynamic));
    // Its `sp` is not entry-relative, so no frame is observed either.
    let facts = &analysis.functions[&at(dynamic)];
    assert_eq!((facts.frame, facts.observed), (None, None));
    let bound = analysis.bound(at(dynamic)).unwrap();
    assert_eq!(bound.bytes, None);
    assert_eq!(
        bound.unresolved,
        [(Place::Function(at(dynamic)), Reason::Unframed)]
    );
}

/// A write of `sp` from `sp`.
#[derive(Debug, PartialEq)]
enum SpWrite {
    /// `addi sp, sp, imm`.
    Add(i32),
    /// `andi sp, sp, imm`.
    Align(i32),
}

/// The writes of `sp` from `sp` in `code`, in order.
fn sp_writes(code: &[u8]) -> Vec<SpWrite> {
    use oer_tools_analysis_riscv_decode::{Base, Instruction, Reg, decode};
    let mut writes = Vec::new();
    let mut offset = 0;
    while let Ok(decoded) = decode(&code[offset..], declared_decoder().set()) {
        match decoded.instruction() {
            Instruction::I(Base::Addi {
                dest: Reg::SP,
                src1: Reg::SP,
                imm,
            }) => writes.push(SpWrite::Add(imm.as_i32())),
            Instruction::I(Base::Andi {
                dest: Reg::SP,
                src1: Reg::SP,
                imm,
            }) => writes.push(SpWrite::Align(imm.as_i32())),
            _ => {}
        }
        offset += decoded.length().bytes();
        if offset >= code.len() {
            break;
        }
    }
    writes
}

#[test]
fn a_realigned_frame_counts_its_realignment_slack() {
    // A function whose local is aligned above the stack's alignment.
    let elf = fixture("realigned-frame");
    let analysis = analyze(&elf, &[], &[]).unwrap();
    let realigned = address(&analysis, "realigned");
    let code = with_facts(&elf, |image| {
        let function = &analysis.functions[&at(realigned)].function;
        Ok(crate::image::function_bytes(image.file(), function)?.to_vec())
    })
    .unwrap();
    // The prologue lowers `sp` by 128 and then aligns it down to 64: below
    // a 16-byte aligned entry `sp`, up to 48 more bytes. The epilogue
    // restores it from the frame pointer and raises it by 128.
    assert_eq!(
        sp_writes(&code),
        [SpWrite::Add(-128), SpWrite::Align(-64), SpWrite::Add(128)]
    );
    // LLVM's record is the 128 bytes alone; after the realignment `sp` is
    // not entry-relative, so no observed depth contradicts it.
    assert_eq!(stack_sizes(&elf).unwrap().get(&realigned), Some(&128));
    let facts = &analysis.functions[&at(realigned)];
    assert_eq!(facts.observed, None);
    // The frame adds the slack, and `memset`, called after the
    // realignment, runs below all of it.
    assert_eq!(
        (facts.frame, facts.source),
        (Some(Offset::new(176)), Some(FrameSource::StackSizes))
    );
    let bound = analysis.bound(at(realigned)).unwrap();
    assert_eq!(bound.bytes, Some(Offset::new(176)));
}
