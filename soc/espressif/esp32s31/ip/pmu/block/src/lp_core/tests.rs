//! The third core's hold over a model of the core: a sleep it is asked for does to it
//! what the words beside the request say as it is asked.

use std::{cell::RefCell, vec, vec::Vec};

use oer_portable_machine_mmio::Block;
use oer_portable_machine_model::{Answers, JournalLog, Read, Write};
use oer_soc_espressif_esp32s31_pac::pmu::{PmuLpCore, lp_cpu_pwr0, lp_cpu_pwr1};
use oer_soc_espressif_esp32s31_testing_models::regions::pmu::REGION as PMU;

use super::LpCore;

/// What the core does.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Core {
    Runs,
    /// It sleeps, stalled and in reset, and nothing wakes it.
    Held,
    /// It sleeps, and something may bring it back: a wake-up source, or that it was
    /// neither stalled nor reset.
    Sleeps,
}

struct Pmu {
    words: RefCell<Vec<u32>>,
    core: RefCell<Core>,
}

impl Answers for Pmu {
    fn written(&self, write: &Write) {
        let mut words = self.words.borrow_mut();
        words[write.offset.get() as usize / 4] = write.word;
        if write.offset.get() as usize == lp_cpu_pwr1::OFFSET {
            let part = PmuLpCore::host(&mut words).expect("the copy holds the block");
            let sleep = part.read_lp_cpu_pwr0();
            let held = sleep.lp_cpu_slp_stall_en()
                && sleep.lp_cpu_slp_reset_en()
                && !sleep.lp_cpu_slp_bypass_intr_en()
                && part.read_lp_cpu_pwr2().lp_cpu_wakeup_en() == 0;
            *self.core.borrow_mut() = if held { Core::Held } else { Core::Sleeps };
        }
    }

    fn answer(&self, read: &Read) -> u32 {
        self.words.borrow()[read.offset.get() as usize / 4]
    }
}

/// Whatever the program before left in the words, the core is held; so is one that
/// sleeps already.
#[test]
fn the_core_is_held_whatever_was_found() {
    for found in [0, u32::MAX, 0x1ff0_0000, 0x5a5a_a5a5] {
        for core in [Core::Runs, Core::Sleeps, Core::Held] {
            let mut log = JournalLog::new(Pmu {
                words: RefCell::new(vec![found; PMU.bytes() / 4]),
                core: RefCell::new(core),
            });
            let block = log.block(PMU, 0);
            let mut device = LpCore::new(PmuLpCore::new(
                Block::hooked(&log, block).expect("the journal holds the block"),
            ));
            device.hold();
            drop(device);
            assert_eq!(
                *log.answers().core.borrow(),
                Core::Held,
                "{found:#x}, {core:?}"
            );
        }
    }
}

/// Of a core as the reset leaves it the hold changes two fields: that a sleep stalls it
/// and that it lays it in reset.
#[test]
fn a_core_at_its_reset_is_changed_by_the_stall_and_the_reset_alone() {
    // SOURCE: the model's reset of `LP_CPU_PWR0`; HW_S31_WORDS_AT_BOOT_20261224.
    let before = 0x1ff0_0000_u32;
    let mut words = vec![0; PMU.bytes() / 4];
    words[lp_cpu_pwr0::OFFSET / 4] = before;
    let mut device = LpCore::new(PmuLpCore::host(&mut words).expect("memory holds the block"));
    device.hold();
    drop(device);
    let changed = words[lp_cpu_pwr0::OFFSET / 4] ^ before;
    assert_eq!(changed.count_ones(), 2, "{changed:#x}");
}
