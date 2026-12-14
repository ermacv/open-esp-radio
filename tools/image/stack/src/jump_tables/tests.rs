use super::*;
use crate::tests::at;
use crate::{Function, TableDispatch, TargetSource, Transfer, TransferKind};
use std::collections::BTreeMap;

const TABLE: u32 = 0x2000;
const DISPATCHER: u32 = 0x1000;
const OTHER: u32 = 0x1100;
/// The `lui` that makes the table's address, and the `jr` through it.
const MADE: u32 = DISPATCHER + 4;
const SITE: u32 = DISPATCHER + 20;
const ARMS: [u32; 3] = [DISPATCHER + 24, DISPATCHER + 28, DISPATCHER + 24];

/// How the dispatcher reads the table, and what else its facts hold.
#[derive(Clone, Default)]
struct Dispatcher {
    /// Dispatches at a constant of the sweep's linear facts.
    linear: Vec<TableDispatch>,
    /// The value analysis's exact bases of unresolved dispatches, by site.
    bases: Vec<(u32, u32)>,
    holes: Vec<(u32, Reason)>,
    /// Its transfers: an unresolved one stands for a dispatch whose base
    /// neither knows.
    transfers: Vec<Transfer>,
    /// Whether the value analysis's graph is complete.
    complete: bool,
}

fn linear() -> Dispatcher {
    Dispatcher {
        linear: vec![TableDispatch {
            site: at(SITE),
            table: at(TABLE),
        }],
        complete: true,
        ..Dispatcher::default()
    }
}

fn facts(entry: u32, name: &str, dispatcher: Dispatcher) -> FunctionFacts {
    FunctionFacts {
        function: Function {
            address: oer_tools_analysis_riscv_decode::Address::new(entry),
            size: oer_tools_analysis_riscv_decode::Offset::new(0x40),
            names: vec![name.to_owned()],
            section: oer_tools_analysis_elf::SectionIndex::new(1),
        },
        frame: Some(oer_tools_analysis_riscv_decode::Offset::new(0)),
        source: None,
        observed: None,
        complete: dispatcher.complete,
        expression_limited: false,
        limit_events: [0; 2],
        terminal_recursive_callees: false,
        transfers: dispatcher.transfers,
        code_facts: BTreeMap::new(),
        site_depths: BTreeMap::new(),
        call_arguments: BTreeMap::new(),
        table_bases: dispatcher
            .bases
            .into_iter()
            .map(|(site, base)| (at(site), at(base)))
            .collect(),
        jump_tables: dispatcher.linear,
        unresolved_registers: BTreeMap::new(),
        level_drops: Vec::new(),
        trap_state_writes: Vec::new(),
        float_sites: Vec::new(),
        holes: dispatcher
            .holes
            .into_iter()
            .map(|(site, reason)| (at(site), reason))
            .collect(),
        alternate_links: Vec::new(),
        alternate_return: None,
        keeps_sp: false,
        edges: Vec::new(),
    }
}

fn analysis(dispatcher: Dispatcher) -> Analysis {
    Analysis {
        traps: Default::default(),
        functions: BTreeMap::from([
            (at(DISPATCHER), facts(DISPATCHER, "dispatcher", dispatcher)),
            (at(OTHER), facts(OTHER, "other", linear())),
        ]),
        code: Vec::new(),
        summaries: BTreeSet::new(),
    }
}

fn view(words: Option<Vec<u32>>, made: Vec<(u32, u32)>) -> View {
    View {
        tables: vec![Table {
            start: at(TABLE),
            words,
        }],
        made: made
            .into_iter()
            .map(|(site, value)| (at(site), at(value)))
            .collect(),
    }
}

fn arms() -> View {
    view(Some(ARMS.to_vec()), vec![(MADE, TABLE)])
}

/// The one refusal's detail, or none.
fn refused(view: &View, analysis: &Analysis) -> Option<String> {
    let resolutions = resolutions(view, analysis);
    let refused = resolutions.refused_bounds();
    assert!(refused.len() <= 1);
    refused.first().map(|refused| {
        assert_eq!(refused.at, at(0));
        assert_eq!(refused.reason, Reason::JumpTable);
        refused.detail.clone()
    })
}

#[test]
fn a_table_its_function_dispatches_through_at_a_constant_is_accepted() {
    // The table's own words make addresses too: none lies in the table.
    let made = vec![(MADE, TABLE), (TABLE, ARMS[0]), (TABLE + 4, ARMS[1])];
    let view = view(Some(ARMS.to_vec()), made);
    assert_eq!(refused(&view, &analysis(linear())), None);
}

#[test]
fn a_hoisted_base_the_value_analysis_knows_exactly_is_accepted() {
    // The address is made before a loop and dispatched through after a
    // merge: the sweep's linear facts lose it, the value analysis does not.
    // A graph the value analysis leaves open (an `sp` it cannot follow) is
    // no reason.
    let hoisted = Dispatcher {
        bases: vec![(SITE, TABLE)],
        ..Dispatcher::default()
    };
    assert_eq!(refused(&arms(), &analysis(hoisted)), None);
}

#[test]
fn a_table_whose_words_are_not_read_only_is_refused() {
    let view = view(None, vec![(MADE, TABLE)]);
    let detail = refused(&view, &analysis(linear())).unwrap();
    assert!(
        detail.contains("not the image's read-only words"),
        "{detail}"
    );
}

#[test]
fn a_word_in_no_function_is_refused() {
    let view = view(Some(vec![ARMS[0], 0x9000]), vec![(MADE, TABLE)]);
    let detail = refused(&view, &analysis(linear())).unwrap();
    assert!(detail.contains("not in one function"), "{detail}");
    assert!(detail.contains("no function"), "{detail}");
}

