//! The platform words' gates, each held or free.
use super::{I2cMasterSource, PlatformClock, PlatformClocks};
use oer_chips_esp32s31_pac::modem_syscon::clk_conf::ClkI2cMstSel160m;
use oer_chips_esp32s31_pac::{hp_sys_clkrst::HpSysClkrstPll160, modem_lpcon::ModemLpconChipClocks};
use std::{vec, vec::Vec};

/// `MODEM_LPCON` up to `CLK_CONF` and `HP_SYS_CLKRST` up to `REF_160M_CTRL0`.
fn memory() -> (Vec<u32>, Vec<u32>) {
    (vec![0xa5a5_a5a0; 0x20 / 4], vec![0xa5a5_a400; 0x184 / 4])
}

const ALL: [PlatformClock; 3] = [
    PlatformClock::Pll160m,
    PlatformClock::AnalogI2cMaster,
    PlatformClock::ModemCoexistence,
];

/// A test's analog-I2C master source select.
struct Source(ClkI2cMstSel160m);

impl I2cMasterSource for Source {
    fn i2c_master_source(&self) -> ClkI2cMstSel160m {
        self.0
    }
    fn set_i2c_master_source(&mut self, source: ClkI2cMstSel160m) {
        self.0 = source;
    }
}

#[test]
fn a_hold_opens_a_closed_gate_and_its_release_closes_it_keeping_every_other_bit() {
    let (mut lpcon, mut clkrst) = memory();
    let mut clocks = PlatformClocks::host(&mut lpcon, &mut clkrst).expect("memory holds the words");
    let mut source = Source(ClkI2cMstSel160m::Default);
    for clock in ALL {
        assert!(!clocks.gate_open(clock));
        clocks.acquire(clock, &mut source);
        assert!(clocks.gate_open(clock), "{clock:?}: the hold opens");
        clocks.acquire(clock, &mut source);
        assert!(
            clocks.gate_open(clock),
            "{clock:?}: a held clock stays held"
        );
        clocks.release(clock, &mut source);
        assert!(!clocks.gate_open(clock), "{clock:?}: the release closes");
        clocks.release(clock, &mut source);
        assert!(
            !clocks.gate_open(clock),
            "{clock:?}: a free clock stays free"
        );
    }
    assert_eq!(source.0, ClkI2cMstSel160m::Default, "the source as found");
    drop(clocks);
    let clkrst = HpSysClkrstPll160::host(&mut clkrst).expect("memory holds the word");
    assert_eq!(
        clkrst.read_ref_160m_ctrl0().record_word(),
        0xa5a5_a400,
        "every other bit of the word keeps its value"
    );
    let lpcon = ModemLpconChipClocks::host(&mut lpcon).expect("memory holds the word");
    assert_eq!(lpcon.read_clk_conf().record_word(), 0xa5a5_a5a0);
}

/// A gate the boot left open stays open after the release, and the
/// analog-I2C master's source is selected while held and written back as
/// found.
#[test]
fn a_gate_found_open_stays_open_and_the_source_goes_back_as_found() {
    let (mut lpcon, mut clkrst) = memory();
    let mut clocks = PlatformClocks::host(&mut lpcon, &mut clkrst).expect("memory holds the words");
    let mut source = Source(ClkI2cMstSel160m::Default);
    for clock in ALL {
        clocks.acquire(clock, &mut source);
    }
    assert_eq!(
        source.0,
        ClkI2cMstSel160m::I2cMst160m,
        "the hold selects 160 MHz"
    );
    // A second epoch starts with every gate open, as the boot leaves two.
    for clock in ALL {
        clocks.release(clock, &mut source);
        clocks.set_gate(clock, true);
    }
    assert_eq!(source.0, ClkI2cMstSel160m::Default);
    for clock in ALL {
        clocks.acquire(clock, &mut source);
        clocks.release(clock, &mut source);
        assert!(clocks.gate_open(clock), "{clock:?}: found open, left open");
    }
}

#[test]
fn the_wifi_power_gate_is_opened_and_closed_by_its_own_edges() {
    let (mut lpcon, mut clkrst) = memory();
    let mut clocks = PlatformClocks::host(&mut lpcon, &mut clkrst).expect("memory holds the words");
    clocks.open_wifi_power();
    assert!(clocks.wifi_power_open());
    assert!(ALL.iter().all(|clock| !clocks.gate_open(*clock)));
    clocks.close_wifi_power();
    assert!(!clocks.wifi_power_open());
}

#[test]
fn the_modem_low_power_word_is_read_only_with_the_radio_s_open_bus() {
    use crate::radio::phy::registers::host::with_registers_memory;
    use oer_chips_esp32s31_pac::hp_sys_clkrst::modem_ctrl0::RegModemClkEn;
    let (mut lpcon, mut clkrst) = memory();
    let clocks = PlatformClocks::host(&mut lpcon, &mut clkrst).expect("memory holds the words");
    let closed = clocks.observe(&crate::radio::phy::power_words::ModemBus::Closed);
    assert_eq!(closed.modem_lpcon_clk_conf, None);
    assert_eq!(closed.hp_sys_clkrst_ref_160m_ctrl0, 0xa5a5_a400);
    let (open, _) = with_registers_memory(0, |registers| {
        let parts = &mut registers.peripherals;
        parts.hp_sys_clkrst_radio.modify_modem_ctrl0(|w| {
            w.set_reg_modem_clk_en(RegModemClkEn::Enabled);
        });
        parts.hp_sys_clkrst_radio.modify_modem_conf(|w| {
            w.set_modem_apb_clk_en(true).set_modem_rst_en(false);
        });
        let (_, bus) = registers.observe_power();
        assert!(
            matches!(bus, crate::radio::phy::power_words::ModemBus::Open { .. }),
            "the gate words read open"
        );
        clocks.observe(&bus)
    });
    assert_eq!(open.modem_lpcon_clk_conf, Some(0xa5a5_a5a0));
    assert_eq!(open.hp_sys_clkrst_ref_160m_ctrl0, 0xa5a5_a400);
}
