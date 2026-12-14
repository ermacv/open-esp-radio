use super::*;

fn immediate(opcode: u32, funct3: u32, dest: u32, base: u32, value: i32) -> u32 {
    ((value as u32 & 0xfff) << 20) | (base << 15) | (funct3 << 12) | (dest << 7) | opcode
}

fn store(funct3: u32, source: u32, base: u32, offset: u32) -> u32 {
    ((offset >> 5) << 25)
        | (source << 20)
        | (base << 15)
        | (funct3 << 12)
        | ((offset & 31) << 7)
        | 0x23
}

fn branch_nonzero(register: u32, offset: u32) -> u32 {
    ((offset >> 12 & 1) << 31)
        | ((offset >> 5 & 63) << 25)
        | (register << 15)
        | (1 << 12)
        | ((offset >> 1 & 15) << 8)
        | ((offset >> 11 & 1) << 7)
        | 0x63
}

/// A byte in a stack argument changes the recursive arm to the terminal
/// arm. The extra call is included even when only the terminal arm uses it.
fn byte_phase(tag: i32, child: bool) -> Symbol {
    let mut words = vec![
        SP_DOWN_32,
        store(2, 1, 2, 28),
        immediate(3, 4, 12, 11, 7), // lbu a2, 7(a1)
        branch_nonzero(12, 20),
        immediate(0x13, 0, 12, 0, tag),
        store(0, 12, 2, 9),
        immediate(0x13, 0, 11, 2, 2),
        call(TEXT + 28, TEXT),
    ];
    if child {
        words.push(call(TEXT + 32, TEXT + 48));
    }
    words.extend([immediate(3, 2, 1, 2, 28), SP_UP_32, RET]);
    Symbol {
        name: "arbitrary_phase",
        words,
        frame: Some(32),
    }
}

fn tagged_dispatch(tag: i32, width: u32) -> Vec<u8> {
    let symbol = Symbol {
        name: "arbitrary_dispatch",
        words: vec![
            SP_DOWN_32,
            store(2, 1, 2, 28),
            immediate(3, 2, 12, 11, 0),
            immediate(0x13, 1, 12, 12, 2), // slli a2, a2, 2
            0x0000_26b7,                   // lui a3, 2
            0x00d6_0633,                   // add a2, a2, a3
            immediate(3, 2, 12, 12, 0),
            immediate(0x67, 0, 0, 12, 0),
            immediate(0x13, 0, 12, 0, tag),
            store(width, 12, 2, 0),
            immediate(0x13, 0, 11, 2, 0),
            call(TEXT + 44, TEXT),
            immediate(3, 2, 1, 2, 28),
            SP_UP_32,
            RET,
        ],
        frame: Some(32),
    };
    labelled(&[symbol], &[TEXT + 32, TEXT + 32, TEXT + 48])
}

#[test]
fn a_recursive_stack_byte_selects_a_terminal_branch() {
    let elf = executable(&[byte_phase(1, false)]);
    let analysis = analyze(&elf, &[], &[]).unwrap();
    assert!(analysis.functions[&at(TEXT)].terminal_recursive_callees);
    let bound = analysis.bound(at(TEXT)).unwrap();
    assert_eq!(bound.bytes, Some(Offset::new(64)));
    assert_eq!(
        bound.path,
        [(at(TEXT), Offset::new(32)), (at(TEXT), Offset::new(32))]
    );
}

#[test]
fn a_recursive_stack_word_selects_a_terminal_jump_table_arm() {
    let analysis = analyze(&tagged_dispatch(2, 2), &[], &[]).unwrap();
    assert!(analysis.functions[&at(TEXT)].terminal_recursive_callees);
    assert_eq!(
        analysis.bound(at(TEXT)).unwrap().bytes,
        Some(Offset::new(64))
    );
}

#[test]
fn a_tag_that_still_recurses_does_not_prove_a_bound() {
    for elf in [executable(&[byte_phase(0, false)]), tagged_dispatch(0, 2)] {
        let analysis = analyze(&elf, &[], &[]).unwrap();
        assert!(!analysis.functions[&at(TEXT)].terminal_recursive_callees);
        assert_eq!(analysis.bound(at(TEXT)).unwrap().bytes, None);
    }
}

