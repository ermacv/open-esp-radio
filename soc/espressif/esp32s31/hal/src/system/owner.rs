//! Hardware ownership, capabilities, and affine lifecycle transitions.

use crate::{Future, RadioPhyRegisters};

use crate::radio::domain::{
    PhyHardware, WifiBusHeld, WithCalibration, WithPhy, WithoutCalibration,
};
use crate::radio::phy::registers::RadioPhyParts;
use crate::radio::places::RadioPlaces;
use oer_soc_espressif_esp32s31_pac::instances;

pub(crate) mod sealed {

    use super::RadioPhyRegisters;
    use crate::radio::domain::{WifiBusHeld, WithPhy};

    pub trait SharedPhyAccess {
        /// Where the registers live: the chip's blocks, or a test's memory.
        type Placement: crate::radio::places::RadioPlaces;
        fn pac(&self) -> &RadioPhyRegisters<Self::Placement>;
        fn pac_mut(&mut self) -> &mut RadioPhyRegisters<Self::Placement>;
        /// The registers with the proof of the PHY module's clocks.
        fn clocked(&mut self) -> (&mut RadioPhyRegisters<Self::Placement>, &WithPhy);
        /// The same, to be read.
        fn clocked_to_read(&self) -> (&RadioPhyRegisters<Self::Placement>, &WithPhy);
        /// The analog bus the PHY is lent with its registers.
        fn bus_mut(&mut self) -> &mut crate::radio::places::RadioAnalogBus<Self::Placement>;
    }

    pub trait SharedPhyContext {}

    pub trait WifiBusAccess: SharedPhyAccess {
        /// The shared PHY registers with the proof that Wi-Fi's register bus is open.
        fn beside_wifi_mut(&mut self) -> (&mut RadioPhyRegisters<Self::Placement>, &WifiBusHeld);
    }

    /// What a loan says beside the PHY module's clocks, where that shows Wi-Fi's register bus.
    pub trait ShowsWifiBus {
        /// The proof.
        fn wifi_bus(&self) -> &WifiBusHeld;
    }

    impl ShowsWifiBus for crate::radio::domain::WithCalibration {
        fn wifi_bus(&self) -> &WifiBusHeld {
            &self.0
        }
    }

    impl ShowsWifiBus for &WifiBusHeld {
        fn wifi_bus(&self) -> &WifiBusHeld {
            self
        }
    }

    pub trait CalibrationAccess: SharedPhyAccess {
        /// The shared PHY registers with the proof of the calibration module's clocks.
        fn clocked_mut(
            &mut self,
        ) -> (
            &mut RadioPhyRegisters<Self::Placement>,
            &crate::radio::domain::WithCalibration,
        );
    }
}

/// Sealed protocol-neutral port accepted by named PHY HAL operations.
///
/// External crates can borrow a lent [`PhyHardware`] or channel HAL but cannot implement this trait for an arbitrary owner. The
/// devices of the PHY's blocks are lent out of it one by one ([`crate::radio::phy`]).
pub trait SharedPhyAccess: sealed::SharedPhyAccess {}

/// Shared PHY access of the PHY's lifecycle owner: the PBus work-mode settle
/// decision and the leaves bounded by it take this owner, and a channel
/// transaction, which has [`SharedPhyAccess`] alone, cannot reach them.
pub trait SharedPhyContext: SharedPhyAccess + sealed::SharedPhyContext {}

/// What the PHY calibration module's guard lends
/// ([`Calibrating`](crate::radio::domain::Calibrating)), its clocks held for the length of the loan:
/// an operation that reaches a block which needs them, the baseband's receive block
/// (HW_S31_WIFI_BB_BRX_NEEDS_WIFI_APB_20261226), is asked of it alone.
pub trait CalibrationAccess: WifiBusAccess + SharedPhyContext + sealed::CalibrationAccess {}

/// A loan that shows Wi-Fi's register bus open: the calibration guard's, and one that is made beside Wi-Fi's level
/// ([`PhyHardware::beside_wifi`]). The two words of the PHY's in the MAC's block are asked of it alone.
pub trait WifiBusAccess: SharedPhyAccess + sealed::WifiBusAccess {}

