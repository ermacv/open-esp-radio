//! The PHY's registers, lent from the radio domain for the length
//! of one operation. A loan is a borrow: letting it go gives nothing back,
//! because nothing left the domain.
use super::{RadioDomain, SharedRadioState};
use oer_ip_espressif_fe_block::registers::clocks as front_end;
use oer_ip_espressif_wifi_bb_block::registers::clocks as baseband;
use oer_ip_espressif_wifi_mac_block::registers::clocks as mac;
use oer_portable_machine_mmio::{On, StandsOn};
use oer_soc_espressif_esp32s31_pac::modem_lpcon::clocks as low_power;

use crate::radio::modem::ownership::GrantTimer;
use crate::radio::places::RadioPlaces;
use oer_portable_machine_mmio::ChipPlaces;

/// The PHY's registers, lent from the domain.
///
/// ```compile_fail,E0499
/// use oer_soc_espressif_esp32s31_hal::radio::domain::Clocked;
/// fn kept(clocked: &mut Clocked<'_, '_>) {
///     let phy = clocked.hardware();
///     let _also = clocked.hardware();
///     drop(phy);
/// }
/// ```
///
/// Only the PHY's module lends them.
///
/// `C` says whether the calibration module's clocks are held for the length of
/// the loan: [`Calibrating`](super::Calibrating) alone lends it
/// [`WithCalibration`]. The baseband's receive block (`WIFI_BB` from `+0x1000` on) answers no
/// load without one of them, `WifiApb`, which the PHY's module does not hold:
/// the hart stands at it until the watchdog
/// (HW_S31_WIFI_BB_BRX_NEEDS_WIFI_APB_20261226), so the operations that reach it are
/// asked of such a loan
/// ([`CalibrationAccess`](crate::radio::owner::CalibrationAccess)):
///
/// ```
/// use oer_soc_espressif_esp32s31_hal::radio::{domain::Clocked, phy::baseband_receiver_agc};
/// fn updated(clocked: &mut Clocked<'_, '_>) {
///     let mut calibrating = clocked.calibrating();
///     let mut hardware = calibrating.hardware();
///     let (mut receiver, agc) = baseband_receiver_agc(&mut hardware);
///     receiver.update(agc);
/// }
/// ```
///
/// ```compile_fail,E0277
/// use oer_soc_espressif_esp32s31_hal::radio::{domain::Clocked, phy::baseband_receiver_agc};
/// fn updated(clocked: &mut Clocked<'_, '_>) {
///     let (mut receiver, agc) = baseband_receiver_agc(&mut clocked.hardware());
///     receiver.update(agc);
/// }
/// ```
pub struct PhyHardware<
    'a,
    P: crate::radio::places::RadioPlaces = oer_portable_machine_mmio::ChipPlaces,
    C = WithoutCalibration,
> {
    pub(crate) registers: &'a mut crate::radio::phy::RadioPhyRegisters<P>,
    pub(crate) bus: &'a mut crate::radio::places::RadioAnalogBus<P>,
    pub(crate) phy: WithPhy,
    pub(crate) clocks: C,
}

/// The PHY module's clocks are held: its module's loan keeps one for its length. Behind them lie the front end and the
/// clocks' low-power side.
///
/// ```compile_fail,E0423
/// use oer_soc_espressif_esp32s31_hal::radio::domain::WithPhy;
/// let _made = WithPhy(());
/// ```
pub struct WithPhy(());

/// A module that lists the clock of Wi-Fi's register bus is held: Wi-Fi's own, whose level lends this
/// ([`WifiOn::over_and_bus`](crate::radio::ieee80211::client::WifiOn::over_and_bus)), or the PHY's calibration, whose
/// loan has it. Behind that clock lie the two words of the PHY's in the MAC's block, which are Wi-Fi's own: the channel's
/// place and the rate of the analog bus. A store without it is lost.
///
/// ```compile_fail,E0423
/// use oer_soc_espressif_esp32s31_hal::radio::domain::WifiBusHeld;
/// let _made = WifiBusHeld(());
/// ```
pub struct WifiBusHeld(());

impl WifiBusHeld {
    /// Of a module that its guard holds.
    pub(in crate::radio) const fn by_a_module() -> Self {
        Self(())
    }
}

/// A loan that says nothing of the calibration module's clocks.
pub struct WithoutCalibration(());

/// The calibration module's clocks are held: the loan of its guard keeps one for its length. The clock of Wi-Fi's
/// register bus is one of them.
pub struct WithCalibration(pub(crate) WifiBusHeld);

impl WithCalibration {
    const fn by_its_guard() -> Self {
        Self(WifiBusHeld::by_a_module())
    }
}

impl<'a, P: RadioPlaces> PhyHardware<'a, P, WithCalibration> {
    /// The loan of `registers` and `bus` to whoever shows by one value that every clock stands which the
    /// calibration's loan needs. On the chip no value shows them all, so nobody makes a loan there but the
    /// domain's guards; over a test's memories any value does.
    ///
    /// ```compile_fail,E0277
    /// use oer_soc_espressif_esp32s31_hal::radio::{domain::{PhyHardware, WithPhy}, phy::RadioPhyRegisters};
    /// use oer_soc_espressif_esp32s31_hal::radio::places::RadioAnalogBus;
    /// use oer_portable_machine_mmio::ChipPlaces;
    /// fn lent(registers: &mut RadioPhyRegisters, bus: &mut RadioAnalogBus<ChipPlaces>, phy: &WithPhy) {
    ///     let _ = PhyHardware::opened(registers, bus, phy);
    /// }
    /// ```
    pub fn opened<C>(
        registers: &'a mut crate::radio::phy::RadioPhyRegisters<P>,
        bus: &'a mut crate::radio::places::RadioAnalogBus<P>,
        _clocks: &'a C,
    ) -> Self
    where
        P::FrontEnd: StandsOn<front_end::Bus, C>,
        P::LowPower: StandsOn<low_power::Bus, C>,
        P::WifiBb: StandsOn<baseband::Bus, C>,
        C: ShowsWifiBus<P>,
    {
        Self {
            registers,
            bus,
            phy: WithPhy(()),
            clocks: WithCalibration::by_its_guard(),
        }
    }
}