#[test]
fn a_partial_payload_write_leaves_the_unwritten_bytes_unknown() {
    let analysis = analyze(&tagged_dispatch(2, 1), &[], &[]).unwrap();
    assert!(!analysis.functions[&at(TEXT)].terminal_recursive_callees);
    assert_eq!(analysis.bound(at(TEXT)).unwrap().bytes, None);
}

#[test]
fn every_unfolded_frame_keeps_its_nonrecursive_callees() {
    let elf = executable(&[byte_phase(1, true), leaf(Some(96))]);
    let analysis = analyze(&elf, &[], &[]).unwrap();
    assert_eq!(
        analysis.bound(at(TEXT)).unwrap().bytes,
        Some(Offset::new(160))
    );
    // A second root must use the ordinary entry context, not a memoized
    // terminal invocation with only one frame.
    assert_eq!(
        analysis.bound(at(TEXT)).unwrap().bytes,
        Some(Offset::new(160))
    );
}

/// `byte_phase` with its self-call at `TEXT + 28`, and its child call at
/// `TEXT + 32` when `child`, replaced by `self_call(site, target)` and
/// `child_call(site, target)`, and `leaf` (96 bytes) after it when `child`.
fn byte_phase_with(
    tag: i32,
    child: bool,
    self_call: impl Fn(u32, u32) -> u32,
    child_call: impl Fn(u32, u32) -> u32,
) -> Vec<u8> {
    let mut symbol = byte_phase(tag, child);
    symbol.words[7] = self_call(TEXT + 28, TEXT);
    if !child {
        return executable(&[symbol]);
    }
    symbol.words[8] = child_call(TEXT + 32, TEXT + 48);
    executable(&[symbol, leaf(Some(96))])
}

/// `jal zero, target` at `site`.
fn jump(site: u32, target: u32) -> u32 {
    call(site, target) - (1 << 7)
}

#[test]
fn a_compressed_self_call_or_child_call_gives_the_jal_s_answer() {
    let c_jal = |site, target| compressed_jump(C_JAL, site, target);
    for (tag, child, expected) in [
        (1, false, (true, Some(64))),
        (1, true, (true, Some(160))),
        (0, false, (false, None)),
        (0, true, (false, None)),
    ] {
        assert_eq!(
            answer(&byte_phase_with(tag, child, c_jal, c_jal)),
            expected,
            "tag {tag}, child {child}",
        );
        assert_eq!(
            answer(&byte_phase_with(tag, child, call, call)),
            expected,
            "tag {tag}, child {child}",
        );
    }
}

#[test]
fn a_compressed_tail_gives_the_jal_zero_s_answer() {
    // The child call becomes a tail to `leaf`.
    let c_jal = |site, target| compressed_jump(C_JAL, site, target);
    let c_j = |site, target| compressed_jump(C_J, site, target);
    for tag in [0, 1] {
        let compressed = answer(&byte_phase_with(tag, true, c_jal, c_j));
        assert_eq!(
            compressed,
            answer(&byte_phase_with(tag, true, call, jump)),
            "tag {tag}"
        );
        assert_eq!(compressed.0, tag == 1, "tag {tag}");
    }
}

#[test]
fn a_proven_direct_recursion_does_not_hide_another_cycle() {
    let helper_at = TEXT + 48;
    let helper = Symbol {
        name: "helper_cycle",
        words: vec![
            SP_DOWN_16,
            SAVE_RA,
            call(helper_at + 8, TEXT),
            LOAD_RA,
            SP_UP_16,
            RET,
        ],
        frame: Some(16),
    };
    let analysis = analyze(&executable(&[byte_phase(1, true), helper]), &[], &[]).unwrap();
    assert!(analysis.functions[&at(TEXT)].terminal_recursive_callees);
    let bound = analysis.bound(at(TEXT)).unwrap();
    assert_eq!(bound.bytes, None);
    assert!(
        bound
            .unresolved
            .contains(&(Place::Function(at(TEXT)), Reason::Recursion))
    );
}

