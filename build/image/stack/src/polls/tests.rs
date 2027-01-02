//! Tests of the loops that read one address, over linked functions of a few
//! instructions.

use super::*;
use crate::tests::{RET, Symbol, TEXT, analyze, at, call, executable, labelled};

const A0: u32 = 10;
const A1: u32 = 11;
const A2: u32 = 12;
const A3: u32 = 13;
const A4: u32 = 14;
const S1: u32 = 9;
const SP: u32 = 2;
const NOP: u32 = 0b001_0011;

/// `lw rd, offset(rs)`.
fn load(rd: u32, offset: u32, rs: u32) -> u32 {
    offset << 20 | rs << 15 | 0b010 << 12 | rd << 7 | 0b000_0011
}

/// `lr.w rd, (rs)`.
fn reserve(rd: u32, rs: u32) -> u32 {
    0b00010 << 27 | rs << 15 | 0b010 << 12 | rd << 7 | 0b010_1111
}

/// `sc.w rd, from, (rs)`.
fn conditional(rd: u32, from: u32, rs: u32) -> u32 {
    0b00011 << 27 | from << 20 | rs << 15 | 0b010 << 12 | rd << 7 | 0b010_1111
}

/// `addi rd, rs, value`.
fn add(rd: u32, rs: u32, value: i32) -> u32 {
    (value.cast_unsigned() & 0xfff) << 20 | rs << 15 | rd << 7 | 0b001_0011
}

/// `andi rd, rs, value`.
fn and(rd: u32, rs: u32, value: u32) -> u32 {
    value << 20 | rs << 15 | 0b111 << 12 | rd << 7 | 0b001_0011
}

/// `add rd, zero, rs`: the other encoding of `mv`.
fn copy(rd: u32, rs: u32) -> u32 {
    rs << 20 | rd << 7 | 0b011_0011
}

/// `lui rd, page`.
fn upper(rd: u32, page: u32) -> u32 {
    page << 12 | rd << 7 | 0b011_0111
}

const EQUAL: u32 = 0b000;
const NOT_EQUAL: u32 = 0b001;

/// The branch `kind` of `left` and `right` from the instruction `from` to `to`.
fn branch(kind: u32, left: u32, right: u32, from: u32, to: u32) -> u32 {
    let offset = to.wrapping_sub(from).wrapping_mul(4);
    let bits = |low: u32, count: u32| (offset >> low) & ((1 << count) - 1);
    bits(12, 1) << 31
        | bits(5, 6) << 25
        | right << 20
        | left << 15
        | kind << 12
        | bits(1, 4) << 8
        | bits(11, 1) << 7
        | 0b110_0011
}

/// `csrr rd, mcycle`.
fn cycles(rd: u32) -> u32 {
    0xb00 << 20 | 0b010 << 12 | rd << 7 | 0b111_0011
}

const STORE: u32 = 0x0005_a023; // sw zero, 0(a1)
const FENCE: u32 = 0x0ff0_000f;
const PAUSE: u32 = 0x0100_000f;
const WFI: u32 = 0x1050_0073;

/// The loads of the function of `words` that read one address in a loop: each by its place
/// among them.
fn polls_of(words: &[u32]) -> Vec<(u32, LoadAddress, Turns)> {
    let mut words = words.to_vec();
    words.push(RET);
    let end = TEXT + 4 * u32::try_from(words.len()).expect("a short function");
    let elf = executable(&[
        Symbol {
            name: "wait",
            words,
            frame: None,
        },
        Symbol {
            name: "called",
            words: vec![RET],
            frame: None,
        },
    ]);
    let analysis = analyze(&elf, &[]).expect("the analysis");
    assert!(analysis.functions.contains_key(&at(end)), "the callee");
    analysis
        .functions
        .get(&at(TEXT))
        .expect("the function")
        .polls
        .iter()
        .map(|poll| {
            (
                (poll.site.get() - TEXT) / 4,
                poll.address.clone(),
                poll.turns,
            )
        })
        .collect()
}

fn exact(address: u32) -> LoadAddress {
    LoadAddress::Exact([at(address)].into())
}

