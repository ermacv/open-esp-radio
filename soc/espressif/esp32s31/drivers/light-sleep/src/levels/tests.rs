//! The LP clock's level over the words of its block.

use core::cell::Cell;

use oer_portable_machine_mmio::{Block, hook::Hooked};
use oer_portable_machine_model::{JournalLog, Unmarked};
use oer_portable_time_values::Instant;
use oer_soc_espressif_esp32s31_pac::{instances, lp_aonclkrst::LpAonRadioClock};
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;

use super::*;

type Log = JournalLog<FromFacts, Unmarked>;

/// A clock that goes on by a microsecond a look.
#[derive(Default)]
struct Ticking(Cell<u64>);
impl Clock for Ticking {
    fn now(&self) -> Instant {
        self.0.set(self.0.get() + 1);
        Instant::from_micros(self.0.get())
    }
}

/// The source as the word has it.
fn source(log: &Log) -> Option<LpFastSource> {
    LpAonRadioClock::<Hooked<'_, Log, instances::LpAonClkrst>>::new(Block::hooked(log))
        .read_root_clk_conf()
        .fast_clk_sel_variant()
}

/// On the oscillator for as long as the guard lives, and on the crystal behind it, whatever stood there.
#[test]
fn the_lp_clock_leaves_the_crystal_for_the_guard_s_life() {
    for found in [0, u32::MAX] {
        let log = Log::new(FromFacts);
        log.fill(found);
        let clock = Ticking::default();
        let level = RcFast::of(
            LpFastClock::new(LpAonRadioClock::new(Block::hooked_at(
                &log,
                instances::LpAonClkrst,
            ))),
            &clock,
        );
        assert_eq!(source(&log), Some(LpFastSource::RcFast));
        drop(level);
        assert_eq!(source(&log), Some(LpFastSource::Xtal));
    }
}
