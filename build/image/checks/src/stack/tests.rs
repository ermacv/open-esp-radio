use super::*;
use oer_build_chip_facts::stacks::Stack;
use oer_build_image_stack::Fact;
use oer_os_files::Memory;

#[path = "handoff_tests.rs"]
mod handoff;
#[path = "reachability_tests.rs"]
mod reachability;

pub(crate) const SP_DOWN_16: u32 = 0xff01_0113; // addi sp, sp, -16
pub(crate) const SAVE_RA: u32 = 0x0011_2623; // sw ra, 12(sp)
pub(crate) const LOAD_RA: u32 = 0x00c1_2083; // lw ra, 12(sp)
pub(crate) const SP_UP_16: u32 = 0x0101_0113; // addi sp, sp, 16
const SP_DOWN_32: u32 = 0xfe01_0113; // addi sp, sp, -32
const SP_UP_32: u32 = 0x0201_0113; // addi sp, sp, 32
pub(crate) const RET: u32 = 0x0000_8067; // jalr zero, 0(ra)
const LOAD_SLOT: u32 = 0x0001_2783; // lw a5, 0(sp)
const CALL_A5: u32 = 0x0007_80e7; // jalr ra, 0(a5)
pub(crate) const TEXT: u32 = 0x1000;
const RODATA: u32 = 0x2000;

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

/// A code symbol: its words and its `.stack_sizes` record, if any.
pub(crate) struct Code {
    pub(crate) name: &'static str,
    pub(crate) words: Vec<u32>,
    pub(crate) frame: Option<u8>,
}

/// The test program, from `TEXT`: `runtime_main` (16 bytes) calls `leaf`
/// (32 bytes) at its full depth, so its bound is 48 bytes; `indirect` (16
/// bytes) calls through a stack slot, an unresolved site; `asm_entry` has no
/// frame record when `records` is false for it.
pub(crate) fn program(asm_record: bool) -> Vec<Code> {
    let leaf = TEXT + 4 * 6;
    vec![
        Code {
            name: "runtime_main",
            words: vec![
                SP_DOWN_16,
                SAVE_RA,
                call(TEXT + 8, leaf),
                LOAD_RA,
                SP_UP_16,
                RET,
            ],
            frame: Some(16),
        },
        Code {
            name: "leaf",
            words: vec![SP_DOWN_32, SP_UP_32, RET],
            frame: Some(32),
        },
        Code {
            name: "indirect",
            words: vec![
                SP_DOWN_16, SAVE_RA, LOAD_SLOT, CALL_A5, LOAD_RA, SP_UP_16, RET,
            ],
            frame: Some(16),
        },
        Code {
            name: "asm_entry",
            words: vec![RET],
            frame: asm_record.then_some(0),
        },
    ]
}

/// A static RV32 executable of `code` in `.text` at `TEXT`, with its frame
/// records in `.stack_sizes` and `data` symbols (name, offset, size; size 0
/// is a label) in a `.rodata` at `RODATA`.
fn executable(code: &[Code], data: &[(&str, u32, u32)]) -> Vec<u8> {
    executable_at(TEXT, code, data)
}

fn executable_at(text_address: u32, code: &[Code], data: &[(&str, u32, u32)]) -> Vec<u8> {
    executable_with_aliases(text_address, code, data, &[])
}

/// [`executable_at`] where each `(alias, function)` adds the global function
/// symbol `alias` at `function`'s address and size: two names, one body.
pub(crate) fn executable_with_aliases(
    text_address: u32,
    code: &[Code],
    data: &[(&str, u32, u32)],
    aliases: &[(&'static str, &'static str)],
) -> Vec<u8> {
    executable_declaring(text_address, code, data, aliases, DECLARED)
}

/// [`executable_with_aliases`] declaring `isa`.
fn executable_declaring(
    text_address: u32,
    code: &[Code],
    data: &[(&str, u32, u32)],
    aliases: &[(&'static str, &'static str)],
    isa: &str,
) -> Vec<u8> {
    let mut text = Vec::new();
    let mut sizes = Vec::new();
    let mut symbols = Vec::new();
    for symbol in code {
        let address = text_address + text.len() as u32;
        for word in &symbol.words {
            text.extend_from_slice(&word.to_le_bytes());
        }
        symbols.push((
            symbol.name,
            address,
            4 * symbol.words.len() as u32,
            0x12_u8,
            1_u16,
        ));
        for &(alias, function) in aliases {
            if function == symbol.name {
                symbols.push((
                    alias,
                    address,
                    4 * symbol.words.len() as u32,
                    0x12_u8,
                    1_u16,
                ));
            }
        }
        if let Some(frame) = symbol.frame {
            sizes.extend_from_slice(&address.to_le_bytes());
            sizes.push(frame);
        }
    }
    let rodata_len = data
        .iter()
        .map(|&(_, offset, size)| offset + size)
        .max()
        .unwrap_or(0)
        .max(4);
    let rodata = vec![0_u8; rodata_len as usize];
    for &(name, offset, size) in data {
        // The linker script's absolute header word: its value is the offset.
        if name == "__runtime_used_harts" {
            symbols.push((name, offset, 0, 0x10, 0xfff1));
            continue;
        }
        // STB_GLOBAL with STT_OBJECT, or STT_NOTYPE for a label.
        let info = if size == 0 { 0x10 } else { 0x11 };
        symbols.push((name, RODATA + offset, size, info, 6));
    }
    let mut strtab = vec![0_u8];
    let mut symtab = vec![0_u8; 16];
    for (name, address, size, info, section) in symbols {
        let offset = strtab.len() as u32;
        strtab.extend_from_slice(name.as_bytes());
        strtab.push(0);
        symtab.extend_from_slice(&offset.to_le_bytes());
        symtab.extend_from_slice(&address.to_le_bytes());
        symtab.extend_from_slice(&size.to_le_bytes());
        symtab.push(info);
        symtab.push(0);
        symtab.extend_from_slice(&section.to_le_bytes());
    }
    let shstrtab =
        b"\0.text\0.stack_sizes\0.symtab\0.strtab\0.shstrtab\0.rodata\0.riscv.attributes\0";
    let attributes = attributes(isa);
    let mut out = vec![0_u8; 52 + 2 * 32];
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
    let attributes_offset = place(&mut out, &attributes);
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
    let sections = out.len() as u32;
    // name, type, flags, address, offset, size, link, info, align, entry size
    let headers: [[u32; 10]; 8] = [
        [0; 10],
        [
            1,
            1,
            6,
            text_address,
            text_offset,
            text.len() as u32,
            0,
            0,
            4,
            0,
        ],
        [7, 1, 0, 0, sizes_offset, sizes.len() as u32, 0, 0, 1, 0],
        [20, 2, 0, 0, symtab_offset, symtab.len() as u32, 4, 1, 4, 16],
        [28, 3, 0, 0, strtab_offset, strtab.len() as u32, 0, 0, 1, 0],
        [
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
        ],
        [46, 1, 2, RODATA, rodata_offset, rodata_len, 0, 0, 4, 0],
        // SHT_RISCV_ATTRIBUTES: the set the image declares.
        [
            54,
            0x7000_0003,
            0,
            0,
            attributes_offset,
            attributes.len() as u32,
            0,
            0,
            1,
            0,
        ],
    ];
    for fields in headers {
        for field in fields {
            out.extend_from_slice(&field.to_le_bytes());
        }
    }
    // ELF header: ELFCLASS32, little endian, ET_EXEC, EM_RISCV.
    let mut elf = Vec::new();
    elf.extend_from_slice(b"\x7fELF\x01\x01\x01\0\0\0\0\0\0\0\0\0");
    elf.extend_from_slice(&2_u16.to_le_bytes());
    elf.extend_from_slice(&243_u16.to_le_bytes());
    for word in [1_u32, text_address, 52, sections, 0] {
        elf.extend_from_slice(&word.to_le_bytes());
    }
    for half in [52_u16, 32, 2, 40, 8, 5] {
        elf.extend_from_slice(&half.to_le_bytes());
    }
    for (offset, address, size, flags) in [
        (text_offset, text_address, text.len() as u32, 5_u32),
        (rodata_offset, RODATA, rodata_len, 4),
    ] {
        for word in [1_u32, offset, address, address, size, size, flags, 4] {
            elf.extend_from_slice(&word.to_le_bytes());
        }
    }
    out[..116].copy_from_slice(&elf);
    out
}

