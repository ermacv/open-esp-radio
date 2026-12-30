//! The PHY's registers as its owner holds them, made of the partition that the chip's root gives.
#![forbid(unsafe_code)]

use oer_portable_machine_mmio::{ChipPlaces, Shut};
use oer_soc_espressif_esp32s31_hal::system::radio_parts::{
    AnalogBusPeripherals, CoexistencePeripherals, RadioPhyPeripherals, SharedRadioPeripherals,
};

use crate::places::{AnalogBus, PhyPlaces};

/// The PHY's grant-protect timer, shut behind the coexistence's clock.
pub type GrantTimer<C> = Shut<
    oer_ip_espressif_coex_block::registers::GrantProtect<C>,
    oer_ip_espressif_coex_block::registers::clocks::Function,
>;

/// The PHY's partitions as the chip's root gives them out.
#[must_use = "dropping a radio partition permanently loses its register authority"]
pub struct PhyPartition<P: PhyPlaces = ChipPlaces> {
    pub registers: RadioPhyPeripherals<P>,
    pub analog_bus: AnalogBusPeripherals<P>,
    /// The timer of the PHY's request to the arbiter.
    pub coexistence: CoexistencePeripherals<P>,
    /// The word of the MAC's block that the start of any radio writes.
    pub shared_radio: SharedRadioPeripherals<P>,
}

/// All that is the PHY's: the registers of its operations, the analog bus, which its take-down writes over too, the timer
/// of its request to the coexistence's arbiter, and the word that the start of any radio writes in the MAC's block, which
/// the PHY writes back behind that block's reset ([`Self::write_back_in_the_mac`]). Whoever holds it by `&mut` is the one
/// who may use the PHY, and by the operations of this package alone: the partition is not reached through it.
///
/// ```compile_fail,E0277
/// use oer_soc_espressif_esp32s31_drivers_radio_phy::registers::PhyRegisters;
/// fn requires_clone<T: Clone>() {}
/// requires_clone::<PhyRegisters>();
/// ```
#[must_use = "dropping the PHY's registers permanently loses them"]
pub struct PhyRegisters<P: PhyPlaces = ChipPlaces> {
    pub(super) registers: RadioPhyPeripherals<P>,
    pub(super) analog_bus: AnalogBus<P>,
    pub(super) coexistence: CoexistencePeripherals<P>,
    pub(super) shared_radio: SharedRadioPeripherals<P>,
}

impl<P: PhyPlaces> PhyRegisters<P> {
    /// Over the partition of the chip's root. No MMIO.
    pub fn new(partition: PhyPartition<P>) -> Self {
        let PhyPartition {
            registers,
            analog_bus,
            coexistence,
            shared_radio,
        } = partition;
        Self {
            registers,
            analog_bus: AnalogBus::<P>::new(analog_bus.i2c_ana_mst, analog_bus.phy_i2c_command_ram),
            coexistence,
            shared_radio,
        }
    }

    /// The partition again, for the reunion of the root. The PHY is at rest, for its guard borrows this.
    pub fn into_partition(self) -> PhyPartition<P> {
        let (i2c_ana_mst, phy_i2c_command_ram) = self.analog_bus.into_parts();
        PhyPartition {
            registers: self.registers,
            analog_bus: AnalogBusPeripherals {
                i2c_ana_mst,
                phy_i2c_command_ram,
            },
            coexistence: self.coexistence,
            shared_radio: self.shared_radio,
        }
    }

    /// The two that a loan of the PHY has.
    pub(crate) const fn lent(&mut self) -> (&mut RadioPhyPeripherals<P>, &mut AnalogBus<P>) {
        (&mut self.registers, &mut self.analog_bus)
    }
}

/// Lend the analog bus's master the PHY is lent to one whole transaction
/// of [`oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block`].
pub fn analog_master<A: crate::registers::access::SharedPhyAccess + ?Sized>(
    registers: &mut A,
) -> oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::Master<
    '_,
    <A::Placement as PhyPlaces>::AnalogMaster,
> {
    crate::registers::access::analog_bus_mut(registers).into_master()
}
