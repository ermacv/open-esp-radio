//! The radio's clocks: the words by which the modem is clocked, one owner for the PHY and for each
//! protocol.
//!
//! [`RadioClocks`] holds them with the set of the modules that are held
//! ([`crate::power::clock`]), and derives each dependency's edge from it, so
//! a module leaving never disables a clock another still holds. Each hold is a
//! guard's, which holds its module as it is made and releases it at its end, so
//! a module is held once and released once and neither can refuse: Wi-Fi's level
//! (the port's `WifiOff::on`), the PHY's calibration
//! ([`Calibrating`](crate::radio::phy::Calibrating)) and its pass
//! ([`Protecting`](crate::radio::phy::Protecting)). The PHY's own module is its guard's, inside
//! which RF closes and opens again: there its clocks are a state, which
//! [`PhyModule::clocked`](crate::radio::phy::PhyModule::clocked)
//! and [`Clocked::release`](crate::radio::phy::Clocked::release) change.
//! What each edge writes is `device`'s, and what stands while anything is held `power_state`'s.
//!
//! No owner of common power exists. Wi-Fi's power-up is Wi-Fi's own two
//! things, the clock gate of its power's block and its low-power clock; every
//! field the radio's modules share is this accounting's, written
//! only at its first hold and its last release.
//!
//! The clocks are not a coexistence grant: they serialize register access, not
//! air time. No lock is shared with an interrupt handler.
#![forbid(unsafe_code)]

use oer_portable_machine_mmio::{ChipPlaces, Shut};
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{self as tree, ModemClocks as ModemSource};
use oer_soc_espressif_esp32s31_ip_lp_aon_clkrst_block::{RtcSlowClock, SlowSource};
use oer_soc_espressif_esp32s31_ip_modem_lpcon_block::{LowPowerGates, LowPowerSources, WifiSource};
use oer_soc_espressif_esp32s31_ip_modem_syscon_block::wifi_mac_line;
use oer_soc_espressif_esp32s31_ip_pmu_block::ModemGating;
use oer_soc_espressif_esp32s31_pac::{
    dictionaries::ClockGate,
    instances,
    modem_lpcon::{self, clocks::Bus},
    modem_syscon,
    ownership::RadioClockPeripherals,
};

use crate::power::clock::{ModemClockModule, ModemClocks};
use crate::radio::places::RadioPlaces;

/// The line that holds the MAC's block in its reset, as the clocks lend it.
pub use oer_soc_espressif_esp32s31_ip_modem_syscon_block::WifiMacLine;

mod device;
mod power_state;
mod proofs;
#[cfg(test)]
mod tests;

pub use power_state::ModemBusHeld;
pub use proofs::{WifiBusHeld, WithCalibration, WithCoexistence, WithPhy};

/// The words by which the modem is clocked. What stands behind the modem's register bus is shut, and opens by
/// [`ModemBusHeld`].
pub(crate) struct ClockParts<P: RadioPlaces = ChipPlaces> {
    /// The modem's clock from the chip's tree.
    pub(crate) modem_clocks: ModemSource<P::At<instances::HpSysClkrst>>,
    /// The code by which the PMU gates it.
    pub(crate) gating: ModemGating<P::At<instances::Pmu>>,
    pub(crate) modem_syscon_clocks:
        Shut<modem_syscon::ModemSysconClocks<P::ModemSystem>, modem_syscon::clocks::Bus>,
    /// The resets of the modem's blocks, which it lends.
    pub(crate) modem_syscon_resets:
        Shut<modem_syscon::ModemSysconResets<P::ModemSystem>, modem_syscon::clocks::Bus>,
    /// The gates of the modem's low-power side.
    pub(crate) modem_lpcon_chip_clocks: Shut<modem_lpcon::ModemLpconChipClocks<P::LowPower>, Bus>,
    pub(crate) modem_lpcon_power: Shut<modem_lpcon::ModemLpconPower<P::LowPower>, Bus>,
    pub(crate) bluetooth_lp_timer_clock: Shut<modem_lpcon::BluetoothLpTimerClock<P::LowPower>, Bus>,
    pub(crate) coex_lp_clock: Shut<modem_lpcon::CoexLpClock<P::LowPower>, Bus>,
    /// What the RTC's slow clock runs from, which Wi-Fi's low-power clock follows.
    pub(crate) rtc_slow_clock: RtcSlowClock<P::At<instances::LpAonClkrst>>,
}

