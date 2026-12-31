//! The staged runtime's own trap entries and exit (`vectors.s`), with the
//! entries and tables its build generates from each chip's facts, assembled
//! by the pinned `rustc` as images assemble them: every entry passes the
//! entry and exit checks, and each way of losing the interrupted state
//! fails them. The program reaches rustc on its standard input; the
//! product's sources it compiles (taken by `include_str!`), the generated
//! files and the (mutated) `vectors.s` it includes are memfds of this
//! process, which it names by `#[path]`, `include!` and `include_str!`.
//! rustc writes only the linked program, into the process's build
//! `trap-exits-<n>-<pid>` under `CARGO_TARGET_TMPDIR`.

use oer_analysis_riscv_model::Work;
use std::io::Write as _;
use std::sync::atomic::{AtomicUsize, Ordering};

use toolchain::{Build, OnFailure};

use oer_analysis_riscv_model::{Error, ErrorCode, Result};
use oer_analysis_riscv_program::facts::ImageFacts;
use oer_build_chip_facts::Vectors;
use oer_build_chip_render::{sections, stacks, vectors};
use oer_build_image_stack::{Kind, TrapEntry, Vector, exception_copies, unserved_entries};
use oer_portable_values_address_space::{Address, Image, Offset};

/// The image address of a test's word.
const fn at(address: u32) -> Address<Image> {
    Address::new(address)
}

#[expect(dead_code, reason = "this test uses the parts it needs")]
mod toolchain;

