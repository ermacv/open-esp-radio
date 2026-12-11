use super::*;
use crate::{Function, TableDispatch};

const TABLE: u32 = 0x2000;
const DISPATCHER: u32 = 0x1000;
const OTHER: u32 = 0x1100;
/// The `lui` that makes the table's address, and the `jr` after it.
const MADE: u32 = DISPATCHER + 4;
const SITE: u32 = DISPATCHER + 20;
const ARMS: [u32; 3] = [DISPATCHER + 24, DISPATCHER + 28, DISPATCHER + 24];

fn facts(entry: u32, name: &str, complete: bool, jump_tables: Vec<TableDispatch>) -> FunctionFacts {
    FunctionFacts {
        function: Function {
            address: entry,
            size: 0x40,
            names: vec![name.to_owned()],
            section: 1,
        },
        frame: Some(0),
        source: None,
        observed: None,
        complete,
        expression_limited: false,
        limit_events: [0; 2],
        terminal_recursive_callees: false,
        transfers: Vec::new(),
        code_facts: BTreeMap::new(),
        site_depths: BTreeMap::new(),
        call_arguments: BTreeMap::new(),
        table_bases: BTreeMap::new(),
        jump_tables,
        unresolved_registers: BTreeMap::new(),
        level_drops: Vec::new(),
        trap_state_writes: Vec::new(),
        float_sites: Vec::new(),
        holes: Vec::new(),
        alternate_links: Vec::new(),
        alternate_return: None,
        keeps_sp: false,
    }
}

fn analysis(complete: bool, dispatches: Vec<TableDispatch>) -> Analysis {
    Analysis {
        traps: Default::default(),
        functions: BTreeMap::from([
            (
                DISPATCHER,
                facts(DISPATCHER, "dispatcher", complete, dispatches),
            ),
            (OTHER, facts(OTHER, "other", true, Vec::new())),
        ]),
        code: Vec::new(),
        summaries: BTreeSet::new(),
    }
}

fn dispatched() -> Vec<TableDispatch> {
    vec![TableDispatch {
        site: SITE,
        table: TABLE,
        made: MADE,
    }]
}

fn view(words: Option<Vec<u32>>, made: Vec<(u32, u32)>) -> View {
    View {
        tables: vec![Table {
            start: TABLE,
            words,
        }],
        made,
    }
}

/// The one refusal's detail, or none.
fn refused(view: &View, analysis: &Analysis) -> Option<String> {
    let resolutions = resolutions(view, analysis);
    let refused = resolutions.refused_bounds();
    assert!(refused.len() <= 1);
    refused.first().map(|refused| {
        assert_eq!(refused.at, TABLE);
        assert_eq!(refused.reason, Reason::JumpTable);
        refused.detail.clone()
    })
}

#[test]
fn a_table_read_by_its_own_function_s_resolved_dispatch_is_accepted() {
    // The table's own words make addresses too: none lies in the table.
    let made = vec![(MADE, TABLE), (TABLE, ARMS[0]), (TABLE + 4, ARMS[1])];
    let view = view(Some(ARMS.to_vec()), made);
    assert_eq!(refused(&view, &analysis(true, dispatched())), None);
}

#[test]
fn a_table_whose_words_are_not_read_only_is_refused() {
    let view = view(None, vec![(MADE, TABLE)]);
    let detail = refused(&view, &analysis(true, dispatched())).unwrap();
    assert!(
        detail.contains("not the image's read-only words"),
        "{detail}"
    );
}

#[test]
fn a_word_in_no_function_is_refused() {
    let view = view(Some(vec![ARMS[0], 0x9000]), vec![(MADE, TABLE)]);
    let detail = refused(&view, &analysis(true, dispatched())).unwrap();
    assert!(detail.contains("not in one function"), "{detail}");
    assert!(detail.contains("no function"), "{detail}");
}

#[test]
fn words_in_two_functions_are_refused() {
    let view = view(Some(vec![ARMS[0], OTHER + 8]), vec![(MADE, TABLE)]);
    let detail = refused(&view, &analysis(true, dispatched())).unwrap();
    assert!(detail.contains("`dispatcher`, `other`"), "{detail}");
}

#[test]
fn a_table_without_words_is_refused() {
    let view = view(Some(Vec::new()), Vec::new());
    let detail = refused(&view, &analysis(true, dispatched())).unwrap();
    assert!(detail.contains("in none"), "{detail}");
}

#[test]
fn an_address_made_in_another_function_is_refused() {
    // The other function makes the address of the table's second word.
    let made = vec![(MADE, TABLE), (OTHER + 4, TABLE + 4)];
    let view = view(Some(ARMS.to_vec()), made);
    let detail = refused(&view, &analysis(true, dispatched())).unwrap();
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
    let detail = refused(&view, &analysis(true, dispatched())).unwrap();
    assert!(
        detail.contains("made at 0x00003000, outside `dispatcher`"),
        "{detail}"
    );
}

#[test]
fn an_incomplete_graph_is_refused() {
    let view = view(Some(ARMS.to_vec()), vec![(MADE, TABLE)]);
    let detail = refused(&view, &analysis(false, dispatched())).unwrap();
    assert!(
        detail.contains("of `dispatcher` is not complete"),
        "{detail}"
    );
}

#[test]
fn an_address_made_with_no_resolved_dispatch_after_it_is_refused() {
    // A second making site in the function, whose value the sweep follows
    // to no dispatch: it may leave in a register.
    let made = vec![(MADE, TABLE), (DISPATCHER + 32, TABLE)];
    let detail = refused(
        &view(Some(ARMS.to_vec()), made),
        &analysis(true, dispatched()),
    )
    .unwrap();
    assert!(
        detail.contains(&format!(
            "made at {:#010x} is followed by no dispatch",
            DISPATCHER + 32
        )),
        "{detail}"
    );
    // A dispatch of another table does not answer for this one.
    let elsewhere = vec![TableDispatch {
        table: TABLE + 0x100,
        ..dispatched()[0]
    }];
    let view = view(Some(ARMS.to_vec()), vec![(MADE, TABLE)]);
    assert!(refused(&view, &analysis(true, elsewhere)).is_some());
}