/// A value that shows Wi-Fi's register bus open at the places `P`: on the chip [`WifiBusHeld`], over a test's memories
/// any.
pub trait ShowsWifiBus<P: RadioPlaces> {}
impl<P: RadioPlaces, C> ShowsWifiBus<P> for C where P::WifiMac: StandsOn<mac::Bus, C> {}

impl<P: RadioPlaces, C> PhyHardware<'_, P, C> {
    /// The same loan with Wi-Fi's register bus open, as `_wifi` shows: what a tuning for Wi-Fi is lent.
    pub fn beside_wifi<'b, W: ShowsWifiBus<P>>(
        &'b mut self,
        _wifi: &'b W,
    ) -> PhyHardware<'b, P, WifiBusHeld> {
        PhyHardware {
            registers: self.registers,
            bus: self.bus,
            phy: WithPhy(()),
            clocks: WifiBusHeld::by_a_module(),
        }
    }
}

impl<'a, P: crate::radio::places::RadioPlaces> PhyHardware<'a, P> {
    /// The same loan, for a shorter borrow.
    pub fn reborrow(&mut self) -> PhyHardware<'_, P> {
        PhyHardware {
            registers: self.registers,
            bus: self.bus,
            phy: WithPhy(()),
            clocks: WithoutCalibration(()),
        }
    }

    /// The loan of the calibration's guard, which holds its module's clocks.
    pub(super) fn with_calibration(self) -> PhyHardware<'a, P, WithCalibration> {
        let Self {
            registers,
            bus,
            phy,
            clocks: _,
        } = self;
        PhyHardware {
            registers,
            bus,
            phy,
            clocks: WithCalibration::by_its_guard(),
        }
    }
}

/// The coexistence module's clocks are held: its guard's loan keeps one for its length.
pub struct WithCoexistence(());

/// The timer of the PHY's request to the arbiter, for as long as its loan is borrowed.
pub type LentGrant<'c, P> =
    oer_ip_espressif_coex_block::registers::GrantProtect<On<'c, <P as RadioPlaces>::Coex>>;

/// The request that stands over a lent timer.
pub type LentRequest<'r, 'c, P> =
    oer_ip_espressif_coex_block::grant_protect::Requested<'r, On<'c, <P as RadioPlaces>::Coex>>;

/// The PHY's registers with its request to the coexistence's arbiter, lent
/// from the domain by the guard that holds the arbiter's clock
/// ([`Protecting`](super::Protecting)). A timer of the block takes no write behind a closed clock
/// (HW_S31_COEX_LOSES_A_STORE_BEHIND_ITS_GATE_20261229),
/// and the PHY's module does not hold it, so no other loan has the request:
///
/// ```compile_fail,E0599
/// use oer_soc_espressif_esp32s31_hal::radio::domain::Clocked;
/// fn requested(clocked: &mut Clocked<'_, '_>) {
///     let _loan = clocked.loan();
/// }
/// ```
pub struct PhyLoan<'a, P: RadioPlaces = ChipPlaces> {
    hardware: PhyHardware<'a, P>,
    grant_timer: &'a mut GrantTimer<P::Coex>,
    clock: WithCoexistence,
}

impl<'a, P: RadioPlaces> PhyLoan<'a, P> {
    /// The registers alone.
    pub fn hardware_mut(&mut self) -> &mut PhyHardware<'a, P> {
        &mut self.hardware
    }

    /// The registers beside the timer of the request.
    pub fn hardware_and_grant(&mut self) -> (&mut PhyHardware<'a, P>, LentGrant<'_, P>) {
        (&mut self.hardware, self.grant_timer.opened(&self.clock))
    }
}

impl<P: RadioPlaces> RadioDomain<P> {
    /// The PHY's registers: lent by the PHY's module while its clocks are held.
    pub(super) fn phy_hardware<'a>(
        &'a mut self,
        bus: &'a mut crate::radio::places::RadioAnalogBus<P>,
    ) -> PhyHardware<'a, P> {
        let state = &mut self.state;
        PhyHardware {
            registers: state.registers.radio_phy_mut(),
            bus,
            phy: WithPhy(()),
            clocks: WithoutCalibration(()),
        }
    }

    /// The PHY's registers with its request to the arbiter: lent by the
    /// guard that holds the coexistence module's clocks beside the PHY's.
    pub(super) fn phy_loan<'a>(
        &'a mut self,
        bus: &'a mut crate::radio::places::RadioAnalogBus<P>,
    ) -> PhyLoan<'a, P> {
        let SharedRadioState { registers, .. } = &mut self.state;
        PhyLoan {
            hardware: PhyHardware {
                registers: &mut registers.radio_phy,
                bus,
                phy: WithPhy(()),
                clocks: WithoutCalibration(()),
            },
            grant_timer: &mut registers.coexistence.phy_grant_protect_timer,
            clock: WithCoexistence(()),
        }
    }
}
