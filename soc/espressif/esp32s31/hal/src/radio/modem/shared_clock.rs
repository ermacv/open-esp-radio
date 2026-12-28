//! Wi-Fi's low-power clock: its source by the RTC's slow clock.

#![forbid(unsafe_code)]

use oer_soc_espressif_esp32s31_ip_modem_lpcon_block::WifiSource;
use oer_soc_espressif_family_radio_power::clocks::{RtcSlowClockSource, WifiLowPowerClockSource};

use crate::radio::phy::RadioPhyRegisters;

impl<P: crate::radio::phy::registers::RadioPlacement> RadioPhyRegisters<P> {
    /// The RTC slow-clock source, as `clk_ll_rtc_slow_get_src` reads it.
    #[doc(hidden)]
    pub fn rtc_slow_clock_source(&self) -> RtcSlowClockSource {
        match (self
            .peripherals
            .lp_aon_radio_clock
            .read_root_clk_conf()
            .slow_clk_sel())
        .to_u8()
        {
            0 => RtcSlowClockSource::SlowOscillator,
            1 => RtcSlowClockSource::Crystal32Khz,
            other => RtcSlowClockSource::Invalid(other),
        }
    }

    /// Select the Wi-Fi power-domain low-power clock with divider zero.
    ///
    /// This is the source and divider half of
    /// `modem_clock_select_lp_clock_source(PERIPH_WIFI_MODULE, src, 0)` as run
    /// by `esp_perip_clk_init`. The Wi-Fi power gate is not here: Wi-Fi's
    /// power-up opens it first (`PlatformClocks::open_wifi_power`).
    #[doc(hidden)]
    pub fn select_wifi_low_power_clock(&mut self, source: WifiLowPowerClockSource) {
        self.peripherals
            .modem_lpcon_power
            .select_wifi(match source {
                WifiLowPowerClockSource::SlowOscillator => WifiSource::SlowOscillator,
                WifiLowPowerClockSource::Crystal32Khz => WifiSource::Crystal32Khz,
            });
    }
}

impl<P: crate::radio::phy::registers::RadioPlacement>
    oer_soc_espressif_family_radio_power::clocks::LowPowerClockPort for RadioPhyRegisters<P>
{
    fn rtc_slow_clock_source(&self) -> RtcSlowClockSource {
        RadioPhyRegisters::rtc_slow_clock_source(self)
    }
    fn select_wifi_low_power_clock(&mut self, source: WifiLowPowerClockSource) {
        RadioPhyRegisters::select_wifi_low_power_clock(self, source);
    }
}
