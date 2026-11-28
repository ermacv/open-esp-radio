//! The shared radio domain of concurrently running protocols.
//!
//! [`RadioDomain`] owns the shared radio registers together with the shared
//! PHY software state (registration epoch and calibration restore slots).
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
//! Modem clocks are counted per dependency by the modem clock accounting
//! inside the domain. Each module's hold is one token: the PHY's
//! ([`PhyModuleHeld`], made from the split's one [`PhyModuleFree`]), its
//! calibration's ([`CalibrationClocks`], which borrows the PHY's hold for its
//! length) and Wi-Fi's (`WifiClocksOn`, made from the one Wi-Fi partition).
//! An enable takes its module's token and a release gives it back, so
//! neither can refuse, and a module leaving never disables a clock another
//! still holds. Wi-Fi's hold is nested inside the PHY's only by its callers'
//! order: the PHY's hold moves through its operations by value, which no
//! borrow can follow. The domain's own platform clocks
//! ([`crate::power::platform`]) give the upstream 160 MHz source, the
//! analog-I2C master clock and coexistence's clock.
//!
//! The domain is not a coexistence grant: it serializes register access, not
//! air time.

use crate::radio::ieee80211::registers::WifiRadioRegisters;

use crate::power::clock::{ModemClockCounts, ModemClockModule, ModemExecution};
pub use crate::power::radio::{RadioClient, RadioClientKind, WifiClient};
#[cfg(test)]
use crate::radio::coex::PhyGrantProtectError;
pub use crate::radio::coex::participation::{CoexAbsent, Coexisting};
use crate::radio::coex::{CoexEventId, CoexPti, CoexPtiTable};
#[cfg(test)]
use crate::radio::coex::{PHY_GRANT_PROTECT_EVENT, PhyGrantProtect};
use crate::{radio::phy::restore::PhyRouteState, system::owner::PhyRegistrationEpoch};

mod lent;
pub use lent::{PhyHardware, PhyLoan};

mod sealed {
    pub trait RadioClientOwner {}
}

/// Protocol register owner that proves which client calls the domain.
///
/// Only the protocol register sets implement it, so a caller cannot enter or
/// leave common power on behalf of a protocol whose registers it lacks.
pub trait RadioClientOwner: sealed::RadioClientOwner {
    /// The client these registers belong to.
    type Client: RadioClientKind;
    const CLIENT: RadioClient = <Self::Client as RadioClientKind>::CLIENT;
}

impl sealed::RadioClientOwner for WifiRadioRegisters {}
impl RadioClientOwner for WifiRadioRegisters {
    type Client = WifiClient;
}

/// Shared registers and the PHY and clock state that must stay with them.
struct SharedRadioState {
    registers: SharedRadioRegisters,
    phy: PhyRouteState,
    clocks: ModemClockCounts,
    phy_grant_protected: bool,
}

/// The PHY module's modem clocks, not held: the split makes it once,
/// beside [`PhyStateRight`], and the reunion takes it back. Only
/// [`RadioDomain::enable_phy_clocks`] takes it.
///
/// ```compile_fail,E0451
/// use oer_chips_esp32s31_hal::radio::domain::{ChipPhy, PhyModuleFree};
/// let _forged = PhyModuleFree::<ChipPhy> { _sealed: core::marker::PhantomData };
/// ```
///
/// One token makes one hold: a second enable needs a second token, and the
/// token moved into the first.
///
/// ```compile_fail,E0382
/// use oer_chips_esp32s31_hal::radio::domain::{ChipPhy, PhyModuleFree, RadioDomain};
/// fn twice(radio: &mut RadioDomain, free: PhyModuleFree<ChipPhy>) {
///     let _first = radio.enable_phy_clocks(free);
///     let _second = radio.enable_phy_clocks(free);
/// }
/// ```
#[must_use = "the PHY module's clocks are enabled from this token, and the reunion takes it back"]
#[derive(Debug)]
pub struct PhyModuleFree<P> {
    _sealed: core::marker::PhantomData<P>,
}