#[test]
fn an_indirect_self_call_is_not_a_proven_terminal_edge() {
    let mut symbol = byte_phase(1, true);
    symbol.words[8] = CALL_A5;
    let analysis = analyze(&executable(&[symbol]), &[], &[]).unwrap();
    assert!(analysis.functions[&at(TEXT)].terminal_recursive_callees);
    let mut resolutions = Resolutions::new();
    resolutions.add(at(TEXT + 32), Fact::FieldType, [TEXT].map(at));
    let bound = analysis.bound_with(at(TEXT), &resolutions).unwrap();
    assert_eq!(bound.bytes, None);
    assert!(
        bound
            .unresolved
            .contains(&(Place::Function(at(TEXT)), Reason::Recursion))
    );
}

#[test]
fn an_unknown_alias_store_discards_a_recursive_payload() {
    let mut symbol = byte_phase(1, false);
    symbol.words[6] = store(2, 0, 10, 0); // sw zero, 0(a0), may alias payload
    // Set a1=sp+2 just before the recursive call; its source bytes have
    // already been killed by the store through an unknown address.
    symbol.words.insert(7, immediate(0x13, 0, 11, 2, 2));
    symbol.words[8] = call(TEXT + 32, TEXT);
    symbol.words[3] = branch_nonzero(12, 24);
    let analysis = analyze(&executable(&[symbol]), &[], &[]).unwrap();
    assert!(!analysis.functions[&at(TEXT)].terminal_recursive_callees);
    assert_eq!(analysis.bound(at(TEXT)).unwrap().bytes, None);
}

#[test]
fn a_path_bypassing_the_payload_store_cannot_borrow_another_paths_fact() {
    let mut symbol = byte_phase(1, false);
    symbol.words.insert(5, branch_nonzero(10, 8));
    symbol.words[8] = call(TEXT + 32, TEXT);
    symbol.words[3] = branch_nonzero(12, 24);
    let analysis = analyze(&executable(&[symbol]), &[], &[]).unwrap();
    assert!(!analysis.functions[&at(TEXT)].terminal_recursive_callees);
    assert_eq!(analysis.bound(at(TEXT)).unwrap().bytes, None);
}

#[test]
fn a_later_byte_store_replaces_the_terminal_tag() {
    let mut symbol = byte_phase(1, false);
    symbol.words.insert(6, store(0, 0, 2, 9));
    symbol.words[8] = call(TEXT + 32, TEXT);
    symbol.words[3] = branch_nonzero(12, 24);
    let analysis = analyze(&executable(&[symbol]), &[], &[]).unwrap();
    assert!(!analysis.functions[&at(TEXT)].terminal_recursive_callees);
    assert_eq!(analysis.bound(at(TEXT)).unwrap().bytes, None);
}

#[test]
fn a_local_cycle_leaves_the_recursive_specialization_unknown() {
    let mut symbol = byte_phase(1, false);
    symbol.words[5] = 0x0000_006f; // jal zero, 0
    let analysis = analyze(&executable(&[symbol]), &[], &[]).unwrap();
    assert!(!analysis.functions[&at(TEXT)].terminal_recursive_callees);
    assert_eq!(analysis.bound(at(TEXT)).unwrap().bytes, None);
}

#[test]
fn the_local_instruction_limit_never_turns_into_a_proof() {
    let mut symbol = byte_phase(1, false);
    symbol.words.extend([0x0000_0013; 1024]);
    let analysis = analyze(&executable(&[symbol]), &[], &[]).unwrap();
    assert!(!analysis.functions[&at(TEXT)].terminal_recursive_callees);
    assert_eq!(analysis.bound(at(TEXT)).unwrap().bytes, None);
}

#[test]
fn recursive_specialization_obeys_the_work_budget() {
    let elf = executable(&[byte_phase(1, false)]);
    with_facts(&elf, |facts| {
        let error = crate::recursion::terminal_callees(
            facts,
            &facts.functions()[0],
            &[Transfer {
                site: at(TEXT + 28),
                target: Some(at(TEXT)),
                kind: TransferKind::Call,
                source: None,
                table: None,
                load: None,
            }],
            &[],
            &mut Work::new(1),
        )
        .unwrap_err();
        assert_eq!(error.code, ErrorCode::ResourceLimited);
        Ok(())
    })
    .unwrap();
}

