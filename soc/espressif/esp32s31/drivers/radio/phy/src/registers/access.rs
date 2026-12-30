//! What an operation of the PHY asks of the loan that it is given: its registers, and of some the proof that a clock
//! beside the PHY module's runs.

use crate::places::PhyPlaces;
use crate::registers::PhyHardware;
use crate::registers::SensedHardware;
use oer_soc_espressif_esp32s31_drivers_radio_clocks::{WifiBusHeld, WithCalibration, WithPhy};
use oer_soc_espressif_esp32s31_hal::system::radio_parts::RadioPhyPeripherals;

pub(crate) mod sealed {

    use super::RadioPhyPeripherals;
    use oer_soc_espressif_esp32s31_drivers_radio_clocks::{
        Held, WifiBusHeld, WithCalibration, WithPhy,
    };

    pub trait SharedPhyAccess {
        /// Where the registers live: the chip's blocks, or a test's memory.
        type Placement: crate::places::PhyPlaces;
        fn pac_mut(&mut self) -> &mut RadioPhyPeripherals<Self::Placement>;
        /// The registers with the proof of the PHY module's clocks.
        fn clocked(&mut self) -> (&mut RadioPhyPeripherals<Self::Placement>, &WithPhy);
        /// The same, to be read.
        fn clocked_to_read(&self) -> (&RadioPhyPeripherals<Self::Placement>, &WithPhy);
        /// The analog bus the PHY is lent with its registers, its master's clock on.
        fn bus_mut(&mut self) -> crate::places::OpenAnalogBus<'_, Self::Placement>;
    }

    pub trait SharedPhyContext {}

    pub trait WifiBusAccess: SharedPhyAccess {
        /// The shared PHY registers with the proof that Wi-Fi's register bus is open.
        fn beside_wifi_mut(&mut self) -> (&mut RadioPhyPeripherals<Self::Placement>, &WifiBusHeld);
    }

    /// What a loan says beside the PHY module's clocks, where that shows Wi-Fi's register bus.
    pub trait HasWifiBus: Sized {
        /// The proof.
        fn wifi_bus<'c>(held: &'c Held<'_, Self>) -> &'c WifiBusHeld;
    }

    impl HasWifiBus for WithCalibration {
        fn wifi_bus<'c>(held: &'c Held<'_, Self>) -> &'c WifiBusHeld {
            held.proof().wifi_bus()
        }
    }

    impl HasWifiBus for WifiBusHeld {
        fn wifi_bus<'c>(held: &'c Held<'_, Self>) -> &'c WifiBusHeld {
            held.proof()
        }
    }

    pub trait CalibrationAccess: SharedPhyAccess {
        /// The shared PHY registers with the proofs of the PHY module's clocks and of the calibration module's.
        fn clocked_mut(
            &mut self,
        ) -> (
            &mut RadioPhyPeripherals<Self::Placement>,
            &WithPhy,
            &WithCalibration,
        );
    }
}

/// What a named operation of the PHY takes: sealed, and of no protocol.
///
/// External crates can borrow a lent [`PhyHardware`] but cannot implement this trait for an arbitrary owner. The
/// devices of the PHY's blocks are lent out of it one by one ([`crate::registers`]).
pub trait SharedPhyAccess: sealed::SharedPhyAccess {}

/// Shared PHY access of the PHY's lifecycle owner: the PBus work-mode settle
/// decision and the leaves bounded by it take this owner, and a channel
/// transaction, which has [`SharedPhyAccess`] alone, cannot reach them.
pub trait SharedPhyContext: SharedPhyAccess + sealed::SharedPhyContext {}

/// What the PHY calibration module's guard lends
/// ([`Calibrating`](crate::registers::Calibrating)), its clocks held for the length of the loan:
/// an operation that reaches a block which needs them, the baseband's receive block
/// (HW_S31_WIFI_BB_BRX_NEEDS_WIFI_APB_20261226), is asked of it alone.
pub trait CalibrationAccess: WifiBusAccess + SharedPhyContext + sealed::CalibrationAccess {}

/// A loan that shows Wi-Fi's register bus open: the calibration guard's, and one that is made beside Wi-Fi's level
/// ([`PhyHardware::beside_wifi`]). The two words of the PHY's in the MAC's block are asked of it alone.
pub trait WifiBusAccess: SharedPhyAccess + sealed::WifiBusAccess {}