/// The PHY module's modem clocks, held: `PERIPH_PHY_MODULE` from the first
/// `esp_phy_enable` until the last `esp_phy_disable`. Made only by
/// [`RadioDomain::enable_phy_clocks`] and taken only by
/// [`RadioDomain::release_phy_clocks`].
///
/// ```compile_fail,E0451
/// use oer_chips_esp32s31_hal::radio::domain::{ChipPhy, PhyModuleHeld};
/// let _forged = PhyModuleHeld::<ChipPhy> { _sealed: core::marker::PhantomData };
/// ```
#[must_use = "the PHY module's clocks stay on until their release takes this hold"]
#[derive(Debug)]
pub struct PhyModuleHeld<P> {
    _sealed: core::marker::PhantomData<P>,
}

/// The PHY calibration module's modem clocks, held:
/// `PERIPH_PHY_CALIBRATION_MODULE`, only while a registration or a wake
/// runs. It borrows the PHY's hold exclusively for its length, so two are
/// never alive at once and none outlives the PHY's.
///
/// ```compile_fail,E0499
/// use oer_chips_esp32s31_hal::radio::domain::{ChipPhy, PhyModuleHeld, RadioDomain};
/// fn twice(radio: &mut RadioDomain, phy: &mut PhyModuleHeld<ChipPhy>) {
///     let first = radio.enable_calibration_clocks(phy);
///     let second = radio.enable_calibration_clocks(phy);
///     radio.release_calibration_clocks(first);
///     radio.release_calibration_clocks(second);
/// }
/// ```
#[must_use = "calibration's clocks stay on until their release takes this hold"]
#[derive(Debug)]
pub struct CalibrationClocks<'phy, P> {
    _phy: core::marker::PhantomData<&'phy mut PhyModuleHeld<P>>,
}

impl PhyModuleHeld<ChipPhy> {
    /// A hold over a host-test domain, without MMIO and without counting
    /// the clocks.
    #[cfg(all(any(test, feature = "test-support"), not(target_arch = "riscv32")))]
    #[doc(hidden)]
    pub const fn for_host_test() -> Self {
        Self {
            _sealed: core::marker::PhantomData,
        }
    }
}

impl PhyModuleFree<ChipPhy> {
    /// A token over a host-test domain, as a release would give it back,
    /// without MMIO.
    #[cfg(all(any(test, feature = "test-support"), not(target_arch = "riscv32")))]
    #[doc(hidden)]
    pub const fn for_host_test() -> Self {
        Self::issued()
    }

    pub(crate) const fn issued() -> Self {
        Self {
            _sealed: core::marker::PhantomData,
        }
    }

    pub(crate) const fn returned(self) {
        let Self { _sealed: _ } = self;
    }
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
/// use oer_chips_esp32s31_hal::radio::domain::{ChipPhy, PhyStateRight};
/// let _forged = PhyStateRight::<ChipPhy> { _sealed: core::marker::PhantomData };
/// ```
///
/// ```compile_fail,E0277
/// fn requires_clone<T: Clone>() {}
/// requires_clone::<oer_chips_esp32s31_hal::radio::domain::PhyStateRight<oer_chips_esp32s31_hal::radio::domain::ChipPhy>>();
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
/// use oer_chips_esp32s31_hal::radio::domain::RadioDomain;
/// fn requires_clone<T: Clone>() {}
/// requires_clone::<RadioDomain>();
/// ```
#[must_use = "dropping the radio domain permanently loses the shared registers"]
pub struct RadioDomain {
    state: SharedRadioState,
}

impl RadioDomain {
    /// Place the shared owner and its PHY state in one domain. This performs
    /// no MMIO.
    pub(crate) fn new(registers: SharedRadioRegisters, phy: PhyRouteState) -> Self {
        Self {
            state: SharedRadioState {
                registers,
                phy,
                clocks: ModemClockCounts::new(),
                phy_grant_protected: false,
            },
        }
    }

