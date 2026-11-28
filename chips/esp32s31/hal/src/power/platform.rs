//! The radio's platform clocks: the gate of the 160 MHz reference
//! (`HP_SYS_CLKRST.REF_160M_CTRL0`) and the analog-I2C master's,
//! coexistence's and Wi-Fi power's gates (`MODEM_LPCON.CLK_CONF`).
//!
//! At run time the radio's owner is these words' one writer: the build's
//! only writers of them are this module's, on the radio's level
//! (`research/449-report-2026-11-28.md`, §2, found by the compiler). So
//! the split hands them to the radio domain's shared registers, and the
//! domain counts each clock's holders itself. Its only holders are the
//! modem clock accounting's edges of the dependencies that need a clock,
//! each paired by the accounting's counts; the build counts them for each
//! clock ([`MOST_HOLDERS`]), so a count can neither wrap nor be refused.
//!
//! What each gate's edge does: a clock's first hold reads its gate before
//! opening it, and its last release writes that back. So a gate the boot
//! left open (the 160 MHz reference feeds the console's PLL chain) stays
//! open, and a stop leaves the gate as its start found it.
//!
//! - **160 MHz reference**: its parent BBPLL is the bootstrap's and stays
//!   powered.
//! - **Analog-I2C master, coexistence**: the root's clock links of
//!   `I2C_ANA_MST` (`master`) and `COEX` (`function`), through their
//!   generated controls. The analog-I2C master's first hold also selects
//!   its 160 MHz source (`MODEM_SYSCON.CLK_CONF.CLK_I2C_MST_SEL_160M`), and
//!   its last release writes back the source it found.
//! - **Wi-Fi power**: opened first by Wi-Fi's power-up and closed last by
//!   its power-down ([`Self::open_wifi_power`], [`Self::close_wifi_power`]).
//!
//! No edge waits: a gate takes effect with its write.

use crate::radio::phy::power_words::ModemBus;
use oer_chips_esp32s31_pac::{
    hp_sys_clkrst::HpSysClkrstPll160, instances, modem_lpcon::ModemLpconChipClocks,
    modem_syscon::clk_conf::ClkI2cMstSel160m, ownership::ChipClockPeripherals,
};
use oer_portable_mmio::{Fixed, Placement};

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

impl PlatformClock {
    /// Every platform clock.
    const ALL: [Self; 3] = [Self::Pll160m, Self::AnalogI2cMaster, Self::ModemCoexistence];
}

/// Each platform clock's most holders, in [`PlatformClock::ALL`]'s order:
/// the modem accounting's edges of the held modules' dependencies that need
/// it ([`crate::power::clock::platform_clock_holders`]).
const MOST_HOLDERS: [u16; PlatformClock::ALL.len()] = {
    let mut holders = [0; PlatformClock::ALL.len()];
    let mut rest = PlatformClock::ALL.as_slice();
    let mut slots = holders.as_mut_slice();
    while let (Some((clock, tail)), Some((slot, slots_tail))) =
        (rest.split_first(), slots.split_first_mut())
    {
        *slot = crate::power::clock::platform_clock_holders(*clock);
        rest = tail;
        slots = slots_tail;
    }
    holders
};

/// The bound [`count_after`] names: no platform clock has more holders than
/// its `u8` count holds.
const _: () = if !oer_chips_family_radio_modem_clock::holders_fit(&MOST_HOLDERS) {
    panic!("a platform clock has more holders than its count holds")
};

/// The analog-I2C master's source select, which its device holds with its
/// gate: in `MODEM_SYSCON`, lent by the modem's registers.
pub(crate) trait I2cMasterSource {
    /// The select as it is.
    fn i2c_master_source(&self) -> ClkI2cMstSel160m;
    /// Write the select.
    fn set_i2c_master_source(&mut self, source: ClkI2cMstSel160m);
}

/// The radio's platform clocks as the accounting's edges reach them: the
/// domain's [`PlatformClocks`], or a test's record of the edges. Each
/// release follows its acquire by the accounting's counts.
pub(crate) trait PlatformGates {
    /// One more holder of `clock`; the first opens its gate.
    fn acquire(&mut self, clock: PlatformClock, source: &mut impl I2cMasterSource);
    /// One holder fewer of `clock`; the last writes back what the first found.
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

/// What a clock's first hold found, for its last release.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Found {
    /// The gate: open or closed.
    Gate { open: bool },
    /// The analog-I2C master's gate and its source select.
    I2cMaster {
        open: bool,
        source: ClkI2cMstSel160m,
    },
}

/// A platform clock: no holder, or its holders and what the first found.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum ClockState {
    #[default]
    Free,
    Held {
        holders: u8,
        found: Found,
    },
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
    P: Placement = Fixed<{ instances::modem_lpcon::BASE }>,
    Q: Placement = Fixed<{ instances::hp_sys_clkrst::BASE }>,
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
    }
}

