use super::*;
use crate::tests::at;

fn observation(records: &[FunctionRecord]) -> Observation {
    let mut observer = Observer {
        deepest: 0,
        shallowest: 0,
        dynamic: None,
        expression_limited: false,
        unexpanded: Vec::new(),
        site_depths: BTreeMap::new(),
        site_registers: BTreeMap::new(),
        loads: BTreeMap::new(),
        transfers: Vec::new(),
        predecessors: BTreeMap::new(),
        edges: Vec::new(),
        open_graph: OpenGraph::default(),
    };
    for record in records {
        observer.record(record, &mut Work::new(u64::MAX)).unwrap();
    }
    Observation {
        depth: Some(Offset::new(0)),
        complete: false,
        keeps_sp: false,
        expression_limited: observer.expression_limited,
        limit_events: [0; 2],
        resolved: observer.transfers,
        local_jumps: observer.unexpanded,
        site_depths: observer.site_depths,
        site_registers: observer.site_registers,
        loads: observer.loads,
        predecessors: observer.predecessors,
        edges: observer.edges,
        jumps_known: false,
        jumps_known_or_blind: false,
        open_graph: observer.open_graph,
    }
}

fn edge(from: u64, target: Option<u64>, relation: EdgeKind, external: bool) -> FunctionRecord {
    FunctionRecord::Edge {
        from,
        target,
        relation,
        external,
    }
}

#[test]
fn expression_limit_is_retained_by_the_stack_observer() {
    let records = [FunctionRecord::SemanticGap {
        offset: 0x1000,
        reason: SemanticGapReason::ExpressionLimit,
    }];
    let observed = observation(&records);
    assert!(observed.expression_limited);
    assert!(!observation(&[]).expression_limited);
}

#[test]
fn closed_graph_keeps_the_shared_contract_for_every_edge_and_gap() {
    for relation in [
        EdgeKind::Taken,
        EdgeKind::Fallthrough,
        EdgeKind::Jump,
        EdgeKind::Call,
        EdgeKind::PossibleContinuation,
        EdgeKind::Indirect,
        EdgeKind::Return,
        EdgeKind::Trap,
        EdgeKind::Stop,
        EdgeKind::Conflict,
    ] {
        for target in [None, Some(0x1010)] {
            for external in [false, true] {
                let record = edge(0x1000, target, relation, external);
                assert_eq!(
                    observation(std::slice::from_ref(&record))
                        .open_graph
                        .closed(),
                    oer_analysis_riscv_analysis::closes_local_graph(&record),
                    "{record:?}",
                );
            }
        }
    }
    for reason in [
        GapReason::Unvisited,
        GapReason::UnsupportedInstruction,
        GapReason::ConflictingBoundary,
        GapReason::DeclaredData,
    ] {
        let record = FunctionRecord::Gap {
            start: 0x1000,
            length: 4,
            reason,
        };
        assert_eq!(
            observation(std::slice::from_ref(&record))
                .open_graph
                .closed(),
            oer_analysis_riscv_analysis::closes_local_graph(&record),
        );
    }
    assert!(observation(&[]).open_graph.closed());
    assert!(!observation(&[]).closed_except(at(0x1000)));
}

#[test]
fn continuations_must_be_local_and_conflicts_and_stops_always_stay_open() {
    for relation in [EdgeKind::Fallthrough, EdgeKind::PossibleContinuation] {
        assert!(
            observation(&[edge(0x1000, Some(0x1010), relation, false)])
                .open_graph
                .closed()
        );
        assert!(
            !observation(&[edge(0x1000, Some(0x1010), relation, true)])
                .open_graph
                .closed()
        );
    }
    for relation in [EdgeKind::Conflict, EdgeKind::Stop] {
        for target in [None, Some(0x1010)] {
            for external in [false, true] {
                assert!(
                    !observation(&[edge(0x1000, target, relation, external)])
                        .open_graph
                        .closed()
                );
            }
        }
    }
    assert!(
        observation(&[edge(0x1000, None, EdgeKind::Call, true)])
            .open_graph
            .closed()
    );
}

#[test]
fn closed_except_requires_only_the_external_unresolved_indirect_exit() {
    let exit = edge(0x1000, None, EdgeKind::Indirect, true);
    let observed = observation(&[exit.clone(), exit.clone()]);
    assert!(observed.open_graph.exits());
    assert!(!observed.open_graph.closed());
    assert!(observed.closed_except(at(0x1000)));
    assert!(!observed.closed_except(at(0x1004)));
    for other in [
        edge(0x1004, None, EdgeKind::Indirect, true),
        edge(0x1000, None, EdgeKind::Indirect, false),
        edge(0x1000, None, EdgeKind::Conflict, true),
        edge(0x1000, None, EdgeKind::Stop, true),
        edge(0x1000, Some(0x1010), EdgeKind::Indirect, false),
        FunctionRecord::Gap {
            start: 0x1000,
            length: 4,
            reason: GapReason::UnsupportedInstruction,
        },
    ] {
        for records in [[exit.clone(), other.clone()], [other.clone(), exit.clone()]] {
            let observed = observation(&records);
            assert!(!observed.open_graph.closed());
            assert!(!observed.closed_except(at(0x1000)), "{records:?}");
            // A second jump of which nothing is known is such a one too, and one into the function is an edge.
            let blind = edge(0x1004, None, EdgeKind::Indirect, true);
            let inside = edge(0x1000, Some(0x1010), EdgeKind::Indirect, false);
            assert_eq!(
                observed.open_graph.exits(),
                records.contains(&blind) || records.contains(&inside),
                "{records:?}"
            );
        }
    }
    let mut observed = observed;
    observed.open_graph.whole = true;
    assert!(!observed.open_graph.exits());
    assert!(!observed.open_graph.closed());
    assert!(!observed.closed_except(at(0x1000)));
}