    /// What keeps the domain from giving its parts back, or nothing. This
    /// changes nothing.
    ///
    /// # Errors
    ///
    /// The grant-protect request is still held, or a PHY calibration still owns a restore
    /// obligation.
    pub(crate) fn releasable(&self) -> Result<(), RadioDomainReleaseError> {
        let state = &self.state;
        if state.phy_grant_protected {
            return Err(RadioDomainReleaseError::PhyGrantProtectHeld);
        }
        if let Err(error) = crate::system::root::check_phy_restore_complete(&state.phy) {
            return Err(RadioDomainReleaseError::Restore(error));
        }
        Ok(())
    }

    /// The parts, from a domain [`Self::releasable`] found holding nothing.
    pub(crate) fn into_released_parts(self) -> (SharedRadioRegisters, PhyRouteState) {
        (self.state.registers, self.state.phy)
    }

    /// The parts, or the unchanged domain with what keeps it.
    #[cfg(test)]
    #[allow(
        clippy::type_complexity,
        clippy::result_large_err,
        reason = "a test's view of the release and its refusal"
    )]
    pub(crate) fn into_parts(
        self,
    ) -> Result<(SharedRadioRegisters, PhyRouteState), (Self, RadioDomainReleaseError)> {
        match self.releasable() {
            Ok(()) => Ok(self.into_released_parts()),
            Err(error) => Err((self, error)),
        }
    }

    #[cfg(test)]
    pub(crate) fn phy_state_mut_for_test(&mut self) -> &mut PhyRouteState {
        &mut self.state.phy
    }

    /// Begin a synthetic registration for a hermetic host ownership model.
    #[cfg(all(any(test, feature = "test-support"), not(target_arch = "riscv32")))]
    pub fn begin_registration_for_host_test(
        &mut self,
    ) -> crate::system::owner::PhyRegistrationGrant {
        crate::system::owner::PhyRegistrationGrant::new(self.state.phy.begin_registration_epoch())
    }

    /// Enable the Wi-Fi receive path on this owned domain.
    #[cfg(target_arch = "riscv32")]
    pub fn enable_wifi_rx(&mut self) {
        crate::radio::ieee80211::baseband::enable_wifi(self.state.registers.radio_phy_mut());
    }

    /// Disable the Wi-Fi receive path on this owned domain.
    #[cfg(target_arch = "riscv32")]
    pub fn disable_wifi_rx(&mut self) {
        crate::radio::ieee80211::baseband::disable_wifi(self.state.registers.radio_phy_mut());
    }

    /// Record a programmed PHY grant-protect request without register
    /// access, so a host test or a probe image can check the release alone.
    #[cfg(test)]
    #[doc(hidden)]
    pub fn hold_phy_grant_protect_for_host_test(&mut self) {
        self.state.phy_grant_protected = true;
    }
}

/// Why the radio domain cannot give its parts back.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RadioDomainReleaseError {
    /// The PHY grant-protect request is still programmed.
    PhyGrantProtectHeld,
    /// A PHY calibration still owns a restore obligation.
    Restore(crate::system::root::RadioPhyReleaseError),
}

impl RadioDomain {
    fn state(&self) -> &SharedRadioState {
        &self.state
    }

    fn state_mut(&mut self) -> &mut SharedRadioState {
        &mut self.state
    }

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

    /// Wi-Fi's power-up, its own three things: its power gate opens first,
    /// its low-power clock is selected after reading what it was, and its
    /// baseband and MAC are reset, as the block's owner does when it takes
    /// it. What it found is the power-down's.
    pub(crate) fn power_up_wifi(
        &mut self,
        _owner: &WifiRadioRegisters,
    ) -> crate::radio::modem::shared_clock::WifiLowPowerFound {
        let registers = &mut self.state_mut().registers;
        registers.platform.open_wifi_power();
        let found = registers.radio_phy.wifi_low_power_found();
        oer_chips_family_radio_power::clocks::select_wifi_low_power_clock(&mut registers.radio_phy);
        // SOURCE: ESP_RADIO_7F914782_S31_WIFI_CLOCKS: the Wi-Fi path pulses
        // the baseband and MAC reset pair together.
        registers.radio_phy.pulse_wifi_baseband_and_mac_reset();
        found
    }

