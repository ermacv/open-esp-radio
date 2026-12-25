//! What the radio's task says on its lane at each pass with work, and what a line costs it there:
//! the cycles of the whole call, its clock's read among them. The lane is off until the host asks.

use oer_hil_agent::lanes::{Lane, Said};
use oer_hil_services_wifi_port::{Cost, Lines as Told};
use oer_portable_machine_riscv::HartCycles;
use oer_portable_time_contracts_clock::Clock as _;
use oer_portable_time_contracts_settle::SettleCounter as _;
use oer_portable_values_counter::Reading;
use oer_protocols_host_link_device::log;
use oer_protocols_host_link_line::text;
use oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter;

/// The lines that wait for the link.
pub(crate) const LINES: usize = 16;

pub(crate) struct Lines {
    lane: Lane<'static, crate::LevelClock, LINES>,
    clock: crate::LevelClock,
    cycles: CycleCounter,
    told: Told,
}

impl Lines {
    pub(crate) fn new(
        lane: Lane<'static, crate::LevelClock, LINES>,
        clock: crate::LevelClock,
        cycles: CycleCounter,
    ) -> Self {
        Self {
            lane,
            clock,
            cycles,
            told: Told::default(),
        }
    }

    /// Say a pass behind which the MAC's handler has counted `ends` chains' ends.
    pub(crate) fn pass(&mut self, ends: u32) {
        let Self {
            lane,
            clock,
            cycles,
            told,
        } = self;
        let mut count = |said, of: fn(&mut Told) -> &mut Cost, begun: Reading<HartCycles>| {
            let spent = cycles.sample().since(begun).count();
            match said {
                Said::Queued => add(of(told), spent),
                Said::Lost => add(&mut told.lost, spent),
                Said::NotAsked => add(&mut told.not_asked, spent),
            }
        };
        let begun = cycles.sample();
        let said = log!(lane, Info, "a pass is over");
        count(said, |told| &mut told.bare, begun);
        let begun = cycles.sample();
        let said = log!(lane, Info, "{} chains ended", ends);
        count(said, |told| &mut told.number, begun);
        let begun = cycles.sample();
        let said = log!(lane, Info, "the pass was {}", text!("with work"));
        count(said, |told| &mut told.word, begun);
        // Never let through by the levels that the scenario asks.
        let begun = cycles.sample();
        let said = log!(lane, Debug, "{} chains ended", ends);
        count(said, |told| &mut told.bare, begun);
        let begun = cycles.sample();
        let _now = core::hint::black_box(clock.now());
        count(Said::Queued, |told| &mut told.clock, begun);
    }

    /// The costs since they were taken last.
    pub(crate) fn take(&mut self) -> Told {
        core::mem::take(&mut self.told)
    }
}

/// One more call that took `spent`.
fn add(cost: &mut Cost, spent: u32) {
    cost.least = if cost.times == 0 {
        spent
    } else {
        cost.least.min(spent)
    };
    cost.times = cost.times.saturating_add(1);
    cost.most = cost.most.max(spent);
    cost.all = cost.all.saturating_add(spent);
}
