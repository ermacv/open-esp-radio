//! The old PHY machines' ports over the analog bus's atoms
//! ([`crate::peripherals::analog_bus`]) and the legacy calibration bus
//! binding. Serial-byte sequencing belongs to
//! `oer_chips_family_radio_phy::serial`.
#![forbid(unsafe_code)]
use super::commands::{
    PHY_I2C_COMMAND_MEMORY_DYNAMIC_INDICES, PHY_I2C_COMMAND_MEMORY_ENTRY_COUNT,
    PHY_I2C_COMMAND_MEMORY_TEMPLATE, PhyI2cCommandMemoryInputs,
};
use super::{Address, Host, Profile, Route};
use crate::peripherals::analog_bus::{
    configure_host_map, data, is_busy, publish_command, publish_read_mask, select_parallel_host_map,
};
use oer_chips_esp32s31_pac::{
    i2c_ana_mst::{I2cAnaMst, dictionaries::ReadWrite},
    i2c_ana_mst_mem::PhyI2cCommandRam,
};
use oer_chips_family_drivers_regi2c::BusRefusal;
use oer_chips_family_radio_phy::serial::{AnalogBus, PhyI2cAccessError, Port, SamplePort};
use oer_portable_bounded::Index;
use oer_portable_mmio::Placement;

/// Exclusive atom loan from the master owner.
pub struct MasterPort<'a, P: Placement> {
    master: &'a mut I2cAnaMst<P>,
}
impl<'a, P: Placement> MasterPort<'a, P> {
    pub(crate) fn new(master: &'a mut I2cAnaMst<P>) -> Self {
        Self { master }
    }
    pub fn pulse_master_reset(&mut self, host: Host) {
        crate::peripherals::analog_bus::pulse_master_reset(self.master, host);
    }
}

/// Read-only observations of the same owned master, with no command authority.
pub struct MasterSample<'a, P: Placement> {
    master: &'a I2cAnaMst<P>,
}
impl<'a, P: Placement> MasterSample<'a, P> {
    pub(crate) fn new(master: &'a I2cAnaMst<P>) -> Self {
        Self { master }
    }
}
/// An address admitted by this master's production routing dictionary.
/// Its fields are private so a route from a fake port cannot command this master.
///
/// ```compile_fail
/// use oer_chips_esp32s31_hal::radio::phy::i2c::{Address, Route, master::MasterAddress};
/// fn forge(address: Address, route: Route) -> MasterAddress {
///     MasterAddress { address, route }
/// }
/// ```
#[derive(Clone, Copy)]
pub struct MasterAddress {
    address: Address,
    route: Route,
}
fn route(address: Address) -> Option<MasterAddress> {
    oer_chips_esp32s31_pac::analog_i2c::route(Profile::LibphyNormal, address.block())
        .map(|route| MasterAddress { address, route })
}
impl<P: Placement> SamplePort for MasterSample<'_, P> {
    type Address = MasterAddress;
    fn route(&self, address: Address) -> Option<MasterAddress> {
        route(address)
    }
    fn host(address: MasterAddress) -> Host {
        address.route.host
    }
    fn is_busy(&self, host: Host) -> bool {
        is_busy(self.master, host)
    }
    fn data(&self, host: Host) -> u8 {
        data(self.master, host)
    }
}
impl<P: Placement> SamplePort for MasterPort<'_, P> {
    type Address = MasterAddress;
    fn route(&self, address: Address) -> Option<MasterAddress> {
        route(address)
    }
    fn host(address: MasterAddress) -> Host {
        address.route.host
    }
    fn is_busy(&self, host: Host) -> bool {
        is_busy(self.master, host)
    }
    fn data(&self, host: Host) -> u8 {
        data(self.master, host)
    }
}
impl<P: Placement> Port for MasterPort<'_, P> {
    fn configure_host_map(&mut self) {
        configure_host_map(self.master);
    }
    fn publish_read_mask(&mut self, address: MasterAddress) {
        publish_read_mask(self.master, address.route);
    }
    fn publish_command(&mut self, address: MasterAddress, value: u8, write: bool) {
        // The family bus trait's one translation into the bit's name.
        publish_command(
            self.master,
            address.route.host,
            address.address,
            value,
            if write {
                ReadWrite::Write
            } else {
                ReadWrite::Read
            },
        );
    }
}
impl<P: Placement> oer_chips_family_radio_phy::i2c::PhyI2cParallelAccess for MasterPort<'_, P> {
    type Pair = oer_chips_family_radio_phy::i2c::PhyI2cParallelWrite<Address>;
    fn is_busy(&self, host: Host) -> bool {
        is_busy(self.master, host)
    }
    /// Select the parallel host map of the retained-wake stage two.
    fn select_parallel_host_map(&mut self) {
        select_parallel_host_map(self.master);
    }

    /// Restore the normal radio host map with one fresh RMW.
    fn restore_radio_host_map(&mut self) {
        configure_host_map(self.master);
    }

    /// Start both writes of one parallel pair, host zero first.
    fn start_pair(&mut self, pair: oer_chips_family_radio_phy::i2c::PhyI2cParallelWrite<Address>) {
        let (address, value) = pair.first;
        publish_command(self.master, Host::Host0, address, value, ReadWrite::Write);
        let (address, value) = pair.second;
        publish_command(self.master, Host::Host1, address, value, ReadWrite::Write);
    }
}
impl PhyI2cCommandMemoryInputs {
    /// The command memory's entries in slot order: the template, its
    /// dynamic slots holding these inputs' values.
    pub fn command_memory_entries(self) -> [(Address, u8); PHY_I2C_COMMAND_MEMORY_ENTRY_COUNT] {
        let mut entries = PHY_I2C_COMMAND_MEMORY_TEMPLATE;
        let mut dynamic = PHY_I2C_COMMAND_MEMORY_DYNAMIC_INDICES
            .into_iter()
            .zip(self.dynamic_values())
            .peekable();
        for (slot, entry) in entries.iter_mut().enumerate() {
            if let Some((_, value)) = dynamic.next_if(|(index, _)| *index == slot) {
                entry.1 = value;
            }
        }
        entries
    }
}

