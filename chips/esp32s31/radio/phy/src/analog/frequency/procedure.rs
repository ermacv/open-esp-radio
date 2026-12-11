//! The frequency's four procedures, whole: the 85-entry table, the
//! capacitor correction of its memory, the frequency I2C publication, and
//! the channel frequency's initialization over them and the RFPLL.

use oer_chips_esp32s31_hal::{radio::phy::frequency, system::owner::SharedPhyAccess};
use oer_portable_settle::SettleCounter;
#[cfg(test)]
use oer_portable_time::Duration;

use super::{
    PHY_FREQUENCY_MEMORY_MODE, PHY_FREQUENCY_TABLE_ENTRY_COUNT, PHY_RF_FREQUENCY_MEMORY_WRITE_MODE,
    PhyChannelFrequencyCalibrationOutcome, PhyChannelFrequencyInitOutcome,
    PhyChannelFrequencyInitRequest, PhyFrequencyCapMemoryOutcome, PhyFrequencyCapMemoryRequest,
    PhyFrequencyI2cNumberAddresses, PhyFrequencyI2cOutcome, PhyFrequencyI2cPublication,
    PhyFrequencyI2cRequest, PhyFrequencyTableOutcome, PhyFrequencyTableParameters,
    PhyFrequencyTableRequest, RecordWord, TableEntry, frequency_i2c_descriptor,
    phy_frequency_cap_adjusted_word, phy_frequency_channel_index,
    phy_frequency_i2c_number_addresses, phy_frequency_memory_record, record_address,
};
use crate::{
    analog::{
        i2c::{Byte, FieldValue, analog_i2c, read_byte, write_byte, write_field},
        rfpll::{RfpllFrequencyRequest, set_frequency},
    },
    executor::wait::PhyShortDelay,
    fault::PhyFault,
    record::{PhyRecord, WaitSite},
};
use oer_chips_esp32s31_hal::radio::phy::frequency::FrequencyMemoryPayload;

/// `phy_freq_i2c_num_addr`'s table: each descriptor's number address
/// depends on its fixed encoded index alone, not on the bytes read.
const NUMBER_ADDRESSES: PhyFrequencyI2cNumberAddresses =
    phy_frequency_i2c_number_addresses(0, 0, 0, false);

/// The descriptors `phy_freq_i2c_write_set` publishes.
const DESCRIPTORS: u8 = 11;

const SEARCH_ENABLE: FieldValue = routed!(
    analog_i2c::rfpll::capacitor_search_enable::CAPACITOR_SEARCH_ENABLE,
    1
);
const RFPLL_REGISTER_0B: Byte =
    routed_byte!(analog_i2c::rfpll::capacitor_search_enable::CAPACITOR_SEARCH_ENABLE.address());
const SDM_REGISTER_0: Byte = routed_byte!(analog_i2c::sdm::update_enable::UPDATE_ENABLE.address());
const FRONT_END_REGISTER_3: Byte = routed_byte!(
    analog_i2c::bbtop::shared_rx_gain_calibration_enable::SHARED_RX_GAIN_CALIBRATION_ENABLE
        .address()
);

/// The longest a frequency I2C publication waits: the search enable's four
/// waits and the three byte reads' two each.
#[cfg(test)]
pub(crate) const FREQUENCY_I2C_BOUND: Duration = Duration::from_micros(
    (crate::analog::i2c::FIELD_WRITE_WAITS + 3 * crate::analog::i2c::COMMAND_WAITS)
        * crate::executor::wait::poll::OBSERVATION_MICROS,
);

/// The longest a channel frequency's initialization waits: its three
/// direct runs, the waits of its own commands (four field writes, a byte
/// write and a byte read) and the publication's.
#[cfg(test)]
pub(crate) const CHANNEL_FREQUENCY_INIT_BOUND: Duration = Duration::from_micros(
    3 * crate::analog::rfpll::SET_FREQUENCY_BOUND.as_micros()
        + (4 * crate::analog::i2c::FIELD_WRITE_WAITS + 2 * crate::analog::i2c::COMMAND_WAITS)
            * crate::executor::wait::poll::OBSERVATION_MICROS
        + FREQUENCY_I2C_BOUND.as_micros(),
);

