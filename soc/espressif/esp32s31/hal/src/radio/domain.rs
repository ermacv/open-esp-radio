//! The shared radio domain of concurrently running protocols.
//!
//! [`RadioDomain`] owns the shared radio registers together with the shared
//! PHY software state (its registration epoch).
//! Protocol drivers hold only their own register partitions; the one owner of
//! the domain, the radio system, transfers an owned PHY transaction for
//! lifecycle and tracking. Client operations take short exclusive borrows;
//! no lock is shared with an interrupt handler.
//!
//! No owner of common power exists. Wi-Fi's power-up is Wi-Fi's own three
//! things (its power gate, its low-power clock, its block's reset); every
//! field the radio's modules share is the modem clock accounting's, written
//! only at its first hold and its last release.
//!
//! Modem clocks are the modem clock accounting's inside the domain: it keeps
//! which modules are held and derives each dependency's edge from that, so
//! a module leaving never disables a clock another still holds, a second
//! hold of a module and a release of one not held change nothing, and
//! neither can refuse. The authority to hold and release the PHY's and its
//! calibration's modules is the PHY's one right ([`PhyStateRight`]), which
//! the PHY's handle keeps for its life; Wi-Fi's is its partition's owner.
//! The domain's own platform clocks
//! ([`crate::power::platform`]) give the upstream 160 MHz source, the
//! analog-I2C master clock and coexistence's clock.
//!
//! The domain is not a coexistence grant: it serializes register access, not
//! air time.

use crate::power::clock::{ModemClockModule, ModemClocks, ModemExecution};
use crate::radio::coex::{CoexEventId, CoexPti, CoexPtiTable};
use crate::{radio::phy::route::PhyRouteState, system::owner::PhyRegistrationEpoch};

mod lent;
pub use lent::{PhyHardware, PhyLoan};
mod phy_module;
pub use phy_module::{Calibrating, Clocked, PhyModule};

/// Shared registers and the PHY and clock state that must stay with them.
struct SharedRadioState<P: RadioPlacement = ChipPlacement> {
    registers: SharedRadioRegisters<P>,
    phy: PhyRouteState,
    clocks: ModemClocks,
    last_phy_take_down: Option<PhyTakeDown>,
}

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
/// [`RadioHardware::split`](crate::system::root::RadioHardware::split) makes
/// it once, beside the domain, in
/// [`ProtocolPartitions`](crate::system::root::ProtocolPartitions);
/// [`RadioHardware::reunite`](crate::system::root::RadioHardware::reunite)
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

/// The shared radio domain: the shared radio registers, the shared PHY
/// software state and the modem clocks' counts, owned by value.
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
pub struct RadioDomain<P: RadioPlacement = ChipPlacement> {
    state: SharedRadioState<P>,
}