/// The set the fixtures declare: the one their code was decoded by before
/// images were read by the set they declare.
pub(crate) const DECLARED: &str = "rv32imafc_zicsr_zifencei_zba_zbb_zbs_zcb_zcmp_zcmt";

/// The bytes of a `.riscv.attributes` section declaring `isa`
/// (`Tag_RISCV_arch`), as LLVM writes it.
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

/// The compiler's facts a fixture stands for: every function of `elf` a
/// member of an erased class, so the census places every address the
/// fixture makes; no function has a body of ours, so no site takes classes.
pub(crate) fn explained(elf: &[u8]) -> oer_build_image_stack::taken::Fact {
    use oer_build_image_stack::taken::{Class, Form, Target};
    let targets = oer_analysis_riscv_program::code::functions(
        &oer_analysis_elf::Executable::read(elf).expect("a fixture is an ELF"),
    )
    .expect("a fixture's functions")
    .into_iter()
    .flat_map(|function| function.names)
    .map(|symbol| Target {
        symbol,
        form: Form::Static,
        class: Class::Erased {
            place: "fixture".into(),
        },
        by: "fixture".into(),
    })
    .collect();
    oer_build_image_stack::taken::Fact {
        targets,
        ..oer_build_image_stack::taken::Fact::default()
    }
}

/// [`Image::new`] of a fixture, with the facts it stands for.
pub(crate) fn fixture(
    elf: Vec<u8>,
    companions: &[&[u8]],
    contract: Option<Contract>,
) -> Result<Image> {
    let taken = explained(&elf);
    Image::new(elf, companions, contract, &taken, &[])
}

/// [`image`] of `code` whose link holds `unit` as well, a unit of the link
/// without its facts.
pub(crate) fn image_without(code: &[Code], unit: oer_build_image_stack::taken::Unit) -> Image {
    let elf = executable(code, &[]);
    let mut taken = explained(&elf);
    taken.units.push(unit);
    Image::new(elf, &[], None, &taken, &[]).unwrap()
}

pub(crate) fn image(code: &[Code], data: &[(&str, u32, u32)]) -> Image {
    fixture(executable(code, data), &[], None).unwrap()
}

/// The symbols a fixture image links for hart `hart`'s task stack of
/// `bytes` bytes from `address`: its bounds by the facts' names.
pub(crate) fn stack(hart: u32, address: u32, bytes: u32) -> [(String, u32, u32); 2] {
    let StackBounds { bottom, top } = StackBounds::runtime(hart, Stack::Main);
    [(bottom, address, 0), (top, address + bytes, 0)]
}

/// `symbols` as the fixture builders take them.
pub(crate) fn named(symbols: &[(String, u32, u32)]) -> Vec<(&str, u32, u32)> {
    symbols
        .iter()
        .map(|(name, address, bytes)| (name.as_str(), *address, *bytes))
        .collect()
}

/// An image of `code` whose hart-0 task stack holds `bytes` bytes from
/// address zero.
fn stack_image(code: &[Code], bytes: u32) -> Image {
    image(code, &named(&stack(0, 0, bytes)))
}

/// An image of `code` whose bootstrap stack holds `bytes` bytes from
/// address zero, its bounds the family's `stack` span.
fn bootstrap_stack_image(code: &[Code], bytes: u32) -> Image {
    let StackBounds { bottom, top } = StackBounds::bootstrap().unwrap();
    image(code, &[(&bottom, 0, 0), (&top, bytes, 0)])
}

pub(crate) fn from_bytes(elf: Vec<u8>) -> Image {
    fixture(elf, &[], None).unwrap()
}

mod frame_limits {
    use super::*;
    use crate::stack::frames::FrameAudit;
    use oer_build_chip_profile::policy::FrameException;
    use oer_build_image_bundle::CheckedElf;

    fn subject(bytes: u32) -> Image {
        let mut image = image(
            &[
                Code {
                    name: "root",
                    words: vec![RET],
                    frame: Some(0),
                },
                // No call reaches this function: the frame report still sees it.
                Code {
                    name: "test::large::<u8>",
                    words: vec![RET],
                    frame: Some(0),
                },
            ],
            &[],
        );
        let address = image.symbol("test::large::<u8>").unwrap();
        image.stack_sizes.insert(
            address,
            oer_portable_values_address_space::Offset::new(bytes),
        );
        image
    }

    fn exception(policy: &mut StackPolicy, bytes: u64) {
        policy.frame_exceptions.runtime.push(FrameException {
            function: "test::large::<u8>".into(),
            reason: "the local packet buffer".into(),
            ceiling_bytes: bytes,
        });
    }

    #[test]
    fn every_record_counts_even_if_unreachable_and_the_limit_is_inclusive() {
        let (_, policy) = policy_with(BASE, "");
        assert!(
            FrameAudit::of(&subject(4096), &policy, CheckedElf::Runtime)
                .check()
                .is_ok()
        );
        let warnings = FrameAudit::of(&subject(4097), &policy, CheckedElf::Runtime)
            .check()
            .unwrap();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("test::large::<u8>") && warnings[0].contains("4097"));
    }

    #[test]
    fn a_frame_of_1024_bytes_within_the_limit_is_listed_without_a_warning() {
        let (_, policy) = policy_with(BASE, "");
        let below = FrameAudit::of(&subject(1023), &policy, CheckedElf::Runtime);
        assert!(below.listed.is_empty());
        let listed = FrameAudit::of(&subject(1024), &policy, CheckedElf::Runtime);
        assert_eq!(listed.listed.len(), 1);
        assert_eq!(listed.listed[0].bytes, 1024);
        assert!(listed.check().unwrap().is_empty());
        let text = listed.render();
        assert!(text.contains("1024\twithin limit\ttest::large::<u8>\n"));
        assert!(text.contains("of at least 1024 1, above limit 0\n"));
    }

    #[test]
    fn the_policy_supplies_the_limit_and_missing_records_belong_to_coverage() {
        let (_fs, mut policy) = policy_with(BASE, "");
        policy.max_move_bytes = 16;
        let mut image = subject(17);
        assert!(
            FrameAudit::of(&image, &policy, CheckedElf::Runtime)
                .check()
                .unwrap()[0]
                .contains("16-byte move limit")
        );
        image.stack_sizes.clear();
        assert!(
            FrameAudit::of(&image, &policy, CheckedElf::Runtime)
                .check()
                .is_ok()
        );
    }

    #[test]
    fn an_exception_reports_growth_above_its_ceiling() {
        let (_fs, mut policy) = policy_with(BASE, "");
        exception(&mut policy, 8192);
        for bytes in [8191, 8192] {
            let audit = FrameAudit::of(&subject(bytes), &policy, CheckedElf::Runtime);
            assert!(audit.check().unwrap().is_empty());
            assert!(
                audit
                    .render()
                    .contains(&format!("{bytes}\t8192\t{}", 8192 - bytes))
            );
        }
        let warnings = FrameAudit::of(&subject(8193), &policy, CheckedElf::Runtime)
            .check()
            .unwrap();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("8193") && warnings[0].contains("ceiling of 8192"));
    }

    #[test]
    fn missing_and_fixed_functions_make_exception_declarations_invalid() {
        let (_fs, mut policy) = policy_with(BASE, "");
        exception(&mut policy, 8192);
        for bytes in [0, 4096] {
            let error = FrameAudit::of(&subject(bytes), &policy, CheckedElf::Runtime)
                .check()
                .unwrap_err()
                .to_string();
            assert!(error.contains("stale frame exception"), "{error}");
        }
        // A different generic instantiation cannot keep the exception alive.
        let mut image = subject(8192);
        image.functions[1].names = vec!["test::large::<u16>".into()];
        let error = FrameAudit::of(&image, &policy, CheckedElf::Runtime)
            .check()
            .unwrap_err()
            .to_string();
        assert!(error.contains("matches 0 functions"), "{error}");
    }
    #[test]
    fn matching_two_implementations_fails_but_aliases_count_once() {
        let (_fs, mut policy) = policy_with(BASE, "");
        exception(&mut policy, 8192);
        let mut image = subject(8192);
        image.functions[1].names.push("test::large::<u8>".into());
        assert!(
            FrameAudit::of(&image, &policy, CheckedElf::Runtime)
                .check()
                .is_ok()
        );
        image.functions[0].names.push("test::large::<u8>".into());
        let error = FrameAudit::of(&image, &policy, CheckedElf::Runtime)
            .check()
            .unwrap_err()
            .to_string();
        assert!(error.contains("matches 2 functions"), "{error}");
    }

    #[test]
    fn rust_hashes_do_not_distinguish_implementations_in_exception_keys() {
        let (_fs, mut policy) = policy_with(BASE, "");
        exception(&mut policy, 8192);
        policy.frame_exceptions.runtime[0].function = "test::example".into();
        let mut image = subject(8192);
        image.functions[1].names = vec!["_ZN4test7example17h0123456789abcdefE".into()];
        assert!(
            FrameAudit::of(&image, &policy, CheckedElf::Runtime)
                .check()
                .is_ok()
        );
        image.functions[0].names = vec!["_ZN4test7example17hfedcba9876543210E".into()];
        let error = FrameAudit::of(&image, &policy, CheckedElf::Runtime)
            .check()
            .unwrap_err()
            .to_string();
        assert!(error.contains("matches 2 functions"), "{error}");
    }

    #[test]
    fn oversized_frames_are_reported_and_bootstrap_uses_its_own_exceptions() {
        let (_fs, mut policy) = policy_with(BASE, "");
        let image = subject(8192);
        for elf in [CheckedElf::Runtime, CheckedElf::Bootstrap] {
            let audit = FrameAudit::of(&image, &policy, elf);
            let warnings = audit.check().unwrap();
            assert_eq!(warnings.len(), 1);
            assert!(warnings[0].contains("test::large::<u8>"));
            let (part, result) = crate::stack::frames::audit(&image, &policy, elf);
            assert_eq!(result.unwrap(), warnings);
            assert_eq!(part.file(), oer_build_image_report::frames_file(elf));
            let text = part.render();
            assert!(
                text.contains("warning: frame `test::large::<u8>`"),
                "{text}"
            );
        }
        exception(&mut policy, 8192);
        assert_eq!(
            FrameAudit::of(&image, &policy, CheckedElf::Bootstrap)
                .check()
                .unwrap()
                .len(),
            1
        );
        policy.frame_exceptions.bootstrap = std::mem::take(&mut policy.frame_exceptions.runtime);
        assert!(
            FrameAudit::of(&image, &policy, CheckedElf::Bootstrap)
                .check()
                .unwrap()
                .is_empty()
        );
    }
}