impl<P: PhyPlaces, C: sealed::HasWifiBus> sealed::WifiBusAccess for PhyHardware<'_, P, C> {
    fn beside_wifi_mut(&mut self) -> (&mut RadioPhyPeripherals<P>, &WifiBusHeld) {
        (self.registers, C::wifi_bus(&self.clocks))
    }
}
impl<P: PhyPlaces, C: sealed::HasWifiBus> WifiBusAccess for PhyHardware<'_, P, C> {}
impl<P: PhyPlaces, C: sealed::HasWifiBus> sealed::WifiBusAccess for SensedHardware<'_, P, C> {
    fn beside_wifi_mut(&mut self) -> (&mut RadioPhyPeripherals<P>, &WifiBusHeld) {
        sealed::WifiBusAccess::beside_wifi_mut(&mut self.hardware)
    }
}
impl<P: PhyPlaces, C: sealed::HasWifiBus> WifiBusAccess for SensedHardware<'_, P, C> {}

impl<P: PhyPlaces> sealed::CalibrationAccess for PhyHardware<'_, P, WithCalibration> {
    fn clocked_mut(&mut self) -> (&mut RadioPhyPeripherals<P>, &WithPhy, &WithCalibration) {
        (self.registers, self.phy.proof(), self.clocks.proof())
    }
}
impl<P: PhyPlaces> CalibrationAccess for PhyHardware<'_, P, WithCalibration> {}
impl<P: PhyPlaces> sealed::CalibrationAccess for SensedHardware<'_, P, WithCalibration> {
    fn clocked_mut(&mut self) -> (&mut RadioPhyPeripherals<P>, &WithPhy, &WithCalibration) {
        sealed::CalibrationAccess::clocked_mut(&mut self.hardware)
    }
}
impl<P: PhyPlaces> CalibrationAccess for SensedHardware<'_, P, WithCalibration> {}

impl<P: PhyPlaces, C> sealed::SharedPhyAccess for PhyHardware<'_, P, C> {
    type Placement = P;

    fn pac_mut(&mut self) -> &mut RadioPhyPeripherals<P> {
        self.registers
    }

    fn clocked(&mut self) -> (&mut RadioPhyPeripherals<P>, &WithPhy) {
        (self.registers, self.phy.proof())
    }

    fn clocked_to_read(&self) -> (&RadioPhyPeripherals<P>, &WithPhy) {
        (self.registers, self.phy.proof())
    }

    fn bus_mut(&mut self) -> crate::places::OpenAnalogBus<'_, P> {
        self.bus.opened(self.phy.proof())
    }
}

impl<P: PhyPlaces, C> sealed::SharedPhyContext for PhyHardware<'_, P, C> {}

impl<P: PhyPlaces, C> SharedPhyAccess for PhyHardware<'_, P, C> {}
impl<P: PhyPlaces, C> SharedPhyContext for PhyHardware<'_, P, C> {}

impl<P: PhyPlaces, C> sealed::SharedPhyAccess for SensedHardware<'_, P, C> {
    type Placement = P;

    fn pac_mut(&mut self) -> &mut RadioPhyPeripherals<P> {
        sealed::SharedPhyAccess::pac_mut(&mut self.hardware)
    }

    fn clocked(&mut self) -> (&mut RadioPhyPeripherals<P>, &WithPhy) {
        sealed::SharedPhyAccess::clocked(&mut self.hardware)
    }

    fn clocked_to_read(&self) -> (&RadioPhyPeripherals<P>, &WithPhy) {
        sealed::SharedPhyAccess::clocked_to_read(&self.hardware)
    }

    fn bus_mut(&mut self) -> crate::places::OpenAnalogBus<'_, P> {
        sealed::SharedPhyAccess::bus_mut(&mut self.hardware)
    }
}

impl<P: PhyPlaces, C> sealed::SharedPhyContext for SensedHardware<'_, P, C> {}
impl<P: PhyPlaces, C> SharedPhyAccess for SensedHardware<'_, P, C> {}
impl<P: PhyPlaces, C> SharedPhyContext for SensedHardware<'_, P, C> {}

/// The placement of the registers an access holds.
type PlacementOf<A> = <A as sealed::SharedPhyAccess>::Placement;

/// The generated blocks of the radio-PHY partition the access holds.
pub(crate) fn phy_blocks_mut<A: SharedPhyAccess + ?Sized>(
    access: &mut A,
) -> &mut RadioPhyPeripherals<PlacementOf<A>> {
    sealed::SharedPhyAccess::pac_mut(access)
}

/// The blocks with the proof of the PHY module's clocks.
pub(crate) fn clocked_blocks_mut<A: SharedPhyAccess + ?Sized>(
    access: &mut A,
) -> (&mut RadioPhyPeripherals<PlacementOf<A>>, &WithPhy) {
    sealed::SharedPhyAccess::clocked(access)
}

/// The analog bus the access is lent.
pub(crate) fn analog_bus_mut<A: SharedPhyAccess + ?Sized>(
    access: &mut A,
) -> crate::places::OpenAnalogBus<'_, PlacementOf<A>> {
    sealed::SharedPhyAccess::bus_mut(access)
}