impl<P: RadioPlacement> RadioDomain<P> {
    /// Place the shared owner and its PHY state in one domain. This performs
    /// no MMIO.
    pub(crate) fn new(registers: SharedRadioRegisters<P>, phy: PhyRouteState) -> Self {
        Self {
            state: SharedRadioState {
                registers,
                phy,
                clocks: ModemClocks::new(),
                last_phy_take_down: None,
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

    fn acquire_module(&mut self, module: ModemClockModule) {
        let state = self.state_mut();
        oer_soc_espressif_family_radio_modem_clock::execution::acquire(
            &mut state.clocks,
            module,
            &mut ModemExecution {
                port: &mut state.registers.radio_phy,
                platform: &mut state.registers.platform,
            },
        );
    }

    fn release_module(&mut self, module: ModemClockModule) {
        let state = self.state_mut();
        oer_soc_espressif_family_radio_modem_clock::execution::release(
            &mut state.clocks,
            module,
            &mut ModemExecution {
                port: &mut state.registers.radio_phy,
                platform: &mut state.registers.platform,
            },
        );
    }

    /// Wi-Fi's modem clock module held (`modem_clock_module_enable(PERIPH_WIFI_MODULE)`), and with
    /// it the modem's register bus open. A hold of what is held already writes nothing.
    pub(crate) fn wifi_clocked(&mut self) -> WifiClocked<'_, P> {
        self.acquire_module(ModemClockModule::Wifi);
        WifiClocked { radio: self }
    }

    /// Reset the Wi-Fi MAC's block and write back what this domain keeps in
    /// it, for a channel of `width`. Wi-Fi's level alone asks for it
    /// ([`WifiOn`](crate::radio::ieee80211::client::WifiOn)), so its clocks are
    /// on.
    pub(crate) fn reset_wifi_mac_block(
        &mut self,
        width: crate::radio::phy::frequency::PhyChannelWidth,
    ) {
        reset_wifi_mac_block(&mut self.state_mut().registers, width);
    }

    /// Whether `module` is held, for a test of the accounting.
    #[cfg(test)]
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
pub(crate) struct WifiClocked<'r, P: RadioPlacement> {
    radio: &'r mut RadioDomain<P>,
}

impl<P: RadioPlacement> WifiClocked<'_, P> {
    /// Wi-Fi's power-up, its own three things: its power gate opens first,
    /// its low-power clock is selected, and its baseband and MAC are reset,
    /// as the block's owner does when it takes it.
    ///
    /// The vendor's bootloader opens the modem's register bus and nothing
    /// closes it, so the vendor's gate opens before the module's clocks come
    /// on; ours, whose bus closes at rest, opens behind them.
    ///
    /// The baseband holds the PHY's registration by now: ours comes before
    /// Wi-Fi's start, the vendor's after it. A departure by the owner's word
    /// of 2026-12-23: of the 47 words read, 46 keep the registration's values
    /// through the pulse and one moves by itself, and restarts receive alike
    /// with and without a wake of the PHY after it
    /// (`HW_S31_BASEBAND_RESET_AFTER_REGISTRATION_20261218`, with what it does
    /// not tell).
    pub(crate) fn power_up(&mut self) {
        let registers = &mut self.radio.state_mut().registers;
        registers.platform.open_wifi_power();
        oer_soc_espressif_family_radio_power::clocks::select_wifi_low_power_clock(
            &mut registers.radio_phy,
        );
        // SOURCE: ESP_RADIO_7F914782_S31_WIFI_CLOCKS: the Wi-Fi path pulses
        // the baseband and MAC reset pair together.
        // REDUNDANT: the whole pulse. Each is reset again before its first use:
        // the baseband at its clock's first hold (`enable_wifi_baseband`), right
        // before this, the MAC by `WifiOn::first_reset`. 450 of 450 restarts
        // with RF open, the pulse made under closed gates then, received as
        // those with a wake (HW_S31_BASEBAND_RESET_AFTER_REGISTRATION_20261218).
        // Not known: a start without this one, which no run made; it stays
        // until a stand run.
        registers.radio_phy.pulse_wifi_baseband_and_mac_reset();
    }

    /// Wi-Fi's power-down: its low-power clock deselected to its reset
    /// values, and its power gate closes last.
    pub(crate) fn power_down(&mut self) {
        let registers = &mut self.radio.state_mut().registers;
        registers.radio_phy.deselect_wifi_low_power_clock();
        registers.platform.close_wifi_power();
    }

    /// Release the module (`modem_clock_module_disable(PERIPH_WIFI_MODULE)`): with the last hold of
    /// anything the bus closes.
    pub(crate) fn release(self) {
        self.radio.release_module(ModemClockModule::Wifi);
    }
}

impl RadioDomain {
    /// The parts. Nothing keeps them: the PHY's right, which the reunion
    /// takes beside them, comes back only from the PHY's take-down, which
    /// ended every restore obligation and the grant-protect request
    /// ([`Self::end_phy_obligations`]).
    pub(crate) fn into_released_parts(self) -> (SharedRadioRegisters, PhyRouteState) {
        (self.state.registers, self.state.phy)
    }

