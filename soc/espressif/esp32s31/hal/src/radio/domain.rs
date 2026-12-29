//! The shared radio domain of concurrently running protocols.
//!
//! [`RadioDomain`] owns the shared radio registers and the modem clocks' accounting.
//! Protocol drivers hold only their own register partitions; the one owner of
//! the domain, the radio's session, lends it for each operation; no lock is shared with an interrupt
//! handler.
//!
//! No owner of common power exists. Wi-Fi's power-up is Wi-Fi's own three
//! things (its power gate, its low-power clock, its block's reset); every
//! field the radio's modules share is the modem clock accounting's, written
//! only at its first hold and its last release.
//!
//! Modem clocks are the modem clock accounting's inside the domain: it keeps
//! which modules are held and derives each dependency's edge from that, so
//! a module leaving never disables a clock another still holds. Each hold is a
//! guard's, which holds its module as it is made and releases it at its end, so
//! a module is held once and released once and neither can refuse: Wi-Fi's level
//! ([`WifiOff::on`](crate::radio::ieee80211::client::WifiOff::on)), the PHY's calibration
//! ([`Calibrating`]) and its pass ([`Protecting`]). The PHY's own module is its guard's, inside
//! which RF closes and opens again: there its clocks are a state, which [`PhyModule::clocked`]
//! and [`Clocked::release`] change. The authority to hold and release the PHY's and its
//! calibration's modules is the PHY's one right ([`PhyStateRight`]), which
//! the PHY's handle keeps for its life; Wi-Fi's is its partition's owner.
//! What each edge writes is [`crate::radio::modem`]'s.
//!
//! The domain is not a coexistence grant: it serializes register access, not
//! air time.

use crate::power::clock::{ModemClockModule, ModemClocks};

mod lent;
pub use crate::radio::modem::power_state::ModemBusHeld;
pub use lent::{
    LentGrant, LentRequest, PhyHardware, PhyLoan, ShowsWifiBus, WifiBusHeld, WithCalibration,
    WithCoexistence, WithPhy, WithoutCalibration,
};
mod phy_module;
pub use phy_module::{Calibrating, Clocked, PhyModule, Protecting};

/// Shared registers and the clock state that must stay with them.
struct SharedRadioState<P: RadioPlaces = ChipPlaces> {
    registers: SharedRadioRegisters<P>,
    clocks: ModemClocks<ModemBusHeld>,
    last_phy_take_down: Option<PhyTakeDown>,
    /// The radio runs from the 160 MHz reference for as long as the domain is: the source of the
    /// modem's PLL clock is behind its gate, which the bootstrap opened.
    reference: Reference,
}

/// The radio's share of the 160 MHz reference, which the clock tree gives a program once.
pub type Reference = oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::Share<
    oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::node::Reference160,
    oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::holder::Radio,
>;

/// A bounded write of the PHY's take-down: made, or missed its bound and
/// recorded.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Written {
    /// Made.
    Made,
    /// Its bound passed: the take-down went on.
    Missed,
}

/// What the PHY's last take-down's bounded writes did: a diagnostic record
/// of the domain, which the take-down's destructor has nobody to return
/// to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTakeDown {
    /// The close's write of the RF close control.
    pub close_control: Written,
}

/// The right to the PHY's one state place.
///
/// [`RadioHardware::split`](crate::radio::partitions::RadioHardware::split) makes
/// it once, beside the domain, in
/// [`ProtocolPartitions`](crate::radio::partitions::ProtocolPartitions);
/// [`RadioHardware::reunite`](crate::radio::partitions::RadioHardware::reunite)
/// takes it back. The PHY's owner makes its place from it, so one split has
/// one place.
///
/// ```compile_fail,E0451
/// use oer_soc_espressif_esp32s31_hal::radio::domain::{ChipPhy, PhyStateRight};
/// let _forged = PhyStateRight::<ChipPhy> { _sealed: core::marker::PhantomData };
/// ```
///
/// ```compile_fail,E0277
/// fn requires_clone<T: Clone>() {}
/// requires_clone::<oer_soc_espressif_esp32s31_hal::radio::domain::PhyStateRight<oer_soc_espressif_esp32s31_hal::radio::domain::ChipPhy>>();
/// ```
#[must_use = "the PHY's place is made from this right, and the reunion takes it back"]
#[derive(Debug)]
pub struct PhyStateRight<P> {
    _sealed: core::marker::PhantomData<P>,
}

/// The brand of this chip's one PHY: its right, its place, its handle and
/// every proof of its RF carry it, so that a proof of one PHY cannot serve
/// another's handle.
#[derive(Debug)]
pub enum ChipPhy {}

impl PhyStateRight<ChipPhy> {
    pub(crate) const fn issued() -> Self {
        Self {
            _sealed: core::marker::PhantomData,
        }
    }

    pub(crate) const fn returned(self) {
        let Self { _sealed: _ } = self;
    }
}

