use super::{Names, StoredScan, Targets};
use crate::in_process::Executable;
use oer_analysis_riscv_model::{ErrorCode, Work};
fn executable(code: &[u32]) -> Vec<u8> {
    let mut bytes = vec![0; 256];
    bytes[..7].copy_from_slice(b"\x7fELF\x01\x01\x01");
    for (offset, value) in [(16, 2u16), (18, 243), (40, 52), (42, 32), (44, 1)] {
        bytes[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
    }
    for (offset, value) in [
        (20, 1u32),
        (24, 0x1000),
        (28, 52),
        (52, 1),
        (56, 256),
        (60, 0x1000),
        (64, 0x1000),
        (68, (code.len() * 4) as u32),
        (72, (code.len() * 4) as u32),
        (76, 5),
        (80, 4),
    ] {
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    for op in code {
        bytes.extend_from_slice(&op.to_le_bytes());
    }
    bytes
}

// (name, address, size, ELF type, ELF section).
pub(crate) type Sym<'a> = (&'a str, u32, u32, u8, u16);

/// An RV32 executable at `base`: one loaded `.text` of `code`, the
/// `symbols`, and with `tables` a `.rodata` and a `.data`.
pub(crate) fn image(base: u32, code: &[u32], symbols: &[Sym<'_>], tables: bool) -> Vec<u8> {
    let tables: &[_] = if tables {
        &[(".rodata", 2), (".data", 3)]
    } else {
        &[]
    };
    image_with(base, code, symbols, tables)
}

/// The same, with a section of three words of each name and flags of `tables`, the second word 0x2334.
fn image_with(base: u32, code: &[u32], symbols: &[Sym<'_>], tables: &[(&str, u32)]) -> Vec<u8> {
    let put = |b: &mut Vec<u8>, value: u32| b.extend_from_slice(&value.to_le_bytes());
    let place = |b: &mut Vec<u8>, bytes: &[u8]| {
        while !b.len().is_multiple_of(4) {
            b.push(0);
        }
        let offset = b.len() as u32;
        b.extend_from_slice(bytes);
        (offset, bytes.len() as u32)
    };
    let mut b = executable(code);
    for offset in [24, 60, 64] {
        b[offset..offset + 4].copy_from_slice(&base.to_le_bytes());
    }
    let mut headers = vec![
        [0u32; 10],
        [1, 1, 6, base, 256, (code.len() * 4) as u32, 0, 0, 4, 0],
    ];
    let mut names = b"\0.text\0".to_vec();
    {
        for &(name, flags) in tables {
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
    if let [_, _] = tables {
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

/// The unwinder's records hold the address of every function, and no call goes through them.
#[test]
fn an_unwind_record_takes_no_address() {
    let symbols = [("entry", 0x1000, 4, 2, 1), ("target", 0x2334, 0, 0, 0xfff1)];
    for (section, found) in [(".rodata", 1), (".eh_frame", 0)] {
        let input = crate::sets::synthetic(image_with(
            0x1000,
            &[0x0000_8067],
            &symbols,
            &[(section, 2)],
        ));
        let inputs = std::slice::from_ref(&input);
        let mut meter = Work::new(u64::MAX);
        let targets = Targets::capture(
            inputs,
            Names::Reached(&[b"target".to_vec()].into()),
            &mut meter,
        )
        .expect("the image's symbols");
        let mut scan = StoredScan::default();
        scan.scan_data(inputs, &targets, &mut meter)
            .expect("the image's data");
        assert_eq!(scan.references.len(), found, "{section}");
    }
}

#[test]
fn data_scan_resource_failure_is_an_error_even_after_candidates_were_found() {
    let input = Executable::new(image(
        0x1000,
        &[0x00008067],
        &[("entry", 0x1000, 4, 2, 1), ("target", 0x2334, 0, 0, 0xfff1)],
        true,
    ));
    let targets = Targets::capture(
        std::slice::from_ref(&input),
        Names::Listed(&["target".into()]),
        &mut Work::new(u64::MAX),
    )
    .unwrap();
    let mut complete = StoredScan::default();
    let mut meter = Work::new(u64::MAX);
    complete
        .scan_data(std::slice::from_ref(&input), &targets, &mut meter)
        .unwrap();
    let count = meter.spent();
    assert_eq!(complete.references.len(), 2);
    drop(complete);
    // Refuse on the last work checkpoint: earlier findings cannot turn failure into success.
    let mut scan = StoredScan::default();
    let error = scan
        .scan_data(
            std::slice::from_ref(&input),
            &targets,
            &mut Work::new(count - 1),
        )
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::ResourceLimited);
    assert!(!scan.references.is_empty());
}

#[test]
fn an_executable_of_another_machine_refuses_the_scan() {
    let symbols = [("entry", 0x1000, 4, 2, 1), ("target", 0x2334, 0, 0, 0xfff1)];
    let rv32 = image(0x1000, &[0x00008067], &symbols, true);
    // Without data sections: no export of data refuses it first.
    let mut other = image(0x1000, &[0x00008067], &symbols, false);
    // `e_machine`: EM_386, the same class and byte order.
    other[18..20].copy_from_slice(&3u16.to_le_bytes());
    let targets = Targets::capture(
        &[Executable::new(rv32.clone())],
        Names::Listed(&["target".into()]),
        &mut Work::new(u64::MAX),
    )
    .unwrap();
    let scan = |bytes: Vec<u8>| {
        let mut scan = StoredScan::default();
        scan.scan_data(
            &[Executable::new(bytes)],
            &targets,
            &mut Work::new(u64::MAX),
        )
        .map(|()| scan.references.len())
    };
    assert_eq!(scan(rv32).unwrap(), 2);
    let refused = scan(other).unwrap_err();
    assert_eq!(refused.code, ErrorCode::Incompatible);
}

mod feeds {
    use super::super::Flow;
    use oer_analysis_riscv_model::{
        AbstractValue, DecodedOp, FunctionRecord, InstructionFlow, MemoryKind, Reg, Result, Work,
    };

    /// The scan before it was one pass: every record for each value. The
    /// answers of [`Flow::feeds_transfer`] are checked against it.
    fn reference(records: &[FunctionRecord], offset: u64, register: u8, address: u32) -> bool {
        let mut end = u64::MAX;
        let mut transfer = None;
        let mut store = None;
        for record in records {
            match record {
                FunctionRecord::Block {
                    start,
                    end: block_end,
                    ..
                } if *start <= offset && offset < *block_end => end = end.min(*block_end),
                FunctionRecord::Value {
                    offset: next,
                    register: written,
                    ..
                } if *next > offset && *written == register => end = end.min(*next),
                FunctionRecord::Instruction {
                    offset: next,
                    decoded,
                    ..
                } if *next > offset => {
                    if matches!(decoded.flow, InstructionFlow::Indirect { base, offset: 0, .. } if base.number() == register)
                    {
                        transfer = Some(transfer.unwrap_or(u64::MAX).min(*next));
                    } else if decoded.flow != InstructionFlow::Next {
                        end = end.min(*next);
                    }
                }
                FunctionRecord::MemoryAccess {
                    offset: next,
                    access: MemoryKind::Store | MemoryKind::StoreConditional,
                    value: Some(value),
                    ..
                } if *next >= offset
                    && (matches!(value, AbstractValue::Constant { value } if *value == address)
                        || matches!(value, AbstractValue::ImageAddress { address: value } if *value == address)) =>
                {
                    store = Some(store.unwrap_or(u64::MAX).min(*next));
                }
                _ => {}
            }
        }
        let Some(site) =
            transfer.filter(|site| *site <= end && store.is_none_or(|store| store > *site))
        else {
            return false;
        };
        records.iter().any(|record| matches!(record, FunctionRecord::Transfer { offset, target: AbstractValue::ImageAddress { address: target }, .. } if *offset == site && *target == address))
    }

    fn answer(records: &[FunctionRecord], offset: u64, register: u8, address: u32) -> Result<bool> {
        let c = &mut Work::new(u64::MAX);
        let flow = Flow::of(records, c)?;
        let end = flow.block_ends([offset].into_iter(), c)?[0];
        flow.feeds_transfer(offset, Reg::every()[usize::from(register)], address, end, c)
    }

    const A: u32 = 0x4000;

    fn block(start: u64, end: u64) -> FunctionRecord {
        FunctionRecord::Block {
            id: start,
            start,
            end,
        }
    }

    fn value(offset: u64, register: u8, address: u32) -> FunctionRecord {
        FunctionRecord::Value {
            offset,
            register,
            value: AbstractValue::ImageAddress { address },
            relocation: None,
        }
    }

    fn instruction(offset: u64, flow: InstructionFlow) -> FunctionRecord {
        FunctionRecord::Instruction {
            offset,
            bytes: vec![0; 4],
            decoded: DecodedOp {
                length: 4,
                text: String::new(),
                flow,
            },
        }
    }

    fn call_through(offset: u64, base: u8) -> FunctionRecord {
        instruction(
            offset,
            InstructionFlow::Indirect {
                base: Reg::every()[usize::from(base)],
                offset: 0,
                link: true,
            },
        )
    }

    fn transfer(offset: u64, address: u32) -> FunctionRecord {
        FunctionRecord::Transfer {
            offset,
            target: AbstractValue::ImageAddress { address },
            call: true,
        }
    }

    fn store(offset: u64, address: u32) -> FunctionRecord {
        FunctionRecord::MemoryAccess {
            offset,
            access: MemoryKind::Store,
            width: 4,
            address: AbstractValue::Constant { value: 0x9000 },
            value: Some(AbstractValue::ImageAddress { address }),
            relocation: None,
        }
    }

    /// `a0` takes `A` at 4 and is called through at 12, which the analysis
    /// resolves to `A`: one block from 0 to 32.
    fn feeding() -> Vec<FunctionRecord> {
        vec![
            block(0, 32),
            value(4, 10, A),
            instruction(8, InstructionFlow::Next),
            call_through(12, 10),
            transfer(12, A),
        ]
    }

    #[test]
    fn each_case_of_the_rule_answers_as_the_scan_did() {
        let cases: [(&str, Vec<FunctionRecord>, bool); 7] = [
            ("called through", feeding(), true),
            (
                "overwritten before the transfer",
                {
                    let mut records = feeding();
                    records.push(value(8, 10, 0x5000));
                    records
                },
                false,
            ),
            (
                "stored and called later",
                {
                    let mut records = feeding();
                    records.push(store(8, A));
                    records
                },
                false,
            ),
            (
                "stored after the call",
                {
                    let mut records = feeding();
                    records.push(store(16, A));
                    records
                },
                true,
            ),
            (
                "the transfer in another block",
                {
                    let mut records = feeding();
                    records[0] = block(0, 8);
                    records.push(block(8, 32));
                    records
                },
                false,
            ),
            (
                "a different control transfer between",
                {
                    let mut records = feeding();
                    records.push(instruction(8, InstructionFlow::Branch { displacement: 8 }));
                    records
                },
                false,
            ),
            (
                "the transfer resolved elsewhere",
                {
                    let mut records = feeding();
                    records[4] = transfer(12, 0x5000);
                    records
                },
                false,
            ),
        ];
        for (name, records, expected) in cases {
            assert_eq!(reference(&records, 4, 10, A), expected, "{name}: the scan");
            assert_eq!(answer(&records, 4, 10, A).unwrap(), expected, "{name}");
        }
    }

    #[test]
    fn every_value_of_every_mixture_answers_as_the_scan_did() {
        // Each subset of five changes to the feeding function, asked at
        // every value offset, register and address it holds.
        let changes: [fn(&mut Vec<FunctionRecord>); 5] = [
            |records| records.push(value(8, 10, 0x5000)),
            |records| records.push(store(8, A)),
            |records| records.push(block(8, 32)),
            |records| records.push(instruction(10, InstructionFlow::Return { base: Reg::RA })),
            |records| {
                records.push(value(16, 11, A));
                records.push(call_through(20, 11));
                records.push(transfer(20, A));
            },
        ];
        for mask in 0u32..32 {
            let mut records = feeding();
            for (bit, change) in changes.iter().enumerate() {
                if mask & (1 << bit) != 0 {
                    change(&mut records);
                }
            }
            for offset in [0, 4, 8, 12, 16, 20] {
                for register in [10, 11] {
                    for address in [A, 0x5000] {
                        assert_eq!(
                            answer(&records, offset, register, address).unwrap(),
                            reference(&records, offset, register, address),
                            "mask {mask:#b}, a value of x{register} at {offset}, {address:#x}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn a_value_in_any_register_but_zero_names_its_target() {
    use super::{Stored, Target};
    use oer_analysis_blobray_domain::LibraryFunction;
    use oer_analysis_riscv_model::{
        AbstractValue, ArtifactId, FunctionRecord, ObjectId, ObjectLocation, SymbolId,
        SymbolTableKind,
    };
    let function = LibraryFunction {
        input: 0,
        symbol: SymbolId {
            object: ObjectId {
                artifact: ArtifactId::of_bytes(b"library"),
                location: ObjectLocation::Standalone,
            },
            table: SymbolTableKind::Static,
            table_section: 1,
            index: 1,
        },
        name: Some(b"caller".to_vec()),
    };
    let c = &mut Work::new(u64::MAX);
    let targets = Targets::new(
        [Target {
            address: 0x4000,
            input: 0,
            name: b"callee".to_vec(),
        }],
        c,
    )
    .unwrap();
    let value = |offset, register| FunctionRecord::Value {
        offset,
        register,
        value: AbstractValue::ImageAddress { address: 0x4000 },
        relocation: None,
    };
    let mut scan = StoredScan::default();
    scan.materialized(&function, &[value(0, 0), value(4, 1)], &targets, c)
        .unwrap();
    let registers: Vec<_> = scan
        .references
        .iter()
        .map(|stored| match stored {
            Stored::Materialized {
                offset, register, ..
            } => (*offset, *register),
            Stored::StoredWord { .. } => (u64::MAX, u8::MAX),
        })
        .collect();
    assert_eq!(registers, [(4, 1)]);
    // A record naming no register is refused.
    let mut scan = StoredScan::default();
    assert!(
        scan.materialized(&function, &[value(0, 32)], &targets, c)
            .is_err()
    );
}
