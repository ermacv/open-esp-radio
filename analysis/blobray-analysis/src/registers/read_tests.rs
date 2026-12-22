use super::*;
use oer_analysis_riscv_decode::{Comparison, IntegerOp};

/// Integer register `number`, as a test states it.
fn x(number: u8) -> Reg {
    Reg::every()[usize::from(number)]
}

#[test]
fn read_flow_uses_the_formula_written_in_the_report() {
    let report = AnalysisResources::new(
        "test",
        OperationLimits { work_units: 1 },
        AnalysisUsage::default(),
        AnalysisLimited::default(),
    );
    let formula = report
        .limits
        .local
        .iter()
        .find(|limit| limit.scope == LocalBudgetScope::ReadFlow)
        .expect("read-flow limit");
    for instructions in [0, 1, 195, 196, 8192, usize::MAX] {
        assert_eq!(
            read_work_limit(instructions),
            formula.limit(instructions as u64)
        );
    }
}

struct Decoder;
impl FunctionDecoder for Decoder {
    fn decode(&self, _bytes: &[u8]) -> Option<DecodedOp> {
        None
    }
    fn reference(
        &self,
        _relocation: &FunctionRelocation,
        _all: &[FunctionRelocation],
        _section: u32,
        _c: &mut Work,
    ) -> Result<NormalizedReference> {
        Err(read_invariant())
    }
}
impl FunctionSemantics for Decoder {
    fn branch(&self, bytes: &[u8]) -> Option<(Comparison, Operand, Operand)> {
        (bytes.first() == Some(&3)).then_some((
            Comparison::NotEqual,
            Operand::Register(x(6)),
            Operand::Immediate(0),
        ))
    }
    fn lift(&self, bytes: &[u8]) -> Lifted {
        Lifted::one({
            match bytes.first() {
                Some(1) => SemanticOp::Memory {
                    kind: MemoryKind::Load,
                    base: x(5),
                    displacement: 0,
                    width: Width::Word,
                    dest: Some(x(6)),
                    source: None,
                    signed: false,
                    swap: false,
                },
                Some(2) => SemanticOp::Integer {
                    op: IntegerOp::And,
                    dest: x(6),
                    left: Operand::Register(x(6)),
                    right: Operand::Immediate(u32::MAX),
                },
                Some(4) => SemanticOp::Memory {
                    kind: MemoryKind::Load,
                    base: x(5),
                    displacement: 0,
                    width: Width::Word,
                    dest: Some(x(7)),
                    source: None,
                    signed: false,
                    swap: false,
                },
                Some(7) | Some(8) => SemanticOp::Integer {
                    op: IntegerOp::Or,
                    dest: x(6),
                    left: Operand::Register(x(6)),
                    right: Operand::Immediate(if bytes.first() == Some(&7) { 1 } else { 2 }),
                },
                Some(6) => SemanticOp::Memory {
                    kind: MemoryKind::Store,
                    base: x(5),
                    displacement: 0,
                    width: Width::Word,
                    dest: None,
                    source: Some(x(6)),
                    signed: false,
                    swap: false,
                },
                Some(5) => SemanticOp::Integer {
                    op: IntegerOp::Add,
                    dest: x(6),
                    left: Operand::Register(x(6)),
                    right: Operand::Register(x(7)),
                },
                _ => SemanticOp::None,
            }
        })
    }
    fn value_relocation(
        &self,
        _relocation: &FunctionRelocation,
        _operation: SemanticOp,
    ) -> ValueRelocation {
        ValueRelocation::Ignore
    }
}

fn number(value: u32) -> AbstractValue {
    AbstractValue::Constant { value }
}
fn graph(depth: u64) -> Vec<FunctionRecord> {
    let mut records = Vec::new();
    for id in 0..depth + 2 {
        let offset = id * 4;
        records.push(FunctionRecord::Instruction {
            offset,
            bytes: vec![if id == 0 {
                1
            } else if id == depth {
                3
            } else {
                2
            }],
            decoded: DecodedOp {
                length: 4,
                text: String::new(),
                flow: if id == depth + 1 {
                    InstructionFlow::Return { base: x(1) }
                } else {
                    InstructionFlow::Next
                },
            },
        });
        records.push(FunctionRecord::Edge {
            from: offset,
            target: (id < depth + 1).then_some(offset + 4),
            relation: if id == depth + 1 {
                EdgeKind::Return
            } else {
                EdgeKind::Fallthrough
            },
            external: id == depth + 1,
        });
    }
    records.push(FunctionRecord::MemoryAccess {
        offset: 0,
        access: MemoryKind::Load,
        width: 4,
        address: number(0x20000),
        value: None,
        relocation: None,
    });
    records
}