/// Program the complete reviewed 45-entry PHY-I²C command memory.
///
/// SOURCE: BLOB_LIBPHY_PHY_I2C (`phy_i2c_master_cmd_mem_init`). Callers
/// provide only the six retained vendor-parameter facts.
pub(crate) fn configure_command_memory<P: Placement>(
    command_ram: &mut PhyI2cCommandRam<P>,
    inputs: PhyI2cCommandMemoryInputs,
) {
    let mut dynamic = PHY_I2C_COMMAND_MEMORY_DYNAMIC_INDICES
        .into_iter()
        .zip(inputs.dynamic_values())
        .peekable();
    for (slot, (address, fixed_value)) in PHY_I2C_COMMAND_MEMORY_TEMPLATE.into_iter().enumerate() {
        let value = match dynamic.next_if(|(index, _)| *index == slot) {
            Some((_, value)) => value,
            None => fixed_value,
        };
        let Ok(index) = Index::<PHY_I2C_COMMAND_MEMORY_ENTRY_COUNT>::new(slot) else {
            unreachable!("the template has one entry per command slot")
        };
        command_ram.write_command_memory(index, |w| {
            w.set_block(address.block())
                .set_register(address.index())
                .set_data(value);
        });
    }
}

/// Binding for the calibration machines that still consume the analog transition port.
/// The command tables prove their routes at compile time; an address from
/// elsewhere is refused as [`BusRefusal::Unrouted`].
pub struct ConfigurationBus<'a, P: Placement>(AnalogBus<MasterPort<'a, P>>);
impl<'a, P: Placement> ConfigurationBus<'a, P> {
    pub(crate) fn new(master: &'a mut I2cAnaMst<P>) -> Self {
        Self(AnalogBus::new(MasterPort::new(master)))
    }
}
impl<P: Placement> oer_chips_family_drivers_regi2c::AnalogRegisterBus for ConfigurationBus<'_, P> {
    type Address = Address;
    fn try_start_read(&mut self, address: Address) -> Result<(), BusRefusal> {
        self.0.try_start_read(address).map_err(refusal)
    }
    fn try_finish_read(&self, address: Address) -> Result<u8, BusRefusal> {
        self.0.try_finish_read(address).map_err(refusal)
    }
    fn try_start_write(&mut self, address: Address, value: u8) -> Result<(), BusRefusal> {
        self.0.try_start_write(address, value).map_err(refusal)
    }
    fn try_finish_write(&self, address: Address) -> Result<(), BusRefusal> {
        self.0.try_finish_write(address).map_err(refusal)
    }
}
/// The port's refusal, in the bus's words.
fn refusal(error: PhyI2cAccessError) -> BusRefusal {
    match error {
        PhyI2cAccessError::Busy => BusRefusal::Busy,
        PhyI2cAccessError::UnroutedAddress => BusRefusal::Unrouted,
    }
}

#[cfg(test)]
mod tests;