/// The hart-0 task stack's root as [`BASE`] writes it.
const TASK_ROOT: &str = "root = \"runtime_main\"\n\n[core.0.interrupt_stack]";

const BASE: &str = r#"
schema = 8
max_move_bytes = 4096
max_copy_bytes = 2048
max_interrupt_copy_bytes = 512
max_future_own_bytes = 512
analysis_stack_bytes = 1024

[core.0.stack]
root = "runtime_main"

[core.0.interrupt_stack]

[bootstrap_stack]
root = "runtime_main"
minimum_free_bytes = 64
"#;

const ASM_REVIEW: &str = r#"
[[reviewed]]
symbols = ["asm_entry"]
category = "assembly"
source = "entry.rs"
reason = "naked entry"
"#;

/// The directory [`policy_with`] puts its policy in.
pub(crate) const POLICY_DIRECTORY: &str = "/policy";

/// The stack policy `policy`, loaded from a file system of its own at
/// [`POLICY_DIRECTORY`], with the coverage `reviews`.
pub(crate) fn policy_with(policy: &str, reviews: &str) -> (CoveragePolicy, StackPolicy) {
    let fs = Memory::new();
    let directory = Path::new(POLICY_DIRECTORY);
    fs.put(&directory.join("stack.toml"), policy.as_bytes())
        .unwrap();
    let reviews = if reviews.is_empty() {
        "reviewed = []\n"
    } else {
        reviews
    };
    let reviews =
        CoveragePolicy::parse("the test's reviews", &format!("schema = 1\n{reviews}")).unwrap();
    let loaded = StackPolicy::load(&fs, &directory.join("stack.toml")).unwrap();
    (reviews, loaded)
}

#[test]
fn bootstrap_exports_the_coverage_reviews_its_stack_check_applies() {
    use crate::{Check, CheckInput, Gates};

    let StackBounds { bottom, top } = StackBounds::bootstrap().unwrap();
    let bootstrap = executable(
        &[
            Code {
                name: "runtime_main",
                words: vec![SP_DOWN_16, SAVE_RA, LOAD_RA, SP_UP_16, RET],
                frame: Some(16),
            },
            Code {
                name: "asm_entry",
                words: vec![RET],
                frame: None,
            },
        ],
        &[(&bottom, 0, 0), (&top, 0x100, 0)],
    );
    let (reviews, policy) = policy_with(BASE, ASM_REVIEW);
    let fs = Memory::new();
    let chip = Path::new("/chip");
    fs.put(
        &chip.join("soc/espressif/esp32s31/facts/chip.toml"),
        br#"
schema = 2
id = "esp32s31"
family = "espressif"
isa = "rv32imac"
vendor-extensions = []
rust-target = "riscv32imac-unknown-none-elf"
boot = "staged"
espflash-chip = "esp32s31"
revisions = ["test"]
observed-functions = []
[properties]
wifi-bands = []
bluetooth = []
ieee802154 = false
cores = 1
[memory]
internal-sram = { origin = 0x1000, length = 0x2000 }
flash-xip = { origin = 0x10000, length = 0x1000 }
retained = { origin = 0x20000, length = 0x100 }
stacks = "sram"
sections = { text = "sram", rodata = "sram", data = "sram", bss = "sram" }
[memory.attributes]
sram = { access = "rwx", kind = "dma", cached = false }
retained = { access = "rwx", kind = "retained", cached = false }
flash-xip = { access = "rx", kind = "mapped", cached = true }
"#,
    )
    .unwrap();
    let profile = oer_build_chip_profile::Profile::load(&fs, chip, "esp32s31")
        .expect("the synthetic chip profile is valid");
    let directory = Path::new(POLICY_DIRECTORY);
    // A clock that moves one millisecond each time it is read.
    let ticks = std::sync::atomic::AtomicU64::new(0);
    let clock = || {
        // ORDERING: one thread reads the test's clock.
        std::time::Duration::from_millis(
            ticks.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1,
        )
    };
    let input = CheckInput {
        clock: &clock,
        fs: &fs,
        root: directory,
        profile: &profile,
        policy: &policy,
        reviews: &reviews,
        elf: &directory.join("bootstrap.elf"),
        flat: None,
        output: directory,
        stage_two_elf: None,
        panics: None,
        taken: &oer_build_image_stack::taken::Fact::default(),
        installed: &[],
        cached_polls: &[],
    };
    for checks in [&[Check::Stack][..], &[Check::Frames][..]] {
        let image =
            fixture(bootstrap.clone(), &[], None).expect("the synthetic bootstrap is valid");
        let mut laps = oer_build_image_report::steps::Laps::start(input.clock);
        let outcome = Gates::of(checks)
            .bootstrap_image(&input, image, &mut laps)
            .expect("the bootstrap checks run");
        // Each check the gates ran is one step, by its name, in the
        // order they ran; each took the one read of the clock it ended at.
        let steps = laps.steps();
        let names: Vec<&str> = steps.iter().map(|step| step.name.as_str()).collect();
        if checks.contains(&Check::Stack) {
            assert_eq!(names, ["bootstrap: sizes", "bootstrap: stack"]);
        } else {
            assert_eq!(names, ["bootstrap: sizes", "bootstrap: frames"]);
        }
        assert!(
            steps
                .iter()
                .all(|step| step.took == std::time::Duration::from_millis(1))
        );
        assert!(outcome.results.iter().all(|(_, result)| result.passes()));
        // Only the stack check applies the coverage review.
        assert_eq!(
            outcome.coverage_reviews.is_empty(),
            !checks.contains(&Check::Stack)
        );
    }
}

