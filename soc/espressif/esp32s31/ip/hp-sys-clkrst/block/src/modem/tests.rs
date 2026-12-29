//! The device on a journal of register accesses.

use oer_portable_machine_mmio::Block;
use oer_portable_machine_model::{Direction, JournalLog};
use oer_soc_espressif_esp32s31_pac::instances;
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;

use super::*;

/// The stores of `change` to the source's word, which lies at `+0x1e0` and reads `found` first.
fn stores(
    found: u32,
    change: impl for<'l> FnOnce(
        &mut ModemClocks<
            oer_portable_machine_mmio::hook::Hooked<
                'l,
                JournalLog<FromFacts>,
                instances::HpSysClkrst,
            >,
        >,
    ),
) -> std::vec::Vec<(u32, u32)> {
    let log = JournalLog::new(FromFacts);
    log.fill(found);
    change(&mut ModemClocks::new(HpSysClkrstRadio::new(
        Block::hooked_at(&log, instances::HpSysClkrst),
    )));
    let written = log.accesses().into_iter();
    written
        .filter(|access| access.direction == Direction::Write)
        .map(|access| (access.offset.get(), access.value))
        .collect()
}

/// The vendor's own words, from what the chip's reset gives, 0x25, to the PLL and back; and from the
/// PLL's to the PLL, as a start behind a reset of one hart finds it: the selector stays.
///
/// SOURCE: `ESP_IDF_B30AD8BA_S31_MODEM_CLOCK_SOURCE`.
#[test]
fn the_modem_s_clock_has_no_source_before_its_selector_moves() {
    for (found, stopped, runs) in [(0x25, 0x05, 0x1d), (0x1d, 0x0d, 0x1d)] {
        assert_eq!(
            stores(found, |clocks| clocks.run_from_pll()),
            [(0x1e0, stopped), (0x1e0, runs)]
        );
    }
    for (found, stopped, runs) in [(0x1d, 0x0d, 0x25), (0x25, 0x05, 0x25)] {
        assert_eq!(
            stores(found, |clocks| clocks.run_from_crystal()),
            [(0x1e0, stopped), (0x1e0, runs)]
        );
    }
}

/// The bus's clock, the source clock, the reset and the reserved bits are kept, set or clear.
#[test]
fn a_change_of_the_source_keeps_the_word_s_other_bits() {
    const SOURCE: u32 = 0b11_1000;
    for found in [0, u32::MAX] {
        let kept = found & !SOURCE;
        assert_eq!(
            stores(found, |clocks| clocks.run_from_pll()),
            [(0x1e0, kept | found & 0x08), (0x1e0, kept | 0x18)]
        );
        assert_eq!(
            stores(found, |clocks| clocks.run_from_crystal()),
            [(0x1e0, kept | found & 0x08), (0x1e0, kept | 0x20)]
        );
    }
}

/// The bus's clock is one field of its word, which lies at `+0x40`, and no other word is written.
#[test]
fn the_register_bus_is_one_bit() {
    for fill in [0, u32::MAX] {
        let log = JournalLog::new(FromFacts);
        log.fill(fill);
        let mut clocks = ModemClocks::new(HpSysClkrstRadio::new(Block::hooked_at(
            &log,
            instances::HpSysClkrst,
        )));
        clocks.open_register_bus();
        clocks.close_register_bus();
        let written: std::vec::Vec<(u32, u32)> = log
            .accesses()
            .into_iter()
            .filter(|access| access.direction == Direction::Write)
            .map(|access| (access.offset.get(), access.value))
            .collect();
        assert_eq!(written, [(0x40, fill | 1), (0x40, fill & !1)]);
    }
}