impl<P: RadioPlaces, C: sealed::ShowsWifiBus> sealed::WifiBusAccess for PhyHardware<'_, P, C> {
    fn beside_wifi_mut(&mut self) -> (&mut RadioPhyRegisters<P>, &WifiBusHeld) {
        (self.registers, self.clocks.wifi_bus())
    }
}
impl<P: RadioPlaces, C: sealed::ShowsWifiBus> WifiBusAccess for PhyHardware<'_, P, C> {}
impl<P: RadioPlaces, C: sealed::ShowsWifiBus> sealed::WifiBusAccess for SensedHardware<'_, P, C> {
    fn beside_wifi_mut(&mut self) -> (&mut RadioPhyRegisters<P>, &WifiBusHeld) {
        sealed::WifiBusAccess::beside_wifi_mut(&mut self.hardware)
    }
}
impl<P: RadioPlaces, C: sealed::ShowsWifiBus> WifiBusAccess for SensedHardware<'_, P, C> {}

impl<P: RadioPlaces> sealed::CalibrationAccess for PhyHardware<'_, P, WithCalibration> {
    fn clocked_mut(&mut self) -> (&mut RadioPhyRegisters<P>, &WithCalibration) {
        (self.registers, &self.clocks)
    }
}
impl<P: RadioPlaces> CalibrationAccess for PhyHardware<'_, P, WithCalibration> {}
impl<P: RadioPlaces> sealed::CalibrationAccess for SensedHardware<'_, P, WithCalibration> {
    fn clocked_mut(&mut self) -> (&mut RadioPhyRegisters<P>, &WithCalibration) {
        sealed::CalibrationAccess::clocked_mut(&mut self.hardware)
    }
}
impl<P: RadioPlaces> CalibrationAccess for SensedHardware<'_, P, WithCalibration> {}

impl<P: RadioPlaces, C> sealed::SharedPhyAccess for PhyHardware<'_, P, C> {
    type Placement = P;

    fn pac(&self) -> &RadioPhyRegisters<P> {
        self.registers
    }

    fn pac_mut(&mut self) -> &mut RadioPhyRegisters<P> {
        self.registers
    }

    fn clocked(&mut self) -> (&mut RadioPhyRegisters<P>, &WithPhy) {
        (self.registers, &self.phy)
    }

    fn clocked_to_read(&self) -> (&RadioPhyRegisters<P>, &WithPhy) {
        (self.registers, &self.phy)
    }

    fn bus_mut(&mut self) -> &mut crate::radio::places::RadioAnalogBus<P> {
        self.bus
    }
}

impl<P: RadioPlaces, C> sealed::SharedPhyContext for PhyHardware<'_, P, C> {}

impl<P: RadioPlaces, C> SharedPhyAccess for PhyHardware<'_, P, C> {}
impl<P: RadioPlaces, C> SharedPhyContext for PhyHardware<'_, P, C> {}

/// The PHY's registers lent with the powered temperature sensor beside
/// them: what an operation that reads the sensor is lent.
pub struct SensedHardware<
    'a,
    P: RadioPlaces = crate::radio::places::ChipPlaces,
    C = WithoutCalibration,
> {
    pub(crate) hardware: PhyHardware<'a, P, C>,
    pub(crate) sensor:
        crate::peripherals::temperature_sensor::Reader<'a, P::At<instances::LpTsens>>,
}

impl<'a, P: RadioPlaces, C> SensedHardware<'a, P, C> {
    /// The registers alone.
    pub fn hardware_mut(&mut self) -> &mut PhyHardware<'a, P, C> {
        &mut self.hardware
    }

    /// `hardware` with the powered sensor's reader beside it.
    pub fn new(
        hardware: PhyHardware<'a, P, C>,
        sensor: crate::peripherals::temperature_sensor::Reader<'a, P::At<instances::LpTsens>>,
    ) -> Self {
        Self { hardware, sensor }
    }
}

impl<P: RadioPlaces, C> sealed::SharedPhyAccess for SensedHardware<'_, P, C> {
    type Placement = P;

    fn pac(&self) -> &RadioPhyRegisters<P> {
        sealed::SharedPhyAccess::pac(&self.hardware)
    }

    fn pac_mut(&mut self) -> &mut RadioPhyRegisters<P> {
        sealed::SharedPhyAccess::pac_mut(&mut self.hardware)
    }

    fn clocked(&mut self) -> (&mut RadioPhyRegisters<P>, &WithPhy) {
        sealed::SharedPhyAccess::clocked(&mut self.hardware)
    }

    fn clocked_to_read(&self) -> (&RadioPhyRegisters<P>, &WithPhy) {
        sealed::SharedPhyAccess::clocked_to_read(&self.hardware)
    }

    fn bus_mut(&mut self) -> &mut crate::radio::places::RadioAnalogBus<P> {
        sealed::SharedPhyAccess::bus_mut(&mut self.hardware)
    }
}