#[test]
fn a_load_and_a_branch_wait_at_the_address_that_the_values_give() {
    let known = [
        upper(A1, 0x5_0001),
        load(A0, 0x10, A1),
        branch(NOT_EQUAL, A0, 0, 2, 1),
    ];
    assert_eq!(polls_of(&known), [(1, exact(0x5000_1010), Turns::Wait)]);
    // An argument's address is not told, and the function's own word is.
    let argument = [load(A0, 0, A1), branch(NOT_EQUAL, A0, 0, 1, 0)];
    assert_eq!(polls_of(&argument), [(0, LoadAddress::Unread, Turns::Wait)]);
    let own = [load(A0, 0, SP), branch(NOT_EQUAL, A0, 0, 1, 0)];
    assert_eq!(polls_of(&own), [(0, LoadAddress::Stack, Turns::Wait)]);
    // The address is made anew at each turn.
    let anew = [
        upper(A1, 0x5_0001),
        load(A0, 0x10, A1),
        branch(NOT_EQUAL, A0, 0, 2, 0),
    ];
    assert_eq!(polls_of(&anew), [(1, exact(0x5000_1010), Turns::Wait)]);
}

#[test]
fn a_store_a_fence_a_pause_a_wfi_or_a_call_on_the_way_ends_the_search() {
    let call = call(TEXT + 4, TEXT + 4 * 4);
    for between in [STORE, FENCE, PAUSE, WFI, call] {
        let words = [load(A0, 0, A1), between, branch(NOT_EQUAL, A0, 0, 2, 0)];
        assert_eq!(polls_of(&words), [], "{between:#010x}");
    }
    // One way round without it is enough.
    let one_way = [
        load(A0, 0, A1),
        branch(EQUAL, A0, A2, 1, 0),
        FENCE,
        branch(NOT_EQUAL, A0, 0, 3, 0),
    ];
    assert_eq!(polls_of(&one_way).len(), 1);
}

#[test]
fn a_register_that_moves_by_itself_counts_and_a_clock_does_not() {
    let counted = [
        load(A0, 0, A1),
        add(A2, A2, -1),
        branch(EQUAL, A0, 0, 2, 4),
        branch(NOT_EQUAL, A2, 0, 3, 0),
    ];
    assert_eq!(polls_of(&counted), [(0, LoadAddress::Unread, Turns::Count)]);
    let deadline = [
        load(A0, 0, A1),
        cycles(A2),
        branch(EQUAL, A0, 0, 2, 4),
        branch(NOT_EQUAL, A2, A3, 3, 0),
    ];
    assert_eq!(polls_of(&deadline), [(0, LoadAddress::Unread, Turns::Wait)]);
}

#[test]
fn a_wait_inside_a_loop_that_counts_or_moves_the_address_is_found() {
    let counted = [
        load(A0, 0, A1),
        branch(NOT_EQUAL, A0, 0, 1, 0),
        add(A2, A2, -1),
        branch(NOT_EQUAL, A2, 0, 3, 0),
    ];
    assert_eq!(polls_of(&counted), [(0, LoadAddress::Unread, Turns::Wait)]);
    let moved = [
        load(A0, 0, A1),
        branch(NOT_EQUAL, A0, 0, 1, 0),
        add(A1, A1, 4),
        branch(NOT_EQUAL, A1, A2, 3, 0),
    ];
    assert_eq!(polls_of(&moved), [(0, LoadAddress::Unread, Turns::Wait)]);
    // A walk alone reads another address at every turn, and so does a list's.
    let walk = [
        load(A0, 0, A1),
        add(A1, A1, 4),
        branch(NOT_EQUAL, A0, 0, 2, 0),
    ];
    assert_eq!(polls_of(&walk), []);
    let list = [load(A1, 0, A1), branch(NOT_EQUAL, A1, 0, 1, 0)];
    assert_eq!(polls_of(&list), []);
}