/// Run `body` over the facts of `elf`, read without a work budget.
fn with_facts<R>(elf: &[u8], body: impl FnOnce(&ImageFacts<'_>) -> Result<R>) -> Result<R> {
    let facts = ImageFacts::new(elf, &[], &mut Work::new(u64::MAX))?;
    body(&facts)
}

/// `bytes` held in memory, and the path rustc opens them by:
/// `/proc/<this process>/fd/<n>`. The descriptor closes on exec; it lives
/// while the returned file does.
fn held(name: &str, bytes: &[u8]) -> (std::fs::File, String) {
    use std::os::fd::AsRawFd as _;
    let mut memory = std::fs::File::from(
        rustix::fs::memfd_create(name, rustix::fs::MemfdFlags::CLOEXEC).unwrap(),
    );
    memory.write_all(bytes).unwrap();
    let path = format!("/proc/{}/fd/{}", std::process::id(), memory.as_raw_fd());
    (memory, path)
}

/// The runtime's hand-written trap assembly: the common entry and exit.
const VECTORS: &str =
    include_str!("../../../../soc/espressif/family/platform/runtime/src/vectors.s");

/// The vectors the runtime's build generates for chip `id`.
fn chip(id: &str) -> Vectors {
    let (facts, _) = oer_build_chip_facts::tracked::facts(id).unwrap();
    Vectors::of(&facts).unwrap()
}

/// The ESP32-S31's vectors.
fn s31() -> Vectors {
    chip("esp32s31")
}

/// The one line of each hart that the fixture's interrupt table has no row for.
const UNSERVED_LINE: u32 = 47;

/// The file modules that the crate root `source` declares with no `#[path]` before them: rustc
/// would look for them beside a memfd.
fn file_modules_without_a_path(source: &str) -> Vec<&str> {
    let mut before = "";
    let mut found = Vec::new();
    for line in source.lines() {
        let is_file = line.trim_start_matches("pub ").starts_with("mod ") && line.ends_with(';');
        if is_file && !before.starts_with("#[path = ") {
            found.push(line);
        }
        before = line;
    }
    found
}

/// A program that assembles `chip`'s generated vectors and `vectors`, with a row for every
/// line but [`UNSERVED_LINE`]: the handlers of the rows alone are defined, so that a line
/// without one does not link unless its entry is left out.
fn runtime(vectors: &str, chip: &Vectors) -> Vec<u8> {
    runtime_built(vectors, chip, false)
}

/// [`runtime`] as a `cfg(oer_profile)` build assembles it when `trace`: each
/// entry also records the interrupted `ra` in the hart's word.
fn runtime_built(vectors: &str, chip: &Vectors, trace: bool) -> Vec<u8> {
    let generated = held("generated.s", vectors::assembly(chip).as_bytes());
    let markers = held(
        "vector-markers.rs",
        vectors::vector_markers(chip).as_bytes(),
    );
    let symbols = held("stack-symbols.rs", stacks::symbols(chip).as_bytes());
    let sections = held(
        "section-symbols.rs",
        sections::runtime_symbols(&oer_build_chip_facts::sections::family().unwrap())
            .replace("#[cfg(chip_vectors)]", "")
            .as_bytes(),
    );
    let vectors = held("vectors.s", vectors.as_bytes());
    // The product's modules, compiled in and held: `oer-portable-machine-riscv`'s
    // crate root names its file modules by their memfds.
    let clic = held(
        "clic.rs",
        include_str!("../../../../portable/machine/riscv/src/clic.rs").as_bytes(),
    );
    let cause = held(
        "cause.rs",
        include_str!("../../../../portable/machine/riscv/src/cause.rs").as_bytes(),
    );
    let hart = held(
        "hart.rs",
        include_str!("../../../../portable/machine/riscv/src/hart.rs").as_bytes(),
    );
    let instructions = held(
        "instructions.rs",
        include_str!("../../../../portable/machine/riscv/src/instructions.rs").as_bytes(),
    );
    let mut architecture = include_str!("../../../../portable/machine/riscv/src/lib.rs").to_owned();
    for (module, held) in [
        ("pub mod clic;\n", &clic),
        ("mod cause;\n", &cause),
        ("mod hart;\n", &hart),
        ("mod instructions;\n", &instructions),
    ] {
        assert_eq!(architecture.matches(module).count(), 1, "{module}");
        architecture = architecture.replace(module, &format!("#[path = {:?}]\n{module}", held.1));
    }
    let unnamed = file_modules_without_a_path(&architecture);
    assert!(
        unnamed.is_empty(),
        "oer-portable-machine-riscv has file modules that this fixture does not hold: {unnamed:?}"
    );
    let riscv = held("riscv.rs", architecture.as_bytes());
    let volatile = held(
        "volatile.rs",
        include_str!("../../../../portable/machine/mmio/src/volatile.rs").as_bytes(),
    );
    let tcontrol = held(
        "tcontrol.rs",
        include_str!("../../../../soc/espressif/family/platform/runtime/src/stacks/tcontrol.rs")
            .as_bytes(),
    );
    let (riscv, volatile, tcontrol) = (&riscv.1, &volatile.1, &tcontrol.1);
    // Compile the runtime's frame declaration and assembly invocation verbatim:
    // adding or changing an operand must affect this fixture as well. Only the
    // includes change, to this test's generated files and mutations.
    let trap = include_str!("../../../../soc/espressif/family/platform/runtime/src/trap.rs")
        .split_once("\n/// Vectors of a hart's CLIC")
        .unwrap()
        .0
        .replace("#[cfg(chip_vectors)]", "");
    let layout_source =
        include_str!("../../../../soc/espressif/family/platform/runtime/src/layout.rs");
    let layout = layout_source
        .split_once("\n/// The linked image's sections and stacks")
        .unwrap()
        .0;
    // The generated `spans()` reads its ranges by the runtime's own `range`.
    let range = layout_source
        .split_once("\nfn range(")
        .and_then(|(_, rest)| rest.split_once("\n}\n"))
        .unwrap()
        .0;
    let layout = format!("{layout}\nfn range({range}\n}}\n");
    let (_, assembly) =
        include_str!("../../../../soc/espressif/family/platform/runtime/src/stacks.rs")
            .split_once("core::arch::global_asm!(")
            .unwrap();
    let assembly = format!("core::arch::global_asm!({assembly}")
        .replace(
            "include_str!(concat!(env!(\"OUT_DIR\"), \"/vectors.s\"))",
            &format!("include_str!({:?})", generated.1),
        )
        .replace(
            "include_str!(\"vectors.s\")",
            &format!("include_str!({:?})", vectors.1),
        );
    // The fixture builds without the image's cfg: a trace build selects the
    // traced operands and template by hand, and gives them their word.
    let (assembly, record) = if trace {
        (
            assembly
                .replace("#[cfg(oer_profile)]", "#[cfg(all())]")
                .replace("#[cfg(not(oer_profile))]", "#[cfg(any())]"),
            "static INTERRUPTED_RA: [core::sync::atomic::AtomicU32; HARTS] = \
             [const { core::sync::atomic::AtomicU32::new(0) }; HARTS];\n\
             use core::sync::atomic::AtomicU32;",
        )
    } else {
        (assembly, "")
    };
    let layout = layout
        .replace(
            "include!(concat!(env!(\"OUT_DIR\"), \"/stack-symbols.rs\"))",
            &format!("include!({:?})", symbols.1),
        )
        .replace(
            "include!(concat!(env!(\"OUT_DIR\"), \"/vector-markers.rs\"))",
            &format!("include!({:?})", markers.1),
        )
        .replace(
            "include!(concat!(env!(\"OUT_DIR\"), \"/section-symbols.rs\"))",
            &format!("include!({:?})", sections.1),
        );
    let tables = vectors::vector_tables(chip).expect("vector tables");
    let (facts, _) = oer_build_chip_facts::tracked::facts("esp32s31").unwrap();
    let frames = oer_build_chip_render::exception_frames(&facts).unwrap();
    let harts = chip.harts;
    let slots = chip.slots;
    let rows: String = (0..harts)
        .flat_map(|hart| (1..chip.lines).map(move |line| (hart, line)))
        .filter(|&(_, line)| line != UNSERVED_LINE)
        .map(|(hart, line)| {
            format!(
                "Declared {{ present: true, binding: Binding {{ hart: {hart}, line: {line} }} }},\n"
            )
        })
        .collect();
    let mtvec_alignment = chip.mtvec_alignment;
    let source = format!(
        r#"
#![no_std]
#![no_main]
#![allow(dead_code, unused_imports, unused_macros)]

extern crate self as oer_portable_machine_riscv;
extern crate self as oer_portable_machine_mmio;
extern crate self as bytemuck;
extern crate self as oer_soc_espressif_family_interrupt_table;
extern crate self as oer_soc_espressif_family_contracts_platform;
// The platform port's constant, from the chip's facts.
{frames}
#[allow(unused_attributes, reason = "oer-portable-machine-riscv's crate root is a fixture module")]
#[path = {riscv:?}]
mod architecture;
pub use architecture::*;
// The layout's volatile read, from oer-portable-memory-dma's own module.
#[path = {volatile:?}]
mod volatile;
pub use volatile::read_volatile;
// The bound of that read, bytemuck's trait, for the one type that the layout reads.
pub trait AnyBitPattern: Copy {{}}
impl AnyBitPattern for u32 {{}}
#[path = {tcontrol:?}]
mod tcontrol;
mod trap {{
    {trap}
}}
mod layout {{
    {layout}
}}
// The runtime's generated `vectors` module, of which its assembly reads
// the one constant below.
mod vectors {{
    pub const MTVEC_ALIGNMENT_BYTES: usize = {mtvec_alignment};
}}
// What the generated constructor reads of an interrupt table's rows.
pub mod __private {{
    pub struct Binding {{ pub hart: u8, pub line: u8 }}
    pub struct Declared {{ pub present: bool, pub binding: Binding }}
}}
mod stacks {{
    use crate::{{clic, machine::status, tcontrol, trigger}};
    const HARTS: usize = {harts};
    const VECTOR_TABLE_WORDS: usize = {slots};
    {record}
    {tables}
    {assembly}
    use crate::__private::{{Binding, Declared}};
    // As the runtime's `interrupt_table!` places it.
    #[unsafe(export_name = "_runtime_mtvt")]
    #[unsafe(link_section = ".trap.mtvt")]
    static VECTORS: VectorTables = vector_tables(&[
        // A row that the build leaves out is no row.
        Declared {{ present: false, binding: Binding {{ hart: 0, line: {UNSERVED_LINE} }} }},
        {rows}
    ]);
}}

#[unsafe(no_mangle)]
pub extern "C" fn handler() {{}}

#[unsafe(no_mangle)]
pub extern "C" fn oer_exception_handler() -> ! {{
    loop {{}}
}}

#[unsafe(no_mangle)]
pub extern "C" fn oer_unserved_interrupt(_: &trap::TrapFrame) {{}}

#[unsafe(no_mangle)]
pub extern "C" fn keep() {{}}

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {{
    loop {{}}
}}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {{
    loop {{}}
}}
"#
    );
    let mut link = vec![
        "--undefined=_runtime_mtvt".to_owned(),
        "--undefined=_start_trap".to_owned(),
    ];
    let hart = chip.boot_hart;
    for (symbol, value) in [
        (format!("__runtime_stack_hart{hart}_bottom"), "0x48000000"),
        (format!("__runtime_stack_hart{hart}_top"), "0x48010000"),
        (format!("__runtime_isr_stack_hart{hart}_top"), "0x2f008000"),
    ] {
        link.push(format!("--defsym={symbol}={value}"));
    }
    for hart in 0..chip.harts {
        for line in (1..chip.lines).filter(|&line| line != UNSERVED_LINE) {
            link.push(format!("--defsym={}=handler", Vectors::handler(hart, line)));
        }
    }
    let link: Vec<&str> = link.iter().map(String::as_str).collect();
    // ORDERING: the counter only names builds apart; nothing else is read
    // through it.
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let build = Build::new(
        &format!("trap-exits-{}", NEXT.fetch_add(1, Ordering::Relaxed)),
        OnFailure::Remove,
    );
    // `oer-portable-machine-riscv` names `oer-portable-values-bounded` and
    // `oer-portable-values-counter`: the program takes each as the image does, a crate of
    // its own for the same target.
    let directory = build.case("main");
    let bounded = toolchain::library(
        &directory,
        "oer_portable_values_bounded",
        "portable/values/bounded/src/lib.rs",
    );
    let counter = toolchain::library(
        &directory,
        "oer_portable_values_counter",
        "portable/values/counter/src/lib.rs",
    );
    std::fs::read(toolchain::program_elf_with(
        &directory,
        &source,
        "s",
        &link,
        &[bounded, counter],
    ))
    .unwrap()
}

/// Check every vector of `elf` with the interrupt check and the exception
/// entry with the entry check; the vectors by slot.
fn checked(elf: &[u8]) -> Result<(Vec<Option<TrapEntry>>, TrapEntry)> {
    with_facts(elf, |facts| {
        let slots =
            oer_build_image_stack::vector_table(facts, "_runtime_mtvt", &mut Work::new(u64::MAX))?;
        let vectors = slots
            .into_iter()
            .map(|slot| {
                slot.map(|entry| {
                    oer_build_image_stack::interrupt_entry(facts, entry, &mut Work::new(u64::MAX))
                })
                .transpose()
            })
            .collect::<Result<Vec<_>>>()?;
        let exception = facts
            .file()
            .address("_start_trap")
            .ok_or_else(|| Error::new(ErrorCode::NotFound, "no _start_trap"))?;
        let exception = u32::try_from(exception)
            .map_err(|_| Error::new(ErrorCode::Integrity, "_start_trap beyond RV32"))?;
        let exception =
            oer_build_image_stack::trap_entry(facts, at(exception), &mut Work::new(u64::MAX))?;
        Ok((vectors, exception))
    })
}

fn address(elf: &[u8], name: &str) -> u32 {
    u32::try_from(
        oer_analysis_elf::Executable::read(elf)
            .unwrap()
            .address(name)
            .unwrap(),
    )
    .unwrap()
}

#[test]
fn every_runtime_entry_returns_through_the_checked_exit() {
    for id in ["esp32s31"] {
        let chip = chip(id);
        let elf = runtime(VECTORS, &chip);
        let (vectors, exception) = checked(&elf).unwrap();
        let handler = address(&elf, "handler");
        let unserved = address(&elf, Vectors::UNSERVED);
        let slots = chip.slots as usize;
        assert_eq!(vectors.len(), slots * chip.harts as usize, "{id}");
        for (slot, vector) in vectors.iter().enumerate() {
            let line = u32::try_from(slot % slots).unwrap();
            match vector {
                Some(vector) => {
                    assert!(line < chip.lines, "{id} slot {slot}");
                    // Line 0 is no source's, so it has no row either.
                    let expected = if [0, UNSERVED_LINE].contains(&line) {
                        assert_eq!(vector.entry, at(unserved), "one entry for every hart");
                        at(address(&elf, "oer_unserved_interrupt"))
                    } else {
                        at(handler)
                    };
                    assert_eq!((vector.frame, vector.handler), (Offset::new(96), expected));
                }
                None => assert!(line >= chip.lines, "{id} slot {slot}"),
            }
        }
        // The entry of a line without a row is not linked.
        let linked = oer_analysis_elf::Executable::read(&elf).unwrap();
        for (hart, line) in chip.entries() {
            assert_eq!(
                linked.address(&Vectors::entry(hart, line)).is_some(),
                line != UNSERVED_LINE,
                "hart {hart} line {line}"
            );
        }
        // Each hart has one entry of such lines, a member of the lowest level.
        let vectors: Vec<Vector> = vectors
            .into_iter()
            .enumerate()
            .filter_map(|(slot, entry)| {
                Some(Vector {
                    hart: u32::try_from(slot / slots).ok()?,
                    line: u32::try_from(slot % slots).ok()?,
                    entry: entry?,
                })
            })
            .collect();
        let entries = unserved_entries(&vectors, at(unserved), 1);
        assert_eq!(
            entries
                .iter()
                .map(|entry| (entry.core, entry.line, entry.level, entry.kind))
                .collect::<Vec<_>>(),
            (0..chip.harts)
                .map(|hart| (hart, 0, 1, Kind::Unserved))
                .collect::<Vec<_>>()
        );
        assert_eq!(exception.frame, Offset::new(96));
        assert_eq!(
            exception_copies(&oer_analysis_elf::Executable::read(&elf).unwrap()).unwrap(),
            1
        );
        assert_eq!(
            exception.handler,
            at(address(&elf, "oer_exception_handler"))
        );
    }
}

#[test]
fn every_traced_entry_records_ra_and_returns_through_the_checked_exit() {
    let chip = s31();
    let elf = runtime_built(VECTORS, &chip, true);
    let (vectors, _) = checked(&elf).unwrap();
    let handler = address(&elf, "handler");
    let entries = vectors.iter().flatten().collect::<Vec<_>>();
    assert_eq!(
        entries.len(),
        (chip.harts * chip.lines) as usize,
        "every line of every hart"
    );
    let unserved = at(address(&elf, Vectors::UNSERVED));
    for vector in entries.iter().filter(|vector| vector.entry != unserved) {
        assert_eq!(
            (vector.frame, vector.handler),
            (Offset::new(96), at(handler))
        );
    }
    // The traced entries reference the hart words; the plain ones do not.
    let words = |elf: &[u8]| {
        oer_analysis_elf::Executable::read(elf)
            .unwrap()
            .symbols()
            .any(|symbol| symbol.demangled().contains("INTERRUPTED_RA"))
    };
    assert!(words(&elf));
    assert!(!words(&runtime(VECTORS, &chip)));
}

#[test]
fn a_traced_entry_that_stores_past_its_record_or_reads_it_fails() {
    for (to, message) in [
        // `t1` holds the record's address after `RECORD_RA`.
        (
            "    RECORD_RA \\hart\n    sw ra, 64(t1)\n",
            "outside its frame",
        ),
        (
            "    RECORD_RA \\hart\n    lw t1, 0(t1)\n",
            "outside its frame",
        ),
    ] {
        let vectors = broken("    RECORD_RA \\hart\n", to);
        match checked(&runtime_built(&vectors, &s31(), true)) {
            Ok(_) => panic!("the broken entry passes: {to}"),
            Err(error) => assert!(error.message.contains(message), "{}", error.message),
        }
    }
}

/// The runtime's assembly with `from` replaced by `to` once, which must
/// change it.
fn broken(from: &str, to: &str) -> String {
    assert!(VECTORS.contains(from), "{from}");
    VECTORS.replacen(from, to, 1)
}

/// The first failure of the checks on `vectors`.
fn failure(vectors: &str) -> String {
    checked(&runtime(vectors, &s31()))
        .map(drop)
        .expect_err("the broken entry passes")
        .message
}

#[test]
fn an_exit_that_loses_mepc_or_mcause_or_reads_a_stale_slot_fails() {
    let lost = broken("    lw t0, {frame_mepc}(sp)\n    csrw mepc, t0\n", "");
    assert!(failure(&lost).contains("without the trap's mepc"));
    let lost = broken("    lw t0, {frame_mcause}(sp)\n    csrw mcause, t0\n", "");
    assert!(failure(&lost).contains("without the trap's mcause"));
    // mepc from the interrupted sp's slot.
    let stale = broken(
        "    lw t0, {frame_mepc}(sp)\n    csrw mepc, t0\n",
        "    lw t0, {frame_sp}(sp)\n    csrw mepc, t0\n",
    );
    assert!(failure(&stale).contains("without the trap's mepc"));
    let lost = broken(
        "    lw t0, {frame_mintthresh}(sp)\n    csrw {mintthresh}, t0\n",
        "",
    );
    assert!(failure(&lost).contains("interrupt threshold"));
}

#[test]
fn an_exit_that_unmasks_early_or_returns_unmasked_fails() {
    // MIE cleared only after mepc and mcause are back.
    let late = broken(
        "    csrci mstatus, {mie}\n    lw t0, {frame_mcause}(sp)",
        "    lw t0, {frame_mcause}(sp)",
    );
    assert!(failure(&late).contains("with interrupts enabled"));
    let unmasked = broken(
        "    addi sp, sp, {frame_bytes}\n    mret",
        "    addi sp, sp, {frame_bytes}\n    csrsi mstatus, {mie}\n    mret",
    );
    assert!(failure(&unmasked).contains("enables interrupts again"));
    let lost = broken("    lw t0, {frame_mstatus}(sp)\n    csrw mstatus, t0\n", "");
    assert!(failure(&lost).contains("mstatus"));
}

#[test]
fn an_exit_on_another_stack_or_without_a_register_fails() {
    // The nested return leaves sp below the interrupted handler's.
    let wrong = broken(
        "    addi sp, sp, {frame_bytes}\n    mret",
        "    addi sp, sp, ({frame_bytes} - 16)\n    mret",
    );
    assert!(failure(&wrong).contains("another stack"));
    let lost = broken("    lw a5, {frame_a5}(sp)\n", "");
    assert!(failure(&lost).contains("without restoring a register"));
}

#[test]
fn an_entry_that_nests_before_saving_or_keeps_the_fpu_on_fails() {
    // In the entry of a row alone: the entry of the lines without one admits no nesting.
    let unsaved = broken("    RECORD_RA \\hart\n", "    sw zero, {frame_mepc}(sp)\n");
    assert!(failure(&unsaved).contains("admits nesting before its frame holds"));
    let fpu = broken("    li t1, {fs}\n    csrc mstatus, t1\n", "");
    assert!(failure(&fpu).contains("with the FPU on"));
}

#[test]
fn an_exit_that_lets_interrupts_in_after_masking_fails() {
    // A window after the threshold's restore that clears MIE again before
    // `mret`: a higher level taken in it overwrites the restored mepc and
    // mcause.
    let window = broken(
        "    lw t0, {frame_outermost}(sp)\n",
        "    csrsi mstatus, {mie}\n    nop\n    nop\n    nop\n    csrci mstatus, {mie}\n    lw t0, {frame_outermost}(sp)\n",
    );
    assert!(failure(&window).contains("enables interrupts again on its way out"));
}

#[test]
fn an_exit_that_moves_sp_below_its_frame_fails() {
    let deep = broken(
        "_runtime_isr_exit:\n",
        "_runtime_isr_exit:\n    addi sp, sp, -1024\n    sw zero, 0(sp)\n    addi sp, sp, 1024\n",
    );
    assert!(failure(&deep).contains("moves sp below its frame on its way out"));
}

#[test]
fn an_entry_deeper_before_its_call_reports_its_deepest_frame() {
    // The entry moves sp down and back before its call: the frame counts
    // the deepest sp, not the one at the call.
    let deep = broken(
        "    csrsi mstatus, {mie}\n",
        "    addi sp, sp, -64\n    sw zero, 0(sp)\n    addi sp, sp, 64\n    csrsi mstatus, {mie}\n",
    );
    let (vectors, _) = checked(&runtime(&deep, &s31())).unwrap();
    assert_eq!(
        vectors[16].map(|vector| vector.frame),
        Some(Offset::new(160))
    );
}

#[test]
fn a_trap_that_touches_the_floating_point_state_or_another_csr_fails() {
    // A dirty-FS task's ft0, before the entry turns the FPU off.
    let ft0 = broken(
        "    li t1, {fs}\n",
        "    .option push\n    .option arch, +f\n    fmv.w.x ft0, zero\n    .option pop\n    li t1, {fs}\n",
    );
    assert!(failure(&ft0).contains("floating-point instruction"));
    // `fcsr` after the exit restored mstatus.
    let fcsr = broken(
        "    lw t0, {frame_outermost}(sp)\n",
        "    csrw 0x003, zero\n    lw t0, {frame_outermost}(sp)\n",
    );
    assert!(failure(&fcsr).contains("a CSR the trap check does not model"));
    let mtvec = broken(
        "    lw t0, {frame_outermost}(sp)\n",
        "    csrw mtvec, zero\n    lw t0, {frame_outermost}(sp)\n",
    );
    assert!(failure(&mtvec).contains("a CSR the trap check does not model"));
}

#[test]
fn a_trap_that_loses_tcontrol_or_changes_it_unsaved_fails() {
    // Without the restore a nested return leaves MPTE as the nested trap
    // set it.
    let lost = broken(
        "    lw t0, {frame_tcontrol}(sp)\n    csrw {tcontrol}, t0\n",
        "",
    );
    assert!(failure(&lost).contains("without the trap's tcontrol"));
    let unsaved = broken(
        "    csrr t1, {tcontrol}\n    sw t1, {frame_tcontrol}(sp)\n",
        "",
    );
    assert!(failure(&unsaved).contains("changes tcontrol before its frame holds it"));
    // Restored before the exit masks.
    let early = broken(
        "    csrci mstatus, {mie}\n    lw t0, {frame_mcause}(sp)",
        "    lw t0, {frame_tcontrol}(sp)\n    csrw {tcontrol}, t0\n    csrci mstatus, {mie}\n    lw t0, {frame_mcause}(sp)",
    );
    assert!(failure(&early).contains("tcontrol with interrupts enabled"));
}

#[test]
fn malformed_exception_nesting_metadata_is_refused() {
    for vectors in [
        VECTORS.replace("_runtime_exception_frames", "_other_exception_frames"),
        VECTORS.replace(
            ".set _runtime_exception_frames, {exception_frames}",
            ".set _runtime_exception_frames, _start_trap + ({exception_frames} * 0)",
        ),
        VECTORS.replace(
            ".set _runtime_exception_frames, {exception_frames}",
            ".set _runtime_exception_frames, ({exception_frames} * 0)",
        ),
    ] {
        let elf = runtime(&vectors, &s31());
        assert!(exception_copies(&oer_analysis_elf::Executable::read(&elf).unwrap()).is_err());
    }
}
