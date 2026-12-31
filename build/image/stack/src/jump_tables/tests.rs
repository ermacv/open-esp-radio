use super::*;
use crate::tests::at;
use crate::{Function, TargetSource, Transfer, TransferKind};
use std::collections::BTreeMap;

const TABLE: u32 = 0x2000;
const DISPATCHER: u32 = 0x1000;
const OTHER: u32 = 0x1100;
/// The `lui` that makes the table's address, and the `jr` through it.
const MADE: u32 = DISPATCHER + 4;
const SITE: u32 = DISPATCHER + 20;
const ARMS: [u32; 3] = [DISPATCHER + 24, DISPATCHER + 28, DISPATCHER + 24];

/// What the dispatcher's facts hold.
#[derive(Clone, Default)]
struct Dispatcher {
    holes: Vec<(u32, Reason)>,
    transfers: Vec<Transfer>,
}

fn facts(entry: u32, name: &str, dispatcher: Dispatcher) -> FunctionFacts {
    FunctionFacts {
        function: Function {
            address: oer_portable_values_address_space::Address::new(entry),
            size: oer_portable_values_address_space::Offset::new(0x40),
            names: vec![name.to_owned()],
            section: oer_analysis_elf::SectionIndex::new(1),
        },
        frame: Some(oer_portable_values_address_space::Offset::new(0)),
        source: None,
        observed: None,
        complete: true,
        expression_limited: false,
        limit_events: [0; 2],
        terminal_recursive_callees: false,
        transfers: dispatcher.transfers,
        code_facts: BTreeMap::new(),
        site_depths: BTreeMap::new(),
        call_arguments: BTreeMap::new(),
        stretch_arguments: BTreeMap::new(),
        unresolved_registers: BTreeMap::new(),
        level_drops: Vec::new(),
        trap_state_writes: Vec::new(),
        float_sites: Vec::new(),
        calls_to_trap: Vec::new(),
        holes: dispatcher
            .holes
            .into_iter()
            .map(|(site, reason)| (at(site), reason))
            .collect(),
        alternate_links: Vec::new(),
        alternate_return: None,
        keeps_sp: false,
        edges: Vec::new(),
        polls: Vec::new(),
    }
}

fn analysis(dispatcher: Dispatcher) -> Analysis {
    Analysis {
        traps: Default::default(),
        functions: BTreeMap::from([
            (at(DISPATCHER), facts(DISPATCHER, "dispatcher", dispatcher)),
            (at(OTHER), facts(OTHER, "other", Dispatcher::default())),
        ]),
        code: Vec::new(),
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
        assert_eq!(refused.at, crate::Place::Image);
        assert_eq!(refused.reason, Reason::JumpTable);
        refused.detail.clone()
    })
}

#[test]
fn a_table_of_one_function_is_accepted_whatever_reads_it() {
    // The table's own words make addresses too: none lies in the table.
    let made = vec![(MADE, TABLE), (TABLE, ARMS[0]), (TABLE + 4, ARMS[1])];
    let view = view(Some(ARMS.to_vec()), made);
    assert_eq!(refused(&view, &analysis(Dispatcher::default())), None);
}

/// A region that begins with a table has its address: the region's bound is no address of the table.
/// The same address by the table's own label, or by no name, is.
#[test]
fn a_layouts_bound_makes_no_address_of_the_table_that_lies_there() {
    use oer_analysis_elf::{SectionIndex, SymbolIndex, SymbolKind};
    let symbol = |name, section: Option<SectionIndex>| LinkedSymbol {
        index: SymbolIndex::new(1),
        name,
        address: TABLE.into(),
        size: 0,
        kind: SymbolKind::Unknown,
        defined: true,
        global: section.is_none(),
        weak: false,
        section,
    };
    let bound = symbol("__runtime_critical_data_start", None);
    let label = symbol(".LJTI0_0", Some(SectionIndex::new(2)));
    assert!(!makes_an_address(Role::AbsoluteHigh, Some(&bound)));
    assert!(makes_an_address(Role::AbsoluteHigh, Some(&label)));
    assert!(makes_an_address(Role::AbsoluteHigh, None));
    assert!(!makes_an_address(Role::AbsoluteLow, Some(&label)));
}

