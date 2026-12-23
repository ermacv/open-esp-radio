use crate::{Entry, SourceNumber};
use oer_portable_machine_riscv::clic::Control;

crate::__fake_table!();

/// A router's install writes every source's silence, then every line's disable, and
/// nothing else.
fn installs<const H: u8>() {
    let controller = fake_router::<H>().controller;
    assert!(controller.routes.iter().all(Option::is_none));
    assert!(
        controller
            .lines
            .iter()
            .all(|line| *line == FakeLine::Disabled)
    );
    // Every source silent first: no line is touched while a source
    // still holds it.
    let first_line = controller
        .writes
        .iter()
        .position(|write| matches!(write, Write::Disable { .. }))
        .unwrap();
    assert_eq!(first_line, 8);
    // Nothing but the silences and the disables: a level task's line
    // too waits for its entry's binding.
    assert_eq!(controller.writes.len(), 8 + 48, "hart {H}");
}

#[test]
fn install_silences_every_source_then_disables_every_line_on_each_hart() {
    installs::<0>();
    installs::<1>();
}

#[test]
fn a_level_task_is_laid_out_in_its_own_table_and_never_in_the_source_table() {
    assert_eq!(<KeeperToken as Entry>::CLASS, crate::Class::LevelTask);
    assert_eq!(
        <KeeperToken as Entry>::CONTEXT,
        crate::Context { level: 3, hart: 0 }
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
fn a_binding_places_the_part_then_writes_the_line_then_the_route() {
    let timer_handler = INTERRUPT_TABLE[0].handler.unwrap();
    let tokens = crate::__tokens!();

    // The radio's entry is hart one's: binding it on hart zero's router
    // fails to compile (`Router::bind`).
    let mut zero = fake_router::<0>();
    let before = zero.controller.writes.len();
    let (token, radio_part) = (tokens.radio, RadioIrq);

    // Before its binding the timer's handler finds no part and runs nothing.
    assert!(<TimerToken as Entry>::PROOF.cell().lend(|_| ()).is_err());
    enter(timer_handler);

    let _bound: crate::Bound<TimerToken> = zero.bind(tokens.timer, TimerIrq::default());
    assert_eq!(crate::Bound::<TimerToken>::SOURCE, SourceNumber::new(3));
    assert_eq!(
        zero.controller.writes[before..],
        [
            Write::Bind {
                line: 16,
                control: Control::level::<1, 3>()
            },
            Write::Route {
                source: 3,
                line: 16
            },
        ]
    );
    assert_eq!(
        <TimerToken as Entry>::PROOF
            .cell()
            .lend(|part| part.handled),
        Ok(0)
    );
    enter(timer_handler);
    enter(timer_handler);
    // Each call of the line's symbol ran the entry's handler on the bound
    // part once.
    assert_eq!(
        <TimerToken as Entry>::PROOF
            .cell()
            .lend(|part| part.handled),
        Ok(2)
    );

    // The pair's entry writes its line once, then routes both sources to
    // it; its line's symbol runs its handler on the bound part.
    let pair_handler = INTERRUPT_TABLE[2].handler.unwrap();
    let before = zero.controller.writes.len();
    let _bound: crate::Bound<PairToken> = zero.bind(tokens.pair, PairIrq::default());
    assert_eq!(
        zero.controller.writes[before..],
        [
            Write::Bind {
                line: 18,
                control: Control::level::<1, 3>()
            },
            Write::Route {
                source: 4,
                line: 18
            },
            Write::Route {
                source: 7,
                line: 18
            },
        ]
    );
    enter(pair_handler);
    assert_eq!(
        <PairToken as Entry>::PROOF.cell().lend(|part| part.handled),
        Ok(1)
    );

    // The keeper's level task: its part placed, its line bound as a task's
    // and nothing routed; before its binding its handler runs nothing.
    let keeper_handler = LEVEL_TASK_TABLE[0].handler.unwrap();
    enter(keeper_handler);
    assert!(<KeeperToken as Entry>::PROOF.cell().lend(|_| ()).is_err());
    let before = zero.controller.writes.len();
    let routes = zero.controller.routes;
    let _bound: crate::Bound<KeeperToken> = zero.bind(tokens.keeper, KeeperPart::default());
    assert_eq!(crate::Bound::<KeeperToken>::LEVEL, 3);
    assert_eq!(
        zero.controller.writes[before..],
        [Write::BindTask {
            line: 34,
            control: Control::level::<3, 3>()
        }]
    );
    assert_eq!(zero.controller.routes, routes);
    enter(keeper_handler);
    enter(keeper_handler);
    assert_eq!(
        <KeeperToken as Entry>::PROOF
            .cell()
            .lend(|part| part.handled),
        Ok(2)
    );

    let mut one = fake_router::<1>();
    let _bound = one.bind(token, radio_part);
    assert_eq!(one.controller.routes[5], Some(17));
    assert_eq!(
        one.controller.lines[17],
        FakeLine::Bound(Control::level::<2, 3>())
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
        (SourceNumber::new(5), 17, 2, 1, crate::Class::Executor)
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

#[test]
fn a_part_no_present_entry_binds_is_silent() {
    // A part a present entry binds, on any hart, fails to compile
    // (`Router::silent`).
    let _silent: crate::Silent<AbsentIrq> = fake_router::<0>().silent();
}