#[test]
fn an_atomic_update_goes_round_only_on_a_change_and_a_lock_waits() {
    for copied in [add(A2, A0, 0), copy(A2, A0)] {
        let update = [
            load(A0, 0, A1),
            copied,
            add(A3, A0, 1),
            reserve(A0, A1),
            branch(NOT_EQUAL, A0, A2, 4, 1),
            conditional(A0, A3, A1),
            branch(NOT_EQUAL, A0, 0, 6, 3),
        ];
        assert_eq!(polls_of(&update), [(3, LoadAddress::Unread, Turns::Change)]);
    }
    let lock = [
        reserve(A0, A1),
        branch(NOT_EQUAL, A0, 0, 1, 0),
        conditional(A0, A3, A1),
        branch(NOT_EQUAL, A0, 0, 3, 0),
    ];
    assert_eq!(polls_of(&lock), [(0, LoadAddress::Unread, Turns::Wait)]);
    // Until the word changes: it stays while two reads agree.
    let until = [copy(A2, A0), load(A0, 0, A1), branch(EQUAL, A0, A2, 2, 0)];
    assert_eq!(polls_of(&until), [(1, LoadAddress::Unread, Turns::Wait)]);
    // The copy is of the value made over, and says nothing of the word.
    let other = [
        copy(A2, A0),
        load(A0, 0, A1),
        add(A0, A0, 1),
        branch(NOT_EQUAL, A0, A2, 3, 0),
    ];
    assert_eq!(polls_of(&other), [(1, LoadAddress::Unread, Turns::Wait)]);
}

/// A loop of two turns, as the compiler lays it: what its end asks is made of a flag that the first
/// turn sets.
#[test]
fn a_loop_that_its_own_constant_ends_counts() {
    let direct = [load(A0, 0, A1), add(A2, 0, 1), branch(EQUAL, A2, 0, 2, 0)];
    assert_eq!(
        polls_of(&direct),
        [(0, LoadAddress::Unread, Turns::CountTo(1))]
    );
    // `DataPlane::link` of one peer: the flag is read before it is set, and the register that
    // the branch compares holds what the loop loads too.
    let read_before = [
        load(A0, 0, A1),
        branch(EQUAL, A0, 0, 1, 3),
        load(A0, 4, A1),
        and(A0, A2, 1),
        add(A2, 0, 1),
        branch(EQUAL, A0, 0, 5, 0),
    ];
    assert_eq!(
        polls_of(&read_before),
        [
            (0, LoadAddress::Unread, Turns::Count),
            (2, LoadAddress::Unread, Turns::Count)
        ]
    );
}

#[test]
fn a_wait_inside_a_loop_of_two_turns_is_found() {
    let words = [
        load(A0, 0, A1),
        branch(EQUAL, A0, 0, 1, 0),
        add(A2, 0, 1),
        branch(EQUAL, A2, 0, 3, 0),
    ];
    assert_eq!(polls_of(&words), [(0, LoadAddress::Unread, Turns::Wait)]);
    // The flag is set before the wait, whose branch asks what was loaded.
    let set_first = [add(A2, 0, 1), load(A0, 0, A1), branch(EQUAL, A0, 0, 2, 0)];
    assert_eq!(
        polls_of(&set_first),
        [(1, LoadAddress::Unread, Turns::Wait)]
    );
}

#[test]
fn a_constant_that_keeps_the_loop_or_that_a_way_round_misses_ends_nothing() {
    // One of the two constants keeps the branch in the loop.
    let kept = [
        load(A0, 0, A1),
        add(A2, 0, 1),
        branch(NOT_EQUAL, A0, 0, 2, 4),
        add(A2, 0, 0),
        branch(EQUAL, A2, 0, 4, 0),
    ];
    assert_eq!(polls_of(&kept), [(0, LoadAddress::Unread, Turns::Wait)]);
    // Whichever of the two is written last.
    let kept = [
        load(A0, 0, A1),
        add(A2, 0, 0),
        branch(NOT_EQUAL, A0, 0, 2, 4),
        add(A2, 0, 1),
        branch(EQUAL, A2, 0, 4, 0),
    ];
    assert_eq!(polls_of(&kept), [(0, LoadAddress::Unread, Turns::Wait)]);
    let missed = [
        load(A0, 0, A1),
        branch(NOT_EQUAL, A0, 0, 1, 3),
        add(A2, 0, 1),
        branch(EQUAL, A2, 0, 3, 0),
    ];
    assert_eq!(polls_of(&missed), [(0, LoadAddress::Unread, Turns::Wait)]);
    // The register gets what the loop loads too.
    let loaded = [
        load(A0, 0, A1),
        add(A2, 0, 1),
        branch(NOT_EQUAL, A0, 0, 2, 4),
        copy(A2, A0),
        branch(EQUAL, A2, 0, 4, 0),
    ];
    assert_eq!(polls_of(&loaded), [(0, LoadAddress::Unread, Turns::Wait)]);
}