#[test]
fn a_table_whose_words_are_not_read_only_is_refused() {
    let view = view(None, vec![(MADE, TABLE)]);
    let detail = refused(&view, &analysis(Dispatcher::default())).unwrap();
    assert!(
        detail.contains("not the image's read-only words"),
        "{detail}"
    );
}

#[test]
fn a_word_in_no_function_is_refused() {
    let view = view(Some(vec![ARMS[0], 0x9000]), vec![(MADE, TABLE)]);
    let detail = refused(&view, &analysis(Dispatcher::default())).unwrap();
    assert!(detail.contains("not in one function"), "{detail}");
    assert!(detail.contains("no function"), "{detail}");
}

#[test]
fn words_in_two_functions_are_refused() {
    let view = view(Some(vec![ARMS[0], OTHER + 8]), vec![(MADE, TABLE)]);
    let detail = refused(&view, &analysis(Dispatcher::default())).unwrap();
    assert!(detail.contains("`dispatcher`, `other`"), "{detail}");
}

#[test]
fn a_table_without_words_is_refused() {
    let view = view(Some(Vec::new()), Vec::new());
    let detail = refused(&view, &analysis(Dispatcher::default())).unwrap();
    assert!(detail.contains("in none"), "{detail}");
}

#[test]
fn an_address_made_in_another_function_is_refused() {
    // The other function makes the address of the table's second word.
    let made = vec![(MADE, TABLE), (OTHER + 4, TABLE + 4)];
    let view = view(Some(ARMS.to_vec()), made);
    let detail = refused(&view, &analysis(Dispatcher::default())).unwrap();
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
    let detail = refused(&view, &analysis(Dispatcher::default())).unwrap();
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
            ..Dispatcher::default()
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
        ..Dispatcher::default()
    };
    assert_eq!(refused(&arms(), &analysis(jump)), None);
}

#[test]
fn an_address_one_word_past_the_table_is_not_the_table_s() {
    // Data right after the table, made by another function and by data: it
    // is no word of the table.
    let past = TABLE + 4 * ARMS.len() as u32;
    let made = vec![(MADE, TABLE), (OTHER + 4, past), (0x3000, past)];
    assert_eq!(
        refused(
            &view(Some(ARMS.to_vec()), made),
            &analysis(Dispatcher::default())
        ),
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
fn a_function_with_a_table_of_its_own_may_leave_its_plain_jump_open() {
    let open = |source| Dispatcher {
        transfers: vec![unresolved(TransferKind::Tail, source)],
        ..Dispatcher::default()
    };
    let own = BTreeSet::from([at(SITE)]);
    // Whatever holds the arm's address: which instructions the compiler reads
    // the table with is its choice.
    for source in [
        TargetSource::Memory,
        TargetSource::Register,
        TargetSource::StackSlot,
    ] {
        assert_eq!(switches(&arms(), &analysis(open(source))), own);
    }
    // A jump that links is a call, and a resolved one is not open.
    let call = Dispatcher {
        transfers: vec![unresolved(TransferKind::Call, TargetSource::Memory)],
        ..Dispatcher::default()
    };
    assert!(switches(&arms(), &analysis(call)).is_empty());
    let resolved = Dispatcher {
        transfers: vec![Transfer {
            target: Some(at(ARMS[0])),
            ..unresolved(TransferKind::Tail, TargetSource::Memory)
        }],
        ..Dispatcher::default()
    };
    assert!(switches(&arms(), &analysis(resolved)).is_empty());
    // A table whose address the function never makes, or one that fails its
    // check, gives no `match`.
    let open = analysis(open(TargetSource::Memory));
    assert!(switches(&view(Some(ARMS.to_vec()), Vec::new()), &open).is_empty());
    let elsewhere = view(Some(vec![ARMS[0], OTHER + 8]), vec![(MADE, TABLE)]);
    assert!(switches(&elsewhere, &open).is_empty());
}
