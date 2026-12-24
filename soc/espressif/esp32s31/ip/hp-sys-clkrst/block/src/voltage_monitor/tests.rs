//! The clocks over host memory from the block's base.

use super::VoltageMonitorClock;
use oer_soc_espressif_esp32s31_pac::{
    dictionaries::ClockGate, hp_sys_clkrst::HpSysClkrstPvt, instances,
};
use std::vec;

/// The three clocks open with the vendor's divider, whatever stood there, and close whole.
///
/// SOURCE: ESP_IDF_B30AD8BA_S31_PVT_LOOP (`pvt_ctrl_config`, `PVT_CLK_DIV`).
#[test]
fn the_clocks_open_behind_the_vendor_s_divider_and_close_whole() {
    for fill in [0, u32::MAX] {
        let mut words = vec![fill; instances::hp_sys_clkrst::SIZE / 4];
        let mut clock = VoltageMonitorClock::new(
            HpSysClkrstPvt::host(&mut words).expect("memory holds the block"),
        );
        clock.open();
        let word = clock.part.read_pvt0_ctrl0();
        assert_eq!(word.reg_pvt0_clk_div_num(), 1, "{fill:#x}");
        assert_eq!(word.reg_pvt0_sys_clk_en(), ClockGate::Enabled);
        assert_eq!(word.reg_pvt0_clk_en(), ClockGate::Enabled);
        let group = clock.part.read_pvt0_peri_ctrl0();
        assert_eq!(group.reg_pvt0_peri_group3_clk_en(), ClockGate::Enabled);
        clock.close();
        let word = clock.part.read_pvt0_ctrl0();
        assert_eq!(word.reg_pvt0_sys_clk_en(), ClockGate::Disabled);
        assert_eq!(word.reg_pvt0_clk_en(), ClockGate::Disabled);
        let group = clock.part.read_pvt0_peri_ctrl0();
        assert_eq!(group.reg_pvt0_peri_group3_clk_en(), ClockGate::Disabled);
    }
}