impl<P: RadioPlaces, C> sealed::SharedPhyContext for SensedHardware<'_, P, C> {}
impl<P: RadioPlaces, C> SharedPhyAccess for SensedHardware<'_, P, C> {}
impl<P: RadioPlaces, C> SharedPhyContext for SensedHardware<'_, P, C> {}

/// An access that is lent the powered temperature sensor: the sensor's
/// atoms over the access's analog bus.
pub trait SensorAccess: SharedPhyAccess {
    /// The sensor's code: one read of its control word.
    fn temperature_code(&self) -> crate::peripherals::temperature_sensor::Code;

    /// The sensor's DAC field read over the access's bus, its wait `wait`.
    ///
    /// # Errors
    ///
    /// The transaction's fault: its wait ran out.
    fn read_temperature_dac<W: oer_portable_time_contracts_settle::Wait>(
        &mut self,
        wait: W,
    ) -> Result<u8, oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::Fault<W::Exhausted>>;

    /// `range` written over the access's bus, its field alone: one transaction,
    /// its wait `wait`. The reader is told, whatever becomes of the transaction.
    ///
    /// # Errors
    ///
    /// The transaction's fault: its wait ran out.
    fn write_temperature_range<W: oer_portable_time_contracts_settle::Wait>(
        &mut self,
        range: crate::peripherals::temperature_sensor::Range,
        wait: W,
    ) -> Result<(), oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::Fault<W::Exhausted>>;
}

impl<P: RadioPlaces, C> SensorAccess for SensedHardware<'_, P, C> {
    fn temperature_code(&self) -> crate::peripherals::temperature_sensor::Code {
        self.sensor.code()
    }

    fn read_temperature_dac<W: oer_portable_time_contracts_settle::Wait>(
        &mut self,
        wait: W,
    ) -> Result<u8, oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::Fault<W::Exhausted>> {
        oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::read_field(
            self.hardware.bus.master(),
            crate::peripherals::temperature_sensor::DAC,
            wait,
        )
    }

    fn write_temperature_range<W: oer_portable_time_contracts_settle::Wait>(
        &mut self,
        range: crate::peripherals::temperature_sensor::Range,
        wait: W,
    ) -> Result<(), oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::Fault<W::Exhausted>> {
        self.sensor.range_is_written();
        oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::write_field(
            self.hardware.bus.master(),
            crate::peripherals::temperature_sensor::placed(range),
            wait,
        )
    }
}

/// The placement of the registers an access holds.
type PlacementOf<A> = <A as sealed::SharedPhyAccess>::Placement;

pub(crate) fn phy_pac<A: SharedPhyAccess + ?Sized>(
    access: &A,
) -> &RadioPhyRegisters<PlacementOf<A>> {
    sealed::SharedPhyAccess::pac(access)
}

pub(crate) fn phy_pac_mut<A: SharedPhyAccess + ?Sized>(
    access: &mut A,
) -> &mut RadioPhyRegisters<PlacementOf<A>> {
    sealed::SharedPhyAccess::pac_mut(access)
}

/// The generated blocks of the radio-PHY partition the access holds.
pub(crate) fn phy_blocks<A: SharedPhyAccess + ?Sized>(
    access: &A,
) -> &RadioPhyParts<PlacementOf<A>> {
    &phy_pac(access).peripherals
}

/// The generated blocks of the radio-PHY partition the access holds.
pub(crate) fn phy_blocks_mut<A: SharedPhyAccess + ?Sized>(
    access: &mut A,
) -> &mut RadioPhyParts<PlacementOf<A>> {
    &mut phy_pac_mut(access).peripherals
}

/// The blocks with the proof of the PHY module's clocks.
pub(crate) fn clocked_blocks_mut<A: SharedPhyAccess + ?Sized>(
    access: &mut A,
) -> (&mut RadioPhyParts<PlacementOf<A>>, &WithPhy) {
    let (registers, phy) = sealed::SharedPhyAccess::clocked(access);
    (&mut registers.peripherals, phy)
}

/// The analog bus the access is lent.
pub(crate) fn analog_bus_mut<A: SharedPhyAccess + ?Sized>(
    access: &mut A,
) -> &mut crate::radio::places::RadioAnalogBus<PlacementOf<A>> {
    sealed::SharedPhyAccess::bus_mut(access)
}

/// Executor-neutral interrupt/event edge.
pub trait AsyncEvent {
    type Event;
    type Error;

    fn wait(&mut self) -> impl Future<Output = Result<Self::Event, Self::Error>> + '_;
}
