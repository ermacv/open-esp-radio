//! End-to-end callers and argument queries over synthetic captured ELF inputs.
use super::support;
use oer_tools_analysis_blobray_application::in_process::Executable;
use oer_tools_analysis_blobray_application::references::{StoredScan, Targets};
use oer_tools_analysis_riscv_model::Work;
use serde_json::{Value, json};

// (name, address, size, ELF type, ELF section).
type Sym<'a> = (&'a str, u32, u32, u8, u16);

fn image(base: u32, code: &[u32], symbols: &[Sym<'_>], tables: bool) -> Vec<u8> {
    let put = |b: &mut Vec<u8>, value: u32| b.extend_from_slice(&value.to_le_bytes());
    let place = |b: &mut Vec<u8>, bytes: &[u8]| {
        while !b.len().is_multiple_of(4) {
            b.push(0);
        }
        let offset = b.len() as u32;
        b.extend_from_slice(bytes);
        (offset, bytes.len() as u32)
    };
    let mut b = support::executable(code);
    for offset in [24, 60, 64] {
        b[offset..offset + 4].copy_from_slice(&base.to_le_bytes());
    }
    let mut headers = vec![
        [0u32; 10],
        [1, 1, 6, base, 256, (code.len() * 4) as u32, 0, 0, 4, 0],
    ];
    let mut names = b"\0.text\0".to_vec();
    if tables {
        for (name, flags) in [(".rodata", 2), (".data", 3)] {
            let name_offset = names.len() as u32;
            names.extend_from_slice(name.as_bytes());
            names.push(0);
            let data = place(
                &mut b,
                &[0, 0, 0, 0, 0x34, 0x23, 0, 0, 0xff, 0xff, 0xff, 0xff],
            );
            headers.push([
                name_offset,
                1,
                flags,
                base + data.0 - 256,
                data.0,
                data.1,
                0,
                0,
                4,
                0,
            ]);
        }
    }
    let loaded = b.len() as u32 - 256;
    b[68..72].copy_from_slice(&loaded.to_le_bytes());
    b[72..76].copy_from_slice(&loaded.to_le_bytes());
    b[76..80].copy_from_slice(&7u32.to_le_bytes());
    let mut strings = vec![0];
    let mut syms = vec![0; 16];
    let mut all = symbols.to_vec();
    if tables {
        all.push(("ro_callbacks", headers[2][3], 12, 1, 2));
        all.push(("rw_callbacks", headers[3][3], 12, 1, 3));
    }
    for (name, address, size, kind, section) in all {
        put(&mut syms, strings.len() as u32);
        strings.extend_from_slice(name.as_bytes());
        strings.push(0);
        put(&mut syms, address);
        put(&mut syms, size);
        syms.extend_from_slice(&[0x10 | kind, 0]);
        syms.extend_from_slice(&section.to_le_bytes());
    }
    let symtab = place(&mut b, &syms);
    let strtab = place(&mut b, &strings);
    let symname = names.len() as u32;
    names.extend_from_slice(b".symtab\0");
    let strname = names.len() as u32;
    names.extend_from_slice(b".strtab\0");
    let shname = names.len() as u32;
    names.extend_from_slice(b".shstrtab\0");
    let shstr = place(&mut b, &names);
    let link = headers.len() as u32 + 1;
    headers.extend([
        [symname, 2, 0, 0, symtab.0, symtab.1, link, 1, 4, 16],
        [strname, 3, 0, 0, strtab.0, strtab.1, 0, 0, 1, 0],
        [shname, 3, 0, 0, shstr.0, shstr.1, 0, 0, 1, 0],
    ]);
    let shoff = place(&mut b, &[]).0;
    b[32..36].copy_from_slice(&shoff.to_le_bytes());
    b[46..48].copy_from_slice(&40u16.to_le_bytes());
    b[48..50].copy_from_slice(&(headers.len() as u16).to_le_bytes());
    b[50..52].copy_from_slice(&((headers.len() - 1) as u16).to_le_bytes());
    for header in headers {
        for value in header {
            put(&mut b, value);
        }
    }
    b
}

fn invoke(command: &str, inputs: &[Vec<u8>], extra: &[&str]) -> super::Output {
    let names: Vec<String> = (0..inputs.len()).map(|i| format!("{i}.elf")).collect();
    let bindings: Vec<String> = names
        .iter()
        .enumerate()
        .map(|(i, name)| format!("input{i}={name}"))
        .collect();
    let mut words = vec!["--format", "json", command, "--symbol", "target"];
    for binding in &bindings {
        words.extend(["--input", binding.as_str()]);
    }
    // The synthetic objects declare no architecture.
    let isa: Vec<String> = (0..inputs.len())
        .map(|i| format!("input{i}=rv32imafc_zicsr_zifencei_zba_zbb_zbs_zcb_zcmp"))
        .collect();
    for read_as in &isa {
        words.extend(["--isa", read_as.as_str()]);
    }
    words.extend(extra);
    let files: Vec<(&str, &[u8])> = names
        .iter()
        .map(String::as_str)
        .zip(inputs.iter().map(Vec::as_slice))
        .collect();
    super::blobray(&words, &files)
}
fn query(command: &str, inputs: &[Vec<u8>]) -> Value {
    let output = invoke(command, inputs, &[]);
    assert!(
        output.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}
fn sites(doc: &Value, field: &str) -> Vec<Value> {
    doc["callers"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|caller| caller[field].as_array().unwrap().clone())
        .collect()
}
const CALL: [u32; 4] = [0x00700513, 0x000022b7, 0x234280e7, 0x00008067]; // a0=7; lui t0,2; jalr ra,0x234(t0); ret

#[test]
fn provide_absolute_symbol_resolves_calls_and_their_arguments() {
    let input = image(
        0x1000,
        &CALL,
        &[
            ("entry", 0x1000, 16, 2, 1),
            ("target", 0x2234, 0, 0, 0xfff1),
        ],
        false,
    );
    let refs = sites(
        &query("callers", std::slice::from_ref(&input)),
        "references",
    );
    assert_eq!(refs.len(), 1);
    assert_eq!(refs[0]["kind"], "transfer");
    assert_eq!(
        refs[0]["destination"],
        json!({"input":0,"address":0x2234,"name":"target"})
    );
    let args = sites(&query("call-arguments", &[input]), "sites");
    assert_eq!(args[0]["offset"], 0x1008);
    assert_eq!(
        args[0]["arguments"][0],
        json!({"kind":"constant","value":7})
    );
}

#[test]
fn rom_only_names_and_same_names_at_different_addresses_stay_separate() {
    let code = [0x000022b7, 0x234280e7, 0x000032b7, 0x234280e7, 0x00008067];
    let inputs = [
        image(0x1000, &code, &[("entry", 0x1000, 20, 2, 1)], false),
        image(0x2234, &[0x00008067], &[("target", 0x2234, 4, 2, 1)], false),
        image(0x3234, &[0x00008067], &[("target", 0x3234, 4, 2, 1)], false),
    ];
    for (command, field) in [("callers", "references"), ("call-arguments", "sites")] {
        let refs = sites(&query(command, &inputs), field);
        assert_eq!(refs.len(), 2, "{refs:?}");
        assert_eq!(refs[0]["destination"]["input"], 1);
        assert_eq!(refs[1]["destination"]["input"], 2);
        assert_eq!(refs[0]["destination"]["address"], 0x2234);
        assert_eq!(refs[1]["destination"]["address"], 0x3234);
    }
}

#[test]
fn a_tail_jump_is_an_exact_transfer() {
    let input = image(
        0x1000,
        &[0x000022b7, 0x23428067],
        &[("entry", 0x1000, 8, 2, 1), ("target", 0x2234, 0, 0, 0xfff1)],
        false,
    );
    let refs = sites(&query("callers", &[input]), "references");
    assert_eq!(refs.len(), 1);
    assert_eq!(refs[0]["kind"], "transfer");
}

#[test]
fn alternative_transfer_targets_are_explicit_may_calls() {
    // beqz a0,+12; lui t0,2; j +8; lui t0,3; jalr ra,0x234(t0); ret
    let input = image(
        0x1000,
        &[
            0x00050663, 0x000022b7, 0x0080006f, 0x000032b7, 0x234280e7, 0x00008067,
        ],
        &[
            ("entry", 0x1000, 24, 2, 1),
            ("target", 0x2234, 0, 0, 0xfff1),
        ],
        false,
    );
    for (command, field) in [("callers", "references"), ("call-arguments", "sites")] {
        let refs = sites(&query(command, std::slice::from_ref(&input)), field);
        assert_eq!(refs.len(), 1, "{refs:?}");
        assert_eq!(refs[0]["kind"], "transfer-may");
        assert_eq!(refs[0]["alternatives"], 2);
    }
}

#[test]
fn both_writable_and_read_only_tables_name_the_word_and_sized_owner() {
    let input = image(
        0x1000,
        &[0x00008067],
        &[("entry", 0x1000, 4, 2, 1), ("target", 0x2334, 0, 0, 0xfff1)],
        true,
    );
    let doc = query("callers", &[input]);
    let stored = doc["stored"].as_array().unwrap();
    assert_eq!(stored.len(), 2, "{doc}");
    for (i, name) in ["ro_callbacks", "rw_callbacks"].into_iter().enumerate() {
        assert_eq!(stored[i]["kind"], "stored-word");
        assert_eq!(stored[i]["owners"][0]["name"], name);
        assert_eq!(stored[i]["address"], 0x1008 + i * 12);
    }
    assert_eq!(doc["scan"]["sections"], 2);
    assert_eq!(doc["scan"]["words"], 6);
}

#[test]
fn a_materialized_pointer_stored_to_memory_is_a_candidate() {
    // lui t0,2; addi t0,t0,0x234; sw t0,0(a0); ret
    let input = image(
        0x1000,
        &[0x000022b7, 0x23428293, 0x00552023, 0x00008067],
        &[
            ("entry", 0x1000, 16, 2, 1),
            ("target", 0x2234, 0, 0, 0xfff1),
        ],
        false,
    );
    let doc = query("callers", &[input]);
    assert_eq!(doc["callers"], json!([]));
    assert_eq!(doc["stored"][0]["kind"], "materialized");
    assert_eq!(doc["stored"][0]["function"]["name"], "entry");
    assert_eq!(doc["stored"][0]["offset"], 0x1004);
}

#[test]
fn archive_call_relocations_keep_their_offset_and_argument_site() {
    use object::{
        Architecture, BinaryFormat, Endianness, RelocationFlags, SectionKind, SymbolFlags,
        SymbolKind, SymbolScope,
        write::{Object, Relocation, Symbol, SymbolSection},
    };
    let mut obj = Object::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
    let text = obj.add_section(vec![], b".text".to_vec(), SectionKind::Text);
    let bytes: Vec<_> = [0x00700513u32, 0x00000097, 0x000080e7, 0x00008067]
        .iter()
        .flat_map(|w| w.to_le_bytes())
        .collect();
    obj.append_section_data(text, &bytes, 4);
    for (name, section, size) in [
        ("entry", SymbolSection::Section(text), 16),
        ("target", SymbolSection::Undefined, 0),
    ] {
        let symbol = obj.add_symbol(Symbol {
            name: name.as_bytes().to_vec(),
            value: 0,
            size,
            kind: SymbolKind::Text,
            scope: SymbolScope::Linkage,
            weak: false,
            section,
            flags: SymbolFlags::None,
        });
        if name == "target" {
            obj.add_relocation(
                text,
                Relocation {
                    offset: 4,
                    symbol,
                    addend: 0,
                    flags: RelocationFlags::Elf {
                        r_type: object::elf::R_RISCV_CALL,
                    },
                },
            )
            .unwrap();
        }
    }
    let bytes = obj.write().unwrap();
    let archive = support::archive(&[(b"entry.o", &bytes)], false);
    let refs = sites(
        &query("callers", std::slice::from_ref(&archive)),
        "references",
    );
    assert_eq!(refs[0]["offset"], 4);
    assert_eq!(refs[0]["site"], 8);
    assert_eq!(refs[0]["kind"], "relocation");
    assert_eq!(refs[0]["relocation_kind"], "call");
    assert_eq!(refs[0]["target"], "target");
    let args = sites(&query("call-arguments", &[archive]), "sites");
    assert_eq!(args[0]["offset"], 8);
    assert_eq!(args[0]["arguments"][0]["value"], 7);
}

#[test]
fn materialization_excludes_the_base_of_a_proven_transfer_and_keeps_auipc_stores() {
    // lui/addi t0,target; jalr ra,0(t0); ret
    let input = image(
        0x1000,
        &[0x000022b7, 0x23428293, 0x000280e7, 0x00008067],
        &[
            ("entry", 0x1000, 16, 2, 1),
            ("target", 0x2234, 0, 0, 0xfff1),
        ],
        false,
    );
    let doc = query("callers", &[input]);
    assert_eq!(sites(&doc, "references").len(), 1);
    assert_eq!(doc["stored"], json!([]), "{doc}");
    // auipc t0,1; addi t0,t0,0x234; sw t0,0(a0); ret
    let input = image(
        0x1000,
        &[0x00001297, 0x23428293, 0x00552023, 0x00008067],
        &[
            ("entry", 0x1000, 16, 2, 1),
            ("target", 0x2234, 0, 0, 0xfff1),
        ],
        false,
    );
    let doc = query("callers", &[input]);
    assert_eq!(doc["stored"][0]["kind"], "materialized");
    assert_eq!(doc["stored"][0]["offset"], 0x1004);
}

#[test]
fn unmatched_and_unresolved_transfers_do_not_match_a_target_name() {
    let inputs = [
        image(
            0x1000,
            &[0x000022b7, 0x234280e7, 0x000500e7, 0x00008067],
            &[("entry", 0x1000, 16, 2, 1)],
            false,
        ),
        image(0x3234, &[0x00008067], &[("target", 0x3234, 4, 2, 1)], false),
    ];
    assert_eq!(query("callers", &inputs)["callers"], json!([]));
    assert_eq!(query("call-arguments", &inputs)["callers"], json!([]));
}

#[test]
fn scanning_cli_never_emits_a_success_document_after_work_exhaustion() {
    let bytes = image(
        0x1000,
        &[0x00008067],
        &[("entry", 0x1000, 4, 2, 1), ("target", 0x2334, 0, 0, 0xfff1)],
        true,
    );
    let input = Executable::new(bytes.clone());
    let mut meter = Work::new(u64::MAX);
    let targets = Targets::capture(
        std::slice::from_ref(&input),
        oer_tools_analysis_blobray_application::references::Names::Listed(&["target".into()]),
        &mut meter,
    )
    .unwrap();
    let mut scan = StoredScan::default();
    scan.scan_data(std::slice::from_ref(&input), &targets, &mut meter)
        .unwrap();
    let budget = (meter.spent() - 1).to_string();
    let output = invoke("callers", &[bytes], &["--max-work-units", &budget]);
    assert!(!output.success());
    assert!(
        output.stdout.is_empty(),
        "partial success must not be emitted"
    );
    let error: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(error["error"]["code"], "resource-limited");
}

#[test]
fn parameter_origins_follow_a_direct_call_to_its_constant_or_name_where_it_stops() {
    let origins = |code: &[u32]| {
        let symbols = [
            ("entry", 0x1000, 4 * code.len() as u32, 2, 1),
            ("target", 0x2234, 0, 0, 0xfff1),
        ];
        let input = image(0x1000, code, &symbols, false);
        let output = invoke("parameter-origins", &[input], &["--parameter", "0"]);
        assert!(
            output.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let doc: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(doc["schema"], 4);
        // Without `--stores` the document holds no stores; no name is shared.
        assert!(doc.get("stores").is_none(), "{doc}");
        assert_eq!(doc["shared"], json!([]));
        assert_eq!(
            (doc["symbol"].clone(), doc["parameter"].clone()),
            (json!("target"), json!(0))
        );
        doc["origins"].as_array().unwrap().clone()
    };
    // `entry` sets a0 = 7 and calls `target`.
    let found = origins(&CALL);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0]["kind"], "value");
    assert_eq!(found[0]["value"], json!({"kind":"constant","value":7}));
    assert_eq!(found[0]["chain"][0]["caller"]["name"], "entry");
    assert_eq!(found[0]["chain"][0]["offset"], 0x1008);
    assert_eq!(found[0]["chain"][0]["argument"], 0);
    // `entry` passes its own a0 on, and nothing calls `entry`.
    let found = origins(&CALL[1..]);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0]["stop"], json!({"kind":"no-caller"}));
    assert_eq!(found[0]["chain"][0]["caller"]["name"], "entry");
}

