//! The PHY's readings of the temperature sensor. The sensor is a device
//! above the PHY (`hal::radio::phy::temperature`): its owner powers it and
//! lends the powered sensor to the operations that read it, and its
//! reading procedure (rev0 ROM `phy_tsens_temp_read`) is the powered
//! sensor's. This module calls it at the PHY's places with the bus's wait
//! and writes a fault into the PHY's record at its site.

#[cfg(test)]
mod journal_tests;

use oer_chips_esp32s31_hal::radio::phy::temperature::{Reading, SensorFault};
use oer_chips_esp32s31_hal::system::owner::SensorAccess;
use oer_portable_settle::SettleCounter;

use crate::{
    executor::wait::WaitTally,
    fault::PhyFault,
    record::{PhyRecord, Transaction, WaitSite},
};

/// The longest the temperature read waits: the DAC's read, the reset
/// DAC's write and the range's write.
#[cfg(test)]
pub(crate) const TEMPERATURE_BOUND: oer_portable_time::Duration =
    oer_portable_time::Duration::from_micros(
        (crate::analog::i2c::COMMAND_WAITS + 2 * crate::analog::i2c::FIELD_WRITE_WAITS)
            * crate::executor::wait::poll::OBSERVATION_MICROS,
    );

/// One reading of the sensor lent with `registers`, each bus transaction's
/// wait the bus command's observed poll on `counter`.
///
/// # Errors
///
/// - [`PhyFault::AnalogBus`]: a wait ran out; the record keeps its byte and
///   `site`.
/// - [`PhyFault::TemperatureDac`]: the DAC read from the bus is none of the
///   table's; the record keeps the code and `site`, and nothing was
///   sampled or written.
pub(crate) fn temperature<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SensorAccess,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<Reading, PhyFault> {
    registers
        .read_temperature(crate::executor::wait::poll::observed(
            counter,
            crate::executor::wait::Polled::BusCommand,
        ))
        .map_err(|fault| match fault {
            SensorFault::Bus(fault) => crate::analog::i2c::bus_fault(record, site, fault.address),
            SensorFault::Dac(dac) => {
                record.exhausted(site, Transaction::TemperatureDac(dac));
                PhyFault::TemperatureDac
            }
        })
}