    /// Wi-Fi's power-down: its low-power clock goes back to what its
    /// power-up found, and its power gate closes last.
    pub(crate) fn power_down_wifi(
        &mut self,
        _owner: &WifiRadioRegisters,
        found: crate::radio::modem::shared_clock::WifiLowPowerFound,
    ) {
        let registers = &mut self.state_mut().registers;
        registers.radio_phy.restore_wifi_low_power(found);
        registers.platform.close_wifi_power();
    }

    /// Enter client `K` into coexistence. The shared radio's owner applies
    /// the coexistence policy.
    pub fn enter_coex<K: RadioClientKind>(&mut self, absent: CoexAbsent<K>) -> Coexisting<K> {
        absent.enter()
    }

    /// Leave client `K` from coexistence.
    pub fn leave_coex<K: RadioClientKind>(&mut self, coexisting: Coexisting<K>) -> CoexAbsent<K> {
        coexisting.leave()
    }

    /// Borrow the shared PHY registers with the route restore state, for a
    /// operation that also borrows a protocol's own registers.
    pub(crate) fn phy_parts_mut(
        &mut self,
    ) -> (
        &mut crate::radio::phy::RadioPhyRegisters,
        &mut PhyRouteState,
    ) {
        let state = self.state_mut();
        (state.registers.radio_phy_mut(), &mut state.phy)
    }

    /// Enable the PHY module's modem clocks: `PERIPH_PHY_MODULE`'s
    /// `modem_clock_module_enable`, from the first `esp_phy_enable`. The
    /// monotonic modem ICG maps are ORed in, then only dependencies no other
    /// module holds are switched on. The upstream 160 MHz source and the
    /// analog-I2C master clock are the domain's platform clocks.
    pub fn enable_phy_clocks(&mut self, free: PhyModuleFree<ChipPhy>) -> PhyModuleHeld<ChipPhy> {
        let PhyModuleFree { _sealed } = free;
        self.acquire_module(ModemClockModule::Phy);
        PhyModuleHeld { _sealed }
    }

    /// Release the PHY module's modem clocks, at the last `esp_phy_disable`:
    /// only dependencies no other module holds are switched off.
    pub fn release_phy_clocks(&mut self, held: PhyModuleHeld<ChipPhy>) -> PhyModuleFree<ChipPhy> {
        let PhyModuleHeld { _sealed } = held;
        self.release_module(ModemClockModule::Phy);
        PhyModuleFree { _sealed }
    }

