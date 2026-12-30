use crate::{Entry, SourceNumber};
use oer_portable_machine_riscv::OnHart;
use oer_portable_machine_riscv::clic::Control;
use std::vec;

crate::__fake_table!();

/// The part of the entry that every build leaves out: nothing else makes one.
const _: AbsentIrq = AbsentIrq;

/// A router's install writes every source's silence, every line's disable, then the
/// table's rows of its hart, and nothing else.
fn installs<const H: u8>(rows: &[Write]) {
    let controller = fake_router::<H>().controller;
    // Every source silent first: no line is touched while a source still holds it.
    let [silences @ .., _] = &controller.writes[..=8] else {
        panic!("the silences and the first disable");
    };
    assert!(
        silences
            .iter()
            .all(|write| matches!(write, Write::Silence { .. }))
    );
    // Every line closed before a row is written.
    assert!(
        controller.writes[8..8 + 48]
            .iter()
            .all(|write| matches!(write, Write::Disable { .. }))
    );
    assert_eq!(&controller.writes[8 + 48..], rows, "hart {H}");
    // The rows' lines are written closed: no enable byte is stored.
    assert!(controller.bytes.log.lock().unwrap().is_empty());
}

#[test]
fn install_closes_every_line_then_writes_the_rows_of_its_hart_once() {
    let one = Control::level::<1, 3>();
    installs::<0>(&[
        Write::Wire {
            line: 16,
            control: one,
        },
        Write::Route {
            source: 3,
            line: 16,
        },
        Write::Wire {
            line: 18,
            control: one,
        },
        Write::Route {
            source: 4,
            line: 18,
        },
        Write::Route {
            source: 7,
            line: 18,
        },
        Write::WireTask {
            line: 34,
            control: Control::level::<3, 3>(),
        },
    ]);
    installs::<1>(&[
        Write::Wire {
            line: 17,
            control: Control::level::<2, 3>(),
        },
        Write::Route {
            source: 5,
            line: 17,
        },
    ]);
}

#[test]
fn a_level_task_is_laid_out_in_its_own_table_and_never_in_the_source_table() {
    assert_eq!(<KeeperToken as Entry>::CLASS, crate::Class::LevelTask);
    assert_eq!(
        (
            <KeeperToken as Entry>::LEVEL,
            <KeeperToken as Entry>::HART.get()
        ),
        (3, 0)
    );
    // The exported task table: the keeper's task, then the one the build
    // leaves out, with no handler.
    let [keeper, absent] = LEVEL_TASK_TABLE else {
        panic!("two level tasks");
    };
    assert_eq!((keeper.line, keeper.level, keeper.hart), (34, 3, 0));
    assert!(keeper.handler.is_some());
    assert_eq!((absent.line, absent.level, absent.hart), (35, 3, 0));
    assert!(absent.handler.is_none());
    // No element of the source table is a task's.
    assert!(
        INTERRUPT_TABLE
            .iter()
            .all(|binding| binding.class != crate::Class::LevelTask && binding.line < 34)
    );
}

/// Enter `vector` in place of its line.
#[expect(unsafe_code, reason = "a test stands in for the line")]
fn enter(vector: crate::Vector) {
    // SAFETY: each test's thread stands in for the line and makes one call at
    // a time.
    unsafe { vector.enter() }
}