fn audit(
    reviews: &CoveragePolicy,
    policy: &StackPolicy,
    image: &Image,
    stack: impl Fn(&StackPolicy) -> Root<'_>,
) -> Result<StackAudit> {
    let (root, bounds, minimum_free_bytes) = stack(policy);
    let mut audit = StackAudit::of(
        reviews,
        image,
        policy,
        &[oer_build_chip_profile::policy::StackRoot {
            hart: Some(0),
            name: "test stack".into(),
            root,
            bounds,
            minimum_free_bytes,
        }],
    )?;
    // This fixture declares hart zero as its boot hart without a chip contract.
    audit.boot_hart = Some(0);
    Ok(audit)
}

/// A stack's root, bounds and reserve, as a [`StackRoot`] holds them.
type Root<'a> = (&'a str, StackBounds, u32);

/// Hart 0's task stack held to a reserve of 512 bytes: the gate's budget
/// with a reserve, the bootstrap stack's rule, on the task stack's fixture.
fn reserved_task(policy: &StackPolicy) -> Root<'_> {
    let stack = policy.stack(0).unwrap();
    (&stack.root, StackBounds::runtime(0, Stack::Main), 512)
}

/// Hart 0's task stack as an image has it: no reserve.
fn task(policy: &StackPolicy) -> Root<'_> {
    let (root, bounds, _) = reserved_task(policy);
    (root, bounds, 0)
}

/// The bootstrap stack with its own reserve.
fn bootstrap(policy: &StackPolicy) -> Root<'_> {
    let stack = policy.bootstrap_stack.as_ref().unwrap();
    (
        &stack.root,
        StackBounds::bootstrap().unwrap(),
        stack.minimum_free_bytes,
    )
}

#[test]
fn the_policy_names_each_stack_root_and_its_reserve() {
    let (_, base) = policy_with(BASE, ASM_REVIEW);
    let directory = Path::new(POLICY_DIRECTORY);
    assert_eq!(base.stack(0).unwrap().root, "runtime_main");
    assert_eq!(
        base.bootstrap_stack.as_ref().unwrap().minimum_free_bytes,
        64
    );
    assert_eq!(
        base.runtime_environment(),
        [
            (
                oer_build_chip_profile::policy::ISR_STACK_GUARD_ENV.to_owned(),
                "placed".to_owned()
            ),
            (
                oer_build_chip_profile::policy::STACK_GUARD_ENV.to_owned(),
                "placed".to_owned()
            ),
            (
                oer_build_chip_profile::policy::USED_HARTS_ENV.to_owned(),
                "1".to_owned()
            ),
            (
                oer_build_chip_facts::stacks::size_environment(0, Stack::Main),
                "1024".to_owned()
            ),
        ]
    );
    // An extension reuses its base unchanged.
    let fs = Memory::new();
    fs.put(&directory.join("stack.toml"), BASE.as_bytes())
        .unwrap();
    let nested = directory.join("hil");
    fs.put(
        &nested.join("stack.toml"),
        b"schema = 8\nextends = \"../stack.toml\"\n",
    )
    .unwrap();
    let extended = StackPolicy::load(&fs, &nested.join("stack.toml")).unwrap();
    assert_eq!(extended.runtime_stacks().len(), 1);
    assert_eq!(extended.runtime_environment(), base.runtime_environment());
    // An extension adds nothing of its own.
    fs.put(
        &nested.join("stack.toml"),
        b"schema = 8\nextends = \"../stack.toml\"\nmax_move_bytes = 1\nmax_copy_bytes=2048\nmax_interrupt_copy_bytes=512\nmax_future_own_bytes=512\n",
    )
    .unwrap();
    assert!(StackPolicy::load(&fs, &nested.join("stack.toml")).is_err());
}

#[test]
fn a_policy_out_of_its_schema_fails() {
    let fs = Memory::new();
    let directory = Path::new(POLICY_DIRECTORY);
    let path = directory.join("stack.toml");
    let load = |source: String| {
        fs.put(&path, source.as_bytes()).unwrap();
        StackPolicy::load(&fs, &path).map(|_| ())
    };
    // The per-frame rules are gone: their fields are unknown.
    assert!(load(format!("{BASE}warn_frame_bytes = 8192\n")).is_err());
    assert!(
        load(format!(
            "{BASE}\n[[reviewed_frames]]\nfunction_contains = \"x\"\n"
        ))
        .is_err()
    );
    assert!(load(BASE.replace("schema = 8", "schema = 4")).is_err());
    // A stack's bounds are the facts' names: the policy writes none.
    assert!(
        load(BASE.replace(
            "minimum_free_bytes = 64",
            "minimum_free_bytes = 64\nbottom_symbol = \"b\"\ntop_symbol = \"t\""
        ))
        .is_err()
    );
    assert!(
        load(BASE.replace(
            "root = \"runtime_main\"\n\n[core.0.interrupt_stack]",
            "root = \"\"\n\n[core.0.interrupt_stack]"
        ))
        .is_err()
    );
    assert!(load(BASE.replace("minimum_free_bytes = 64", "minimum_free_bytes = 0")).is_err());
    assert!(
        load(BASE.replace(
            "root = \"runtime_main\"\n\n[core.0.interrupt_stack]",
            "root = \"runtime_main\"\nminimum_free_bytes = 512\n\n[core.0.interrupt_stack]"
        ))
        .is_err()
    );
    assert!(load(BASE.to_owned()).is_ok());
    // A policy of the move limit alone names no stacks; one that names
    // some names all of them.
    let compiler = StackPolicy::load(&fs, {
        fs.put(
            &path,
            b"schema = 8\nmax_move_bytes = 4096\nmax_copy_bytes=2048\nmax_interrupt_copy_bytes=512\nmax_future_own_bytes=512\nanalysis_stack_bytes = 1024\n",
        )
        .unwrap();
        &path
    })
    .unwrap();
    assert!(compiler.stacks().is_err());
    assert!(compiler.runtime_environment().is_empty());
    // The coverage reviews are rendered from the chip's facts: a policy
    // names none.
    assert!(load(format!("{BASE}coverage_policy = \"c.toml\"\n")).is_err());
    // An extension may not extend an extension.
    fs.put(
        &directory.join("base.toml"),
        b"schema = 8\nextends = \"stack.toml\"\n",
    )
    .unwrap();
    assert!(load("schema = 8\nextends = \"base.toml\"\n".to_owned()).is_err());
}

#[test]
fn a_bound_within_its_budget_passes_with_its_headroom_reported() {
    let (reviews, policy) = policy_with(BASE, ASM_REVIEW);
    // 1024 bytes less 512 free: a 512-byte budget for a 48-byte bound.
    let image = stack_image(&program(false), 1024);
    let audit = audit(&reviews, &policy, &image, reserved_task).unwrap();
    assert_eq!(audit.check().unwrap(), Vec::<String>::new());
    let report = audit.render();
    let usage = budget::header(&image.resources);
    assert!(image.resources.usage.work_units > 0);
    assert!(report.starts_with(&usage), "{report}");
    assert!(
        report.contains("`runtime_main` needs 48 bytes, proven"),
        "{report}"
    );
    assert!(report.contains("budget 512 bytes"), "{report}");
    assert!(report.contains("464 bytes of headroom"), "{report}");
    assert!(
        report.contains("    16 runtime_main\n        32 leaf"),
        "{report}"
    );
}

#[test]
fn a_bound_over_its_budget_fails() {
    let (reviews, policy) = policy_with(BASE, ASM_REVIEW);
    let fits = stack_image(&program(false), 512 + 48);
    audit(&reviews, &policy, &fits, reserved_task)
        .unwrap()
        .check()
        .unwrap();
    let over = stack_image(&program(false), 512 + 47);
    let error = audit(&reviews, &policy, &over, reserved_task)
        .unwrap()
        .check()
        .unwrap_err()
        .to_string();
    assert!(error.contains("needs 48 bytes"), "{error}");
    assert!(error.contains("47-byte budget"), "{error}");
    // Storage that cannot keep its reserve fails whatever the bound.
    let small = stack_image(&program(false), 512);
    assert!(
        audit(&reviews, &policy, &small, reserved_task)
            .unwrap()
            .check()
            .is_err()
    );
}