    /// Enable the PHY calibration module's modem clocks for one registration
    /// or wake: ESP-IDF's `phy_module_enable`.
    pub fn enable_calibration_clocks<'phy>(
        &mut self,
        _phy: &'phy mut PhyModuleHeld<ChipPhy>,
    ) -> CalibrationClocks<'phy, ChipPhy> {
        self.acquire_module(ModemClockModule::PhyCalibration);
        CalibrationClocks {
            _phy: core::marker::PhantomData,
        }
    }

    /// Release the PHY calibration module's modem clocks after its
    /// registration or wake, whatever its outcome.
    pub fn release_calibration_clocks(&mut self, clocks: CalibrationClocks<'_, ChipPhy>) {
        let CalibrationClocks { _phy } = clocks;
        self.release_module(ModemClockModule::PhyCalibration);
    }

    /// Enable Wi-Fi's module clocks: `modem_clock_module_enable(PERIPH_WIFI_MODULE)`.
    /// Its one caller consumed the one Wi-Fi partition's powered owner, and
    /// its hold (`WifiClocksOn`) is what the release takes.
    pub(crate) fn enable_wifi_clocks(&mut self, _owner: &WifiRadioRegisters) {
        self.acquire_module(ModemClockModule::Wifi);
    }

    /// Release Wi-Fi's module clocks; its one caller gives up `WifiClocksOn`.
    pub(crate) fn release_wifi_clocks(&mut self, _owner: &WifiRadioRegisters) {
        self.release_module(ModemClockModule::Wifi);
    }

    /// Record whether Wi-Fi is initialized, as ESP-IDF's
    /// `modem_clock_configure_wifi_status` does after `esp_wifi_init` and in
    /// `esp_wifi_deinit`. While it is, a module's release keeps the Wi-Fi
    /// clock dependencies' hardware enabled.
    pub fn set_wifi_initialized(
        &mut self,
        _owner: &WifiRadioRegisters,
        initialized: crate::radio::ieee80211::client::WifiInitialization,
    ) {
        self.state_mut().clocks.set_wifi_initialized(initialized);
    }

    fn acquire_module(&mut self, module: ModemClockModule) {
        let state = self.state_mut();
        oer_chips_family_radio_modem_clock::execution::acquire(
            &mut state.clocks,
            crate::power::clock::module_dependencies(module),
            &mut ModemExecution {
                port: &mut state.registers.radio_phy,
                platform: &mut state.registers.platform,
            },
        );
    }

    fn release_module(&mut self, module: ModemClockModule) {
        let state = self.state_mut();
        oer_chips_family_radio_modem_clock::execution::release(
            &mut state.clocks,
            crate::power::clock::module_dependencies(module),
            &mut ModemExecution {
                port: &mut state.registers.radio_phy,
                platform: &mut state.registers.platform,
            },
        );
    }

    /// The holders of each modem clock dependency `module` lists, for a
    /// test of the accounting.
    #[cfg(test)]
    pub(crate) fn module_holders(&self, module: ModemClockModule) -> std::vec::Vec<u8> {
        crate::power::clock::module_dependencies(module)
            .low_bit_first()
            .map(|dependency| self.state().clocks.holders(dependency))
            .collect()
    }

    /// The coexistence priority of `event`: the vendor's table, which no
    /// code of this tree changes.
    pub fn coex_pti(&self, event: CoexEventId) -> CoexPti {
        CoexPtiTable::VENDOR.pti(event)
    }

    /// Borrow the PHY grant-protect request for one maintenance operation.
    #[cfg(test)]
    pub fn phy_grant_protect(&mut self) -> PhyGrantProtect<'_> {
        let state = self.state_mut();
        let pti = CoexPtiTable::VENDOR.pti(PHY_GRANT_PROTECT_EVENT);
        PhyGrantProtect::new(
            state.registers.coex_grant_timer_mut(),
            pti,
            &mut state.phy_grant_protected,
        )
    }

    /// Program the PHY grant-protect request ([`PhyGrantProtect::acquire`]).
    ///
    /// # Errors
    ///
    /// The request is already programmed; nothing is written.
    #[cfg(test)]
    pub fn acquire_phy_grant_protect(&mut self) -> Result<(), PhyGrantProtectError> {
        self.phy_grant_protect().acquire()
    }

    /// Withdraw the PHY grant-protect request ([`PhyGrantProtect::release`]).
    ///
    /// # Errors
    ///
    /// No request is programmed; nothing is written.
    #[cfg(test)]
    pub fn release_phy_grant_protect(&mut self) -> Result<(), PhyGrantProtectError> {
        self.phy_grant_protect().release()
    }

    /// Whether the PHY grant-protect request is programmed.
    pub fn phy_grant_protected(&self) -> bool {
        self.state().phy_grant_protected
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

    /// Reset the Wi-Fi MAC's block for its member, whose clocks `_clocks`
    /// proves on, for the first time since their clocking (`first`, one a
    /// clocking), and write back what the block's other owners keep in it;
    /// `cbw` is the channel the member is tuned to, lowered for the PHY. The
    /// answer is the reset's proof, which the member's cold preparation
    /// takes. A few writes and one read, with no wait and no failure.
    ///
    /// The pulse is `modem_clock_module_mac_reset(PERIPH_WIFI_MODULE)`'s,
    /// through `modem_syscon_ll_reset_wifimac`; the write-back is
    /// [`SharedRadioRegisters::write_back_wifi_mac_foreign_words`].
    pub fn reset_wifi_mac_block(
        &mut self,
        _clocks: &crate::radio::ieee80211::client::WifiClocksOn,
        first: crate::radio::ieee80211::client::MacFirstReset,
        cbw: u8,
    ) -> crate::radio::ieee80211::init::MacBlockReset {
        let crate::radio::ieee80211::client::MacFirstReset { _private: () } = first;
        reset_wifi_mac_block(self.registers_mut(), cbw)
    }

    /// Reset the Wi-Fi MAC's block after its member's stop: the walker's
    /// edge, then the MAC's stop request and its hold, which `stop` proves.
    /// The same pulse and write-back as [`Self::reset_wifi_mac_block`]; the
    /// answer adds the proof the receive ring's release takes.
    pub fn reset_stopped_wifi_mac_block(
        &mut self,
        _clocks: &crate::radio::ieee80211::client::WifiClocksOn,
        stop: crate::radio::ieee80211::mac::StopRequested,
        cbw: u8,
    ) -> (
        crate::radio::ieee80211::init::MacBlockReset,
        crate::radio::ieee80211::init::MacStopReset,
    ) {
        reset_stopped_wifi_mac_block(self.registers_mut(), stop, cbw)
    }

    /// Read the three words inside the `WIFI_MAC` block that this domain
    /// owns, without effect, for a probe's observation of the block's reset.
    pub fn foreign_wifi_mac_words(&self) -> crate::radio::modem::ForeignWifiMacWords {
        self.registers().foreign_wifi_mac_words()
    }

    pub(crate) fn registers(&self) -> &SharedRadioRegisters {
        &self.state().registers
    }

    /// Borrow the shared registers for a protocol transaction that also
    /// touches protocol registers.
    pub(crate) fn registers_mut(&mut self) -> &mut SharedRadioRegisters {
        &mut self.state_mut().registers
    }
}