/// The shared radio domain: the shared radio registers and the modem clocks' accounting, owned by
/// value.
///
/// ```compile_fail,E0277
/// use oer_soc_espressif_esp32s31_hal::radio::domain::RadioDomain;
/// fn requires_clone<T: Clone>() {}
/// requires_clone::<RadioDomain>();
/// ```
///
/// Its placement is the chip's; a host test of the HAL's `test-support`
/// places it over a journal.
#[must_use = "dropping the radio domain permanently loses the shared registers"]
pub struct RadioDomain<P: RadioPlaces = ChipPlaces> {
    state: SharedRadioState<P>,
}

impl<P: RadioPlaces> RadioDomain<P> {
    /// Place the shared owner in one domain. This performs no MMIO.
    pub(crate) fn new(registers: SharedRadioRegisters<P>, reference: Reference) -> Self {
        Self {
            state: SharedRadioState {
                registers,
                clocks: ModemClocks::new(),
                last_phy_take_down: None,
                reference,
            },
        }
    }

    /// What the PHY's last take-down's bounded writes did; absent before
    /// the first take-down. Writes nothing.
    pub const fn last_phy_take_down(&self) -> Option<PhyTakeDown> {
        self.state.last_phy_take_down
    }

    fn state(&self) -> &SharedRadioState<P> {
        &self.state
    }

    fn state_mut(&mut self) -> &mut SharedRadioState<P> {
        &mut self.state
    }

    /// Hold `module`, which nobody holds: a guard's making.
    fn acquire_module(&mut self, module: ModemClockModule) {
        let state = self.state_mut();
        state.clocks.acquire(module, &mut state.registers.radio_phy);
    }

    /// Release `module`, which the guard that ends holds.
    fn release_module(&mut self, module: ModemClockModule) {
        let state = self.state_mut();
        state.clocks.release(module, &mut state.registers.radio_phy);
    }

    /// Wi-Fi's modem clock module held (`modem_clock_module_enable(PERIPH_WIFI_MODULE)`), and with
    /// it the modem's register bus open: the first step of Wi-Fi's level, which alone asks for it.
    pub(crate) fn hold_wifi(&mut self) -> WifiClocked<'_, P> {
        self.acquire_module(ModemClockModule::Wifi);
        self.wifi_held()
    }

    /// The same view as the level ends, its module held since its first step. Writes nothing.
    pub(crate) const fn wifi_held(&mut self) -> WifiClocked<'_, P> {
        WifiClocked {
            radio: self,
            bus: ModemBusHeld::by_a_module(),
        }
    }

    /// Reset the Wi-Fi MAC's block and write back what this domain keeps in
    /// it, for a channel of `width`. The pulse is the MAC's own, by the line that this domain
    /// lends. Wi-Fi's level alone asks for it
    /// ([`WifiOn`](crate::radio::ieee80211::client::WifiOn)), whose clocks are
    /// on, as `wifi` shows.
    pub(crate) fn reset_wifi_mac_block<T>(
        &mut self,
        width: crate::radio::phy::PhyChannelWidth,
        wifi: &WifiBusHeld,
        pulse: impl for<'l> FnOnce(&MacResetLine<'l, P::At<instances::ModemSyscon>>) -> T,
    ) -> T {
        let registers = &mut self.state_mut().registers;
        let mac = pulse(
            &registers
                .radio_phy_mut()
                .peripherals
                .modem_syscon_resets
                .wifi_mac(),
        );
        // Nothing of it before the pulse, which would clear it.
        registers.write_back_wifi_mac_foreign_words(width, wifi);
        mac
    }

    /// Whether `module` is held.
    pub(crate) fn module_held(&self, module: ModemClockModule) -> bool {
        self.state().clocks.holds(module)
    }
}

/// The radio's domain with Wi-Fi's clocks held: the one value that writes Wi-Fi's power, whose words
/// lie behind the modem's register bus. The bus is open for as long as any module is held, and the
/// PHY lets its module go when RF closes: a write made without a hold is lost and says nothing of
/// it (`HW_S31_WIFI_POWER_GATE_BEHIND_A_CLOSED_BUS_20261225`).
///
/// Letting it go leaves the clocks held; [`Self::release`] switches them off.
pub(crate) struct WifiClocked<'r, P: RadioPlaces> {
    radio: &'r mut RadioDomain<P>,
    bus: ModemBusHeld,
}

/// Wi-Fi's clocks held and its power gate open: the proof by which its MAC, and Wi-Fi's words of the
/// blocks beside it, are reached at all
/// ([`StandsOn`](oer_portable_machine_mmio::StandsOn)). Only the domain makes one, and it
/// borrows the domain, whose accounting keeps the clocks.
pub struct WifiPowered<'r, P: RadioPlaces> {
    _radio: &'r RadioDomain<P>,
}

