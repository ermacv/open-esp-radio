//! The platform words' gates, each held or free.
use super::{I2cMasterSource, PlatformClock, PlatformClocks};
use oer_soc_espressif_esp32s31_pac::modem_lpcon::ModemLpconChipClocks;
use oer_soc_espressif_esp32s31_pac::modem_syscon::clk_conf::ClkI2cMstSel160m;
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
    fn set_i2c_master_source(&mut self, source: ClkI2cMstSel160m) {
        self.0 = source;
    }
}

/// The radio's own gates: a hold opens a closed gate, a release closes it,
/// every other bit of the word as it was.
#[test]
fn a_hold_opens_the_radio_s_gate_and_its_release_closes_it_keeping_every_other_bit() {
    let (mut lpcon, mut clkrst) = memory();
    let mut clocks = PlatformClocks::host(&mut lpcon, &mut clkrst).expect("memory holds the words");
    let mut source = Source(ClkI2cMstSel160m::Default);
    for clock in [
        PlatformClock::AnalogI2cMaster,
        PlatformClock::ModemCoexistence,
    ] {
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
    let lpcon = ModemLpconChipClocks::host(&mut lpcon).expect("memory holds the word");
    assert_eq!(lpcon.read_clk_conf().record_word(), 0xa5a5_a5a0);
}

/// Whatever the boot left (every gate open, the source selected), a
/// release writes the radio's gates closed and the source's reset value.
/// Nothing found is given back.
#[test]
fn a_release_writes_the_known_values_whatever_the_boot_left() {
    let (mut lpcon, mut clkrst) = memory();
    let mut clocks = PlatformClocks::host(&mut lpcon, &mut clkrst).expect("memory holds the words");
    for clock in ALL {
        clocks.set_gate(
            clock,
            oer_soc_espressif_esp32s31_pac::dictionaries::ClockGate::Enabled,
        );
    }
    let mut source = Source(ClkI2cMstSel160m::I2cMst160m);
    for clock in ALL {
        clocks.acquire(clock, &mut source);
    }
    assert_eq!(
        source.0,
        ClkI2cMstSel160m::I2cMst160m,
        "the hold selects 160 MHz"
    );
    for clock in ALL {
        clocks.release(clock, &mut source);
    }
    assert!(!clocks.gate_open(PlatformClock::AnalogI2cMaster));
    assert!(!clocks.gate_open(PlatformClock::ModemCoexistence));
    assert_eq!(
        source.0,
        ClkI2cMstSel160m::Default,
        "the select's reset value"
    );
}

/// The 160 MHz reference's gate is not the radio's: a hold opens it, and
/// no release writes it, whatever was there.
#[test]
fn the_160_mhz_gate_is_opened_and_never_written_at_a_release() {
    for before in [
        oer_soc_espressif_esp32s31_pac::dictionaries::ClockGate::Disabled,
        oer_soc_espressif_esp32s31_pac::dictionaries::ClockGate::Enabled,
    ] {
        let (mut lpcon, mut clkrst) = memory();
        let mut source = Source(ClkI2cMstSel160m::Default);
        {
            let mut clocks =
                PlatformClocks::host(&mut lpcon, &mut clkrst).expect("memory holds the words");
            clocks.set_gate(PlatformClock::Pll160m, before);
            clocks.acquire(PlatformClock::Pll160m, &mut source);
            assert!(clocks.gate_open(PlatformClock::Pll160m), "the hold opens");
        }
        let held = clkrst.clone();
        {
            let mut clocks =
                PlatformClocks::host(&mut lpcon, &mut clkrst).expect("memory holds the words");
            clocks.clocks.pll160m = super::ClockState::Held;
            clocks.release(PlatformClock::Pll160m, &mut source);
        }
        assert_eq!(clkrst, held, "the release writes nothing");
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
    use oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::modem_ctrl0::RegModemClkEn;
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
            w.set_modem_apb_clk_en().clear_modem_rst_en();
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