#[test]
fn a_declared_stack_holds_the_known_part_of_its_need_and_reports_the_rest() {
    use crate::linker::stack::SizeSource;

    let (reviews, policy) = policy_with(BASE, ASM_REVIEW);
    let declared = |reviews: &CoveragePolicy, code: &[Code], bytes: u32| {
        let mut audit = audit(reviews, &policy, &stack_image(code, bytes), task).unwrap();
        audit.size_sources.insert(0, SizeSource::Declared);
        audit
    };
    // `runtime_main` calls `indirect`, whose call is not resolved: 32 + ?.
    let mut code = program(false);
    code[0].words[2] = call(TEXT + 8, TEXT + 4 * (6 + 3));
    let error = declared(&reviews, &code, 16)
        .check()
        .unwrap_err()
        .to_string();
    assert!(error.contains("needs 32 + ? bytes"), "{error}");
    assert!(error.contains("16-byte budget"), "{error}");
    let warnings = declared(&reviews, &code, 32).check().unwrap();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("32 + ? bytes"), "{warnings:?}");
    // `runtime_main` calls `asm_entry`, whose frame nothing says: the known
    // part is the caller's 16 bytes, and the function is named.
    let (unreviewed, _) = policy_with(BASE, "");
    code[0].words[2] = call(TEXT + 8, TEXT + 4 * (6 + 3 + 7));
    let warnings = declared(&unreviewed, &code, 16).check().unwrap();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("asm_entry at"), "{warnings:?}");
    // No stack declared: the same function refuses the image.
    let mut proven = declared(&unreviewed, &code, 16);
    proven.size_sources.insert(0, SizeSource::Bound);
    assert!(proven.check().is_err());
}

#[test]
fn a_frameless_root_fits_storage_that_is_exactly_its_reserve() {
    let (reviews, policy) = policy_with(BASE, ASM_REVIEW);
    let frameless = [Code {
        name: "runtime_main",
        words: vec![RET],
        frame: Some(0),
    }];
    let exact = stack_image(&frameless, 512);
    audit(&reviews, &policy, &exact, reserved_task)
        .unwrap()
        .check()
        .unwrap();
    // Less than the reserve still fails, even for a frameless root.
    let short = stack_image(&frameless, 496);
    assert!(
        audit(&reviews, &policy, &short, reserved_task)
            .unwrap()
            .check()
            .is_err()
    );
}

#[test]
fn a_root_the_image_lacks_fails() {
    let (reviews, policy) = policy_with(
        &BASE.replace(TASK_ROOT, &TASK_ROOT.replace("runtime_main", "absent")),
        ASM_REVIEW,
    );
    let image = stack_image(&program(false), 1024);
    let error = audit(&reviews, &policy, &image, reserved_task)
        .unwrap_err()
        .to_string();
    assert!(error.contains("has no `absent`"), "{error}");
}

#[test]
fn a_stack_the_image_does_not_link_fails() {
    let (reviews, policy) = policy_with(BASE, ASM_REVIEW);
    let unlinked = image_without_storage();
    let error = audit(&reviews, &policy, &unlinked, reserved_task)
        .unwrap_err()
        .to_string();
    assert!(error.contains("links no test stack"), "{error}");
}

fn image_without_storage() -> Image {
    image(&program(false), &[])
}

#[test]
fn a_partial_boot_hart_bound_warns_with_its_unresolved_sites_reported() {
    let policy_source = BASE.replace(TASK_ROOT, &TASK_ROOT.replace("runtime_main", "indirect"));
    let (reviews, policy) = policy_with(&policy_source, ASM_REVIEW);
    let image = stack_image(&program(false), 1024);
    let audit = audit(&reviews, &policy, &image, reserved_task).unwrap();
    let warnings = audit.check().unwrap();
    assert!(warnings.iter().any(|warning| warning.contains("16 + ?")));
    let report = audit.render();
    assert!(report.contains("needs 16 + ? bytes, partial"), "{report}");
    let site = TEXT + 4 * (6 + 3 + 3);
    assert!(
        report.contains(&format!(
            "indirect call through a stack slot at {site:#010x} in indirect+0xc (needs: {})",
            Reason::StackSlotCall.needs()
        )),
        "{report}"
    );
    // The hint names the missing proof, never a stage that closes the site.
    assert!(!report.contains("closed by"), "{report}");
    // The part a partial bound proves must still fit.
    let over = image_with_stack(512 + 15);
    let error = audit_of(&reviews, &policy, &over)
        .check()
        .unwrap_err()
        .to_string();
    assert!(error.contains("16 + ? bytes"), "{error}");
}

#[test]
fn a_partial_task_bound_passes_the_gate_on_every_hart_with_its_warning() {
    // Which harts may run on a partial bound is the link's question: it
    // sizes such a stack only from the image's declaration.
    let partial = BASE.replace(TASK_ROOT, &TASK_ROOT.replace("runtime_main", "indirect"));
    let (reviews, policy) = policy_with(&partial, ASM_REVIEW);
    for harts in [3, 7] {
        let boot = harts - 1;
        let mut contract = Contract::of(
            &crate::stack::contract::tracked_profile("esp32s31"),
            crate::stack::contract::tracked_margin("esp32s31"),
            oer_build_chip_facts::roots::Stage::Runtime,
        )
        .unwrap()
        .unwrap();
        contract.interrupts.harts = (0..harts).collect();
        contract.interrupts.boot_hart = boot;
        let mut image = image_with_stack(1024);
        image.contract = Some(contract);
        for hart in 0..harts {
            let stack = policy.stack(0).unwrap();
            let root = oer_build_chip_profile::policy::StackRoot {
                hart: Some(hart),
                name: format!("hart {hart} task stack"),
                root: &stack.root,
                bounds: StackBounds::runtime(0, Stack::Main),
                minimum_free_bytes: 0,
            };
            let audit = StackAudit::of(&reviews, &image, &policy, &[root]).unwrap();
            let warnings = audit.check().unwrap();
            assert!(
                warnings
                    .iter()
                    .any(|warning| warning.contains("unresolved sites are in the report")),
                "{warnings:?}"
            );
        }
    }
}

#[test]
fn a_partial_task_bound_is_reported_and_a_full_one_passes_silently() {
    let partial = BASE.replace(TASK_ROOT, &TASK_ROOT.replace("runtime_main", "indirect"));
    let (reviews, partial_policy) = policy_with(&partial, ASM_REVIEW);
    let image = image_with_stack(1024);
    let audit = audit_of(&reviews, &partial_policy, &image);
    assert!(!audit.check().unwrap().is_empty());
    let site = TEXT + 4 * (6 + 3 + 3);
    assert!(
        audit
            .render()
            .contains(&format!("{site:#010x} in indirect+0xc")),
        "{}",
        audit.render()
    );
    let (reviews, policy) = policy_with(BASE, ASM_REVIEW);
    let full = audit_of(&reviews, &policy, &image);
    assert_eq!(full.check().unwrap(), Vec::<String>::new());
}

/// The `indirect` root of [`program`] with its stack-slot call resolved to
/// `leaf` by `fact`.
fn resolved_through(fact: Fact) -> (CoveragePolicy, StackPolicy, Image) {
    let source = BASE.replace(TASK_ROOT, &TASK_ROOT.replace("runtime_main", "indirect"));
    let (reviews, policy) = policy_with(&source, ASM_REVIEW);
    let mut image = image_with_stack(1024);
    let site = TEXT + 4 * (6 + 3 + 3);
    image
        .resolutions
        .add(Address::new(site), fact, [TEXT + 4 * 6].map(Address::new));
    (reviews, policy, image)
}

#[test]
fn a_complete_bound_is_proven() {
    let (reviews, policy, image) = resolved_through(Fact::Classes);
    let mut audit = audit_of(&reviews, &policy, &image);
    audit
        .size_sources
        .insert(0, crate::linker::stack::SizeSource::Bound);
    let report = audit.render();
    assert!(
        report.contains("`indirect` needs 48 bytes, proven;"),
        "{report}"
    );
    assert!(
        report.contains("allocated from its proven bound with the margin"),
        "{report}"
    );
}

