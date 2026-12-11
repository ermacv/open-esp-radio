use super::*;
use object::{
    Architecture, BinaryFormat, Endianness, RelocationFlags, SectionKind, SymbolFlags, SymbolKind,
    SymbolScope,
    write::{Object, Relocation, Symbol, SymbolSection},
};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
};

fn fixture() -> Executable {
    let mut object = Object::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
    let mut symbols = BTreeMap::new();
    let mut sections = BTreeMap::new();
    for (name, words) in [
        ("leaf", vec![0x0250_0513u32, 0x0000_8067]),
        ("middle", vec![0x0000_0317, 0x0003_0067]), // tail leaf
        (
            "root",
            vec![
                0xff01_0113,
                0x0011_2623,
                0x0000_0097,
                0x0000_80e7,
                0x0015_0513,
                0x00c1_2083,
                0x0101_0113,
                0x0000_8067,
            ],
        ),
        ("unrelated", vec![0x07b0_0793, 0x0000_8067]),
    ] {
        let section = object.add_section(
            Vec::new(),
            format!(".text.{name}").into_bytes(),
            SectionKind::Text,
        );
        let bytes: Vec<_> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        object.append_section_data(section, &bytes, 4);
        let symbol = object.add_symbol(Symbol {
            name: name.as_bytes().to_vec(),
            value: 0,
            size: bytes.len() as u64,
            kind: SymbolKind::Text,
            scope: SymbolScope::Linkage,
            weak: false,
            section: SymbolSection::Section(section),
            flags: SymbolFlags::None,
        });
        sections.insert(name, section);
        symbols.insert(name, symbol);
    }
    for (caller, offset, callee) in [("root", 8, "middle"), ("middle", 0, "leaf")] {
        object
            .add_relocation(
                sections[caller],
                Relocation {
                    offset,
                    symbol: symbols[callee],
                    addend: 0,
                    flags: RelocationFlags::Elf {
                        r_type: object::elf::R_RISCV_CALL_PLT,
                    },
                },
            )
            .expect("call relocation");
    }
    Executable::new(object.write().expect("synthetic object"))
}

/// The decoders of the files, each counting the words it decodes.
#[derive(Default)]
struct Decoder(RefCell<BTreeSet<u32>>);
impl crate::sets::Decoders for Decoder {
    fn decoder(
        &self,
        set: oer_tools_analysis_riscv_decode::Extensions,
    ) -> Box<dyn FunctionSemantics + '_> {
        Box::new(Counted {
            seen: &self.0,
            isa: oer_tools_analysis_riscv_lift::RiscvDecoder::new(set),
        })
    }
}

/// One file's decoder, counting the words it decodes.
struct Counted<'c> {
    seen: &'c RefCell<BTreeSet<u32>>,
    isa: oer_tools_analysis_riscv_lift::RiscvDecoder,
}
impl FunctionDecoder for Counted<'_> {
    fn decode(&self, bytes: &[u8]) -> Option<DecodedOp> {
        if let Some(word) = bytes.get(..4).and_then(|bytes| bytes.try_into().ok()) {
            self.seen.borrow_mut().insert(u32::from_le_bytes(word));
        }
        self.isa.decode(bytes)
    }
    fn unsupported_flow(&self, bytes: &[u8]) -> UnsupportedFlow {
        self.isa.unsupported_flow(bytes)
    }
    fn reference(
        &self,
        relocation: &FunctionRelocation,
        all: &[FunctionRelocation],
        section: u32,
        c: &mut Work,
    ) -> Result<NormalizedReference> {
        self.isa.reference(relocation, all, section, c)
    }
}
impl FunctionSemantics for Counted<'_> {
    fn lift(&self, bytes: &[u8]) -> Lifted {
        self.isa.lift(bytes)
    }
    fn unfollowed_reads(&self, bytes: &[u8]) -> u32 {
        self.isa.unfollowed_reads(bytes)
    }
    fn value_relocation(
        &self,
        relocation: &FunctionRelocation,
        operation: SemanticOp,
    ) -> ValueRelocation {
        self.isa.value_relocation(relocation, operation)
    }
}

fn records(
    inputs: &[Executable],
    names: &[String],
    summaries: bool,
    decoder: &Decoder,
) -> BTreeMap<Vec<u8>, Vec<FunctionRecord>> {
    let mut out = BTreeMap::new();
    analyze_library(
        inputs,
        Assumptions {
            functions: names,
            abi: Some(CallAbi::RiscvInteger),
            call_summaries: summaries,
            undeclared: crate::sets::read_as_every(),
            ..Assumptions::default()
        },
        decoder,
        &mut Work::new(u64::MAX),
        &mut |outcome, _| {
            match outcome {
                LibraryOutcome::Analyzed(a) => {
                    out.insert(
                        a.function.name.clone().expect("fixture name"),
                        a.records.to_vec(),
                    );
                }
                LibraryOutcome::Blocked { reason, .. } => panic!("fixture blocked: {reason}"),
                LibraryOutcome::Gap { reason, .. } => panic!("fixture gap: {reason}"),
            }
            Ok(())
        },
    )
    .expect("library selection");
    out
}

