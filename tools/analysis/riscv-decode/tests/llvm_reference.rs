//! Which encodings decode, against the pinned toolchain's `llvm-objdump`.
//!
//! Every 16-bit encoding, and for every 32-bit major opcode every `funct3`
//! and every value of bits 31:20 with sampled `rd` and `rs1` fields, must
//! decode with the set `rv32imafc_zicsr_zifencei_zba_zbb_zbs_zcb_zcmp`
//! declares exactly when LLVM disassembles it with the
//! same extensions, except for the differences `expected` names. Field values
//! are covered by the unit tests; this checks the accepted encoding space.
//!
//! It runs with the crate's tests (a few seconds). It uses only the pinned toolchain's llvm-tools component, with no
//! environment override, and hands it the probes through a pipe: no file is
//! written.
#![cfg_attr(
    test,
    expect(
        clippy::cast_possible_truncation,
        reason = "test code: a cast or a dropped result in a test loses no product's value"
    )
)]
#![allow(
    clippy::arithmetic_side_effects,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::unwrap_used,
    reason = "test code: a test may panic"
)]

use oer_tools_analysis_riscv_decode::{Extensions, FileSet, decode};

/// Every name the decoder decodes, as a file declares them.
fn decoded() -> Extensions {
    match FileSet::read(Some("rv32imafc_zicsr_zifencei_zba_zbb_zbs_zcb_zcmp")) {
        Ok(FileSet::Declared(declared)) => Some(declared.set),
        Ok(FileSet::Undeclared) | Err(_) => None,
    }
    .expect("the string declares a set")
}
#[path = "support/objdump.rs"]
mod objdump;

use objdump::disassemble;

fn llvm_decodes(text: &Option<String>) -> bool {
    text.as_deref()
        .is_some_and(|text| !text.is_empty() && !text.starts_with("<unknown>"))
}

/// Why the decoder and LLVM may disagree about `encoding`, given whether the
/// decoder accepted it.
fn expected(encoding: u32, compressed: bool, decoded: bool) -> Option<&'static str> {
    if compressed {
        let half = encoding as u16;
        let mvsa01 = half & 0xfc63 == 0xac22 && (half >> 7) & 7 == (half >> 2) & 7;
        return (!decoded && mvsa01)
            .then_some("cm.mvsa01 reserves equal registers (Zcmp); LLVM decodes it");
    }
    let (major, funct3) = (encoding & 0x7f, (encoding >> 12) & 7);
    match (major, funct3, decoded) {
        (0x73, _, false) => Some(
            "privileged instructions but the trap returns and wfi (sfence.vma, …) are not decoded",
        ),
        (0x0f, 1, true) => Some(
            "FENCE.I with nonzero imm, rs1 or rd: base implementations ignore those fields; \
             LLVM does not decode them",
        ),
        (0x0f, 0, true) => Some(
            "FENCE with nonzero rd, rs1 or a reserved fm: base implementations ignore \
             those fields; LLVM does not decode them",
        ),
        _ => None,
    }
}

fn compare(encodings: &[u32], compressed: bool, unexpected: &mut Vec<String>) {
    let slot = 4;
    let mut code = Vec::with_capacity(encodings.len() * slot);
    for &encoding in encodings {
        if compressed {
            // The probe, then c.nop, so a 32-bit reading cannot swallow the next probe.
            code.extend_from_slice(&(encoding as u16).to_le_bytes());
            code.extend_from_slice(&1u16.to_le_bytes());
        } else {
            code.extend_from_slice(&encoding.to_le_bytes());
        }
    }
    let texts = disassemble(&code, slot);
    let set = decoded();
    for (&encoding, text) in encodings.iter().zip(&texts) {
        let probe = if compressed {
            (encoding as u16).to_le_bytes().to_vec()
        } else {
            encoding.to_le_bytes().to_vec()
        };
        let ours = decode(&probe, set);
        let decoded = ours.is_ok_and(|ours| ours.length().bytes() == probe.len());
        if decoded != llvm_decodes(text) && expected(encoding, compressed, decoded).is_none() {
            unexpected.push(format!(
                "{encoding:0width$x}: decoder {} LLVM {:?}",
                if decoded { "accepts" } else { "rejects" },
                text,
                width = probe.len() * 2
            ));
        }
    }
}

#[test]
fn the_accepted_encodings_are_llvm_s() {
    let mut unexpected = Vec::new();
    let halves: Vec<u32> = (0..=u16::MAX)
        .filter(|h| h & 3 != 3)
        .map(u32::from)
        .collect();
    compare(&halves, true, &mut unexpected);
    for major in (0..128u32).filter(|m| m & 3 == 3 && m & 0x1c != 0x1c) {
        let words: Vec<u32> = (0..8)
            .flat_map(|funct3| (0..4096).map(move |high| (high << 20) | (funct3 << 12) | major))
            .flat_map(|word| {
                [(0, 0), (1, 10), (10, 31), (31, 1)].map(|(rd, rs1)| word | (rd << 7) | (rs1 << 15))
            })
            .collect();
        compare(&words, false, &mut unexpected);
    }
    assert!(
        unexpected.is_empty(),
        "{} unexpected differences, first: {:#?}",
        unexpected.len(),
        &unexpected[..unexpected.len().min(20)]
    );
}