#[test]
fn the_site_report_lists_each_taken_site_with_its_fact() {
    let site = TEXT + 4 * (6 + 3 + 3);
    let kind = oer_build_image_report::sites::Kind::Classes;
    let (reviews, policy, image) = resolved_through(Fact::Classes);
    let audit = audit_of(&reviews, &policy, &image);
    let mut gathered = sites::Report::default();
    for (label, bound) in audit.roots(&policy) {
        gathered.add(&image, &label, bound);
    }
    let report = gathered.part();
    let [root] = &report.roots[..] else {
        panic!("one root: {report:?}");
    };
    assert_eq!(root.label, format!("CPU{}", 0));
    assert_eq!(root.root, "indirect");
    assert_eq!(
        root.sites,
        [oer_build_image_report::sites::Site {
            site,
            function: "indirect".to_owned(),
            offset: 0xc,
            targets: 1,
            facts: vec![kind],
        }]
    );
    assert_eq!(report.totals.sites, 1);
    assert_eq!(report.totals.by_fact, [(kind, 1)]);
    let text = report.render();
    assert!(
        text.contains(&format!(
            "  {site:#010x}\t1\t{}\tindirect+0xc\n",
            kind.name()
        )),
        "{text}"
    );
    assert!(
        text.contains(&format!("totals: 1 distinct sites: {} 1\n", kind.name())),
        "{text}"
    );
    let json: serde_json::Value = serde_json::to_value(&report).unwrap();
    assert_eq!(json["roots"][0]["sites"][0]["facts"][0], kind.name());
    // A site the machine code resolves by itself is not a fact's site.
    let (reviews, policy) = policy_with(BASE, ASM_REVIEW);
    let image = image_with_stack(1024);
    let audit = audit_of(&reviews, &policy, &image);
    let mut gathered = sites::Report::default();
    for (label, bound) in audit.roots(&policy) {
        gathered.add(&image, &label, bound);
    }
    let report = gathered.part();
    assert!(report.roots[0].sites.is_empty(), "{report:?}");
}

fn image_with_stack(bytes: u32) -> Image {
    stack_image(&program(false), bytes)
}

fn audit_of(reviews: &CoveragePolicy, policy: &StackPolicy, image: &Image) -> StackAudit {
    audit(reviews, policy, image, reserved_task).unwrap()
}

#[test]
fn stack_report_counts_functions_with_expression_limits() {
    let (reviews, policy) = policy_with(BASE, ASM_REVIEW);
    let mut image = image_with_stack(256);
    assert_eq!(image.analysis.expression_limited_functions(), 0);
    assert!(
        !audit_of(&reviews, &policy, &image)
            .render()
            .contains("expression limits:")
    );
    image
        .analysis
        .functions
        .values_mut()
        .next()
        .unwrap()
        .expression_limited = true;
    assert_eq!(image.analysis.expression_limited_functions(), 1);
    assert!(
        audit_of(&reviews, &policy, &image)
            .render()
            .contains("expression limits: 1 functions")
    );
}

#[test]
fn a_range_stack_takes_its_capacity_from_its_bounds() {
    let (reviews, policy) = policy_with(BASE, ASM_REVIEW);
    let image = bootstrap_stack_image(&program(false), 0x100);
    let audit = audit(&reviews, &policy, &image, bootstrap).unwrap();
    audit.check().unwrap();
    let bounds = StackBounds::bootstrap().unwrap();
    assert!(
        audit
            .render()
            .contains(&format!("budget 192 bytes (256 bytes of {bounds} less 64"))
    );
    // One bound without the other is a broken layout.
    let broken = image_one_bound();
    assert!(audit_bootstrap(&reviews, &policy, &broken).is_err());
}

fn image_one_bound() -> Image {
    let StackBounds { bottom, .. } = StackBounds::bootstrap().unwrap();
    image(&program(false), &[(&bottom, 0, 0)])
}

fn audit_bootstrap(
    reviews: &CoveragePolicy,
    policy: &StackPolicy,
    image: &Image,
) -> Result<StackAudit> {
    audit(reviews, policy, image, bootstrap)
}

#[test]
fn an_image_without_frame_records_fails() {
    let (reviews, policy) = policy_with(BASE, ASM_REVIEW);
    let mut code = program(true);
    for symbol in &mut code {
        symbol.frame = None;
    }
    let image = stack_image(&code, 1024);
    let error = audit(&reviews, &policy, &image, reserved_task)
        .unwrap_err()
        .to_string();
    assert!(error.contains("-Z emit-stack-sizes"), "{error}");
}

#[test]
fn every_function_without_a_frame_record_needs_one_review() {
    let image = stack_image(&program(false), 1024);
    let (reviewed_reviews, reviewed) = policy_with(BASE, ASM_REVIEW);
    let audit_reviewed = audit_of(&reviewed_reviews, &reviewed, &image);
    audit_reviewed.check().unwrap();
    assert_eq!(audit_reviewed.coverage.functions, 4);
    assert_eq!(audit_reviewed.coverage.measured, 3);
    assert!(audit_reviewed.render().contains(&format!(
        "reviewed Assembly {:#010x} asm_entry",
        TEXT + 4 * 16
    )));
    let (reviews, unreviewed) = policy_with(BASE, "");
    let error = audit_of(&reviews, &unreviewed, &image)
        .check()
        .unwrap_err()
        .to_string();
    assert!(error.contains("asm_entry at"), "{error}");
    // A recorded function needs no review, and its review applies to nothing.
    assert_eq!(
        audit_reviewed.coverage.applied,
        ["asm_entry".to_owned()].into()
    );
    let (reviews, unreviewed) = policy_with(BASE, "");
    audit_of(&reviews, &unreviewed, &image_with_records())
        .check()
        .unwrap();
    assert!(
        audit_of(&reviewed_reviews, &reviewed, &image_with_records())
            .coverage
            .applied
            .is_empty()
    );
    // Two reviews of one symbol are refused.
    let parse = |source: String| CoveragePolicy::parse("reviews", &source);
    assert!(parse(format!("schema = 1\n{ASM_REVIEW}{ASM_REVIEW}")).is_err());
    assert!(
        parse(format!("schema = 1\n{ASM_REVIEW}").replace("\"assembly\"", "\"any-rust\"")).is_err()
    );
    // One review is read.
    assert!(parse(format!("schema = 1\n{ASM_REVIEW}")).is_ok());
}

fn image_with_records() -> Image {
    stack_image(&program(true), 1024)
}

#[test]
fn reviews_match_without_crate_disambiguators_only() {
    use coverage::without_crate_disambiguators as stable;
    assert_eq!(
        stable("hal[1234567890abcdef]::entry::<app[abcdef1234567890]::main::{closure#0}>"),
        "hal::entry::<app::main::{closure#0}>"
    );
    assert_eq!(
        stable(
            "esp_hal[c21304bb353fc7d6]::soc::start_core1_init::<oer_chip_a_hil_agent[bd01774463a7ff5]::runtime_main::{closure#0}>"
        ),
        "esp_hal::soc::start_core1_init::<oer_chip_a_hil_agent::runtime_main::{closure#0}>"
    );
    assert_eq!(stable("crate[0]::entry"), "crate::entry");
    for name in [
        "hal::entry_impl::<A>",
        "hal::entry::<[u8; 16]>",
        "hal[not-a-crate-hash]::entry::<B>",
        "hal[]::entry",
        "hal[1234567890abcdef0]::entry",
        "hal::entry::<[1234]>",
    ] {
        assert_eq!(stable(name), name);
    }
}

#[test]
fn the_repository_policies_load_with_their_chips_reviews() {
    let fs = Memory::new();
    let root = Path::new("/repository");
    for (path, text) in oer_build_chip_facts::tracked::FILES
        .iter()
        .copied()
        .chain([(
            "soc/espressif/esp32s31/facts/stack.toml",
            include_str!("../../../../../soc/espressif/esp32s31/facts/stack.toml"),
        )])
    {
        fs.put(&root.join(path), text.as_bytes()).unwrap();
    }
    let chips = oer_build_chip_profile::Profile::all(&fs, root).unwrap();
    assert!(!chips.is_empty());
    for chip in chips {
        let policy = StackPolicy::load(&fs, &root.join(chip.stack_policy())).unwrap();
        if policy.stacks().is_ok() {
            // The chip's reviews explain every vector entry of its facts,
            // which no compiler frame record covers.
            let reviews = CoveragePolicy::of(&chip.facts.id).unwrap();
            let vectors = oer_build_chip_facts::Vectors::of(&chip.facts).unwrap();
            for entry in oer_build_chip_facts::roots::entry_symbols(&vectors) {
                assert!(
                    reviews
                        .reviewed
                        .iter()
                        .any(|review| review.symbols.contains(&entry)),
                    "{entry}"
                );
            }
        }
    }
}