#[test]
fn words_in_two_functions_are_refused() {
    let view = view(Some(vec![ARMS[0], OTHER + 8]), vec![(MADE, TABLE)]);
    let detail = refused(&view, &analysis(linear())).unwrap();
    assert!(detail.contains("`dispatcher`, `other`"), "{detail}");
}

#[test]
fn a_table_without_words_is_refused() {
    let view = view(Some(Vec::new()), Vec::new());
    let detail = refused(&view, &analysis(linear())).unwrap();
    assert!(detail.contains("in none"), "{detail}");
}

#[test]
fn an_address_made_in_another_function_is_refused() {
    // The other function makes the address of the table's second word.
    let made = vec![(MADE, TABLE), (OTHER + 4, TABLE + 4)];
    let view = view(Some(ARMS.to_vec()), made);
    let detail = refused(&view, &analysis(linear())).unwrap();
    assert!(
        detail.contains(&format!(
            "made at {:#010x}, outside `dispatcher`",
            OTHER + 4
        )),
        "{detail}"
    );
}

#[test]
fn an_address_made_in_data_is_refused() {
    let view = view(Some(ARMS.to_vec()), vec![(MADE, TABLE), (0x3000, TABLE)]);
    let detail = refused(&view, &analysis(linear())).unwrap();
    assert!(
        detail.contains("made at 0x00003000, outside `dispatcher`"),
        "{detail}"
    );
}

#[test]
fn an_instruction_the_sweep_does_not_read_is_refused() {
    for reason in [
        Reason::Undecoded,
        Reason::OutsideSet {
            needs: Default::default(),
        },
    ] {
        let unread = Dispatcher {
            holes: vec![(DISPATCHER + 12, reason)],
            ..linear()
        };
        let detail = refused(&arms(), &analysis(unread)).unwrap();
        assert!(
            detail
                .contains("the sweep of `dispatcher` does not read the instruction at 0x0000100c"),
            "{detail}"
        );
    }
    // A hole of another kind leaves the sweep whole.
    let jump = Dispatcher {
        holes: vec![(DISPATCHER + 12, Reason::IndirectJump)],
        ..linear()
    };
    assert_eq!(refused(&arms(), &analysis(jump)), None);
}

#[test]
fn a_table_its_function_never_dispatches_through_is_refused() {
    let none = Dispatcher {
        complete: true,
        ..Dispatcher::default()
    };
    let detail = refused(&arms(), &analysis(none)).unwrap();
    assert!(
        detail.contains("`dispatcher` has no dispatch through it"),
        "{detail}"
    );
    // A dispatch through another table, or at another base, does not
    // answer for this one.
    let elsewhere = Dispatcher {
        linear: vec![TableDispatch {
            site: at(SITE),
            table: at(TABLE + 0x100),
        }],
        bases: vec![(SITE + 4, TABLE + 4)],
        ..Dispatcher::default()
    };
    assert!(refused(&arms(), &analysis(elsewhere)).is_some());
}

#[test]
fn an_address_one_word_past_the_table_is_not_the_table_s() {
    // Data right after the table, made by another function and by data: it
    // is no word of the table.
    let past = TABLE + 4 * ARMS.len() as u32;
    let made = vec![(MADE, TABLE), (OTHER + 4, past), (0x3000, past)];
    assert_eq!(
        refused(&view(Some(ARMS.to_vec()), made), &analysis(linear())),
        None
    );
}

/// An unresolved transfer at the dispatch's site, of `kind` through a
/// target from `source`.
fn unresolved(kind: TransferKind, source: TargetSource) -> Transfer {
    Transfer {
        site: at(SITE),
        target: None,
        kind,
        source: Some(source),
        table: None,
        load: None,
    }
}

#[test]
fn an_unresolved_jump_through_a_loaded_word_is_a_hole_of_its_own_not_the_table_s() {
    // The entry's address carried through a stack slot with an unknown
    // index: neither the sweep nor the value analysis knows the base, and
    // the jump stays unresolved.
    let carried = Dispatcher {
        transfers: vec![unresolved(TransferKind::Tail, TargetSource::Memory)],
        ..Dispatcher::default()
    };
    assert_eq!(refused(&arms(), &analysis(carried)), None);
    // A call through a loaded word, or a jump through another register or a
    // stack slot, is no dispatch through a table.
    for (kind, source) in [
        (TransferKind::Call, TargetSource::Memory),
        (TransferKind::Tail, TargetSource::Register),
        (TransferKind::Tail, TargetSource::StackSlot),
    ] {
        let other = Dispatcher {
            transfers: vec![unresolved(kind, source)],
            ..Dispatcher::default()
        };
        let detail = refused(&arms(), &analysis(other)).unwrap();
        assert!(
            detail.contains("nor an unresolved jump through a loaded word"),
            "{detail}"
        );
    }
}

#[test]
fn a_resolved_jump_through_a_loaded_word_does_not_stand_for_the_table_s_dispatch() {
    // The jump's target is known: it is no hole, so it cannot be the
    // dispatch whose base neither the sweep nor the value analysis knows.
    let resolved = Dispatcher {
        transfers: vec![Transfer {
            target: Some(at(ARMS[0])),
            ..unresolved(TransferKind::Tail, TargetSource::Memory)
        }],
        ..Dispatcher::default()
    };
    let detail = refused(&arms(), &analysis(resolved)).unwrap();
    assert!(
        detail.contains("nor an unresolved jump through a loaded word"),
        "{detail}"
    );
}
