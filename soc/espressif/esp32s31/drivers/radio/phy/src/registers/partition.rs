//! The PHY's registers as its owner holds them, made of the partition that the chip's root gives.
#![forbid(unsafe_code)]

use oer_portable_machine_mmio::{ChipPlaces, Shut};
use oer_soc_espressif_esp32s31_hal::radio::{
    partitions::{PhyPartition, RadioPhyPeripherals},
    places::{RadioAnalogBus, RadioPlaces},
};

/// The PHY's grant-protect timer, shut behind the coexistence's clock.
pub type GrantTimer<C> = Shut<
    oer_ip_espressif_coex_block::registers::GrantProtect<C>,
    oer_ip_espressif_coex_block::registers::clocks::Function,
>;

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
pub struct PhyRegisters<P: RadioPlaces = ChipPlaces> {
    pub(super) partition: PhyPartition<P>,
}

impl<P: RadioPlaces> PhyRegisters<P> {
    /// Over the partition of the chip's root. No MMIO.
    pub const fn new(partition: PhyPartition<P>) -> Self {
        Self { partition }
    }

    /// The partition again, for the reunion of the root. The PHY is at rest, for its guard borrows this.
    pub fn into_partition(self) -> PhyPartition<P> {
        self.partition
    }

    /// The two that a loan of the PHY has.
    pub(crate) const fn lent(&mut self) -> (&mut RadioPhyPeripherals<P>, &mut RadioAnalogBus<P>) {
        (
            &mut self.partition.registers,
            &mut self.partition.analog_bus,
        )
    }
}

/// Lend the analog bus's master the PHY is lent to one whole transaction
/// of [`oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block`].
pub fn analog_master<A: crate::registers::access::SharedPhyAccess + ?Sized>(
    registers: &mut A,
) -> oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::Master<
    '_,
    <A::Placement as RadioPlaces>::AnalogMaster,
> {
    crate::registers::access::analog_bus_mut(registers).into_master()
}