/// The first queue of a category's two identifiers, as the compiler lays it
/// (`QueueSet::each_of` of `protocols/ieee80211/core/datapath`, whose two choices of a place are
/// jump tables of eight): the register that counts holds a loaded place in between, so does the one
/// that the end compares, and the bound stands in a third since before the loop. `bound` is the
/// instruction before the loop, `again` the branch behind the place that the stack gave, and
/// `against` the register that the last branch compares the count with.
fn two_turns(bound: u32, again: u32, against: u32) -> [u32; 15] {
    [
        bound,
        add(A2, 0, 0),
        // The loop: a place of two, and what lies there.
        add(A4, A1, 0),
        branch(EQUAL, A0, 0, 3, 5),
        add(A4, A1, 4),
        load(A0, 0, A4),
        // The turns so far, in the register that held the place.
        add(A4, A2, 1),
        branch(EQUAL, A0, 0, 7, 13),
        // A place of two that the frame keeps, in the register that counts.
        branch(EQUAL, A0, A1, 8, 11),
        load(A2, 0x10, SP),
        branch(EQUAL, 0, 0, 10, 12),
        load(A2, 0x14, SP),
        again,
        add(A2, 0, 1),
        branch(NOT_EQUAL, A4, against, 14, 2),
    ]
}

/// The two loads of the frame, by what ends the loop.
fn own_stack(turns: Turns) -> Vec<(u32, LoadAddress, Turns)> {
    [9, 11]
        .map(|site| (site, LoadAddress::Stack, turns))
        .to_vec()
}

#[test]
fn a_loop_counts_where_several_ways_lead_to_its_count_and_its_bound_stands_before_it() {
    let out = branch(NOT_EQUAL, A2, 0, 12, 15);
    let counts = two_turns(add(A3, 0, 2), out, A3);
    assert_eq!(polls_of(&counts), own_stack(Turns::Count));
}

#[test]
fn a_wait_on_its_own_stack_in_such_a_loop_is_found() {
    // It goes round until the frame's word is no longer zero, whatever is counted.
    let until = branch(EQUAL, A2, 0, 12, 2);
    let waits = two_turns(add(A3, 0, 2), until, A3);
    assert_eq!(polls_of(&waits), own_stack(Turns::Wait));
}

#[test]
fn a_bound_from_before_the_loop_ends_it_only_where_it_is_known_and_reached() {
    let out = branch(NOT_EQUAL, A2, 0, 12, 15);
    for (bound, why) in [
        (NOP, "the caller gave it"),
        (load(A3, 0x18, SP), "it was loaded"),
        (add(A3, 0, 1), "the count goes past it"),
    ] {
        let words = two_turns(bound, out, A3);
        assert_eq!(polls_of(&words), own_stack(Turns::Wait), "{why}");
    }
    // One way to the loop sets it and the other brings the caller's.
    let mut one_way = vec![branch(EQUAL, A0, 0, 0, 2)];
    one_way.extend(two_turns(add(A3, 0, 2), out, A3));
    let turns: Vec<_> = polls_of(&one_way)
        .into_iter()
        .map(|(_, _, turns)| turns)
        .collect();
    assert_eq!(turns, [Turns::Wait; 2]);
    // A call before the loop keeps a saved register and no other.
    for (register, turns) in [(S1, Turns::Count), (A3, Turns::Wait)] {
        let mut words = vec![add(register, 0, 2)];
        // Behind the loop's fifteen words, the bound and the function's return.
        let called = call(TEXT + 4, TEXT + 4 * 17);
        words.extend(two_turns(called, out, register));
        let found = polls_of(&words);
        let expected = own_stack(turns)
            .into_iter()
            .map(|(site, address, turns)| (site + 1, address, turns))
            .collect::<Vec<_>>();
        assert_eq!(found, expected, "register {register}");
    }
}

/// A walk of a list by its links, which looks at one word at every turn: what the list says moves it on.
#[test]
fn a_walk_of_a_list_counts_by_its_links() {
    let walk = [
        load(A2, 0, S1),
        load(A0, 0, A1),
        copy(S1, A2),
        branch(NOT_EQUAL, S1, 0, 3, 0),
    ];
    assert_eq!(polls_of(&walk), [(1, LoadAddress::Unread, Turns::Count)]);
}

