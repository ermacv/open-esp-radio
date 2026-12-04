//! What the compiler's frame records say of frames whose size the code
//! decides at run time, on programs built by the pinned toolchain.
use super::*;
use std::path::PathBuf;

/// The pinned toolchain's LLVM tools (its `llvm-tools` component), beside
/// the host's target libraries.
fn llvm_tools() -> PathBuf {
    let output = std::process::Command::new("rustc")
        .args(["--print", "target-libdir"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let libraries = PathBuf::from(String::from_utf8(output.stdout).unwrap().trim());
    libraries.parent().unwrap().join("bin")
}

/// LLVM IR `source` compiled for RV32 by the pinned `llc` with frame
/// records, as images' C is (`-fstack-size-section`), and linked by the
/// pinned `rust-lld` with `entry` as the entry and the relocations kept.
fn compiled_ir(source: &str, entry: &str) -> Vec<u8> {
    let build = build_directory("ir");
    let directory = build.path();
    let input = directory.join("main.ll");
    let object = directory.join("main.o");
    let output = directory.join("main.elf");
    std::fs::write(&input, source).unwrap();
    let tools = llvm_tools();
    let status = std::process::Command::new(tools.join("llc"))
        .args(["-O2", "-mattr=+m,+a,+f,+c", "-stack-size-section"])
        .args(["-filetype=obj", "-o"])
        .arg(&object)
        .arg(&input)
        .status()
        .unwrap();
    assert!(status.success());
    let status = std::process::Command::new(tools.join("rust-lld"))
        .args(["-flavor", "gnu", "--emit-relocs", "-e", entry, "-o"])
        .arg(&output)
        .arg(&object)
        .status()
        .unwrap();
    assert!(status.success());
    std::fs::read(&output).unwrap()
}

/// The address of the function `name` in `analysis`.
fn address(analysis: &Analysis, name: &str) -> u32 {
    analysis
        .functions
        .values()
        .find(|facts| facts.function.names.iter().any(|n| n == name))
        .unwrap()
        .function
        .address
}

const DYNAMIC: &str = r#"
target datalayout = "e-m:e-p:32:32-i64:64-n32-S128"
target triple = "riscv32-unknown-none-elf"

define void @dynamic(i32 %n) {
  %buffer = alloca i8, i32 %n, align 4
  call void @sink(ptr %buffer)
  ret void
}

define void @sink(ptr %p) noinline {
  ret void
}
"#;

#[test]
fn a_dynamic_frame_has_no_record_and_stays_unframed() {
    let elf = compiled_ir(DYNAMIC, "dynamic");
    let analysis = analyze(&elf, &[], &[]).unwrap();
    let (dynamic, sink) = (address(&analysis, "dynamic"), address(&analysis, "sink"));
    // LLVM records the fixed frame and leaves the dynamic one out: never a
    // record of its fixed part alone.
    let records = stack_sizes(&elf).unwrap();
    assert_eq!(records.get(&sink), Some(&0));
    assert!(!records.contains_key(&dynamic));
    // Its `sp` is not entry-relative, so no frame is observed either.
    let facts = &analysis.functions[&dynamic];
    assert_eq!((facts.frame, facts.observed), (None, None));
    let bound = analysis
        .bound(dynamic, &mut ledger(), &mut || Ok(()))
        .unwrap();
    assert_eq!(bound.bytes, None);
    assert_eq!(bound.unresolved, [(dynamic, Reason::Unframed)]);
}

const REALIGNED: &str = r#"
#![no_std]
#![no_main]

#[repr(align(64))]
pub struct Aligned([u8; 64]);

#[unsafe(no_mangle)]
#[inline(never)]
pub extern "C" fn realigned(x: u8) -> u8 {
    let mut aligned = Aligned([x; 64]);
    core::hint::black_box(&mut aligned);
    aligned.0[3]
}

#[unsafe(no_mangle)]
pub extern "C" fn keep() {}

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    core::hint::black_box(realigned(1));
    loop {}
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {}
}
"#;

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
    use oer_tools_analysis_riscv_decode::{Extensions, Inst, Instruction, Reg, decode};
    let mut writes = Vec::new();
    let mut offset = 0;
    while let Some((instruction, length)) = decode(&code[offset..], Extensions::ALL) {
        match instruction {
            Instruction::Base(Inst::Addi {
                dest: Reg(2),
                src1: Reg(2),
                imm,
            }) => writes.push(SpWrite::Add(imm.as_i32())),
            Instruction::Base(Inst::Andi {
                dest: Reg(2),
                src1: Reg(2),
                imm,
            }) => writes.push(SpWrite::Align(imm.as_i32())),
            _ => {}
        }
        offset += length;
        if offset >= code.len() {
            break;
        }
    }
    writes
}

#[test]
fn a_realigned_frame_counts_its_realignment_slack() {
    let elf = compiled(REALIGNED);
    let analysis = analyze(&elf, &[], &[]).unwrap();
    let realigned = address(&analysis, "realigned");
    let code = with_facts(&elf, |image| {
        let function = &analysis.functions[&realigned].function;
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
    let facts = &analysis.functions[&realigned];
    assert_eq!(facts.observed, None);
    // The frame adds the slack, and `memset`, called after the
    // realignment, runs below all of it.
    assert_eq!(
        (facts.frame, facts.source),
        (Some(176), Some(FrameSource::StackSizes))
    );
    let bound = analysis
        .bound(realigned, &mut ledger(), &mut || Ok(()))
        .unwrap();
    assert_eq!(bound.bytes, Some(176));
}
