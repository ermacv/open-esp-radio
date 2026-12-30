//! The PHY's registers, lent for the length of one operation. A loan is a borrow: letting it go gives
//! nothing back, because nothing left its owner.
use oer_portable_machine_mmio::On;
use oer_soc_espressif_esp32s31_hal::radio::clocks::{
    Held, ShowsWifiBus, WifiBusHeld, WithCoexistence, WithPhy, WithoutCalibration,
};

use super::partition::GrantTimer;
use oer_portable_machine_mmio::ChipPlaces;
use oer_soc_espressif_esp32s31_hal::radio::partitions::RadioPhyPeripherals;
use oer_soc_espressif_esp32s31_hal::radio::places::RadioAnalogBus;
use oer_soc_espressif_esp32s31_hal::radio::places::RadioPlaces;

/// The PHY's registers, lent.
///
/// ```compile_fail,E0499
/// use oer_soc_espressif_esp32s31_drivers_radio_phy::registers::Clocked;
/// fn kept(clocked: &mut Clocked<'_>) {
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
/// [`WithCalibration`](oer_soc_espressif_esp32s31_hal::radio::clocks::WithCalibration). The baseband's receive block (`WIFI_BB` from `+0x1000` on) answers no
/// load without one of them, `WifiApb`, which the PHY's module does not hold:
/// the hart stands at it until the watchdog
/// (HW_S31_WIFI_BB_BRX_NEEDS_WIFI_APB_20261226), so the operations that reach it are
/// asked of such a loan
/// ([`CalibrationAccess`](crate::registers::access::CalibrationAccess)):
///
/// ```
/// use oer_soc_espressif_esp32s31_drivers_radio_phy::registers::{Clocked, baseband_receiver_agc};
/// fn updated(clocked: &mut Clocked<'_>) {
///     let mut calibrating = clocked.calibrating();
///     let mut hardware = calibrating.hardware();
///     let (mut receiver, mut agc) = baseband_receiver_agc(&mut hardware);
///     receiver.update(&mut agc);
/// }
/// ```
///
/// ```compile_fail,E0277
/// use oer_soc_espressif_esp32s31_drivers_radio_phy::registers::{Clocked, baseband_receiver_agc};
/// fn updated(clocked: &mut Clocked<'_>) {
///     let (mut receiver, mut agc) = baseband_receiver_agc(&mut clocked.hardware());
///     receiver.update(&mut agc);
/// }
/// ```
pub struct PhyHardware<
    'a,
    P: oer_soc_espressif_esp32s31_hal::radio::places::RadioPlaces = oer_portable_machine_mmio::ChipPlaces,
    C = WithoutCalibration,
> {
    pub(crate) registers: &'a mut RadioPhyPeripherals<P>,
    pub(crate) bus: &'a mut RadioAnalogBus<P>,
    pub(crate) phy: Held<'a, WithPhy>,
    pub(crate) clocks: Held<'a, C>,
}

impl<'a, P: RadioPlaces, C> PhyHardware<'a, P, C> {
    /// The loan of `registers` and `bus` with the proofs of what is held, which the clocks' guards give
    /// ([`oer_soc_espressif_esp32s31_hal::radio::clocks`]).
    pub const fn new(
        registers: &'a mut RadioPhyPeripherals<P>,
        bus: &'a mut RadioAnalogBus<P>,
        phy: Held<'a, WithPhy>,
        clocks: Held<'a, C>,
    ) -> Self {
        Self {
            registers,
            bus,
            phy,
            clocks,
        }
    }
}

impl<P: RadioPlaces, C> PhyHardware<'_, P, C> {
    /// The same loan with Wi-Fi's register bus open, as `wifi` shows: what a tuning for Wi-Fi is lent.
    pub fn beside_wifi<'b, W: ShowsWifiBus<P>>(
        &'b mut self,
        wifi: &'b W,
    ) -> PhyHardware<'b, P, WifiBusHeld> {
        PhyHardware {
            registers: self.registers,
            bus: self.bus,
            phy: self.phy.lent(),
            clocks: WifiBusHeld::held(wifi),
        }
    }
}

impl<'a, P: oer_soc_espressif_esp32s31_hal::radio::places::RadioPlaces> PhyHardware<'a, P> {
    /// The same loan, for a shorter borrow.
    pub fn reborrow(&mut self) -> PhyHardware<'_, P> {
        PhyHardware {
            registers: self.registers,
            bus: self.bus,
            phy: self.phy.lent(),
            clocks: WithoutCalibration::alone(),
        }
    }
}

/// The timer of the PHY's request to the arbiter, for as long as its loan is borrowed.
pub type LentGrant<'c, P> =
    oer_ip_espressif_coex_block::registers::GrantProtect<On<'c, <P as RadioPlaces>::Coex>>;

/// The request that stands over a lent timer.
pub type LentRequest<'r, 'c, P> =
    oer_ip_espressif_coex_block::grant_protect::Requested<'r, On<'c, <P as RadioPlaces>::Coex>>;

/// The PHY's registers with its request to the coexistence's arbiter, lent
/// by the guard that holds the arbiter's clock
/// ([`Protecting`](super::Protecting)). A timer of the block takes no write behind a closed clock
/// (HW_S31_COEX_LOSES_A_STORE_BEHIND_ITS_GATE_20261229),
/// and the PHY's module does not hold it, so no other loan has the request:
///
/// ```compile_fail,E0599
/// use oer_soc_espressif_esp32s31_drivers_radio_phy::registers::Clocked;
/// fn requested(clocked: &mut Clocked<'_>) {
///     let _loan = clocked.loan();
/// }
/// ```
pub struct PhyLoan<'a, P: RadioPlaces = ChipPlaces> {
    pub(super) hardware: PhyHardware<'a, P>,
    pub(super) grant_timer: &'a mut GrantTimer<P::Coex>,
    pub(super) clock: Held<'a, WithCoexistence>,
}

impl<'a, P: RadioPlaces> PhyLoan<'a, P> {
    /// The registers alone.
    pub fn hardware_mut(&mut self) -> &mut PhyHardware<'a, P> {
        &mut self.hardware
    }

    /// The registers beside the timer of the request.
    pub fn hardware_and_grant(&mut self) -> (&mut PhyHardware<'a, P>, LentGrant<'_, P>) {
        (
            &mut self.hardware,
            self.grant_timer.opened(self.clock.proof()),
        )
    }
}