/// The transmit book's walk of a queue, whose link lies in two octets: whether there is a next one, and which. The link
/// is read only where there is one, and only then the loop goes round, so no turn stands still.
fn by_an_optional_link(asks: u32, meanwhile: u32) -> [u32; 7] {
    [
        copy(S1, A2),
        load(A3, 0, S1),
        branch(EQUAL, A3, 0, 2, 4),
        load(A2, 4, S1),
        load(A0, 0, A1),
        meanwhile,
        branch(asks, A3, 0, 6, 0),
    ]
}

#[test]
fn a_link_that_is_read_where_the_loop_goes_round_alone_moves_it() {
    let walk = by_an_optional_link(NOT_EQUAL, NOP);
    assert_eq!(polls_of(&walk), [(4, LoadAddress::Unread, Turns::Count)]);
}

/// The same loop that goes round where there is no next one waits for one to come, and one whose register was written
/// since it was asked says nothing.
#[test]
fn a_loop_that_goes_round_where_no_link_was_read_waits() {
    for walk in [
        by_an_optional_link(EQUAL, NOP),
        by_an_optional_link(NOT_EQUAL, load(A3, 8, A1)),
    ] {
        let found = polls_of(&walk);
        assert!(
            found.contains(&(4, LoadAddress::Unread, Turns::Wait)),
            "{found:?}"
        );
    }
}

/// What lies where a word points is awaited as the word is: neither place is made of what it gives.
#[test]
fn a_word_behind_a_pointer_is_awaited() {
    let pointed = [load(A2, 0, A1), load(A0, 0, A2), branch(EQUAL, A0, 0, 2, 0)];
    assert_eq!(polls_of(&pointed), [(0, LoadAddress::Unread, Turns::Wait)]);
}

/// A state machine whose state is a constant in a register, as the compiler lays `serve` of
/// `protocols/ieee80211/runtime`: the state 2 reads a word and goes to 1, which reads another and has `then` behind
/// it, and 0 stores and goes to 2. No one constant turns the branches out of the loop, since each state has its own.
fn by_a_state(then: u32) -> [u32; 12] {
    [
        add(A3, 0, 1),
        // The turn: which state.
        branch(EQUAL, A2, 0, 1, 9),
        branch(EQUAL, A2, A3, 2, 6),
        load(A0, 0, A1),
        add(A2, 0, 1),
        branch(EQUAL, 0, 0, 5, 1),
        load(A4, 4, A1),
        then,
        branch(EQUAL, 0, 0, 8, 1),
        STORE,
        add(A2, 0, 2),
        branch(EQUAL, 0, 0, 11, 1),
    ]
}

#[test]
fn a_state_that_leads_out_ends_the_way_round() {
    assert_eq!(polls_of(&by_a_state(add(A2, 0, 0))), []);
}

#[test]
fn states_that_lead_back_wait() {
    let waits = |site| (site, LoadAddress::Unread, Turns::Wait);
    // The state 1 stays, and nothing comes back to 2.
    assert_eq!(polls_of(&by_a_state(add(A2, 0, 1))), [waits(6)]);
    // The two take turns.
    assert_eq!(polls_of(&by_a_state(add(A2, 0, 2))), [waits(3), waits(6)]);
    // The state is what was read: it may be any.
    assert_eq!(polls_of(&by_a_state(copy(A2, A4))), [waits(3), waits(6)]);
}