/// `phy_get_rf_freq_init`'s publication, whole: the three words of each of
/// the 85 entries, in order. No wait and no bus.
pub(crate) fn frequency_table(
    registers: &mut impl SharedPhyAccess,
    request: PhyFrequencyTableRequest,
) -> PhyFrequencyTableOutcome {
    let mut entry = Some(TableEntry::FIRST);
    while let Some(current) = entry {
        let record = phy_frequency_memory_record(request, current.index());
        let mut word = Some(RecordWord::CapAndSdm);
        while let Some(written) = word {
            frequency::write_memory(
                registers,
                record_address(current, written),
                record.word(written),
                PHY_FREQUENCY_MEMORY_MODE,
            );
            word = written.next();
        }
        entry = current.next();
    }
    PhyFrequencyTableOutcome {
        entries_written: PHY_FREQUENCY_TABLE_ENTRY_COUNT,
        low_frequency_cap: request.low_frequency_cap,
        high_frequency_cap: request.high_frequency_cap,
    }
}

/// rev0 ROM `phy_pll_cap_mem_update`, whole: each entry's first word read
/// and, when its corrected code stays within nine bits, written corrected;
/// then the channel index restored. No wait and no bus.
pub(crate) fn cap_memory(
    registers: &mut impl SharedPhyAccess,
    request: PhyFrequencyCapMemoryRequest,
) -> PhyFrequencyCapMemoryOutcome {
    let mut out_of_range = 0_u8;
    let mut entry = Some(TableEntry::FIRST);
    while let Some(current) = entry {
        let address = record_address(current, RecordWord::CapAndSdm);
        let read = frequency::read_memory(registers, address);
        match phy_frequency_cap_adjusted_word(read, request.correction) {
            Some(value) => frequency::write_memory(
                registers,
                address,
                FrequencyMemoryPayload::CapAndSdm(value),
                PHY_RF_FREQUENCY_MEMORY_WRITE_MODE,
            ),
            // A code outside nine bits is not written; the entry keeps its
            // tuning.
            None => out_of_range = out_of_range.saturating_add(1),
        }
        entry = current.next();
    }
    let frequency_index = phy_frequency_channel_index(request.current_channel);
    frequency::restore_channel_index(registers, frequency_index);
    PhyFrequencyCapMemoryOutcome {
        entries_updated: PHY_FREQUENCY_TABLE_ENTRY_COUNT.saturating_sub(out_of_range),
        entries_out_of_range: out_of_range,
        correction: request.correction,
        restored_frequency_index: frequency_index,
    }
}

/// `phy_freq_i2c_data_write`, whole: the capacitor search's snapshot
/// enabled, the three bytes read, the command memory published for a cold
/// publication, and the number-address table.
///
/// # Errors
///
/// [`PhyFault::AnalogBus`]: a wait of a bus call ran out; the record
/// keeps its byte and `site`.
pub(crate) fn frequency_i2c<K: SettleCounter + crate::executor::wait::WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    request: PhyFrequencyI2cRequest,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<PhyFrequencyI2cOutcome, PhyFault> {
    write_field(counter, registers, SEARCH_ENABLE, record, site)?;
    let rfpll_register_0b = read_byte(counter, registers, RFPLL_REGISTER_0B, record, site)?;
    let sdm_register_0 = read_byte(counter, registers, SDM_REGISTER_0, record, site)?;
    let front_end_register_3 = read_byte(counter, registers, FRONT_END_REGISTER_3, record, site)?;
    if let PhyFrequencyI2cPublication::MemoryAndAddresses = request.publication {
        for index in 0..DESCRIPTORS {
            let descriptor = frequency_i2c_descriptor(
                index,
                rfpll_register_0b,
                sdm_register_0,
                front_end_register_3,
                request.front_end_parameter_bit,
            );
            for copy in 0..descriptor.memory_write_count() {
                let (address, value, mode) = descriptor.memory_write(copy);
                frequency::write_memory(registers, address, value, mode);
            }
        }
    }
    frequency::configure_i2c_number_addresses(registers, NUMBER_ADDRESSES);
    Ok(PhyFrequencyI2cOutcome {
        rfpll_register_0b,
        sdm_register_0,
        front_end_register_3,
        number_addresses: NUMBER_ADDRESSES,
    })
}

