//! The device on a journal of register accesses.

use oer_portable_machine_mmio::{Block, hook::Hooked};
use oer_portable_machine_model::{Direction, JournalLog, Probe};
use oer_soc_espressif_esp32s31_pac::{dictionaries::Reset, instances};
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;
use std::vec::Vec;

use super::*;

type Log = JournalLog<FromFacts>;

/// The device over a journal, or over the probe of a question about one.
fn clocks<H: oer_portable_machine_mmio::hook::Hook>(
    hook: &H,
) -> ModemClocks<Hooked<'_, H, instances::HpSysClkrst>> {
    ModemClocks::new(HpSysClkrstRadio::new(Block::hooked_at(
        hook,
        instances::HpSysClkrst,
    )))
}

/// What the source's word holds: the fields that move, and the three that nobody of ours writes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Source {
    on_pll: bool,
    pll: ClockGate,
    crystal: ClockGate,
    kept: (ClockGate, Reset, ClockGate),
}

fn source(probe: &Probe) -> Source {
    let word = clocks(probe).source();
    Source {
        on_pll: word.modem_clk_source_sel(),
        pll: word.modem_pll_clk_en(),
        crystal: word.modem_xtal_clk_en(),
        kept: (
            word.modem_apb_clk_en(),
            word.modem_rst_en(),
            word.modem_clk_en(),
        ),
    }
}

/// The stores of the source's word that `change` makes, and that it makes no other.
fn stores(log: &Log, change: impl FnOnce()) -> Vec<Source> {
    let before = log.accesses().len();
    let earlier = log.writes_of(source).len();
    change();
    let made = log.accesses();
    let writes = made[before..]
        .iter()
        .filter(|access| access.direction == Direction::Write);
    let stores: Vec<_> = log.writes_of(source)[earlier..]
        .iter()
        .map(|(_, stored)| *stored)
        .collect();
    assert_eq!(writes.count(), stores.len(), "no other word is written");
    stores
}

const CRYSTAL: [bool; 3] = [false, false, true];
const PLL: [bool; 3] = [true, true, false];

/// The word with the source's three fields `[on_pll, pll, crystal]`.
fn at([on_pll, pll, crystal]: [bool; 3], kept: (ClockGate, Reset, ClockGate)) -> Source {
    let gate = |open: bool| {
        if open {
            ClockGate::Enabled
        } else {
            ClockGate::Disabled
        }
    };
    Source {
        on_pll,
        pll: gate(pll),
        crystal: gate(crystal),
        kept,
    }
}

/// From what the chip's reset gives, the crystal, to the PLL and back; and from the PLL's to the PLL,
/// as a start behind a reset of one hart finds it: the selector stays while both gates are shut.
///
/// SOURCE: `ESP_IDF_B30AD8BA_S31_MODEM_CLOCK_SOURCE`.
#[test]
fn the_modem_s_clock_has_no_source_before_its_selector_moves() {
    let log = Log::new(FromFacts);
    // The chip's reset: the APB's clock and the source clock on, the modem's reset released.
    let kept = (ClockGate::Enabled, Reset::Released, ClockGate::Enabled);
    let shut = |on_pll| at([on_pll, false, false], kept);
    let mut clocks = clocks(&log);
    let mut runs = |change: fn(&mut ModemClocks<Hooked<'_, Log, instances::HpSysClkrst>>)| {
        stores(&log, || change(&mut clocks))
    };
    assert_eq!(
        runs(|clocks| clocks.run_from_crystal()),
        [shut(false), at(CRYSTAL, kept)]
    );
    assert_eq!(
        runs(|clocks| clocks.run_from_pll()),
        [shut(false), at(PLL, kept)]
    );
    assert_eq!(
        runs(|clocks| clocks.run_from_pll()),
        [shut(true), at(PLL, kept)]
    );
    assert_eq!(
        runs(|clocks| clocks.run_from_crystal()),
        [shut(true), at(CRYSTAL, kept)]
    );
}

/// The bus's clock, the source clock, the reset and the reserved bits are kept, set or clear.
#[test]
fn a_change_of_the_source_keeps_the_word_s_other_bits() {
    for found in [0, u32::MAX] {
        let same = |change: fn(&mut ModemClocks<Hooked<'_, Log, instances::HpSysClkrst>>),
                    sources: fn(&mut modem_conf::W)| {
            let parted = oer_portable_machine_model::compare_runs(
                || FromFacts,
                |log: &mut Log| {
                    log.fill(found);
                    change(&mut clocks(log));
                },
                |log| {
                    log.fill(found);
                    let part = &mut clocks(log).part;
                    part.modify_modem_conf(|w| {
                        w.set_modem_pll_clk_en(ClockGate::Disabled)
                            .set_modem_xtal_clk_en(ClockGate::Disabled);
                    });
                    part.modify_modem_conf(sources);
                },
            );
            assert_eq!(parted, None, "over {found:#x}");
        };
        same(
            |clocks| clocks.run_from_pll(),
            |w| {
                w.set_modem_clk_source_sel()
                    .set_modem_pll_clk_en(ClockGate::Enabled);
            },
        );
        same(
            |clocks| clocks.run_from_crystal(),
            |w| {
                w.clear_modem_clk_source_sel()
                    .set_modem_xtal_clk_en(ClockGate::Enabled);
            },
        );
    }
}

/// The bus's clock is one field of its word, and no other word is written.
#[test]
fn the_register_bus_is_one_bit() {
    for fill in [0, u32::MAX] {
        let parted = oer_portable_machine_model::compare_runs(
            || FromFacts,
            |log: &mut Log| {
                log.fill(fill);
                let mut clocks = clocks(log);
                clocks.open_register_bus();
                clocks.close_register_bus();
            },
            |log| {
                log.fill(fill);
                let part = &mut clocks(log).part;
                for gate in [RegModemClkEn::Enabled, RegModemClkEn::Disabled] {
                    part.modify_modem_ctrl0(|w| {
                        w.set_reg_modem_clk_en(gate);
                    });
                }
            },
        );
        assert_eq!(parted, None, "over {fill:#x}");
    }
}