/// The writes of [`RadioDomain::reset_wifi_mac_block`].
pub(crate) trait MacBlockResetPort {
    /// `RST_WIFIMAC`, asserted or released.
    fn set_wifi_mac_reset(&mut self, reset: oer_chips_esp32s31_pac::dictionaries::Reset);
    /// What the domain keeps inside the block, for the lowered width `cbw`.
    fn write_back_wifi_mac_foreign_words(&mut self, cbw: u8);
}

impl MacBlockResetPort for SharedRadioRegisters {
    fn set_wifi_mac_reset(&mut self, reset: oer_chips_esp32s31_pac::dictionaries::Reset) {
        self.radio_phy_mut().set_wifi_mac_reset(reset);
    }
    fn write_back_wifi_mac_foreign_words(&mut self, cbw: u8) {
        SharedRadioRegisters::write_back_wifi_mac_foreign_words(self, cbw);
    }
}

/// Register transaction of [`RadioDomain::reset_wifi_mac_block`]: the pulse,
/// then the write-back; nothing before the pulse, which would clear it.
pub(crate) fn reset_wifi_mac_block(
    port: &mut impl MacBlockResetPort,
    cbw: u8,
) -> crate::radio::ieee80211::init::MacBlockReset {
    port.set_wifi_mac_reset(oer_chips_esp32s31_pac::dictionaries::Reset::Asserted);
    port.set_wifi_mac_reset(oer_chips_esp32s31_pac::dictionaries::Reset::Released);
    port.write_back_wifi_mac_foreign_words(cbw);
    crate::radio::ieee80211::init::MacBlockReset::after_pulse()
}

/// Register transaction of [`RadioDomain::reset_stopped_wifi_mac_block`]:
/// the stop's proof taken, the same pulse and write-back, the release's proof
/// beside the block's.
pub(crate) fn reset_stopped_wifi_mac_block(
    port: &mut impl MacBlockResetPort,
    stop: crate::radio::ieee80211::mac::StopRequested,
    cbw: u8,
) -> (
    crate::radio::ieee80211::init::MacBlockReset,
    crate::radio::ieee80211::init::MacStopReset,
) {
    let crate::radio::ieee80211::mac::StopRequested { _private: () } = stop;
    (
        reset_wifi_mac_block(port, cbw),
        crate::radio::ieee80211::init::MacStopReset { _private: () },
    )
}

#[cfg(test)]
mod tests;

use crate::radio::modem::SharedRadioRegisters;