#[test]
fn read_states_and_sink_storage_are_reused() {
    {
        let records = graph(128);
        let facts = Facts::<oer_portable_values_address_space::Section>::new(
            &records,
            &mut Work::new(u64::MAX),
        )
        .expect("facts");
        let mut reads = FlowEngine::<Reads>::new(facts.expressions());
        let mut steps = Work::new(u64::MAX);
        reads
            .analyze(
                None,
                &Decoder,
                &mut |_, _, _| Ok(true),
                &|_| None,
                &mut steps,
            )
            .expect("read analysis");
        // 128 instructions at a bounded price each (5 205 units measured).
        assert!(
            steps.spent() < 64 * 128,
            "straight-line dependencies take linear work: {}",
            steps.spent()
        );
        let mut repeated = Work::new(u64::MAX);
        reads
            .analyze(
                None,
                &Decoder,
                &mut |_, _, _| Ok(true),
                &|_| None,
                &mut repeated,
            )
            .expect("reuse analysis");
        assert_eq!(repeated.spent(), 0);
        let result = reads
            .reads(
                oer_portable_values_address_space::Address::<
                    oer_portable_values_address_space::Image,
                >::new(0),
                &number(0x20000),
                Width::Word,
                MemoryKind::Load,
                &mut Work::new(u64::MAX),
            )
            .expect("read uses");
        assert_eq!(
            result.uses,
            [ReadUse {
                bits: u32::MAX,
                sink: ReadSink::Branch { site: 512 },
                precision: ReadPrecision::Exact
            }]
        );
        assert_eq!(result.unused | result.preserved, 0);
        assert!(result.unknown.is_empty());
    }
}

#[test]
fn operation_errors_propagate_unchanged() {
    for provenance in [false, true] {
        let records = graph(128);
        let facts = Facts::<oer_portable_values_address_space::Section>::new(
            &records,
            &mut Work::new(u64::MAX),
        )
        .expect("facts");
        let mut control = Work::new(16);
        let result = if provenance {
            FlowEngine::<provenance::Provenance>::new(facts.expressions()).analyze(
                None,
                &Decoder,
                &mut |_, _, _| Ok(true),
                &|_| None,
                &mut control,
            )
        } else {
            FlowEngine::<Reads>::new(facts.expressions()).analyze(
                None,
                &Decoder,
                &mut |_, _, _| Ok(true),
                &|_| None,
                &mut control,
            )
        };
        assert_eq!(
            result.map_err(|error| error.code),
            Err(ErrorCode::ResourceLimited)
        );
    }
}

#[test]
fn conflicting_mappings_demote_but_a_missing_source_does_not_demote() {
    let facts =
        Facts::<oer_portable_values_address_space::Section>::new(&[], &mut Work::new(u64::MAX))
            .expect("facts");
    let mut reads = FlowEngine::<Reads>::new(facts.expressions());
    let mut c = Work::new(u64::MAX);
    let address = number(0x20000);
    reads.sources.push(ReadSource {
        origin: ReadOrigin::Load {
            site: 0,
            address: &address,
            width: 4,
        },
        preserved: 0,
        narrowed: [0; 2],
        limits: [0; 4],
        event: 0,
    });
    let original =
        Reads::seed(&mut reads, 0, Width::Word, false, u32::MAX, &mut c).expect("load seed");
    assert_eq!(
        Reads::join(&mut reads, original, 0, &mut c).expect("join absent"),
        original
    );
    let shifted = Reads::map(&mut reads, original, |i| i.checked_sub(1), &mut c).expect("shift");
    let join = Reads::join(&mut reads, original, shifted, &mut c).expect("conflicting join");
    let dependency = reads
        .domain
        .flows
        .values(join)
        .expect("flow")
        .first()
        .expect("source");
    assert_eq!(dependency.selected(u32::MAX), (0, u32::MAX));
}

