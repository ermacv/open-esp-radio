//! The word over host memory from the block's base.

use super::*;
use oer_portable_machine_mmio::Host;
use oer_soc_espressif_esp32s31_pac::instances;
use std::{vec, vec::Vec};

fn words(fill: u32) -> Vec<u32> {
    vec![fill; instances::hp_sys_clkrst::SIZE / 4]
}

fn device(words: &mut [u32]) -> PsramControllerClock<Host<'_>> {
    PsramControllerClock::new(HpSysClkrstPsramClock::host(words).expect("host memory holds it"))
}

#[test]
fn the_psram_controller_s_resets_move_together_and_its_clocks_open() {
    let mut memory = words(0);
    let mut word = device(&mut memory);
    word.reset_controller(Reset::Asserted);
    word.open_bus();
    word.select_memory_pll();
    word.open_function();
    drop(word);
    let view = HpSysClkrstPsramClock::host(&mut memory).expect("host memory holds it");
    let psram = view.read_psram_ctrl0();
    assert_eq!(psram.reg_psram_axi_rst_en(), Reset::Asserted);
    assert_eq!(psram.reg_psram_apb_rst_en(), Reset::Asserted);
    assert_eq!(psram.reg_psram_sys_clk_en(), ClockGate::Enabled);
    assert_eq!(psram.reg_psram_pll_clk_en(), ClockGate::Enabled);
    assert_eq!(psram.reg_psram_core_clk_en(), ClockGate::Enabled);
    assert_eq!(
        psram.reg_psram_clk_src_sel_variant(),
        Some(RegPsramClkSrcSel::Mpll)
    );
    drop(view);
    let mut word = device(&mut memory);
    word.reset_controller(Reset::Released);
    drop(word);
    let view = HpSysClkrstPsramClock::host(&mut memory).expect("host memory holds it");
    let psram = view.read_psram_ctrl0();
    assert_eq!(psram.reg_psram_axi_rst_en(), Reset::Released);
    assert_eq!(psram.reg_psram_apb_rst_en(), Reset::Released);
}
