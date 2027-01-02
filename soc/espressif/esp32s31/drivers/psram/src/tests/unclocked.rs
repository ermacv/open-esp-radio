//! The PSRAM out of its clocks under a program, over the journal of the bring-up's tests.

use super::rest::{Moved, moved, up};
use super::*;
use crate::unclocked::{Unclocked, WayBack};
use oer_ip_espressif_cache_block::{CORE_0, InstructionCache, Suspended};
use oer_soc_espressif_family_boot::wait::Tries;

/// Three tries, each longer than both waits for a calibration that does not come.
const BACK: WayBack = WayBack {
    values: ANALOG,
    waits: WAITS,
    tries: Tries {
        times: core::num::NonZeroU8::MIN.saturating_add(2),
        each: match BootBudget::below(Duration::from_millis(50), Duration::from_secs(9)) {
            Some(budget) => budget,
            None => panic!("the budget is below its watchdog"),
        },
    },
};

/// The fetch of a hart shut, each of whose steps the caches answer at once.
fn shut<'c, P: oer_portable_machine_mmio::Placement>(
    cache: InstructionCache<'c, CORE_0, P>,
) -> Suspended<'c, CORE_0, P> {
    /// Ask `state` until it has its next.
    fn until<T, U>(mut state: T, step: impl Fn(T) -> Result<U, T>) -> U {
        for _ in 0..100 {
            state = match step(state) {
                Ok(next) => return next,
                Err(same) => same,
            };
        }
        panic!("the caches answer")
    }
    let shut = until(cache.shut(), |shut| shut.autoload_ended());
    let shut = until(shut, |shut| shut.preload_ended());
    let shut = until(shut, |shut| shut.sync_idle());
    let quiet = until(shut, |shut| shut.lock_idle());
    let thawing = quiet.freeze(|freezing| Ok::<_, ()>(until(freezing, |one| one.frozen())));
    until(thawing.ok().unwrap(), |thawing| thawing.thawed())
}

const OFF: [Moved; 6] = [
    Moved::Held(true),
    Moved::OnPll(false),
    Moved::Function(false),
    Moved::Bus(false),
    Moved::Pll(false),
    Moved::PllGate(false),
];

const ON: [Moved; 6] = [
    Moved::Bus(true),
    Moved::Pll(true),
    Moved::PllGate(true),
    Moved::OnPll(true),
    Moved::Function(true),
    Moved::Held(false),
];

/// The pads are held before the first clock goes and let go behind the last that comes; the die is told
/// nothing, and the cache's engine is asked for nothing.
#[test]
fn the_clocks_are_off_for_as_long_as_the_value_lives_and_the_die_hears_nothing() {
    let log = journal(REGISTERS, HostIdle::AtFirstRead);
    let mut bench = Bench::new(&log);
    let _up = up(&log, &mut bench);
    let (commands, synced_before) = (mode_registers(&log).len(), synced(&log).len());
    let clock = log.read_time();
    for _ in 0..3 {
        let mut cache = L1Cache::new(Control::new(Block::hooked_at(&log, instances::Cache)));
        let quiet = shut(cache.instruction_cache::<CORE_0>());
        let seen = log.answers().moved.borrow().len();
        let (devices, _) = bench.lend();
        let unclocked = Unclocked::of(devices, &quiet, BACK, &clock).ok().unwrap();
        assert_eq!(moved(&log, seen), OFF);
        let seen = log.answers().moved.borrow().len();
        drop(unclocked);
        assert_eq!(moved(&log, seen), ON);
    }
    assert_eq!(mode_registers(&log).len(), commands);
    assert_eq!(synced(&log).len(), synced_before);
}

#[test]
fn a_controller_that_still_runs_keeps_its_clocks() {
    let log = journal_with(REGISTERS, HostIdle::AtFirstRead, Stuck::Transfers);
    let mut bench = Bench::new(&log);
    let _up = up(&log, &mut bench);
    let mut cache = L1Cache::new(Control::new(Block::hooked_at(&log, instances::Cache)));
    let quiet = shut(cache.instruction_cache::<CORE_0>());
    let seen = log.answers().moved.borrow().len();
    let clock = log.read_time();
    let (devices, _) = bench.lend();
    assert_eq!(
        Unclocked::of(devices, &quiet, BACK, &clock).err(),
        Some(PsramStartFailure::Wait(WaitFailure::TimedOut(
            "psram-transaction"
        )))
    );
    assert_eq!(moved(&log, seen), []);
}

/// The way back is made again for a PLL that did not come, and nothing of the PSRAM's has a clock before.
#[test]
fn a_memory_pll_that_comes_at_a_later_try_is_back() {
    let log = journal(REGISTERS, HostIdle::AtFirstRead);
    let mut bench = Bench::new(&log);
    let _up = up(&log, &mut bench);
    let mut cache = L1Cache::new(Control::new(Block::hooked_at(&log, instances::Cache)));
    let quiet = shut(cache.instruction_cache::<CORE_0>());
    let clock = log.read_time();
    let (devices, _) = bench.lend();
    let unclocked = Unclocked::of(devices, &quiet, BACK, &clock).ok().unwrap();
    let (last, off_at) = *log.answers().moved.borrow().last().unwrap();
    assert_eq!(last, Moved::PllGate(false));
    // Longer than a try's first wait for the calibration.
    let comes_at = off_at + 150;
    log.answers().pll_from.set(comes_at);
    let seen = log.answers().moved.borrow().len();
    assert_eq!(unclocked.end().err(), None);
    let moved = log.answers().moved.borrow();
    let source = moved[seen..]
        .iter()
        .find(|(one, _)| *one == Moved::OnPll(true))
        .unwrap();
    assert!(source.1 >= comes_at);
    assert_eq!(moved.last().unwrap().0, Moved::Held(false));
}

/// A PLL that never comes ends the tries: what did not come is told, the controllers stay on the crystal without a clock,
/// and the pads are held.
#[test]
fn a_memory_pll_that_never_comes_is_told_and_the_psram_keeps_no_clock() {
    let log = journal(REGISTERS, HostIdle::AtFirstRead);
    let mut bench = Bench::new(&log);
    let _up = up(&log, &mut bench);
    let mut cache = L1Cache::new(Control::new(Block::hooked_at(&log, instances::Cache)));
    let quiet = shut(cache.instruction_cache::<CORE_0>());
    let clock = log.read_time();
    let (devices, _) = bench.lend();
    let unclocked = Unclocked::of(devices, &quiet, BACK, &clock).ok().unwrap();
    log.answers().pll_from.set(u64::MAX);
    let seen = log.answers().moved.borrow().len();
    assert!(matches!(
        unclocked.end(),
        Err(PsramStartFailure::Wait(WaitFailure::TimedOut(_)))
    ));
    let moved = moved(&log, seen);
    for with_it in [
        Moved::OnPll(true),
        Moved::Function(true),
        Moved::Held(false),
    ] {
        assert!(!moved.contains(&with_it), "{moved:?}");
    }
    let tries = moved.iter().filter(|one| **one == Moved::Bus(true)).count();
    assert!(tries <= 3, "{moved:?}");
}