impl<P: RadioPlaces> ClockParts<P> {
    pub(crate) fn new(
        RadioClockPeripherals {
            hp_sys_clkrst_radio,
            pmu_modem_gating,
            modem_syscon_clocks,
            modem_syscon_resets,
            bluetooth_lp_timer_clock,
            coex_lp_clock,
            modem_lpcon_chip_clocks,
            modem_lpcon_power,
            lp_aon_radio_clock,
        }: RadioClockPeripherals<P>,
    ) -> Self {
        Self {
            modem_clocks: ModemSource::new(hp_sys_clkrst_radio),
            gating: ModemGating::new(pmu_modem_gating),
            modem_syscon_clocks,
            modem_syscon_resets,
            modem_lpcon_chip_clocks,
            modem_lpcon_power,
            bluetooth_lp_timer_clock,
            coex_lp_clock,
            rtc_slow_clock: RtcSlowClock::new(lp_aon_radio_clock),
        }
    }
}

/// The radio's share of the 160 MHz reference, which the clock tree gives a program once.
pub type Reference = tree::Share<tree::node::Reference160, tree::holder::Radio>;

/// The radio's clocks: their words and the set of the modules that are held. On the chip it is that set alone,
/// eight octets, and moves as a handle does.
///
/// ```compile_fail,E0277
/// use oer_soc_espressif_esp32s31_hal::radio::clocks::RadioClocks;
/// fn requires_clone<T: Clone>() {}
/// requires_clone::<RadioClocks>();
/// ```
///
/// Its placement is the chip's; `testing/radio` places it over a journal.
#[must_use = "dropping the radio's clocks permanently loses their registers"]
pub struct RadioClocks<P: RadioPlaces = ChipPlaces> {
    pub(crate) parts: ClockParts<P>,
    held: ModemClocks<ModemBusHeld>,
    /// The radio runs from the 160 MHz reference for as long as this is: the source of the
    /// modem's PLL clock is behind its gate, which the bootstrap opened.
    reference: Reference,
}

const _: () = {
    if size_of::<RadioClocks>() > 8 {
        panic!("the radio's clocks cross a function by value");
    }
};

impl<P: RadioPlaces> RadioClocks<P> {
    /// Over their partition, nothing held. This performs no MMIO.
    pub fn new(parts: RadioClockPeripherals<P>, reference: Reference) -> Self {
        Self::of(ClockParts::new(parts), reference)
    }

    /// Over the parts that the root keeps.
    pub(crate) const fn of(parts: ClockParts<P>, reference: Reference) -> Self {
        Self {
            parts,
            held: ModemClocks::new(),
            reference,
        }
    }

    /// Hold `module`, which nobody holds: a guard's making.
    pub(in crate::radio) fn acquire(&mut self, module: ModemClockModule) {
        self.held.acquire(module, &mut self.parts);
    }

    /// Release `module`, which the guard that ends holds.
    pub(in crate::radio) fn release(&mut self, module: ModemClockModule) {
        self.held.release(module, &mut self.parts);
    }

    /// Whether `module` is held.
    pub(in crate::radio) fn holds(&self, module: ModemClockModule) -> bool {
        self.held.holds(module)
    }

    /// Wi-Fi's modem clock module held (`modem_clock_module_enable(PERIPH_WIFI_MODULE)`), and with
    /// it the modem's register bus open: the first step of Wi-Fi's level, which alone asks for it.
    fn hold_wifi(&mut self) -> WifiClocked<'_, P> {
        self.acquire(ModemClockModule::Wifi);
        self.wifi_held()
    }

    /// The same view as the level ends, its module held since its first step. Writes nothing.
    const fn wifi_held(&mut self) -> WifiClocked<'_, P> {
        WifiClocked {
            clocks: self,
            bus: ModemBusHeld::by_a_module(),
        }
    }

    /// Wi-Fi on: its modem clock module held, which switches on only what no other module holds and opens the
    /// modem's register bus at the first hold of anything; then the clock gate of its power's block and its
    /// low-power clock. Wi-Fi's level alone asks for it, and keeps the answer until its end.
    pub fn switch_wifi_on(&mut self) -> WifiHeld {
        self.hold_wifi().power_up();
        WifiHeld(WifiBusHeld::by_a_module())
    }

    /// Wi-Fi off, whose level ends and with it `_held`: its power down, then its module released.
    pub fn switch_wifi_off(&mut self, _held: &WifiHeld) {
        let mut clocked = self.wifi_held();
        clocked.power_down();
        clocked.release();
    }

    /// The reset line of the MAC's block, lent for its pulse. It clears words of the PHY's in that block, so Wi-Fi's
    /// level alone asks for it, in the operation that has them written back
    /// (the port's `LendsRadio::write_back`). `wifi` shows its module
    /// held, and with it the modem's register bus open.
    pub fn mac_reset<'c>(&'c mut self, wifi: &'c WifiBusHeld) -> WifiMacLine<'c, P::ModemSystem> {
        wifi_mac_line(self.parts.modem_syscon_resets.lent(wifi))
    }

    /// The parts, as the root keeps them. Nothing is held: each hold is a guard's, which borrows this.
    pub(crate) fn into_parts(self) -> (ClockParts<P>, Reference) {
        (self.parts, self.reference)
    }

    /// Whether each modem clock dependency `module` lists is on, for a test
    /// of the accounting.
    #[cfg(test)]
    pub(crate) fn module_dependencies_on(&self, module: ModemClockModule) -> std::vec::Vec<bool> {
        module
            .dependencies()
            .members()
            .map(|dependency| self.held.on(dependency))
            .collect()
    }
}

