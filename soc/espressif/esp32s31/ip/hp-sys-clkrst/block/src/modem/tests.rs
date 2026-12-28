//! The device on a journal of register accesses.

use oer_portable_machine_mmio::Block;
use oer_portable_machine_model::{AsWritten, Direction, JournalLog};
use oer_soc_espressif_esp32s31_testing_models::regions::hp_sys_clkrst::REGION;

use super::*;

/// What one store of the modem's clock word says.
#[derive(Debug, Eq, PartialEq)]
struct Stored {
    /// The selector names the PLL, not the crystal.
    on_pll: bool,
    pll_gate: bool,
    crystal_gate: bool,
}

/// The source a change goes to.
#[derive(Clone, Copy)]
enum To {
    Pll,
    Crystal,
}

/// Every store of the change to `to` over a word of `fill`, in its order. The modem's
/// bus stays clocked and out of its reset through each.
fn stores(fill: u32, to: To) -> std::vec::Vec<Stored> {
    let mut log = JournalLog::new(AsWritten);
    let memory = log.block(REGION, fill);
    let mut clkrst = ModemClocks::new(HpSysClkrstRadio::new(
        Block::hooked(&log, memory).expect("the memory holds the part"),
    ));
    match to {
        To::Pll => clkrst.run_from_pll(),
        To::Crystal => clkrst.run_from_crystal(),
    }
    log.accesses()
        .into_iter()
        .filter(|access| access.direction == Direction::Write)
        .map(|access| {
            let mut words = std::vec![0; instances::hp_sys_clkrst::SIZE / 4];
            words[access.offset.get() as usize / 4] = access.value;
            let word = HpSysClkrstRadio::host(&mut words)
                .expect("the words hold the part")
                .read_modem_conf();
            assert!(word.modem_apb_clk_en() && word.modem_clk_en() && !word.modem_rst_en());
            Stored {
                on_pll: word.modem_clk_source_sel(),
                pll_gate: word.modem_pll_clk_en(),
                crystal_gate: word.modem_xtal_clk_en(),
            }
        })
        .collect()
}

const fn stored(on_pll: bool, pll_gate: bool, crystal_gate: bool) -> Stored {
    Stored {
        on_pll,
        pll_gate,
        crystal_gate,
    }
}

#[test]
fn the_modem_s_clock_has_no_source_before_its_selector_moves() {
    for fill in [0, u32::MAX] {
        assert_eq!(
            stores(fill, To::Pll),
            [stored(false, false, false), stored(true, true, false)],
            "to the PLL, over {fill:#x}"
        );
        assert_eq!(
            stores(fill, To::Crystal),
            [stored(true, false, false), stored(false, false, true)],
            "to the crystal, over {fill:#x}"
        );
    }
}
/// The bus's clock is one field of its word, which lies at `+0x40`, and no other word is written.
#[test]
fn the_register_bus_is_one_bit() {
    for fill in [0, u32::MAX] {
        let mut log = JournalLog::new(AsWritten);
        let memory = log.block(REGION, fill);
        let mut clocks = ModemClocks::new(HpSysClkrstRadio::new(
            Block::hooked(&log, memory).expect("the memory holds the part"),
        ));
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