const CM_PUSH_RA_48: u16 = 0xb84a; // cm.push {ra}, -48
const CM_POPRET_RA_48: u16 = 0xbe4a; // cm.popret {ra}, 48
const CM_POPRETZ_RA_48: u16 = 0xbc4a; // cm.popretz {ra}, 48
const CM_MVA01S_S0_S1: u16 = 0xac66; // cm.mva01s s0, s1
const CM_MVA01S_S1_S0: u16 = 0xace2; // cm.mva01s s1, s0
const C_NOP: u16 = 0x0001;

/// A compressed instruction followed by `c.nop`, so that the words after
/// it stay aligned.
fn compressed(half: u16) -> u32 {
    u32::from(half) | u32::from(C_NOP) << 16
}

/// How a function saves `ra` in a frame of 48 bytes and returns.
#[derive(Clone, Copy)]
enum Form {
    /// `cm.push` and `cm.popret`/`cm.popretz`.
    Zcmp,
    /// The base instructions the Zcmp forms stand for.
    Base,
}

impl Form {
    fn prologue(self) -> Vec<u32> {
        match self {
            Form::Zcmp => vec![compressed(CM_PUSH_RA_48)],
            Form::Base => vec![immediate(0x13, 0, 2, 2, -48), store(2, 1, 2, 44)],
        }
    }

    /// The return, with `a0` zeroed first when `zero`.
    fn epilogue(self, zero: bool) -> Vec<u32> {
        match self {
            Form::Zcmp if zero => vec![compressed(CM_POPRETZ_RA_48)],
            Form::Zcmp => vec![compressed(CM_POPRET_RA_48)],
            Form::Base => {
                let mut words = Vec::new();
                if zero {
                    words.push(immediate(0x13, 0, 10, 0, 0)); // li a0, 0
                }
                words.extend([immediate(3, 2, 1, 2, 44), immediate(0x13, 0, 2, 2, 48), RET]);
                words
            }
        }
    }

    /// `a1 = sp` through `s1` and a move of the pair `a0, a1`.
    fn moved_argument(self) -> Vec<u32> {
        let mut words = vec![immediate(0x13, 0, 9, 2, 0)]; // mv s1, sp
        match self {
            Form::Zcmp => words.push(compressed(CM_MVA01S_S0_S1)),
            Form::Base => words.extend([
                immediate(0x13, 0, 10, 8, 0), // mv a0, s0
                immediate(0x13, 0, 11, 9, 0), // mv a1, s1
            ]),
        }
        words
    }
}

/// `a1 = sp`.
const DIRECT_ARGUMENT: [u32; 1] = [0x0001_0593]; // mv a1, sp

/// The table base: `lui a3, 2`, or `auipc a3` and `addi a3` reaching
/// the same address from the instruction's own `pc`.
#[derive(Clone, Copy)]
enum TableBase {
    Absolute,
    PcRelative,
}

/// The form of `StoredAcquisition::new` in `esp32s31-rx-ring`: a frame
/// pushed for `ra`, a word read through `a1` indexing a jump table by
/// `sh2add`, and an arm that stores `tag` in a stack slot, passes the
/// slot's address in `a1` to a direct self-call and returns. Entries 0
/// and 1 of the table return at once; entry 2 is the recursive arm. The
/// slot is written again by `between`, and `argument` sets `a1`.
fn slot_dispatch(form: Form, tag: i32, between: &[u32], argument: &[u32], zero: bool) -> Vec<u8> {
    let mut arm = vec![immediate(0x13, 0, 12, 0, tag), store(2, 12, 2, 0)];
    arm.extend(between);
    arm.extend(argument);
    dispatch(form, &[], TableBase::Absolute, &arm, zero)
}