#[test]
fn a_large_straight_line_function_gets_a_size_proportional_budget() {
    let records = graph(8192);
    let facts = Facts::<oer_portable_values_address_space::Section>::new(
        &records,
        &mut Work::new(u64::MAX),
    )
    .expect("large facts");
    let mut reads = FlowEngine::<Reads>::new(facts.expressions());
    let mut work = Work::new(u64::MAX);
    reads
        .analyze(
            None,
            &Decoder,
            &mut |_, _, _| Ok(true),
            &|_| None,
            &mut work,
        )
        .expect("large straight line");
    assert!(
        work.spent() > read_work_limit(0),
        "fixture exceeds the old flat limit"
    );
    let result =
        reads
            .reads(
                oer_portable_values_address_space::Address::<
                    oer_portable_values_address_space::Image,
                >::new(0),
                &number(0x20000),
                Width::Word,
                MemoryKind::Load,
                &mut Work::new(u64::MAX),
            )
            .expect("large result");
    assert!(result.unknown.is_empty());
    assert_eq!(result.uses[0].bits, u32::MAX);
    assert_eq!(result.uses[0].sink, ReadSink::Branch { site: 8192 * 4 });
}

/// Many distinct loads accumulate around a cycle. Unlike straight-line code,
/// dependency sets grow on repeated visits and must still hit the local cap.
fn accumulating_cycle(depth: u64) -> Vec<FunctionRecord> {
    let mut records = graph(depth);
    for record in &mut records {
        match record {
            FunctionRecord::Instruction { offset, bytes, .. } if *offset < depth * 4 => {
                bytes[0] = if *offset % 8 == 0 { 4 } else { 5 };
            }
            FunctionRecord::Edge { from, target, .. } if *from == depth * 4 => *target = Some(0),
            _ => {}
        }
    }
    for id in (2..depth).step_by(2) {
        records.push(FunctionRecord::MemoryAccess {
            offset: id * 4,
            access: MemoryKind::Load,
            width: 4,
            address: number(0x20000),
            value: None,
            relocation: None,
        });
    }
    records
}

#[test]
fn a_function_work_limit_leaves_budget_for_the_next_function() {
    let records = accumulating_cycle(256);
    let local_limit = read_work_limit(258);
    let mut budget = Work::new(local_limit * 3);
    {
        let facts = Facts::<oer_portable_values_address_space::Section>::new(
            &records,
            &mut Work::new(u64::MAX),
        )
        .expect("large facts");
        let mut reads = FlowEngine::<Reads>::new(facts.expressions());
        reads
            .analyze(
                None,
                &Decoder,
                &mut |_, _, _| Ok(true),
                &|_| None,
                &mut budget,
            )
            .expect("per-function limit is reported");
        assert!(
            budget.limit() - budget.spent() >= local_limit,
            "a function cannot spend the entire operation budget"
        );
        let result = reads
            .reads(
                oer_portable_values_address_space::Address::<
                    oer_portable_values_address_space::Image,
                >::new(0),
                &number(0x20000),
                Width::Word,
                MemoryKind::Load,
                &mut budget,
            )
            .expect("limited result");
        assert_eq!(
            result.unknown,
            [ReadLimit {
                bits: u32::MAX,
                limit: ReadLimitKind::WorkLimit
            }]
        );
    }
    {
        let records = graph(2);
        let facts = Facts::<oer_portable_values_address_space::Section>::new(
            &records,
            &mut Work::new(u64::MAX),
        )
        .expect("small facts");
        let mut reads = FlowEngine::<Reads>::new(facts.expressions());
        reads
            .analyze(
                None,
                &Decoder,
                &mut |_, _, _| Ok(true),
                &|_| None,
                &mut budget,
            )
            .expect("next function still analyzed");
        let result = reads
            .reads(
                oer_portable_values_address_space::Address::<
                    oer_portable_values_address_space::Image,
                >::new(0),
                &number(0x20000),
                Width::Word,
                MemoryKind::Load,
                &mut budget,
            )
            .expect("next result");
        assert!(result.unknown.is_empty());
        assert_eq!(result.uses.first().expect("branch use").bits, u32::MAX);
    }
}