#[test]
fn selected_records_equal_full_records_and_only_transitive_callees_are_analyzed() {
    let inputs = [fixture()];
    for summaries in [false, true] {
        let full_decoder = Decoder::default();
        let full = records(&inputs, &[], summaries, &full_decoder);
        let decoder = Decoder::default();
        let selected = records(&inputs, &["root".into()], summaries, &decoder);
        assert_eq!(selected.len(), 1);
        assert_eq!(
            serde_json::to_vec(&selected[b"root".as_slice()]).expect("selected records"),
            serde_json::to_vec(&full[b"root".as_slice()]).expect("full records")
        );
        let decoded = decoder.0.borrow();
        assert!(
            !decoded.contains(&0x07b0_0793),
            "unrelated function is never decoded"
        );
        assert_eq!(
            decoded.contains(&0x0250_0513),
            summaries,
            "transitive leaf is needed only for summaries"
        );
        if summaries {
            assert!(selected[b"root".as_slice()].iter().any(|record| matches!(
                record,
                FunctionRecord::ReturnValue {
                    low: AbstractValue::Constant { value: 38 },
                    ..
                }
            )));
        }
    }
}

#[test]
fn a_missing_name_decodes_no_function() {
    let decoder = Decoder::default();
    assert!(records(&[fixture()], &["missing".into()], true, &decoder).is_empty());
    assert!(decoder.0.borrow().is_empty());
}

#[test]
fn symbolic_store_provenance_is_opt_in_and_preserves_the_same_word() {
    let mut object = Object::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
    let text = object.add_section(Vec::new(), b".text.field".to_vec(), SectionKind::Text);
    // Load the pointer at a0+0x34, set its word's bit 22, then store it.
    let mut bytes: Vec<_> = [
        0x0345_2783u32,
        0x0007_a703,
        0x0040_06b7,
        0x00d7_6733,
        0x00e7_a023,
    ]
    .iter()
    .flat_map(|word| word.to_le_bytes())
    .collect();
    bytes.extend(0x8082u16.to_le_bytes());
    assert_eq!(bytes.len(), 22);
    object.append_section_data(text, &bytes, 2);
    object.add_symbol(Symbol {
        name: b"field".to_vec(),
        value: 0,
        size: bytes.len() as u64,
        kind: SymbolKind::Text,
        scope: SymbolScope::Linkage,
        weak: false,
        section: SymbolSection::Section(text),
        flags: SymbolFlags::None,
    });
    let inputs = [Executable::new(object.write().expect("symbolic fixture"))];
    let mut reports = Vec::new();
    for symbolic_stores in [false, true] {
        let mut observations = Vec::new();
        register_accesses(
            &inputs,
            Assumptions {
                symbolic_stores,
                undeclared: crate::sets::read_as_every(),
                ..Default::default()
            },
            &[],
            &crate::sets::Riscv,
            &mut Work::new(u64::MAX),
            &mut |r, _| {
                observations.push(r.clone());
                Ok(())
            },
        )
        .expect("symbolic access report");
        reports.push(observations);
    }
    let default = reports.first().expect("default report");
    let enabled = reports.get(1).expect("opt-in report");
    let mut projected = enabled.clone();
    let mut stores = 0;
    for record in &mut projected {
        if let RegisterAccess::Observation {
            stored, mask, fact, ..
        } = record
            && matches!(
                fact.as_ref(),
                FunctionRecord::MemoryAccess {
                    access: MemoryKind::Store,
                    ..
                }
            )
        {
            let runs = stored.as_ref().expect("requested symbolic provenance");
            assert!(runs.iter().any(|run| run.low == 22
                && run.width == 1
                && run.source == StoredBitsSource::Constant { value: 1 }));
            let kept = runs.iter().filter(|run| matches!(run.source, StoredBitsSource::Load { same_word: true, low, .. } if low == run.low)).map(|run| u32::from(run.width)).sum::<u32>();
            assert_eq!(kept, 31);
            *stored = None;
            *mask = None;
            stores += 1;
        }
    }
    assert_eq!(stores, 1);
    assert_eq!(
        serde_json::to_vec(default).expect("default records"),
        serde_json::to_vec(&projected).expect("opt-in projected records")
    );
    assert!(!Assumptions::default().symbolic_stores);
}