#[test]
fn the_reviews_are_the_chips_whatever_harts_an_image_runs() {
    // The chip's reviews cover its secondary entries.
    let reviews = CoveragePolicy::of("esp32s31").unwrap();
    let secondary = oer_build_chip_facts::Vectors::secondary_entry(1);
    assert!(
        reviews
            .reviewed
            .iter()
            .any(|review| review.symbols.contains(&secondary))
    );
    // Facts with one hart render reviews that parse, without the
    // secondary entries' review.
    let (facts, _) = oer_build_chip_facts::tracked::facts("esp32s31").unwrap();
    let vectors = oer_build_chip_facts::Vectors::of(&facts).unwrap();
    let one = vectors.clone().used_by(1 << vectors.boot_hart).unwrap();
    let narrowed = CoveragePolicy::rendered("esp32s31", &one).unwrap();
    assert!(
        narrowed
            .reviewed
            .iter()
            .all(|review| { !review.symbols.is_empty() && !review.symbols.contains(&secondary) })
    );
    assert_eq!(
        narrowed.reviewed.len().checked_add(1),
        Some(reviews.reviewed.len())
    );
}

#[test]
fn an_audit_refuses_a_policy_without_every_harts_stacks() {
    let (reviews, policy) = policy_with(
        "schema = 8\nmax_move_bytes = 4096\nmax_copy_bytes=2048\nmax_interrupt_copy_bytes=512\nmax_future_own_bytes=512\nanalysis_stack_bytes = 1024\n",
        "",
    );
    let error = StackAudit::of(&reviews, &image_with_stack(1024), &policy, &[])
        .err()
        .unwrap();
    assert!(
        error.to_string().contains("needs every hart's stacks"),
        "{error}"
    );
}

mod cores {
    use super::*;
    use crate::stack::cores;

    const POLICY: &str = r#"
schema = 8
max_move_bytes = 4096
max_copy_bytes = 2048
max_interrupt_copy_bytes = 512
max_future_own_bytes = 512
analysis_stack_bytes = 1024

[core.0.stack]
root = "runtime_main"

[core.0.interrupt_stack]

[core.1.stack]
unused = true

[core.1.interrupt_stack]
unused = true
"#;

    const USED: &str = r#"
schema = 8
max_move_bytes = 4096
max_copy_bytes = 2048
max_interrupt_copy_bytes = 512
max_future_own_bytes = 512
analysis_stack_bytes = 1024

[core.0.stack]
root = "runtime_main"

[core.0.interrupt_stack]

[core.1.stack]
root = "ROOT"

[core.1.interrupt_stack]
"#;

    /// The stage-two header's used-hart word of a boot-only image.
    const BOOT_ONLY: (&str, u32, u32) = ("__runtime_used_harts", 0b01, 0);
    /// The same word of an image that also runs core 1.
    const BOTH: (&str, u32, u32) = ("__runtime_used_harts", 0b11, 0);

    /// The tracked chip's profile, from its files held in memory.
    fn chip() -> oer_build_chip_profile::Profile {
        let fs = Memory::new();
        let root = Path::new("/repository");
        for (path, text) in oer_build_chip_facts::tracked::FILES {
            fs.put(&root.join(path), text.as_bytes()).unwrap();
        }
        oer_build_chip_profile::Profile::load(&fs, root, "esp32s31").unwrap()
    }

    fn starter(name: &'static str) -> Code {
        Code {
            name,
            words: vec![RET],
            frame: Some(0),
        }
    }

    fn with(extra: Option<Code>) -> Vec<Code> {
        let mut code = program(true);
        code.extend(extra);
        code
    }

    #[test]
    fn an_image_that_links_no_starter_proves_core_one_unused() {
        let (_, policy) = policy_with(POLICY, "");
        let image = image(&with(None), &[("boot_stack", 0, 1024), BOOT_ONLY]);
        let report = cores::audit_runtime(&image, &policy, &chip())
            .unwrap()
            .render();
        assert!(report.contains("1\tunused"), "{report}");
        // An empty linked range is an explicit 0.
        let hart = 1;
        let StackBounds { bottom, top } = StackBounds::runtime(hart, Stack::Isr);
        let empty = self::image(
            &with(None),
            &[
                ("boot_stack", 0, 1024),
                (&bottom, 0x800, 0),
                (&top, 0x800, 0),
                BOOT_ONLY,
            ],
        );
        cores::audit_runtime(&empty, &policy, &chip()).unwrap();
        cores::audit_bootstrap(&empty, &chip()).unwrap();
    }

    #[test]
    fn a_linked_starter_with_core_one_unused_fails() {
        let (_, policy) = policy_with(POLICY, "");
        for name in [
            "oer_soc_espressif_esp32s31_hal::system::cores::Cores::start_hart1::<closure>",
            "<oer_soc_espressif_esp32s31_hal::system::cores::Cores>::start_hart1",
            "oer_soc_espressif_esp32s31_hal::system::cores::Cores::start_hart1",
        ] {
            let image = image(
                &with(Some(starter(name))),
                &[("boot_stack", 0, 1024), BOOT_ONLY],
            );
            let error = cores::audit_runtime(&image, &policy, &chip())
                .unwrap_err()
                .to_string();
            assert!(
                error.contains("declares the task stack of core 1 unused"),
                "{name}: {error}"
            );
            assert!(error.contains(name), "{error}");
            assert!(cores::audit_bootstrap(&image, &chip()).is_err());
        }
        // A function that only resembles a starter is none.
        let image = image(
            &with(Some(starter(
                "oer_soc_espressif_esp32s31_hal::system::cores::Cores::park",
            ))),
            &[("boot_stack", 0, 1024), BOOT_ONLY],
        );
        cores::audit_runtime(&image, &policy, &chip()).unwrap();
    }

    #[test]
    fn a_starter_behind_an_alias_that_sorts_first_is_still_a_starter() {
        let (_, policy) = policy_with(POLICY, "");
        let starter_name = "oer_soc_espressif_esp32s31_hal::system::cores::Cores::start_hart1";
        // Two names, one body: `aaa_shared_body` sorts before the starter, so
        // it is the address's first name.
        let image = from_bytes(executable_with_aliases(
            TEXT,
            &with(Some(starter(starter_name))),
            &[("boot_stack", 0, 1024), BOOT_ONLY],
            &[("aaa_shared_body", starter_name)],
        ));
        let address = image.symbol(starter_name).unwrap();
        assert_eq!(image.names.label(address), Some("aaa_shared_body"));
        let error = cores::audit_runtime(&image, &policy, &chip())
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("declares the task stack of core 1 unused"),
            "{error}"
        );
        assert!(error.contains(starter_name), "{error}");
        assert!(cores::audit_bootstrap(&image, &chip()).is_err());
    }

    #[test]
    fn storage_linked_for_an_unused_stack_fails() {
        let (_, policy) = policy_with(POLICY, "");
        let hart = 1;
        for stack in Stack::ALL {
            let StackBounds { bottom, top } = StackBounds::runtime(hart, stack);
            let image = image(
                &with(None),
                &[
                    ("boot_stack", 0, 1024),
                    (&bottom, 0x800, 0),
                    (&top, 0x900, 0),
                    BOOT_ONLY,
                ],
            );
            let error = cores::audit_runtime(&image, &policy, &chip())
                .unwrap_err()
                .to_string();
            assert!(
                error.contains("unused") && error.contains("256 bytes"),
                "{error}"
            );
        }
    }

    #[test]
    fn a_policy_that_omits_a_core_of_the_chip_fails() {
        let one_core = POLICY.split("[core.1").next().unwrap();
        let (_, policy) = policy_with(one_core, "");
        let image = image(&with(None), &[("boot_stack", 0, 1024), BOOT_ONLY]);
        let error = cores::audit_runtime(&image, &policy, &chip())
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("names 1 cores but the chip has 2"),
            "{error}"
        );
    }

    #[test]
    fn a_used_core_s_partial_bound_passes_the_gate_with_its_warning() {
        // `leaf`-rooted core 1 is proven; `indirect`-rooted is `+ ?`.
        for (root, proven) in [("leaf", true), ("indirect", false)] {
            let (reviews, policy) = policy_with(&USED.replace("ROOT", root), ASM_REVIEW);
            let image = image(
                &with(Some(starter(
                    "oer_soc_espressif_esp32s31_hal::system::cores::Cores::start_hart1",
                ))),
                &[
                    named(&stack(0, 0, 1024)),
                    named(&stack(1, 0x400, 1024)),
                    vec![BOTH],
                ]
                .concat(),
            );
            cores::audit_runtime(&image, &policy, &chip()).unwrap();
            let audit =
                StackAudit::of(&reviews, &image, &policy, &policy.runtime_stacks()).unwrap();
            assert_eq!(audit.stacks.len(), 2);
            // The link sizes a partial bound only from the image's
            // declaration; the gate reports it.
            let warnings = audit.check().unwrap();
            assert_eq!(warnings.is_empty(), proven, "{root}: {warnings:?}");
        }
    }

    #[test]
    fn a_header_word_that_disagrees_with_the_policy_fails() {
        let (_, policy) = policy_with(POLICY, "");
        for data in [
            vec![("boot_stack", 0, 1024), BOTH],
            vec![("boot_stack", 0, 1024)],
        ] {
            let image = image(&with(None), &data);
            let error = cores::audit_runtime(&image, &policy, &chip())
                .unwrap_err()
                .to_string();
            assert!(
                error.contains("used harts")
                    || error.contains("used-hart")
                    || error.contains("__runtime_used_harts"),
                "{error}"
            );
        }
    }
}