/// A dependency means that a source reaches a sink on paths carrying it.
/// Word provenance agrees across distinct physical loads of the same word.
#[test]
fn distinct_loads_at_a_join_preserve_the_same_word() {
    {
        let mut records = Vec::new();
        for (site, byte) in [(0, 3), (4, 1), (8, 0), (12, 1), (16, 6), (20, 0)] {
            records.push(FunctionRecord::Instruction {
                offset: site,
                bytes: vec![byte],
                decoded: DecodedOp {
                    length: 4,
                    text: String::new(),
                    flow: if site == 20 {
                        InstructionFlow::Return { base: x(1) }
                    } else {
                        InstructionFlow::Next
                    },
                },
            });
        }
        for (from, target, relation) in [
            (0, 4, EdgeKind::Fallthrough),
            (0, 12, EdgeKind::Taken),
            (4, 8, EdgeKind::Fallthrough),
            (8, 16, EdgeKind::Jump),
            (12, 16, EdgeKind::Fallthrough),
            (16, 20, EdgeKind::Fallthrough),
        ] {
            records.push(FunctionRecord::Edge {
                from,
                target: Some(target),
                relation,
                external: false,
            });
        }
        records.push(FunctionRecord::Edge {
            from: 20,
            target: None,
            relation: EdgeKind::Return,
            external: true,
        });
        for site in [4, 12, 16] {
            records.push(FunctionRecord::MemoryAccess {
                offset: site,
                access: if site == 16 {
                    MemoryKind::Store
                } else {
                    MemoryKind::Load
                },
                address: number(0x20000),
                width: 4,
                value: None,
                relocation: None,
            });
        }
        let facts = Facts::<oer_portable_values_address_space::Section>::new(
            &records,
            &mut Work::new(u64::MAX),
        )
        .expect("facts");
        let mut reads = ReadUsesEvaluator::new(&facts);
        reads
            .analyze(
                None,
                &Decoder,
                &mut |_, _, _| Ok(true),
                &|_| None,
                &mut Work::new(u64::MAX),
            )
            .expect("read domain");
        for site in [4, 12] {
            let result = reads
                .reads(
                    oer_portable_values_address_space::Address::new(site),
                    &number(0x20000),
                    Width::Word,
                    MemoryKind::Load,
                    &mut Work::new(u64::MAX),
                )
                .expect("read uses");
            assert_eq!(result.preserved, u32::MAX);
            assert!(result.uses.is_empty());
            assert!(result.unknown.is_empty());
        }
        let mut provenance = StoredProvenanceEvaluator::new(&facts);
        provenance
            .analyze(None, &Decoder, &|_| None, &mut Work::new(u64::MAX))
            .expect("provenance domain");
        assert!(!provenance.work_limited());
        assert_eq!(
            provenance
                .stored(
                    oer_portable_values_address_space::Address::new(16),
                    &number(0x20000),
                    Width::Word,
                    None,
                    &mut Work::new(u64::MAX)
                )
                .expect("projection"),
            [StoredBits {
                low: 0,
                width: 32,
                source: StoredBitsSource::Load {
                    address: Some(0x20000),
                    width: 4,
                    low: 0,
                    same_word: true
                }
            }]
        );
    }
}

#[test]
fn a_word_and_a_forced_bit_at_a_join_remain_unknown_while_other_bits_are_kept() {
    let mut records = Vec::new();
    for (site, byte) in [
        (0, 3),
        (4, 1),
        (8, 7),
        (12, 0),
        (16, 1),
        (20, 8),
        (24, 6),
        (28, 0),
    ] {
        records.push(FunctionRecord::Instruction {
            offset: site,
            bytes: vec![byte],
            decoded: DecodedOp {
                length: 4,
                text: String::new(),
                flow: if site == 28 {
                    InstructionFlow::Return { base: x(1) }
                } else {
                    InstructionFlow::Next
                },
            },
        });
    }
    for (from, target, relation) in [
        (0, 4, EdgeKind::Fallthrough),
        (0, 16, EdgeKind::Taken),
        (4, 8, EdgeKind::Fallthrough),
        (8, 12, EdgeKind::Fallthrough),
        (12, 24, EdgeKind::Jump),
        (16, 20, EdgeKind::Fallthrough),
        (20, 24, EdgeKind::Fallthrough),
        (24, 28, EdgeKind::Fallthrough),
    ] {
        records.push(FunctionRecord::Edge {
            from,
            target: Some(target),
            relation,
            external: false,
        });
    }
    records.push(FunctionRecord::Edge {
        from: 28,
        target: None,
        relation: EdgeKind::Return,
        external: true,
    });
    for site in [4, 16, 24] {
        records.push(FunctionRecord::MemoryAccess {
            offset: site,
            access: if site == 24 {
                MemoryKind::Store
            } else {
                MemoryKind::Load
            },
            address: number(0x20000),
            width: 4,
            value: None,
            relocation: None,
        });
    }
    let facts = Facts::<oer_portable_values_address_space::Section>::new(
        &records,
        &mut Work::new(u64::MAX),
    )
    .expect("facts");
    let mut reads = ReadUsesEvaluator::new(&facts);
    reads
        .analyze(
            None,
            &Decoder,
            &mut |_, _, _| Ok(true),
            &|_| None,
            &mut Work::new(u64::MAX),
        )
        .expect("reads");
    for (site, forced) in [(4, 1), (16, 2)] {
        assert_eq!(
            reads
                .reads(
                    oer_portable_values_address_space::Address::new(site),
                    &number(0x20000),
                    Width::Word,
                    MemoryKind::Load,
                    &mut Work::new(u64::MAX)
                )
                .expect("read")
                .preserved,
            !forced
        );
    }
    let mut provenance = StoredProvenanceEvaluator::new(&facts);
    provenance
        .analyze(None, &Decoder, &|_| None, &mut Work::new(u64::MAX))
        .expect("provenance");
    assert!(!provenance.work_limited());
    let stored = provenance
        .stored(
            oer_portable_values_address_space::Address::new(24),
            &number(0x20000),
            Width::Word,
            None,
            &mut Work::new(u64::MAX),
        )
        .expect("store");
    assert_eq!(
        stored,
        [
            StoredBits {
                low: 0,
                width: 2,
                source: StoredBitsSource::Unknown
            },
            StoredBits {
                low: 2,
                width: 30,
                source: StoredBitsSource::Load {
                    address: Some(0x20000),
                    width: 4,
                    low: 2,
                    same_word: true
                }
            }
        ]
    );
    assert_eq!(
        write_mask(Width::Word, &stored),
        Some(RegisterMask {
            kind: RegisterMaskKind::WriteReplacement,
            bits: 3
        })
    );
}