impl<P: Placement, Q: Placement> PlatformClocks<P, Q> {
    /// One more holder of `clock`: the first reads its gate (and the
    /// analog-I2C master's source), then opens it.
    pub(crate) fn acquire(&mut self, clock: PlatformClock, source: &mut impl I2cMasterSource) {
        let state = *self.clocks.of(clock);
        let next = match state {
            ClockState::Free => {
                let open = self.gate_open(clock);
                let found = match clock {
                    PlatformClock::AnalogI2cMaster => Found::I2cMaster {
                        open,
                        source: source.i2c_master_source(),
                    },
                    PlatformClock::Pll160m | PlatformClock::ModemCoexistence => {
                        Found::Gate { open }
                    }
                };
                self.set_gate(clock, true);
                if let PlatformClock::AnalogI2cMaster = clock {
                    // SOURCE: ESP-IDF 4d80c1b2
                    // `esp_hal_regi2c/esp32s31/include/hal/regi2c_ctrl_ll.h:66-69`
                    // (`regi2c_ctrl_ll_master_configure_clock`).
                    source.set_i2c_master_source(ClkI2cMstSel160m::I2cMst160m);
                }
                ClockState::Held { holders: 1, found }
            }
            ClockState::Held { holders, found } => ClockState::Held {
                // At most `MOST_HOLDERS` holders exist (the const above):
                // no wrap.
                holders: count_after(holders, 1),
                found,
            },
        };
        *self.clocks.of(clock) = next;
    }

    /// One holder fewer of `clock`: the last writes back what the first
    /// found, the source before the gate.
    pub(crate) fn release(&mut self, clock: PlatformClock, source: &mut impl I2cMasterSource) {
        let ClockState::Held { holders, found } = *self.clocks.of(clock) else {
            // No holder: the accounting's counts pair every release with
            // its acquire.
            return;
        };
        // A release follows its acquire's increment: no wrap.
        let holders = count_after(holders, -1);
        if holders != 0 {
            *self.clocks.of(clock) = ClockState::Held { holders, found };
            return;
        }
        let open = match found {
            Found::Gate { open } => open,
            Found::I2cMaster {
                open,
                source: found,
            } => {
                source.set_i2c_master_source(found);
                open
            }
        };
        self.set_gate(clock, open);
        *self.clocks.of(clock) = ClockState::Free;
    }

    /// Open the Wi-Fi power gate: the first write of Wi-Fi's power-up.
    ///
    /// SOURCE: esp-hal 1f646c5 `esp-hal/src/rtc_cntl/rtc/esp32s31.rs:670`
    /// and `esp-hal/src/soc/esp32s31/regi2c.rs` (`enable_wifi_power_clock`).
    pub(crate) fn open_wifi_power(&mut self) {
        self.lpcon.set_modem_pwr_wifi_power_clock(true);
    }

    /// Close the Wi-Fi power gate: the last write of Wi-Fi's power-down.
    pub(crate) fn close_wifi_power(&mut self) {
        self.lpcon.set_modem_pwr_wifi_power_clock(false);
    }

    /// Whether `clock`'s gate reads open: what its first hold finds.
    pub(crate) fn gate_open(&self, clock: PlatformClock) -> bool {
        match clock {
            PlatformClock::Pll160m => self.pll_f160m.read_ref_160m_ctrl0().reg_ref_160m_clk_en(),
            PlatformClock::AnalogI2cMaster => self.lpcon.read_clk_conf().clk_i2c_mst_en(),
            PlatformClock::ModemCoexistence => self.lpcon.read_clk_conf().clk_coex_en(),
        }
    }

    fn set_gate(&mut self, clock: PlatformClock, on: bool) {
        match clock {
            // SOURCE: ESP-IDF 4d80c1b2 `components/esp_hal_clock/esp32s31/include/hal/clk_gate_ll.h:321-327`.
            PlatformClock::Pll160m => self.pll_f160m.modify_ref_160m_ctrl0(|w| {
                w.set_reg_ref_160m_clk_en(on);
            }),
            PlatformClock::AnalogI2cMaster => self.lpcon.set_i2c_ana_mst_master_clock(on),
            PlatformClock::ModemCoexistence => self.lpcon.set_coex_function_clock(on),
        }
    }

    /// The two words as the hardware has them, `MODEM_LPCON.CLK_CONF` only
    /// behind the modem register bus `bus` proves open. Writes nothing.
    pub(crate) fn observe(&self, bus: &ModemBus<'_>) -> ChipClockWords {
        ChipClockWords {
            hp_sys_clkrst_ref_160m_ctrl0: self.pll_f160m.read_ref_160m_ctrl0().record_word(),
            modem_lpcon_clk_conf: match bus {
                ModemBus::Open { proof: _, .. } => Some(self.lpcon.read_clk_conf().record_word()),
                ModemBus::Closed => None,
            },
        }
    }
}

/// `count` moved by `step`, in a count the holders bound (`MOST_HOLDERS`).
const fn count_after(count: u8, step: i8) -> u8 {
    count.wrapping_add_signed(step)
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