/// [`slot_dispatch`]'s function with `head` before the frame is pushed,
/// the table's base reached by `base`, and `arm` before the self-call.
fn dispatch(form: Form, head: &[u32], base: TableBase, arm: &[u32], zero: bool) -> Vec<u8> {
    let mut words = head.to_vec();
    words.extend(form.prologue());
    words.push(immediate(3, 2, 12, 11, 0)); // lw a2, 0(a1)
    let at = |words: &Vec<u32>| TEXT + 4 * words.len() as u32;
    match base {
        TableBase::Absolute => words.push(0x0000_26b7), // lui a3, 2
        TableBase::PcRelative => {
            let offset = RODATA.wrapping_sub(at(&words));
            let upper = offset.wrapping_add(0x800) & !0xfff;
            words.push(upper | 13 << 7 | 0x17); // auipc a3, %pcrel_hi
            words.push(immediate(
                0x13,
                0,
                13,
                13,
                offset.wrapping_sub(upper) as i32,
            ));
        }
    }
    words.extend([
        0x20d6_4633,                // sh2add a2, a2, a3
        immediate(3, 2, 12, 12, 0), // lw a2, 0(a2)
        immediate(0x67, 0, 0, 12, 0),
    ]);
    let recursive = at(&words);
    words.extend(arm);
    words.push(call(at(&words), TEXT));
    words.extend(form.epilogue(false));
    let terminal = at(&words);
    words.extend(form.epilogue(zero));
    let symbol = Symbol {
        name: "slot_dispatch",
        words,
        frame: Some(48),
    };
    labelled(&[symbol], &[terminal, terminal, recursive])
}

/// Whether the self-call is proven terminal, and the bound.
fn answer(elf: &[u8]) -> (bool, Option<u64>) {
    let analysis = analyze(elf, &[], &[]).unwrap();
    (
        analysis.functions[&at(TEXT)].terminal_recursive_callees,
        analysis
            .bound(at(TEXT))
            .unwrap()
            .bytes
            .map(|bytes| u64::from(bytes.get())),
    )
}

#[test]
fn a_pushed_frame_s_slot_selects_the_terminal_arm_of_a_shift_add_table() {
    let elf = slot_dispatch(Form::Zcmp, 0, &[], &DIRECT_ARGUMENT, false);
    assert_eq!(answer(&elf), (true, Some(96)));
}

#[test]
fn the_base_form_of_a_pushed_frame_gives_the_same_answer() {
    for tag in [0, 1, 2] {
        for zero in [false, true] {
            assert_eq!(
                answer(&slot_dispatch(Form::Zcmp, tag, &[], &DIRECT_ARGUMENT, zero)),
                answer(&slot_dispatch(Form::Base, tag, &[], &DIRECT_ARGUMENT, zero)),
                "tag {tag}, zero {zero}",
            );
        }
    }
}

#[test]
fn a_return_that_zeroes_a0_ends_its_path_like_a_plain_return() {
    for form in [Form::Zcmp, Form::Base] {
        let elf = slot_dispatch(form, 1, &[], &DIRECT_ARGUMENT, true);
        assert_eq!(answer(&elf), (true, Some(96)));
    }
}

#[test]
fn a_nested_call_that_can_recur_is_refused_in_both_forms() {
    for form in [Form::Zcmp, Form::Base] {
        let elf = slot_dispatch(form, 2, &[], &DIRECT_ARGUMENT, false);
        assert_eq!(answer(&elf), (false, None));
    }
}

#[test]
fn a_store_into_the_slot_before_the_nested_call_replaces_the_tag() {
    let recurring = [immediate(0x13, 0, 12, 0, 2), store(2, 12, 2, 0)];
    let unknown = [store(2, 10, 2, 0)]; // sw a0, 0(sp)
    for form in [Form::Zcmp, Form::Base] {
        for between in [&recurring[..], &unknown[..]] {
            let elf = slot_dispatch(form, 0, between, &DIRECT_ARGUMENT, false);
            assert_eq!(answer(&elf), (false, None));
        }
    }
}