/// The radio's clocks with Wi-Fi's held: the one value that writes Wi-Fi's power, whose words
/// lie behind the modem's register bus. The bus is open for as long as any module is held, and the
/// PHY lets its module go when RF closes: a write made without a hold is lost and says nothing of
/// it (`HW_S31_WIFI_POWER_GATE_BEHIND_A_CLOSED_BUS_20261225`).
///
/// Letting it go leaves the clocks held; `release` switches them off.
struct WifiClocked<'r, P: RadioPlaces> {
    clocks: &'r mut RadioClocks<P>,
    bus: ModemBusHeld,
}

/// Wi-Fi's clocks held, the gate of its power's block (`CLK_WIFIPWR_EN`) among them: the proof by which its MAC, and
/// Wi-Fi's words of the blocks beside it, are reached at all
/// ([`StandsOn`](oer_portable_machine_mmio::StandsOn)). The clocks' owner alone gives one
/// ([`RadioClocks::switch_wifi_on`]), and Wi-Fi's level keeps it as long as they are on.
///
/// ```compile_fail,E0423
/// use oer_soc_espressif_esp32s31_hal::radio::clocks::WifiHeld;
/// let _made = WifiHeld(());
/// ```
pub struct WifiHeld(WifiBusHeld);

impl WifiHeld {
    /// Its register bus is open with it.
    pub const fn bus(&self) -> &WifiBusHeld {
        &self.0
    }
}

impl<P: RadioPlaces> WifiClocked<'_, P> {
    /// Wi-Fi's power-up, its own two things: the clock gate of its power's block opens, then its
    /// low-power clock is selected.
    ///
    /// The vendor's bootloader opens the modem's register bus and nothing
    /// closes it, so the vendor's gate opens before the module's clocks come
    /// on; ours, whose bus closes at rest, opens behind them.
    ///
    /// DEPARTURE: the Wi-Fi path of esp-radio pulses the resets of the baseband and of the MAC
    /// together here (SOURCE: ESP_RADIO_7F914782_S31_WIFI_CLOCKS), by the owner's word of
    /// 2026-12-25 ours does not. Each has a reset of its own before its first use: the baseband's
    /// at its clock's first hold (`enable_wifi_baseband`), the MAC's in the port's `WifiOn::first_reset`.
    /// SOURCE: HW_S31_WIFI_START_WITHOUT_THE_COMMON_PULSE_20261225.
    fn power_up(&mut self) {
        let parts = &mut self.clocks.parts;
        // SOURCE: esp-hal 1f646c5 `esp-hal/src/rtc_cntl/rtc/esp32s31.rs:670`
        // and `esp-hal/src/soc/esp32s31/regi2c.rs` (`enable_wifi_power_clock`).
        LowPowerGates::new(parts.modem_lpcon_chip_clocks.opened(&self.bus))
            .set_wifi_power(ClockGate::Enabled);
        // SOURCE: ESP_IDF_4D59230D_S31_WIFI_LOW_POWER_CLOCK (`esp_perip_clk_init`): the crystal where
        // the RTC's slow clock runs from it, and the oscillator for every other source, one that
        // the vendor calls invalid among them.
        let source = match parts.rtc_slow_clock.source() {
            SlowSource::Crystal32Khz => WifiSource::Crystal32Khz,
            SlowSource::SlowOscillator | SlowSource::Invalid => WifiSource::SlowOscillator,
        };
        LowPowerSources::new(parts.modem_lpcon_power.opened(&self.bus)).select_wifi(source);
    }

    /// Wi-Fi's power-down: its low-power clock deselected to its reset
    /// values, and the clock gate of its power's block closes last.
    fn power_down(&mut self) {
        let parts = &mut self.clocks.parts;
        LowPowerSources::new(parts.modem_lpcon_power.opened(&self.bus)).deselect_wifi();
        LowPowerGates::new(parts.modem_lpcon_chip_clocks.opened(&self.bus))
            .set_wifi_power(ClockGate::Disabled);
    }

    /// Release the module (`modem_clock_module_disable(PERIPH_WIFI_MODULE)`): with the last hold of
    /// anything the bus closes.
    fn release(self) {
        self.clocks.release(ModemClockModule::Wifi);
    }
}