/// A jump through a register of which nothing is known, as a wake is through its table, leaves the function where the image
/// makes no address inside it, and what its constants say of a loop stands. Where the image makes one, or does not say what
/// it makes, the jump may lead into the loop with any state.
#[test]
fn a_jump_through_a_pointer_leaves_where_no_address_inside_is_made() {
    const TAIL_A5: u32 = 0x0007_8067; // jalr zero, 0(a5)
    let states = by_a_state(add(A2, 0, 0));
    let mut words = vec![branch(EQUAL, A0, 0, 0, 13)];
    words.extend(states);
    words.push(TAIL_A5);
    let end = TEXT + 4 * 14;
    let symbols = || {
        let symbol = |name, words| Symbol {
            name,
            words,
            frame: None,
        };
        [symbol("wait", words.clone()), symbol("called", vec![RET])]
    };
    let polls = |elf: &[u8]| {
        let analysis = analyze(elf, &[]).expect("the analysis");
        let facts = analysis.functions.get(&at(TEXT)).expect("the function");
        let polls = facts.polls.iter();
        polls
            .map(|poll| (poll.site, poll.turns))
            .collect::<Vec<_>>()
    };
    assert_eq!(polls(&labelled(&symbols(), &[TEXT, end])), []);
    let waits = [(at(TEXT + 4 * 4), Turns::Wait)];
    for inside in [TEXT + 4 * 4, end - 4] {
        assert_eq!(polls(&labelled(&symbols(), &[end, inside])), waits);
    }
    assert_eq!(polls(&executable(&symbols())), waits);
}

/// What stood before the loop is known where it is one constant: here the number of the state 1 is 1 or 2, and as
/// 2 that state reads the first word again.
#[test]
fn a_state_whose_number_is_one_of_two_waits() {
    let mut words = vec![add(A3, 0, 1), branch(EQUAL, A0, 0, 1, 3), add(A3, 0, 2)];
    words.extend(by_a_state(add(A2, 0, 0)).into_iter().skip(1));
    assert_eq!(polls_of(&words), [(5, LoadAddress::Unread, Turns::Wait)]);
}

/// Three groups written into a table of places, each once (`Groups::join` in a loop over an array): a turn reads the same
/// words of the socket, looks the group up, and where it is there already stores nothing. `first` gives the count what it
/// begins with, `step` moves it, and `last` ends the loop.
fn by_groups(first: u32, step: u32, last: impl Fn(u32) -> u32) -> Vec<u32> {
    vec![
        upper(A1, 0x5_0001),
        add(A3, 0, 3),
        first,
        // The loop: the socket's word, and out of it where it is none.
        load(A0, 0x10, A1),
        branch(EQUAL, A0, 0, 4, 10),
        step,
        // The group is there, or it is stored.
        load(A4, 0, A2),
        branch(EQUAL, A4, A0, 7, 9),
        STORE,
        last(9),
    ]
}

const SOCKET: u32 = 0x5000_1010;
/// The count of [`by_groups`], a register that a call would keep.
const S2: u32 = 18;

#[test]
fn a_count_from_a_constant_to_a_constant_says_how_often_it_reads() {
    let again = |from| branch(NOT_EQUAL, S2, A3, from, 3);
    for (first, turns) in [(0, 3), (1, 2), (-5, 8)] {
        let words = by_groups(add(S2, 0, first), add(S2, S2, 1), again);
        assert!(
            polls_of(&words).contains(&(3, exact(SOCKET), Turns::CountTo(turns))),
            "{first}: {:?}",
            polls_of(&words)
        );
    }
    // Down to nothing, by three.
    let down = by_groups(add(S2, 0, 9), add(S2, S2, -3), |from| {
        branch(NOT_EQUAL, S2, 0, from, 3)
    });
    assert!(polls_of(&down).contains(&(3, exact(SOCKET), Turns::CountTo(3))));
}

/// The nearest loops that are not known to end soon: each differs from the one before in one instruction.
#[test]
fn a_count_without_a_proven_end_has_no_bound_and_a_wait_stays_one() {
    let again = |from| branch(NOT_EQUAL, S2, A3, from, 3);
    let of_the_socket = |words: &[u32]| -> Vec<Turns> {
        let polls = polls_of(words);
        let socket = polls.into_iter().filter(|(at, ..)| *at == 3);
        socket.map(|(_, _, turns)| turns).collect()
    };
    // It begins with what the caller gave, and it steps past its bound.
    let given = by_groups(copy(S2, A4), add(S2, S2, 1), again);
    let past = by_groups(add(S2, 0, 0), add(S2, S2, 2), again);
    for words in [given, past] {
        assert_eq!(of_the_socket(&words), [Turns::Count]);
    }
    // The word itself leads back, past the count: for as long as it stands there.
    let mut waits = by_groups(add(S2, 0, 0), add(S2, S2, 1), again);
    waits[4] = branch(EQUAL, A0, 0, 4, 3);
    assert_eq!(of_the_socket(&waits), [Turns::Wait]);
    // The three turns are made again and again: nothing is stored in between.
    let mut anew = by_groups(add(S2, 0, 0), add(S2, S2, 1), again);
    anew.push(branch(EQUAL, 0, 0, 10, 2));
    assert_eq!(of_the_socket(&anew), [Turns::Count]);
    // Behind a store it is another search, and each of them has its three.
    let mut stored = by_groups(add(S2, 0, 0), add(S2, S2, 1), again);
    stored.extend([STORE, branch(NOT_EQUAL, A4, 0, 11, 2)]);
    assert_eq!(of_the_socket(&stored), [Turns::CountTo(3)]);
}

