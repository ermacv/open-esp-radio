//! The radio's platform clocks: the gate of the 160 MHz reference
//! (`HP_SYS_CLKRST.REF_160M_CTRL0`) and the analog-I2C master's,
//! coexistence's and Wi-Fi power's gates (`MODEM_LPCON.CLK_CONF`).
//!
//! At run time the radio's owner is these words' one writer: the build's
//! only writers of them are this module's, on the radio's level
//! (`research/449-report-2026-11-28.md`, §2, found by the compiler). So
//! the split hands them to the radio domain's shared registers. Each clock
//! is taken by the edges of one dependency of the modem clock accounting
//! (the modem PLL source, the analog-I2C master, coexistence), which come
//! once on and once off: so a clock is held or free, with no count.
//!
//! What each gate's edge does: a clock's hold opens its gate, and its
//! release writes a known value. Nothing is read first and kept.
//!
//! - **160 MHz reference**: not the radio's. Its parent BBPLL is the
//!   bootstrap's, and the console's PLL chain hangs on the gate: a hold
//!   opens it, and a release writes nothing.
//! - **Analog-I2C master, coexistence**: the root's clock links of
//!   `I2C_ANA_MST` (`master`) and `COEX` (`function`), through their
//!   generated controls; the radio's at run time. A release closes them.
//!   The analog-I2C master's hold also selects its 160 MHz source
//!   (`MODEM_SYSCON.CLK_CONF.CLK_I2C_MST_SEL_160M`), and its release writes
//!   the select's reset value.
//! - **Wi-Fi power**: opened first by Wi-Fi's power-up and closed last by
//!   its power-down ([`Self::open_wifi_power`], [`Self::close_wifi_power`]).
//!
//! No edge waits: a gate takes effect with its write.

use crate::radio::phy::power_words::ModemBus;
use oer_portable_mmio::{At, Placement};
use oer_soc_espressif_esp32s31_pac::{
    hp_sys_clkrst::HpSysClkrstPll160, instances, modem_lpcon::ModemLpconChipClocks,
    modem_syscon::clk_conf::ClkI2cMstSel160m, ownership::ChipClockPeripherals,
};

#[cfg(test)]
mod tests;

/// A clock whose gate lies in a word the radio's platform clocks hold.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PlatformClock {
    /// The 160 MHz reference that feeds the modem PLL source.
    Pll160m,
    /// The analog-I2C master clock gate in `MODEM_LPCON.CLK_CONF`.
    AnalogI2cMaster,
    /// The modem coexistence clock gate in `MODEM_LPCON.CLK_CONF`.
    ModemCoexistence,
}

/// The analog-I2C master's source select, which its device holds with its
/// gate: in `MODEM_SYSCON`, lent by the modem's registers.
pub(crate) trait I2cMasterSource {
    /// Write the select.
    fn set_i2c_master_source(&mut self, source: ClkI2cMstSel160m);
}

/// The radio's platform clocks as the accounting's edges reach them: the
/// domain's [`PlatformClocks`], or a test's record of the edges.
pub(crate) trait PlatformGates {
    /// Hold `clock`: its gate opens.
    fn acquire(&mut self, clock: PlatformClock, source: &mut impl I2cMasterSource);
    /// Release `clock`: its gate's known value at rest.
    fn release(&mut self, clock: PlatformClock, source: &mut impl I2cMasterSource);
}

impl<P: Placement, Q: Placement> PlatformGates for PlatformClocks<P, Q> {
    fn acquire(&mut self, clock: PlatformClock, source: &mut impl I2cMasterSource) {
        PlatformClocks::acquire(self, clock, source);
    }
    fn release(&mut self, clock: PlatformClock, source: &mut impl I2cMasterSource) {
        PlatformClocks::release(self, clock, source);
    }
}

/// A platform clock: free, or held.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum ClockState {
    #[default]
    Free,
    Held,
}

/// Each platform clock's state.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Clocks {
    pll160m: ClockState,
    analog_i2c: ClockState,
    coexistence: ClockState,
}

impl Clocks {
    fn of(&mut self, clock: PlatformClock) -> &mut ClockState {
        match clock {
            PlatformClock::Pll160m => &mut self.pll160m,
            PlatformClock::AnalogI2cMaster => &mut self.analog_i2c,
            PlatformClock::ModemCoexistence => &mut self.coexistence,
        }
    }
}