impl<'r, P: RadioPlaces> WifiClocked<'r, P> {
    /// Wi-Fi's power-up, its own two things: its power gate opens, then its low-power clock is
    /// selected.
    ///
    /// The vendor's bootloader opens the modem's register bus and nothing
    /// closes it, so the vendor's gate opens before the module's clocks come
    /// on; ours, whose bus closes at rest, opens behind them.
    ///
    /// DEPARTURE: the Wi-Fi path of esp-radio pulses the resets of the baseband and of the MAC
    /// together here (SOURCE: ESP_RADIO_7F914782_S31_WIFI_CLOCKS), by the owner's word of
    /// 2026-12-25 ours does not. Each has a reset of its own before its first use: the baseband's
    /// at its clock's first hold (`enable_wifi_baseband`), the MAC's in `WifiOn::first_reset`.
    /// SOURCE: HW_S31_WIFI_START_WITHOUT_THE_COMMON_PULSE_20261225.
    pub(crate) fn power_up(self) -> WifiPowered<'r, P> {
        let registers = &mut self.radio.state_mut().registers;
        // SOURCE: esp-hal 1f646c5 `esp-hal/src/rtc_cntl/rtc/esp32s31.rs:670`
        // and `esp-hal/src/soc/esp32s31/regi2c.rs` (`enable_wifi_power_clock`).
        LowPowerGates::new(
            registers
                .radio_phy
                .peripherals
                .modem_lpcon_chip_clocks
                .opened(&self.bus),
        )
        .set_wifi_power(ClockGate::Enabled);
        // SOURCE: ESP_IDF_4D59230D_S31_WIFI_LOW_POWER_CLOCK (`esp_perip_clk_init`): the crystal where
        // the RTC's slow clock runs from it, and the oscillator for every other source, one that
        // the vendor calls invalid among them.
        let parts = &mut registers.radio_phy.peripherals;
        let source = match parts.rtc_slow_clock.source() {
            SlowSource::Crystal32Khz => WifiSource::Crystal32Khz,
            SlowSource::SlowOscillator | SlowSource::Invalid => WifiSource::SlowOscillator,
        };
        LowPowerSources::new(parts.modem_lpcon_power.opened(&self.bus)).select_wifi(source);
        WifiPowered { _radio: self.radio }
    }

    /// Wi-Fi's power-down: its low-power clock deselected to its reset
    /// values, and its power gate closes last.
    pub(crate) fn power_down(&mut self) {
        let parts = &mut self.radio.state_mut().registers.radio_phy.peripherals;
        LowPowerSources::new(parts.modem_lpcon_power.opened(&self.bus)).deselect_wifi();
        LowPowerGates::new(parts.modem_lpcon_chip_clocks.opened(&self.bus))
            .set_wifi_power(ClockGate::Disabled);
    }

    /// Release the module (`modem_clock_module_disable(PERIPH_WIFI_MODULE)`): with the last hold of
    /// anything the bus closes.
    pub(crate) fn release(self) {
        self.radio.release_module(ModemClockModule::Wifi);
    }
}

impl<P: RadioPlaces> RadioDomain<P> {
    /// The parts. Nothing keeps them: the PHY's right, which the reunion takes beside them, comes back
    /// only from the PHY's take-down.
    pub(crate) fn into_parts(self) -> (SharedRadioRegisters<P>, Reference) {
        (self.state.registers, self.state.reference)
    }

    /// Whether each modem clock dependency `module` lists is on, for a test
    /// of the accounting.
    #[cfg(test)]
    pub(crate) fn module_dependencies_on(&self, module: ModemClockModule) -> std::vec::Vec<bool> {
        module
            .dependencies()
            .members()
            .map(|dependency| self.state().clocks.on(dependency))
            .collect()
    }

    /// The radio's power, clock and reset words under this domain, and the
    /// modem register bus: its words and its proof when its gate words read
    /// open
    /// ([`crate::radio::phy::RadioPhyRegisters::observe_power`]). Writes
    /// nothing.
    pub fn observe_power(
        &self,
    ) -> (
        crate::radio::phy::power_words::RadioPowerWords,
        crate::radio::phy::power_words::ModemBus<'_>,
    ) {
        self.registers().radio_phy().observe_power()
    }

    pub(crate) fn registers(&self) -> &SharedRadioRegisters<P> {
        &self.state().registers
    }
}

#[cfg(test)]
mod tests;

use crate::radio::ieee80211::registers::MacResetLine;
use crate::radio::modem::SharedRadioRegisters;
use crate::radio::places::RadioPlaces;
use oer_portable_machine_mmio::ChipPlaces;
use oer_soc_espressif_esp32s31_ip_lp_aon_clkrst_block::SlowSource;
use oer_soc_espressif_esp32s31_ip_modem_lpcon_block::{LowPowerGates, LowPowerSources, WifiSource};
use oer_soc_espressif_esp32s31_pac::dictionaries::ClockGate;
use oer_soc_espressif_esp32s31_pac::instances;