/// The walk of [`by_groups`] with two branches back: one behind the store and one where the group was there, each with the
/// constant that its `bounds` say. Between them the turn looks through a table of a length that nobody knows.
fn two_ways_back(bounds: [i32; 2], behind_the_store: impl Fn(u32, u32) -> u32) -> Vec<u32> {
    const S3: u32 = 19;
    const S4: u32 = 20;
    vec![
        upper(A1, 0x5_0001),
        add(S3, 0, bounds[0]),
        add(S4, 0, bounds[1]),
        add(S2, 0, 0),
        // The loop.
        load(A0, 0x10, A1),
        branch(EQUAL, A0, 0, 5, 15),
        add(S2, S2, 1),
        // The table: another count, of which nothing is known.
        load(A4, 0, A2),
        branch(EQUAL, A4, A0, 8, 14),
        add(A2, A2, 4),
        branch(NOT_EQUAL, A2, A3, 10, 7),
        STORE,
        behind_the_store(S3, 12),
        branch(EQUAL, 0, 0, 13, 15),
        branch(NOT_EQUAL, S2, S4, 14, 4),
    ]
}

/// What ends the loop of the word that stands at `at`.
fn ends_of(words: &[u32], at: u32) -> Vec<Turns> {
    let polls = polls_of(words).into_iter();
    polls
        .filter(|(site, ..)| *site == at)
        .map(|(_, _, turns)| turns)
        .collect()
}

/// The walk of `hil-access-point` over its three groups (724/7): the count is compared behind the store, and again where
/// nothing was stored.
#[test]
fn a_count_is_followed_through_each_branch_that_compares_it() {
    let compares = |bound, from| branch(NOT_EQUAL, S2, bound, from, 4);
    assert_eq!(
        ends_of(&two_ways_back([3, 3], compares), 4),
        [Turns::CountTo(3)]
    );
    // Two bounds that the count stays below. The way behind the store is another search, so the other bound ends this one.
    const LESS: u32 = 0b100;
    let below = |bounds: [i32; 2]| {
        let mut words = two_ways_back(bounds, |bound, from| branch(LESS, S2, bound, from, 4));
        words[14] = branch(LESS, S2, 20, 14, 4);
        words
    };
    for (bounds, most) in [([2, 5], 5), ([5, 2], 2)] {
        let mut words = below(bounds);
        assert_eq!(ends_of(&words, 4), [Turns::CountTo(most)]);
        // With nothing stored both are on one way, and the count goes to the larger.
        words[11] = NOP;
        assert_eq!(ends_of(&words, 4), [Turns::CountTo(5)]);
    }
    // Two that it is only asked to differ from: on the way of the one it steps past the other, and goes on.
    assert_eq!(ends_of(&two_ways_back([2, 5], compares), 4), [Turns::Count]);
}

/// The nearest loop that may wait: one of the two branches back asks the word and not the count.
#[test]
fn a_way_back_that_the_count_does_not_turn_has_no_bound() {
    let mut asks_the_word = two_ways_back([3, 3], |_, from| branch(NOT_EQUAL, A0, 0, from, 4));
    asks_the_word[11] = NOP;
    assert_eq!(ends_of(&asks_the_word, 4), [Turns::Count]);
    asks_the_word[6] = NOP;
    assert_eq!(ends_of(&asks_the_word, 4), [Turns::Wait]);
    // Behind a store it ends the search, and the other way back has its bound.
    let stores = two_ways_back([3, 3], |_, from| branch(NOT_EQUAL, A0, 0, from, 4));
    assert_eq!(ends_of(&stores, 4), [Turns::Count]);
}