/// The words of the platform clocks and each clock's state.
pub(crate) struct PlatformClocks<
    P: Placement = At<instances::ModemLpcon>,
    Q: Placement = At<instances::HpSysClkrst>,
> {
    lpcon: ModemLpconChipClocks<P>,
    pll_f160m: HpSysClkrstPll160<Q>,
    clocks: Clocks,
}

impl PlatformClocks {
    /// The words with no holder. This performs no MMIO.
    pub(crate) fn new(parts: ChipClockPeripherals) -> Self {
        let ChipClockPeripherals {
            modem_lpcon_chip_clocks,
            hp_sys_clkrst_pll160,
        } = parts;
        Self {
            lpcon: modem_lpcon_chip_clocks,
            pll_f160m: hp_sys_clkrst_pll160,
            clocks: Clocks::default(),
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
impl<P: Placement, Q: Placement> PlatformClocks<P, Q> {
    /// The words over `lpcon` and `pll_f160m` at a test's placement, with
    /// no holder. No MMIO.
    pub(crate) const fn of_parts(
        lpcon: ModemLpconChipClocks<P>,
        pll_f160m: HpSysClkrstPll160<Q>,
    ) -> Self {
        Self {
            lpcon,
            pll_f160m,
            clocks: Clocks {
                pll160m: ClockState::Free,
                analog_i2c: ClockState::Free,
                coexistence: ClockState::Free,
            },
        }
    }
}

#[cfg(test)]
impl<'a, 'b> PlatformClocks<oer_portable_mmio::Host<'a>, oer_portable_mmio::Host<'b>> {
    /// The words over host memory from each instance's base.
    pub(crate) fn host(
        modem_lpcon: &'a mut [u32],
        hp_sys_clkrst: &'b mut [u32],
    ) -> Result<Self, oer_portable_mmio::HostTooSmall> {
        Ok(Self {
            lpcon: ModemLpconChipClocks::host(modem_lpcon)?,
            pll_f160m: HpSysClkrstPll160::host(hp_sys_clkrst)?,
            clocks: Clocks::default(),
        })
    }
}

#[cfg(test)]
impl<P: Placement, Q: Placement> PlatformClocks<P, Q> {
    /// Whether the Wi-Fi power gate reads open.
    pub(crate) fn wifi_power_open(&self) -> bool {
        self.lpcon.read_clk_conf().clk_wifipwr_en()
            == oer_soc_espressif_esp32s31_pac::dictionaries::ClockGate::Enabled
    }
}

impl<P: Placement, Q: Placement> PlatformClocks<P, Q> {
    /// Hold `clock`: open its gate (and select the analog-I2C master's
    /// source). A clock held already changes nothing.
    pub(crate) fn acquire(&mut self, clock: PlatformClock, source: &mut impl I2cMasterSource) {
        if let ClockState::Held = *self.clocks.of(clock) {
            return;
        }
        self.set_gate(
            clock,
            oer_soc_espressif_esp32s31_pac::dictionaries::ClockGate::Enabled,
        );
        if let PlatformClock::AnalogI2cMaster = clock {
            // SOURCE: ESP-IDF 4d80c1b2
            // `esp_hal_regi2c/esp32s31/include/hal/regi2c_ctrl_ll.h:66-69`
            // (`regi2c_ctrl_ll_master_configure_clock`).
            source.set_i2c_master_source(ClkI2cMstSel160m::I2cMst160m);
        }
        *self.clocks.of(clock) = ClockState::Held;
    }

    /// Release `clock`: the source before the gate. The analog-I2C master's
    /// select goes to its reset value and its gate closes; coexistence's
    /// gate closes. The 160 MHz reference's gate is not the radio's to
    /// close: nothing is written. A free clock changes nothing.
    pub(crate) fn release(&mut self, clock: PlatformClock, source: &mut impl I2cMasterSource) {
        if let ClockState::Free = *self.clocks.of(clock) {
            return;
        }
        match clock {
            // Not the radio's to close. SOURCE:
            // HW_S31_REF160M_GATE_HOLDS_CONSOLE_20261128: in a power turn
            // that closed this gate among its writes, the USB Serial JTAG
            // console went down and the gate's opening did not bring it
            // back; which write took it down is not established. Its owner
            // is the PLL chain's.
            PlatformClock::Pll160m => {}
            PlatformClock::AnalogI2cMaster => {
                // SOURCE: S31_ESP_PACS_SVD and the IDF header (the select's
                // reset value 0, `ClkI2cMstSel160m::Default`).
                source.set_i2c_master_source(ClkI2cMstSel160m::Default);
                self.set_gate(
                    clock,
                    oer_soc_espressif_esp32s31_pac::dictionaries::ClockGate::Disabled,
                );
            }
            PlatformClock::ModemCoexistence => self.set_gate(
                clock,
                oer_soc_espressif_esp32s31_pac::dictionaries::ClockGate::Disabled,
            ),
        }
        *self.clocks.of(clock) = ClockState::Free;
    }

    /// Open the Wi-Fi power gate: the first write of Wi-Fi's power-up.
    ///
    /// SOURCE: esp-hal 1f646c5 `esp-hal/src/rtc_cntl/rtc/esp32s31.rs:670`
    /// and `esp-hal/src/soc/esp32s31/regi2c.rs` (`enable_wifi_power_clock`).
    pub(crate) fn open_wifi_power(&mut self) {
        self.lpcon.set_modem_pwr_wifi_power_clock(
            oer_soc_espressif_esp32s31_pac::dictionaries::ClockGate::Enabled,
        );
    }

    /// Close the Wi-Fi power gate: the last write of Wi-Fi's power-down.
    pub(crate) fn close_wifi_power(&mut self) {
        self.lpcon.set_modem_pwr_wifi_power_clock(
            oer_soc_espressif_esp32s31_pac::dictionaries::ClockGate::Disabled,
        );
    }

    /// Whether `clock`'s gate reads open: a test's and a diagnostic's
    /// reading; no edge reads it.
    #[cfg(test)]
    pub(crate) fn gate_open(&self, clock: PlatformClock) -> bool {
        match clock {
            PlatformClock::Pll160m => self.pll_f160m.read_ref_160m_ctrl0().reg_ref_160m_clk_en(),
            PlatformClock::AnalogI2cMaster => {
                self.lpcon.read_clk_conf().clk_i2c_mst_en()
                    == oer_soc_espressif_esp32s31_pac::dictionaries::ClockGate::Enabled
            }
            PlatformClock::ModemCoexistence => {
                self.lpcon.read_clk_conf().clk_coex_en()
                    == oer_soc_espressif_esp32s31_pac::dictionaries::ClockGate::Enabled
            }
        }
    }

    fn set_gate(
        &mut self,
        clock: PlatformClock,
        gate: oer_soc_espressif_esp32s31_pac::dictionaries::ClockGate,
    ) {
        match clock {
            // SOURCE: ESP-IDF 4d80c1b2 `components/esp_hal_clock/esp32s31/include/hal/clk_gate_ll.h:321-327`.
            PlatformClock::Pll160m => self.pll_f160m.modify_ref_160m_ctrl0(|w| match gate {
                oer_soc_espressif_esp32s31_pac::dictionaries::ClockGate::Enabled => {
                    w.set_reg_ref_160m_clk_en();
                }
                oer_soc_espressif_esp32s31_pac::dictionaries::ClockGate::Disabled => {
                    w.clear_reg_ref_160m_clk_en();
                }
            }),
            PlatformClock::AnalogI2cMaster => self.lpcon.set_i2c_ana_mst_master_clock(gate),
            PlatformClock::ModemCoexistence => self.lpcon.set_coex_function_clock(gate),
        }
    }

    /// The two words as the hardware has them, `MODEM_LPCON.CLK_CONF` only
    /// behind the modem register bus `bus` proves open. Writes nothing.
    pub(crate) fn observe(&self, bus: &ModemBus<'_>) -> ChipClockWords {
        ChipClockWords {
            hp_sys_clkrst_ref_160m_ctrl0: self.pll_f160m.read_ref_160m_ctrl0().record_word(),
            modem_lpcon_clk_conf: match bus {
                ModemBus::Open { .. } => Some(self.lpcon.read_clk_conf().record_word()),
                ModemBus::Closed => None,
            },
        }
    }
}

/// The platform clock words for a diagnostic record.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChipClockWords {
    /// The 160 MHz reference's gate.
    pub hp_sys_clkrst_ref_160m_ctrl0: u32,
    /// The modem low-power clock gates; absent while the modem register bus
    /// is closed: not read.
    pub modem_lpcon_clk_conf: Option<u32>,
}