#[test]
fn parameter_origins_take_one_of_the_eight_argument_registers() {
    let input = image(
        0x1000,
        &CALL,
        &[
            ("entry", 0x1000, 16, 2, 1),
            ("target", 0x2234, 0, 0, 0xfff1),
        ],
        false,
    );
    assert!(
        !invoke(
            "parameter-origins",
            std::slice::from_ref(&input),
            &["--parameter", "8"]
        )
        .success()
    );
    assert!(invoke("parameter-origins", &[input], &["--parameter", "7"]).success());
}

#[test]
fn parameter_origins_with_stores_report_the_named_function_s_stores() {
    let input = image(
        0x1000,
        &CALL,
        &[
            ("entry", 0x1000, 16, 2, 1),
            ("target", 0x2234, 0, 0, 0xfff1),
        ],
        false,
    );
    let output = invoke(
        "parameter-origins",
        &[input],
        &["--parameter", "0", "--stores"],
    );
    assert!(
        output.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let doc: Value = serde_json::from_slice(&output.stdout).unwrap();
    // `target` is an absolute symbol with no code of its own: asked, it
    // stores nothing.
    assert_eq!(doc["stores"], json!([]));
}

/// Link 5's form: the parameters kept in saved registers across a call,
/// then stored at the call's result and 4 past it.
const KEPT_ACROSS_A_CALL: [u32; 15] = [
    0xff01_0113, // addi sp, sp, -16
    0x0011_2623, // sw ra, 12(sp)
    0x0081_2423, // sw s0, 8(sp)
    0x0091_2223, // sw s1, 4(sp)
    0x0005_8413, // mv s0, a1
    0x0006_0493, // mv s1, a2
    0x0200_00ef, // jal ra, item
    0x0085_2023, // sw s0, 0(a0)
    0x0095_2223, // sw s1, 4(a0)
    0x00c1_2083, // lw ra, 12(sp)
    0x0081_2403, // lw s0, 8(sp)
    0x0041_2483, // lw s1, 4(sp)
    0x0101_0113, // addi sp, sp, 16
    0x0000_8067, // ret
    0x0000_8067, // item: ret
];

#[test]
fn parameter_origins_with_stores_follow_a_parameter_kept_across_a_call() {
    let input = image(
        0x1000,
        &KEPT_ACROSS_A_CALL,
        &[("target", 0x1000, 56, 2, 1), ("item", 0x1038, 4, 2, 1)],
        false,
    );
    let result = json!({"kind": "call-result", "callsite": 0x1018, "register": 10});
    let stores = |parameter: &str, abi: &[&str]| {
        let mut extra = vec!["--parameter", parameter, "--stores"];
        extra.extend(abi);
        let output = invoke("parameter-origins", std::slice::from_ref(&input), &extra);
        assert!(
            output.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let doc: Value = serde_json::from_slice(&output.stdout).unwrap();
        doc["stores"]
            .as_array()
            .unwrap()
            .iter()
            .map(|store| {
                (
                    store["offset"].clone(),
                    store["width"].clone(),
                    store["address"].clone(),
                )
            })
            .collect::<Vec<_>>()
    };
    let abi = ["--abi", "riscv-integer"];
    assert_eq!(
        stores("1", &abi),
        [(json!(0x101c), json!(4), result.clone())]
    );
    assert_eq!(
        stores("2", &abi),
        [(
            json!(0x1020),
            json!(4),
            json!({"kind": "integer", "op": "add", "left": result, "right": {"kind": "constant", "value": 4}})
        )]
    );
    // Without the ABI the call may change `s0` and `s1`: the stored value is
    // unknown, and no store is the parameter's.
    assert!(stores("1", &[]).is_empty());
}

/// `jal ra` from `from` to `to`.
fn jal(from: u32, to: u32) -> u32 {
    let d = to.wrapping_sub(from);
    ((d >> 20 & 1) << 31)
        | ((d >> 1 & 0x3ff) << 21)
        | ((d >> 11 & 1) << 20)
        | ((d >> 12 & 0xff) << 12)
        | (1 << 7)
        | 0x6f
}

/// An image whose `loader` loads `target`'s address `k` times, each into
/// `a1` and passed to `register`: the work units of `command` over it.
fn work_of_loading(command: &str, k: u32) -> u64 {
    let base = 0x10000u32;
    let target = base;
    let register = base + 16;
    let loader = base + 32;
    let mut code = vec![0x8067, 0x13, 0x13, 0x13, 0x8067, 0x13, 0x13, 0x13];
    for i in 0..k {
        let (hi, lo) = ((target + 0x800) & 0xffff_f000, target & 0xfff);
        code.extend([
            hi | (11 << 7) | 0x37,
            (lo << 20) | (11 << 15) | (11 << 7) | 0x13,
            jal(loader + 12 * i + 8, register),
        ]);
    }
    code.push(0x8067);
    let symbols = [
        ("target", target, 16, 2, 1),
        ("register", register, 16, 2, 1),
        ("loader", loader, 12 * k + 4, 2, 1),
    ];
    let input = image(base, &code, &symbols, false);
    let output = invoke(command, &[input], &[]);
    assert!(
        output.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let doc: Value = serde_json::from_slice(&output.stdout).unwrap();
    doc["analysis_resources"]["usage"]["work_units"]
        .as_u64()
        .unwrap()
}

#[test]
fn the_work_of_a_function_loading_one_address_many_times_grows_with_it_not_its_square() {
    for command in ["callers", "call-arguments"] {
        let (small, large) = (work_of_loading(command, 64), work_of_loading(command, 256));
        // Four times the loads: within twice their ratio, far below its
        // square (16).
        assert!(
            large < 8 * small,
            "{command}: {small} units at 64 loads, {large} at 256"
        );
        println!("{command}: {small} at 64, {large} at 256");
    }
}

/// `rd = imm << 12`.
fn lui(rd: u32, imm: u32) -> u32 {
    (imm << 12) | (rd << 7) | 0x37
}

/// `rd = rs + imm`.
fn addi(rd: u32, rs: u32, imm: u32) -> u32 {
    (imm << 20) | (rs << 15) | (rd << 7) | 0x13
}

/// `lw rd, off(rs)`.
fn lw(rd: u32, rs: u32, off: u32) -> u32 {
    (off << 20) | (rs << 15) | (2 << 12) | (rd << 7) | 0x03
}

/// `sw rs2, off(rs1)`.
fn sw(rs2: u32, rs1: u32, off: u32) -> u32 {
    ((off >> 5) << 25) | (rs2 << 20) | (rs1 << 15) | (2 << 12) | ((off & 31) << 7) | 0x23
}

/// `target` at 0x2334; `dispatch` at 0x2010 loads the word at `word` and
/// calls through it with `a0` = 7; `writer` at 0x2030, when given, stores
/// `stored` there. `.data` (`rw_callbacks`) is at 0x234c and holds 0,
/// 0x2334 and 0xffff_ffff.
fn declared_image(word: u32, stored: Option<u32>) -> Vec<u8> {
    let mut code = vec![0x13; 0x340 / 4];
    let at = |code: &mut Vec<u32>, address: u32, words: &[u32]| {
        for (index, word) in words.iter().enumerate() {
            code[(address - 0x2000) as usize / 4 + index] = *word;
        }
    };
    at(
        &mut code,
        0x2010,
        &[
            lui(15, word >> 12),
            lw(15, 15, word & 0xfff),
            addi(10, 0, 7),
            0x0007_80e7, // jalr ra, 0(a5)
            0x8067,
        ],
    );
    if let Some(stored) = stored {
        at(
            &mut code,
            0x2030,
            &[
                lui(14, word >> 12),
                lui(13, stored >> 12),
                addi(13, 13, stored & 0xfff),
                sw(13, 14, word & 0xfff),
                0x8067,
            ],
        );
    }
    at(&mut code, 0x2334, &[0x8067]);
    let mut symbols = vec![("dispatch", 0x2010, 20, 2, 1), ("target", 0x2334, 4, 2, 1)];
    if stored.is_some() {
        symbols.push(("writer", 0x2030, 20, 2, 1));
    }
    image(0x2000, &code, &symbols, true)
}

/// The origins of `target`'s `a0` with `declarations`.
fn declared_origins(input: Vec<u8>, declarations: &[&str]) -> super::Output {
    let mut extra = vec!["--parameter", "0"];
    extra.extend(declarations);
    invoke("parameter-origins", &[input], &extra)
}

fn constant_seven(doc: &Value) -> Option<Value> {
    doc["origins"]
        .as_array()?
        .iter()
        .find(|origin| origin["value"] == json!({"kind": "constant", "value": 7}))
        .cloned()
}

#[test]
fn a_declared_word_makes_the_call_through_it_a_caller_edge_that_names_it() {
    let word = 0x2354;
    let without = declared_origins(declared_image(word, None), &[]);
    let doc: Value = serde_json::from_slice(&without.stdout).unwrap();
    assert_eq!(constant_seven(&doc), None, "{doc}");
    let with = declared_origins(
        declared_image(word, None),
        &["--constant-word", "0x2354=0x2334@the ROM's table"],
    );
    assert!(with.success(), "{}", String::from_utf8_lossy(&with.stderr));
    let doc: Value = serde_json::from_slice(&with.stdout).unwrap();
    let origin = constant_seven(&doc).unwrap_or_else(|| panic!("{doc}"));
    assert_eq!(origin["chain"][0]["caller"]["name"], "dispatch");
    assert_eq!(origin["chain"][0]["declarations"], json!([0]));
    assert_eq!(
        doc["declarations"],
        json!([{
            "declaration": {"declared": {"kind": "word", "address": 0x2354, "value": 0x2334}, "source": "the ROM's table"},
            "agreeing": [],
            "unchecked": []
        }])
    );
}

#[test]
fn declared_bytes_are_read_from_the_file() {
    let with = declared_origins(
        declared_image(0x2350, None),
        &["--constant-bytes", "0x234c:12@the table in .data"],
    );
    assert!(with.success(), "{}", String::from_utf8_lossy(&with.stderr));
    let doc: Value = serde_json::from_slice(&with.stdout).unwrap();
    assert!(constant_seven(&doc).is_some(), "{doc}");
}

#[test]
fn a_declaration_the_images_stores_contradict_is_refused_naming_the_store() {
    let refused = declared_origins(
        declared_image(0x2354, Some(5)),
        &["--constant-word", "0x2354=0x2334@the ROM's table"],
    );
    assert!(!refused.success());
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(
        stderr.contains("the ROM's table") && stderr.contains("0x203c in writer"),
        "{stderr}"
    );
    let ranged = declared_origins(
        declared_image(0x2350, Some(0x2334)),
        &["--constant-bytes", "0x234c:12@the table in .data"],
    );
    assert!(!ranged.success());
    assert!(String::from_utf8_lossy(&ranged.stderr).contains("0x203c in writer"));
    // A store of the declared value agrees and is listed.
    let agreed = declared_origins(
        declared_image(0x2354, Some(0x2334)),
        &["--constant-word", "0x2354=0x2334@the ROM's table"],
    );
    assert!(
        agreed.success(),
        "{}",
        String::from_utf8_lossy(&agreed.stderr)
    );
    let doc: Value = serde_json::from_slice(&agreed.stdout).unwrap();
    assert_eq!(
        doc["declarations"][0]["agreeing"][0]["function"]["name"],
        "writer"
    );
    assert_eq!(doc["declarations"][0]["agreeing"][0]["offset"], 0x203c);
}

#[test]
fn a_declaration_is_written_with_its_source() {
    for bad in [
        ["--constant-word", "0x2354=0x2334"],
        ["--constant-word", "0x2356=0x2334@unaligned"],
        ["--constant-bytes", "0x234c:12@"],
    ] {
        let output = declared_origins(declared_image(0x2354, None), &bad);
        assert!(!output.success(), "{bad:?}");
    }
    // A range outside the file bytes of one data section.
    let output = declared_origins(
        declared_image(0x2354, None),
        &["--constant-bytes", "0x2000:16@code"],
    );
    assert!(!output.success());
}

#[test]
fn a_store_of_a_parameter_into_a_declared_word_is_listed_unchecked() {
    // `writer` stores its own a0 into the declared word.
    let word = 0x2354u32;
    let mut input = declared_image(word, Some(0));
    let writer = [
        lui(14, word >> 12),
        sw(10, 14, word & 0xfff),
        0x8067,
        0x13,
        0x13,
    ];
    let code_at = 256 + (0x2030 - 0x2000) as usize;
    for (index, instruction) in writer.iter().enumerate() {
        input[code_at + 4 * index..code_at + 4 * index + 4]
            .copy_from_slice(&instruction.to_le_bytes());
    }
    let output = declared_origins(input, &["--constant-word", "0x2354=0x2334@the ROM's table"]);
    assert!(
        output.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let doc: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(constant_seven(&doc).is_some(), "{doc}");
    assert_eq!(doc["declarations"][0]["agreeing"], json!([]));
    let unchecked = &doc["declarations"][0]["unchecked"];
    assert_eq!(unchecked.as_array().unwrap().len(), 1, "{doc}");
    assert_eq!(unchecked[0]["function"]["name"], "writer");
    assert_eq!(unchecked[0]["offset"], 0x2034);
    // As the analysis holds a stored value: its source masked to the
    // store's width.
    assert_eq!(
        unchecked[0]["value"],
        json!({
            "kind": "integer",
            "op": "and",
            "left": {"kind": "entry-argument", "index": 0},
            "right": {"kind": "constant", "value": 0xffff_ffffu32}
        })
    );
}
