//! Route-owned MODEM_LPCON shared-clock capability.
//!
//! The register block travels with the Wi-Fi route. Public callers receive observations and semantic
//! route operations, never a register handle or a droppable clock token.

#![forbid(unsafe_code)]

use oer_chips_family_radio_power::clocks::{RtcSlowClockSource, WifiLowPowerClockSource};

use crate::{radio::modem::values::ModemLowPowerClockDivider, radio::phy::RadioPhyRegisters};

impl<P: crate::radio::phy::registers::RadioPlacement> RadioPhyRegisters<P> {
    /// The RTC slow-clock source, as `clk_ll_rtc_slow_get_src` reads it.
    #[doc(hidden)]
    pub fn rtc_slow_clock_source(&self) -> RtcSlowClockSource {
        match super::field_byte(
            self.peripherals
                .lp_aon_radio_clock
                .read_root_clk_conf()
                .slow_clk_sel(),
        ) {
            0 => RtcSlowClockSource::SlowOscillator,
            1 => RtcSlowClockSource::Crystal32Khz,
            other => RtcSlowClockSource::Invalid(other),
        }
    }

    /// Select the Wi-Fi power-domain low-power clock with divider zero.
    ///
    /// This is the source and divider half of
    /// `modem_clock_select_lp_clock_source(PERIPH_WIFI_MODULE, src, 0)` as run
    /// by `esp_perip_clk_init`: every source is deselected in the
    /// slow-oscillator, fast-oscillator, 32-kHz crystal, main-crystal order,
    /// the one source is selected (the 32-kHz crystal also selects the
    /// crystal as the modem 32-kHz source) and the divider is written, each
    /// as its own field write. The Wi-Fi power clock gate shares its word
    /// with ESP-HAL's reference-counted gates; `esp_hal::init` sets it and
    /// nothing clears it.
    #[doc(hidden)]
    pub fn select_wifi_low_power_clock(&mut self, source: WifiLowPowerClockSource) {
        let registers = &mut self.peripherals.modem_lpcon_power;
        super::ops::deselect_wifi_low_power_clock_slow_oscillator(registers);
        super::ops::deselect_wifi_low_power_clock_fast_oscillator(registers);
        super::ops::deselect_wifi_low_power_clock_crystal_32khz(registers);
        super::ops::deselect_wifi_low_power_clock_crystal(registers);
        match source {
            WifiLowPowerClockSource::SlowOscillator => {
                super::ops::select_wifi_low_power_clock_slow_oscillator(registers);
            }
            WifiLowPowerClockSource::Crystal32Khz => {
                super::ops::select_wifi_low_power_clock_crystal_32khz(registers);
                super::ops::select_modem_32khz_clock_crystal(registers);
            }
        }
        super::ops::set_wifi_low_power_clock_divider(
            registers,
            const { ModemLowPowerClockDivider::new(0).expect("zero is a valid low-power divider") },
        );
    }

    /// Wi-Fi's low-power clock fields as they are, before its power-up
    /// selects them.
    pub(crate) fn wifi_low_power_found(&self) -> WifiLowPowerFound {
        let registers = &self.peripherals.modem_lpcon_power;
        let conf = registers.read_wifi_lp_clk_conf();
        WifiLowPowerFound {
            slow_oscillator: conf.clk_wifipwr_lp_sel_osc_slow(),
            fast_oscillator: conf.clk_wifipwr_lp_sel_osc_fast(),
            crystal_32khz: conf.clk_wifipwr_lp_sel_xtal32k(),
            crystal: conf.clk_wifipwr_lp_sel_xtal(),
            divider: conf.clk_wifipwr_lp_div_num(),
            modem_32khz: registers.read_modem_32k_clk_conf().clk_modem_32k_sel(),
        }
    }

    /// Write back what Wi-Fi's power-up found: its power-down.
    pub(crate) fn restore_wifi_low_power(&mut self, found: WifiLowPowerFound) {
        let registers = &mut self.peripherals.modem_lpcon_power;
        registers.modify_wifi_lp_clk_conf(|w| {
            w.set_clk_wifipwr_lp_sel_osc_slow(found.slow_oscillator)
                .set_clk_wifipwr_lp_sel_osc_fast(found.fast_oscillator)
                .set_clk_wifipwr_lp_sel_xtal32k(found.crystal_32khz)
                .set_clk_wifipwr_lp_sel_xtal(found.crystal)
                .set_clk_wifipwr_lp_div_num(found.divider);
        });
        registers.modify_modem_32k_clk_conf(|w| {
            w.set_clk_modem_32k_sel(found.modem_32khz);
        });
    }

    #[doc(hidden)]
    pub fn prepare_shared_modem_clock_map(&mut self) {
        // This is the vendor's monotonic global ICG-map initialization, not
        // lease-owned state. It preserves the existing image and is therefore
        // intentionally not rolled back when an individual route is released.
        super::ops::initialize_shared_modem_power_state_map(
            &mut self.peripherals.modem_lpcon_power,
        );
    }
}

/// Wi-Fi's low-power clock fields as its power-up found them: what its
/// power-down writes back.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WifiLowPowerFound {
    slow_oscillator: bool,
    fast_oscillator: bool,
    crystal_32khz: bool,
    crystal: bool,
    divider: oer_chips_esp32s31_pac::Bits<12>,
    modem_32khz: oer_chips_esp32s31_pac::Bits<2>,
}

impl WifiLowPowerFound {
    /// A value over a host-test partition, which no power-up read.
    #[cfg(all(any(test, feature = "test-support"), not(target_arch = "riscv32")))]
    pub(crate) const fn for_host_test() -> Self {
        Self {
            slow_oscillator: false,
            fast_oscillator: false,
            crystal_32khz: false,
            crystal: false,
            divider: oer_chips_esp32s31_pac::Bits::constant::<0>(),
            modem_32khz: oer_chips_esp32s31_pac::Bits::constant::<0>(),
        }
    }
}

impl<P: crate::radio::phy::registers::RadioPlacement>
    oer_chips_family_radio_power::clocks::LowPowerClockPort for RadioPhyRegisters<P>
{
    fn rtc_slow_clock_source(&self) -> RtcSlowClockSource {
        RadioPhyRegisters::rtc_slow_clock_source(self)
    }
    fn select_wifi_low_power_clock(&mut self, source: WifiLowPowerClockSource) {
        RadioPhyRegisters::select_wifi_low_power_clock(self, source);
    }
}