const CAP_LOW: Byte = routed_byte!(analog_i2c::rfpll::capacitor_low::ADDRESS);
const CAP_HIGH_OFF: FieldValue = routed!(analog_i2c::rfpll::capacitor_high::CAPACITOR_HIGH, 0);
const RFPLL_OFF: FieldValue = routed!(
    analog_i2c::rfpll::capacitor_high::INITIAL_CONFIGURATION_HIGH,
    0
);
const CAP_RANGE: FieldValue = routed!(
    analog_i2c::rfpll::capacitor_high::INITIAL_CONFIGURATION_LOW,
    0x3f
);
const RFPLL_ON: FieldValue = routed!(
    analog_i2c::rfpll::capacitor_high::INITIAL_CONFIGURATION_HIGH,
    1
);
const SDM_REGISTER_SIX: Byte = routed_byte!(analog_i2c::sdm::low::LOW.address());

/// `phy_set_chan_freq_hw_init(2, 4)`, whole: the frequency registers set
/// up, and unless the table is built already, the RFPLL calibrated at the
/// nominal, low and high frequencies and the 85-entry table published from
/// the two outer capacitors; then the cold frequency I2C publication. The
/// table's bit is the request's.
///
/// # Errors
///
/// [`PhyFault::AnalogBus`]: a wait of a bus call ran out; the record
/// keeps its byte and [`WaitSite::ChannelFrequencyInit`].
pub(crate) fn channel_frequency_init<
    D: PhyShortDelay,
    K: SettleCounter + crate::executor::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    request: PhyChannelFrequencyInitRequest,
    record: &mut PhyRecord,
) -> Result<PhyChannelFrequencyInitOutcome, PhyFault> {
    const SITE: WaitSite = WaitSite::ChannelFrequencyInit;
    frequency::initialize_registers(registers, request.frequency_register_mode);
    let calibration = if request.frequency_table_initialized {
        None
    } else {
        write_byte(counter, registers, CAP_LOW, 0xc8, record, SITE)?;
        write_field(counter, registers, CAP_HIGH_OFF, record, SITE)?;
        write_field(counter, registers, RFPLL_OFF, record, SITE)?;
        let point = |frequency_code| RfpllFrequencyRequest {
            crystal_selector: request.crystal_selector,
            frequency_code,
            offset: 0,
        };
        let nominal = set_frequency::<D, _>(counter, registers, point(0x985), record, SITE)?;
        write_field(counter, registers, CAP_RANGE, record, SITE)?;
        write_field(counter, registers, RFPLL_ON, record, SITE)?;
        let low = set_frequency::<D, _>(counter, registers, point(0x960), record, SITE)?;
        let high = set_frequency::<D, _>(counter, registers, point(0x9a0), record, SITE)?;
        let sdm_register_six = read_byte(counter, registers, SDM_REGISTER_SIX, record, SITE)?;
        let table = frequency_table(
            registers,
            PhyFrequencyTableRequest {
                parameters: PhyFrequencyTableParameters {
                    crystal_selector: request.crystal_selector,
                    middle_xtal_duty: request.middle_xtal_duty,
                    outer_xtal_duty: request.outer_xtal_duty,
                    sdm_register_six_upper: placed!(analog_i2c::sdm::low::LOW, 0)
                        .apply(sdm_register_six),
                },
                // The pinned archive reads each capacitor again after its
                // run; the run's outcome holds the same final value.
                low_frequency_cap: low.final_cap,
                high_frequency_cap: high.final_cap,
            },
        );
        Some(PhyChannelFrequencyCalibrationOutcome {
            nominal,
            low,
            high,
            table,
        })
    };
    let i2c = frequency_i2c(
        counter,
        registers,
        PhyFrequencyI2cRequest::cold(request.front_end_parameter_bit),
        record,
        SITE,
    )?;
    Ok(PhyChannelFrequencyInitOutcome {
        table_was_initialized: request.frequency_table_initialized,
        table_is_initialized: true,
        calibration,
        i2c,
    })
}
