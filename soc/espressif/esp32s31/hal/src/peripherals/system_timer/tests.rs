//! The system timer's clocks over the journal: opened by the bootstrap, and as the program finds them.

use std::vec::Vec;

use oer_portable_machine_mmio::{Block, hook::Hooked};
use oer_portable_machine_model::{JournalLog, Probe};
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;

use super::*;

type Placed<'l> = Hooked<'l, JournalLog<FromFacts>, instances::HpSysClkrst>;
/// The bus clock, the reset and the function clock.
type Word = (ClockGate, Reset, ClockGate);

const ON: ClockGate = ClockGate::Enabled;
const OFF: ClockGate = ClockGate::Disabled;

/// The stores of `run` over the clocks' word, which stood as `found`, and how many accesses it made.
fn over<T>(
    found: Word,
    run: impl for<'l> FnOnce(SystimerClock<Placed<'l>>) -> T,
) -> (T, Vec<Word>, usize) {
    let log = JournalLog::new(FromFacts);
    let word = || HpSysClkrstSystimer::new(Block::hooked_at(&log, instances::HpSysClkrst));
    let (bus, reset, function) = found;
    word().modify_systimer_ctrl0(|w| {
        w.set_reg_systimer_apb_clk_en(bus)
            .set_reg_systimer_rst_en(reset)
            .set_reg_systimer_clk_en(function);
    });
    let before = log.entries().len();
    let answer = run(SystimerClock::new(word()));
    let made = log.entries().len() - before;
    let stores = log
        .told(&[|at| {
            let word = HpSysClkrstSystimer::<Hooked<'_, Probe, instances::HpSysClkrst>>::new(
                Block::hooked(at),
            )
            .read_systimer_ctrl0();
            (
                word.reg_systimer_apb_clk_en(),
                word.reg_systimer_rst_en(),
                word.reg_systimer_clk_en(),
            )
        }])
        .into_iter()
        .filter(|(at, _)| at.get() >= before)
        .map(|(_, word)| word)
        .collect();
    (answer, stores, made)
}

const OPEN: Word = (ON, Reset::Released, ON);

/// A timer that counts is a user of its clocks: found as wanted, its word is read once and not written.
#[test]
fn a_timer_handed_over_running_is_read_once_and_counts_on() {
    let (gate, stores, made) = over(OPEN, |clock| clock.taken().1);
    assert_eq!((gate, stores, made), (Gate::Open, Vec::new(), 1));
}

/// Any other word gets the bootstrap's own set-up and is told.
#[test]
fn a_timer_found_shut_is_set_up_as_the_bootstrap_does_and_told() {
    for found in [
        (OFF, Reset::Released, ON),
        (ON, Reset::Released, OFF),
        (ON, Reset::Asserted, ON),
        (OFF, Reset::Released, OFF),
    ] {
        let (gate, taken, _) = over(found, |clock| clock.taken().1);
        assert_eq!(gate, Gate::Shut, "{found:?}");
        let ((), opened, _) = over(found, |clock| {
            clock.open();
        });
        assert_eq!(taken, opened, "{found:?}");
        let (_, reset, function) = found;
        assert_eq!(
            taken,
            [
                (ON, reset, function),
                (ON, Reset::Asserted, function),
                (ON, Reset::Released, function),
                OPEN,
            ]
        );
    }
}