#[test]
fn a_root_that_reaches_the_rom_s_code_fails() {
    // The ROM's code is the tracked chip's address map row: a function
    // just below it, one at its start and one inside it.
    let forbidden = oer_build_chip_profile::Profile::tracked("esp32s31")
        .expect("the tracked profile")
        .facts
        .rom_code();
    let Some(code) = forbidden else {
        panic!("the tracked chip has the ROM's code");
    };
    const BELOW: u32 = 4;
    let rom_start = code
        .origin()
        .checked_sub(BELOW)
        .expect("an address below the ROM");
    // The root's code lies within a direct call's reach of the ROM.
    let text = code
        .origin()
        .checked_sub(0x1_0000)
        .expect("room below the ROM");
    let rom = executable_at(
        rom_start,
        &[
            Code {
                name: "rom_below",
                words: vec![RET],
                frame: Some(0),
            },
            Code {
                name: "rom_first",
                words: vec![RET],
                frame: Some(0),
            },
            Code {
                name: "rom_inside",
                words: vec![RET],
                frame: Some(0),
            },
        ],
        &[],
    );
    let calling = |target: u32| {
        fixture(
            executable_at(
                text,
                &[Code {
                    name: "runtime_main",
                    words: vec![
                        SP_DOWN_16,
                        SAVE_RA,
                        call(text + 8, target),
                        LOAD_RA,
                        SP_UP_16,
                        RET,
                    ],
                    frame: Some(16),
                }],
                &named(&stack(0, 0, 1024)),
            ),
            &[&rom],
            None,
        )
        .expect("the synthetic image is valid")
    };
    let (reviews, policy) = policy_with(BASE, "");
    let below = calling(rom_start);
    let audit = audit_of(&reviews, &policy, &below);
    rom::audit_forbidden(&below, forbidden, audit.roots(&policy)).unwrap();
    for (target, name) in [
        (code.origin(), "rom_first"),
        (code.origin() + BELOW, "rom_inside"),
    ] {
        let reaching = calling(target);
        let audit = audit_of(&reviews, &policy, &reaching);
        let error = rom::audit_forbidden(&reaching, forbidden, audit.roots(&policy))
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("CPU0 reaches the ROM's code")
                && error.contains(&format!("runtime_main -> {name}")),
            "{error}"
        );
    }
}

#[test]
fn every_hart_has_its_own_root_bound_and_nonoverlapping_task_storage() {
    for harts in [1, 3, 7] {
        let mut source = String::from(
            "schema=8\nmax_move_bytes=4096\nmax_copy_bytes=2048\nmax_interrupt_copy_bytes=512\nmax_future_own_bytes=512\nanalysis_stack_bytes=1024\n",
        );
        for hart in 0..harts {
            source.push_str(&format!(
                "[core.{hart}.stack]\nroot='runtime_main'\n[core.{hart}.interrupt_stack]\n"
            ));
        }
        let (reviews, policy) = policy_with(&source, ASM_REVIEW);
        let storage: Vec<_> = (0..harts)
            .flat_map(|hart| stack(hart, hart * 1024, 1024))
            .collect();
        let image = image(&program(false), &named(&storage));
        let audit = StackAudit::of(&reviews, &image, &policy, &policy.runtime_stacks()).unwrap();
        audit.check().unwrap();
        assert_eq!(audit.stacks.len(), harts as usize);
        let labels: Vec<_> = audit
            .roots(&policy)
            .into_iter()
            .map(|(label, _)| label)
            .collect();
        for hart in 0..harts {
            assert!(labels.contains(&format!("CPU{hart}")));
        }
        // Every used root is checked, including one beyond the original geometry.
        let mut missing = policy.clone();
        missing.stack_mut(harts - 1).unwrap().root = "missing_entry".into();
        assert!(StackAudit::of(&reviews, &image, &missing, &missing.runtime_stacks()).is_err());
        if harts > 1 {
            // The last stack moved onto the first.
            let mut overlapping = storage.clone();
            let n = overlapping.len();
            overlapping[n - 2].1 = 0;
            overlapping[n - 1].1 = 1024;
            let image = self::image(&program(false), &named(&overlapping));
            let error = StackAudit::of(&reviews, &image, &policy, &policy.runtime_stacks())
                .unwrap_err()
                .to_string();
            assert!(error.contains("overlaps"), "{error}");
        }
    }
}

#[test]
fn the_stack_report_lists_the_declared_roots_and_bounds_the_image_holds() {
    let (reviews, policy) = policy_with(BASE, ASM_REVIEW);
    let mut image = image_with_stack(256);
    image.roots = crate::roots::Checks {
        roots: Vec::from([crate::roots::Checked {
            symbol: "_start_trap".into(),
            kind: oer_build_chip_facts::roots::RootKind::ExceptionEntry,
            address: Address::new(0x2f00_0040),
        }]),
        bounds: Vec::from([(
            "__runtime_isr_text_start".to_owned(),
            Address::new(0x2f00_0000),
        )]),
    };
    let report = audit_of(&reviews, &policy, &image).render();
    assert!(report.contains("declared roots: 1 installed where their kinds say"));
    assert!(report.contains("  0x2f000040 ExceptionEntry _start_trap"));
    assert!(report.contains("layout bounds: 1"));
    assert!(report.contains("  0x2f000000 __runtime_isr_text_start"));
}

#[test]
fn an_image_warns_of_each_declared_name_the_decoder_does_not_decode_and_no_other() {
    let declaring = |isa| from_bytes(executable_declaring(TEXT, &program(false), &[], &[], isa));
    // Our images' string: Zcmt's table jumps are named and refused, and
    // `zce` holds Zcmt.
    let ours = declaring(
        "rv32i2p1_m2p0_a2p1_f2p2_c2p0_b1p0_zicsr2p0_zifencei2p0_zmmul1p0_zaamo1p0_zalrsc1p0_\
         zca1p0_zcb1p0_zce1p0_zcf1p0_zcmp1p0_zcmt1p0_zba1p0_zbb1p0_zbs1p0",
    );
    assert_eq!(
        ours.not_decoded_warning("runtime").as_deref(),
        Some("the runtime image declares names the decoder does not decode: zcmt, zce")
    );
    // A string the decoder decodes whole warns of nothing.
    let decoded = declaring("rv32imafc_zicsr_zifencei_zba_zbb_zbs_zcb_zcmp");
    assert_eq!(decoded.not_decoded_warning("runtime"), None);
}