#[test]
fn a_write_replaces_the_bits_of_its_width_that_it_does_not_copy() {
    let copied = |low: u8, width: u8| StoredBits {
        low,
        width,
        source: StoredBitsSource::Load {
            address: Some(0x20000),
            width: 4,
            low,
            same_word: true,
        },
    };
    let replaced = |bits: u32| {
        Some(RegisterMask {
            kind: RegisterMaskKind::WriteReplacement,
            bits,
        })
    };
    assert_eq!(write_mask(Width::Byte, &[copied(4, 4)]), replaced(0x0f));
    assert_eq!(write_mask(Width::Half, &[copied(8, 8)]), replaced(0x00ff));
    assert_eq!(write_mask(Width::Word, &[copied(16, 16)]), replaced(0xffff));
    // Bits copied above the write's width preserve nothing it writes.
    assert_eq!(write_mask(Width::Byte, &[copied(8, 8)]), None);
}

#[test]
fn audit_stack_collection_preserves_live_maps_and_shared_roots() {
    {
        let records = graph(2);
        let facts = Facts::<oer_portable_values_address_space::Section>::new(
            &records,
            &mut Work::new(u64::MAX),
        )
        .unwrap();
        let mut reads = FlowEngine::<Reads>::new(facts.expressions());
        reads
            .prepare(&Decoder, &mut |_, _, _| Ok(false), &mut Work::new(u64::MAX))
            .unwrap();
        let mut roots = Vec::new();
        let mut stack = 0;
        for value in 0..300 {
            stack = reads
                .store_byte(
                    stack,
                    -8,
                    ReadCell::constant(value),
                    &mut Work::new(u64::MAX),
                )
                .unwrap();
            if value == 100 || value == 200 {
                roots.push(stack);
            }
        }
        let before = roots
            .iter()
            .map(|&id| {
                reads
                    .stacks
                    .values(id)
                    .unwrap()
                    .iter()
                    .map(|s| (s.offset, s.cell))
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        for (id, root) in [roots[0], roots[1], roots[0]].into_iter().enumerate() {
            let mut state = ReadState::entry();
            state.slots = root;
            reads.nodes[id].input = Some(state);
        }
        let old = reads.stacks.entries.len();
        reads.audit_stack_gc_at = 0;
        reads
            .compact_audit_stacks(&mut Work::new(u64::MAX))
            .unwrap();
        assert_eq!(
            reads.stacks.entries.len(),
            old,
            "ordinary #317 state is unchanged"
        );
        reads.audit_results = true;
        reads
            .compact_audit_stacks(&mut Work::new(u64::MAX))
            .unwrap();
        assert!(reads.stacks.entries.len() < old);
        for (id, expected) in [(0, &before[0]), (1, &before[1]), (2, &before[0])] {
            let root = reads.nodes[id].input.unwrap().slots;
            let values = reads
                .stacks
                .values(root)
                .unwrap()
                .iter()
                .map(|s| (s.offset, s.cell))
                .collect::<Vec<_>>();
            assert_eq!(&values, expected);
        }
        assert_eq!(
            reads.nodes[0].input.unwrap().slots,
            reads.nodes[2].input.unwrap().slots
        );
        let erased = reads
            .store_byte(
                reads.nodes[0].input.unwrap().slots,
                -8,
                ReadCell::default(),
                &mut Work::new(u64::MAX),
            )
            .unwrap();
        assert!(
            reads.stacks.values(erased).unwrap().is_empty(),
            "unknown overwrites erase an earlier tracked byte"
        );
    }
}

/// `lui sp, 0x1`; `lw t1, 0(t0)`; `sw t1, 0(sp)`; `ret`, by their first
/// byte: a store through `sp` whose address is no stack slot.
struct SpDecoder;
impl FunctionDecoder for SpDecoder {
    fn decode(&self, _bytes: &[u8]) -> Option<DecodedOp> {
        None
    }
    fn reference(
        &self,
        _relocation: &FunctionRelocation,
        _all: &[FunctionRelocation],
        _section: u32,
        _c: &mut Work,
    ) -> Result<NormalizedReference> {
        Err(read_invariant())
    }
}
impl FunctionSemantics for SpDecoder {
    fn lift(&self, bytes: &[u8]) -> Lifted {
        Lifted::one(match bytes.first() {
            Some(10) => SemanticOp::Upper {
                dest: Reg::SP,
                value: 0x1000,
                pc_relative: false,
            },
            Some(1) => SemanticOp::Memory {
                kind: MemoryKind::Load,
                base: x(5),
                displacement: 0,
                width: Width::Word,
                dest: Some(x(6)),
                source: None,
                signed: false,
                swap: false,
            },
            Some(11) => SemanticOp::Memory {
                kind: MemoryKind::Store,
                base: Reg::SP,
                displacement: 0,
                width: Width::Word,
                dest: None,
                source: Some(x(6)),
                signed: false,
                swap: false,
            },
            _ => SemanticOp::None,
        })
    }
    fn value_relocation(
        &self,
        _relocation: &FunctionRelocation,
        _operation: SemanticOp,
    ) -> ValueRelocation {
        ValueRelocation::Ignore
    }
}

#[test]
fn a_store_through_sp_off_the_stack_is_a_spill_limit_not_a_store() {
    let mut records = Vec::new();
    for (site, byte) in [(0, 10), (4, 1), (8, 11), (12, 0)] {
        records.push(FunctionRecord::Instruction {
            offset: site,
            bytes: vec![byte],
            decoded: DecodedOp {
                length: 4,
                text: String::new(),
                flow: if site == 12 {
                    InstructionFlow::Return { base: Reg::RA }
                } else {
                    InstructionFlow::Next
                },
            },
        });
        records.push(FunctionRecord::Edge {
            from: site,
            target: (site < 12).then_some(site + 4),
            relation: if site == 12 {
                EdgeKind::Return
            } else {
                EdgeKind::Fallthrough
            },
            external: site == 12,
        });
    }
    records.push(FunctionRecord::MemoryAccess {
        offset: 4,
        access: MemoryKind::Load,
        width: 4,
        address: number(0x20000),
        value: None,
        relocation: None,
    });
    let facts = Facts::<oer_portable_values_address_space::Section>::new(
        &records,
        &mut Work::new(u64::MAX),
    )
    .expect("facts");
    let mut reads = ReadUsesEvaluator::new(&facts);
    reads
        .analyze(
            None,
            &SpDecoder,
            &mut |_, _, _| Ok(true),
            &|_| None,
            &mut Work::new(u64::MAX),
        )
        .expect("read domain");
    let result = reads
        .reads(
            oer_portable_values_address_space::Address::new(4),
            &number(0x20000),
            Width::Word,
            MemoryKind::Load,
            &mut Work::new(u64::MAX),
        )
        .expect("read uses");
    assert!(
        result
            .unknown
            .iter()
            .any(|limit| limit.limit == ReadLimitKind::StackSpill),
        "{result:?}"
    );
    assert!(
        !result
            .uses
            .iter()
            .any(|used| matches!(used.sink, ReadSink::Store { .. })),
        "{result:?}"
    );
}

#[test]
fn a_summary_s_entry_sources_are_the_argument_registers() {
    use super::domain::{Domain, Reads};
    for register in Reg::every() {
        assert_eq!(
            <Reads as Domain>::entry_source(register, true),
            (10..18).contains(&register.number()),
            "{register:?}"
        );
        assert!(!<Reads as Domain>::entry_source(register, false));
    }
}
