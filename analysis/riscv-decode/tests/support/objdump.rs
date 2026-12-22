//! The pinned toolchain's `llvm-objdump` over probes handed through a pipe:
//! the reference both `llvm_reference` (which encodings decode) and the
//! encoder's test (what an encoded word is) compare with. No file is
//! written.
use std::{
    io::Write as _,
    path::PathBuf,
    process::{Command, Stdio},
};

pub const ATTRIBUTES: &str = "+m,+a,+f,+c,+zba,+zbb,+zbs,+zcb,+zcmp";

fn objdump() -> PathBuf {
    let rustc = |argument: &str| {
        let output = Command::new("rustc").arg(argument).output().unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout).unwrap()
    };
    let sysroot = rustc("--print=sysroot");
    let verbose = rustc("-vV");
    let host = verbose
        .lines()
        .find_map(|line| line.strip_prefix("host: "))
        .unwrap();
    PathBuf::from(sysroot.trim())
        .join("lib/rustlib")
        .join(host)
        .join("bin/llvm-objdump")
}

/// A size or an offset of the probes' ELF, which are small.
fn word(value: usize) -> u32 {
    u32::try_from(value).unwrap()
}

/// A relocatable RV32 ELF whose only content is `code` in `.text`.
fn elf(code: &[u8]) -> Vec<u8> {
    let names = b"\0.text\0.shstrtab\0";
    let text = 52;
    let strings = text + code.len();
    let sections = (strings + names.len()).next_multiple_of(4);
    let mut out = Vec::with_capacity(sections + 120);
    out.extend_from_slice(b"\x7fELF\x01\x01\x01\0\0\0\0\0\0\0\0\0");
    for half in [1u16, 243] {
        out.extend_from_slice(&half.to_le_bytes()); // ET_REL, EM_RISCV
    }
    for word in [1u32, 0, 0, word(sections), 1] {
        out.extend_from_slice(&word.to_le_bytes()); // version .. e_flags (RVC)
    }
    for half in [52u16, 0, 0, 40, 3, 2] {
        out.extend_from_slice(&half.to_le_bytes());
    }
    out.extend_from_slice(code);
    out.extend_from_slice(names);
    out.resize(sections, 0);
    let header = |out: &mut Vec<u8>, fields: [u32; 10]| {
        for field in fields {
            out.extend_from_slice(&field.to_le_bytes());
        }
    };
    header(&mut out, [0; 10]);
    // .text: PROGBITS, ALLOC | EXECINSTR.
    header(
        &mut out,
        [1, 1, 6, 0, word(text), word(code.len()), 0, 0, 2, 0],
    );
    // .shstrtab: STRTAB.
    header(
        &mut out,
        [7, 3, 0, 0, word(strings), word(names.len()), 0, 0, 1, 0],
    );
    out
}

/// LLVM's text for each probe, by probe index: every probe occupies `slot`
/// bytes.
pub fn disassemble(code: &[u8], slot: usize) -> Vec<Option<String>> {
    let mut child = Command::new(objdump())
        .args([
            "-d",
            "-M",
            "no-aliases",
            &format!("--mattr={ATTRIBUTES}"),
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("llvm-objdump runs");
    let mut input = child.stdin.take().expect("the probes' pipe");
    let probes = elf(code);
    // The pipe is written beside the reads of its answer, so neither side
    // waits for the other's buffer.
    let writer = std::thread::spawn(move || input.write_all(&probes));
    let output = child.wait_with_output().expect("llvm-objdump answers");
    writer
        .join()
        .unwrap()
        .expect("the probes reach llvm-objdump");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let mut texts = vec![None; code.len() / slot];
    for line in String::from_utf8(output.stdout).unwrap().lines() {
        let Some((address, rest)) = line.trim_start().split_once(':') else {
            continue;
        };
        let Ok(address) = usize::from_str_radix(address, 16) else {
            continue;
        };
        if address % slot != 0 {
            continue;
        }
        // Encoding bytes, then the instruction after a tab.
        let text = rest.split_once('\t').map_or("", |(_, text)| text).trim();
        texts[address / slot] = Some(text.to_owned());
    }
    texts
}