    /// The parts, for a test of the reunion's parts.
    #[cfg(test)]
    pub(crate) fn into_parts(self) -> (SharedRadioRegisters, PhyRouteState) {
        self.into_released_parts()
    }

    /// Begin a synthetic registration for a hermetic host ownership model.
    #[cfg(all(any(test, feature = "test-support"), not(target_arch = "riscv32")))]
    pub fn begin_registration_for_host_test(
        &mut self,
    ) -> crate::system::owner::PhyRegistrationGrant {
        crate::system::owner::PhyRegistrationGrant::new(self.state.phy.begin_registration_epoch())
    }
}

impl RadioDomain {
    /// The registration that currently describes the shared PHY.
    pub fn registration_epoch(&self) -> Option<PhyRegistrationEpoch> {
        self.state().phy.registration_epoch()
    }

    /// The platform clock words as the hardware has them, the modem
    /// low-power word only behind the open modem register bus `bus`
    /// ([`Self::observe_power`]). Writes nothing.
    pub fn observe_platform_clocks(
        &self,
        bus: &crate::radio::phy::power_words::ModemBus<'_>,
    ) -> crate::power::ChipClockWords {
        self.state().registers.platform.observe(bus)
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

    /// The coexistence priority of `event`: the vendor's table, which no
    /// code of this tree changes.
    pub fn coex_pti(&self, event: CoexEventId) -> CoexPti {
        CoexPtiTable::VENDOR.pti(event)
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

    /// Read the three words inside the `WIFI_MAC` block that this domain
    /// owns, without effect, for a probe's observation of the block's reset.
    pub fn foreign_wifi_mac_words(&self) -> crate::radio::modem::ForeignWifiMacWords {
        self.registers().foreign_wifi_mac_words()
    }

    pub(crate) fn registers(&self) -> &SharedRadioRegisters {
        &self.state().registers
    }
}

/// The writes of `RadioDomain::reset_wifi_mac_block`.
pub(crate) trait MacBlockResetPort {
    /// `RST_WIFIMAC`, asserted or released.
    fn set_wifi_mac_reset(&mut self, reset: oer_soc_espressif_esp32s31_pac::dictionaries::Reset);
    /// What the domain keeps inside the block, for the channel's width.
    fn write_back_wifi_mac_foreign_words(
        &mut self,
        width: crate::radio::phy::frequency::PhyChannelWidth,
    );
}

impl<P: RadioPlacement> MacBlockResetPort for SharedRadioRegisters<P> {
    fn set_wifi_mac_reset(&mut self, reset: oer_soc_espressif_esp32s31_pac::dictionaries::Reset) {
        self.radio_phy_mut().set_wifi_mac_reset(reset);
    }
    fn write_back_wifi_mac_foreign_words(
        &mut self,
        width: crate::radio::phy::frequency::PhyChannelWidth,
    ) {
        SharedRadioRegisters::write_back_wifi_mac_foreign_words(self, width);
    }
}

/// Register transaction of `RadioDomain::reset_wifi_mac_block`: the pulse,
/// then the write-back; nothing before the pulse, which would clear it.
pub(crate) fn reset_wifi_mac_block(
    port: &mut impl MacBlockResetPort,
    width: crate::radio::phy::frequency::PhyChannelWidth,
) {
    port.set_wifi_mac_reset(oer_soc_espressif_esp32s31_pac::dictionaries::Reset::Asserted);
    port.set_wifi_mac_reset(oer_soc_espressif_esp32s31_pac::dictionaries::Reset::Released);
    port.write_back_wifi_mac_foreign_words(width);
}

#[cfg(test)]
mod tests;

use crate::radio::modem::SharedRadioRegisters;
use crate::radio::phy::registers::{ChipPlacement, RadioPlacement};