// The only test that takes the tokens and binds: both are once per image.
#[test]
fn a_binding_places_the_part_and_gives_the_right_to_the_line() {
    let timer_handler = INTERRUPT_TABLE[0].handler.unwrap();
    let (tokens, _) = crate::__tokens!();
    let hart = OnHart::<0>::host();
    let handled = || {
        <TimerToken as Entry>::PROOF
            .cell()
            .lend(|placed| placed.part.handled)
    };

    // The radio's entry is hart one's: binding it on hart zero's router
    // fails to compile (`Router::bind`).
    let zero = fake_router::<0>();
    let written = zero.controller.writes.len();
    let bytes = || zero.controller.bytes.log.lock().unwrap().clone();

    // Before its row is bound nobody has a right to the line, so an interrupt of it is what no
    // hardware of ours must do: the entry finds no part, runs no handler and closes the line.
    assert!(handled().is_err());
    enter(timer_handler);
    assert_eq!(*UNBOUND.lock().unwrap(), [TimerToken::LINE]);

    // The bind writes nothing to the controller, and the line stays closed.
    let mut timer: crate::Line<TimerToken> = zero.bind(tokens.timer, TimerIrq::default());
    assert_eq!((zero.controller.writes.len(), bytes()), (written, vec![]));
    assert_eq!(handled(), Ok(0));

    // Its line is open for as long as the guard lives.
    {
        let open = timer.open(&hart);
        assert_eq!(bytes(), [(16, true)]);
        enter(timer_handler);
        enter(timer_handler);
        assert_eq!((handled(), bytes().len()), (Ok(2), 1));
        // What the third entry leaves stands: the entry closes its own line, and the
        // right's holder opens it again.
        enter(timer_handler);
        assert_eq!(bytes(), [(16, true), (16, false)]);
        open.again();
        assert_eq!(open.held(|| bytes().last().copied()), Some((16, false)));
        assert_eq!(bytes().last(), Some(&(16, true)));
    }
    assert_eq!(bytes().last(), Some(&(16, false)));

    // A device that starts and stops: the line held closed, open, closed again and open again; its
    // last state let go closes it.
    let before = bytes().len();
    let again = timer.closed(&hart).open().close().open();
    drop(again);
    assert_eq!(
        bytes()[before..],
        [false, true, false, true, false].map(|open| (16, open))
    );

    // A guard that was forgotten leaves the line open; the device's next step closes it.
    #[expect(
        clippy::mem_forget,
        reason = "what a forgotten guard leaves is the subject"
    )]
    core::mem::forget(timer.open(&hart));
    assert_eq!(bytes().last(), Some(&(16, true)));
    timer.close(&hart);
    assert_eq!(bytes().last(), Some(&(16, false)));

    // The pair's handler runs on its part; an entry is bound at any time.
    let pair_handler = INTERRUPT_TABLE[2].handler.unwrap();
    let _pair: crate::Line<PairToken> = zero.bind(tokens.pair, PairIrq::default());
    enter(pair_handler);
    assert_eq!(
        <PairToken as Entry>::PROOF
            .cell()
            .lend(|placed| placed.part.handled),
        Ok(1)
    );

    // The keeper's level task: before its binding its handler runs nothing.
    let keeper_handler = LEVEL_TASK_TABLE[0].handler.unwrap();
    enter(keeper_handler);
    assert!(<KeeperToken as Entry>::PROOF.cell().lend(|_| ()).is_err());
    let _keeper: crate::Line<KeeperToken> = zero.bind(tokens.keeper, KeeperPart::default());
    assert_eq!(crate::Line::<KeeperToken>::LEVEL, 3);
    enter(keeper_handler);
    enter(keeper_handler);
    assert_eq!(
        <KeeperToken as Entry>::PROOF
            .cell()
            .lend(|placed| placed.part.handled),
        Ok(2)
    );
    assert_eq!(zero.controller.writes.len(), written);

    // A wake is opened for good.
    let one = fake_router::<1>();
    one.bind(tokens.radio, RadioIrq)
        .open_for_good(&OnHart::<1>::host());
    assert_eq!(
        one.controller.bytes.log.lock().unwrap().as_slice(),
        [(17, true)]
    );
}

#[test]
fn the_table_lays_out_each_entry_as_the_tools_read_it() {
    let [timer, radio, pair_4, pair_7, absent] = INTERRUPT_TABLE else {
        panic!("five bindings");
    };
    assert_eq!(
        (
            timer.source,
            timer.line,
            timer.level,
            timer.hart,
            timer.class
        ),
        (SourceNumber::new(3), 16, 1, 0, crate::Class::Hardware)
    );
    assert!(timer.handler.is_some());
    assert_eq!(
        (
            radio.source,
            radio.line,
            radio.level,
            radio.hart,
            radio.class
        ),
        (SourceNumber::new(5), 17, 2, 1, crate::Class::Hardware)
    );
    // The pair's entry lays out one binding per source: the same line,
    // level, hart and handler.
    for (binding, source) in [(pair_4, 4), (pair_7, 7)] {
        assert_eq!(
            (binding.source, binding.line, binding.level, binding.hart),
            (SourceNumber::new(source), 18, 1, 0)
        );
    }
    let (Some(first), Some(second)) = (pair_4.handler, pair_7.handler) else {
        panic!("both bindings of the pair have its handler");
    };
    assert!(core::ptr::fn_addr_eq(first.0, second.0));
    assert!(absent.handler.is_none());
}