#[test]
fn a_moved_pair_passes_the_slot_in_its_second_register() {
    for form in [Form::Zcmp, Form::Base] {
        let elf = slot_dispatch(form, 0, &[], &form.moved_argument(), false);
        assert_eq!(answer(&elf), (true, Some(96)));
    }
    // The pair moved the other way leaves `a1` the unknown `s0`.
    let swapped = [immediate(0x13, 0, 9, 2, 0), compressed(CM_MVA01S_S1_S0)];
    let elf = slot_dispatch(Form::Zcmp, 0, &[], &swapped, false);
    assert_eq!(answer(&elf), (false, None));
}

#[test]
fn a_push_saves_its_registers_at_their_addresses_after_what_was_there() {
    // A terminal tag stored where the push saves `ra` (`-4(sp)`) is
    // overwritten by the unknown `ra`; one stored below the saved word
    // (`-8(sp)`) stays. The self-call passes the slot's address after the
    // frame of 48 bytes is pushed.
    let tag_at = |offset: i32| {
        [
            immediate(0x13, 0, 12, 0, 0),
            store(2, 12, 2, offset as u32 & 0xfff),
        ]
    };
    let saved = tag_at(-4);
    let below = tag_at(-8);
    for form in [Form::Zcmp, Form::Base] {
        let pass = |at: i32| [immediate(0x13, 0, 11, 2, 48 + at)]; // addi a1, sp, 48 + at
        let overwritten = dispatch(form, &saved, TableBase::Absolute, &pass(-4), false);
        assert_eq!(answer(&overwritten), (false, None));
        let kept = dispatch(form, &below, TableBase::Absolute, &pass(-8), false);
        assert_eq!(answer(&kept), (true, Some(96)));
    }
}

#[test]
fn an_upper_immediate_added_to_its_own_pc_reaches_the_table() {
    // Tags 0 and 1 are the terminal entries beside the table's start and
    // the recursive one: a base a word off either way selects another arm.
    for form in [Form::Zcmp, Form::Base] {
        for tag in [0, 1] {
            let arm = [
                immediate(0x13, 0, 12, 0, tag),
                store(2, 12, 2, 0),
                DIRECT_ARGUMENT[0],
            ];
            let elf = dispatch(form, &[], TableBase::PcRelative, &arm, false);
            assert_eq!(answer(&elf), (true, Some(96)), "tag {tag}");
        }
    }
}

#[test]
fn a_memory_access_of_a_kind_the_proof_does_not_model_ends_it() {
    // Each touches 16(sp), a word apart from the slot: only its kind can
    // end the proof.
    let kinds = [
        0x0005_202f, // amoadd.w zero, zero, (a0)
        0x1005_202f, // lr.w zero, (a0)
        0x1805_202f, // sc.w zero, zero, (a0)
        0x0005_2007, // flw f0, 0(a0)
    ];
    for form in [Form::Zcmp, Form::Base] {
        for kind in kinds {
            let between = [immediate(0x13, 0, 10, 2, 16), kind]; // addi a0, sp, 16
            let elf = slot_dispatch(form, 0, &between, &DIRECT_ARGUMENT, false);
            assert_eq!(answer(&elf), (false, None), "{kind:#010x}");
        }
        // The same address written by a plain store keeps the proof.
        let between = [immediate(0x13, 0, 10, 2, 16), store(2, 0, 10, 0)];
        let elf = slot_dispatch(form, 0, &between, &DIRECT_ARGUMENT, false);
        assert_eq!(answer(&elf), (true, Some(96)));
    }
}

#[test]
fn an_environment_call_or_breakpoint_on_the_path_ends_the_proof() {
    // The recursive arm stores a recurring tag, then `ecall` or `ebreak`,
    // then the self-call: the handler may come back to it.
    const ECALL: u32 = 0x0000_0073;
    const EBREAK: u32 = 0x0010_0073;
    for form in [Form::Zcmp, Form::Base] {
        for stop in [ECALL, EBREAK] {
            let arm = [
                immediate(0x13, 0, 12, 0, 2),
                store(2, 12, 2, 0),
                stop,
                DIRECT_ARGUMENT[0],
            ];
            let elf = dispatch(form, &[], TableBase::Absolute, &arm, false);
            assert_eq!(answer(&elf), (false, None), "{stop:#010x}");
        }
    }
}
