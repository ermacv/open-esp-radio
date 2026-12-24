//! `phy_dcode_cal_init` and its `phy_reset_ckgen`, whole.
//!
//! SOURCE: rev0 ROM `phy_dcode_cal_init` at `0x2f82_b8da`, size 128: for
//! Wi-Fi channels 1, 5, 10 and 14, the table frequency, the clock
//! generator's four field writes, and the two six-bit D-codes.

use oer_portable_time_contracts_settle::SettleCounter;
#[cfg(test)]
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyAccess;

use super::PhyDcodeOutcome;
use crate::{
    analog::{
        i2c::{FieldValue, RoutedField, analog_i2c, read_field, write_field},
        rfpll::{TableFrequency, set_table_frequency, table_frequency},
    },
    fault::PhyFault,
    record::{PhyRecord, WaitSite},
};

/// The channels `phy_dcode_cal_init` visits, from its four-byte table.
const CHANNELS: [TableFrequency; 4] = [
    table_frequency!(1),
    table_frequency!(5),
    table_frequency!(10),
    table_frequency!(14),
];

/// `phy_reset_ckgen`'s four masked writes, in order.
const CKGEN: [FieldValue; 4] = [
    routed_value!(
        analog_i2c::rfpll::dcode_0_source_select::DCODE_0_SOURCE_SELECT,
        analog_i2c::rfpll::dcode_0_source_select::Dcode0SourceSelect::Internal
    ),
    routed_value!(
        analog_i2c::rfpll::dcode_1_source_select::DCODE_1_SOURCE_SELECT,
        analog_i2c::rfpll::dcode_1_source_select::Dcode1SourceSelect::Internal
    ),
    routed!(analog_i2c::rfpll::dcode_ckgen_reset::DCODE_CKGEN_RESET, 0),
    routed!(analog_i2c::rfpll::dcode_ckgen_reset::DCODE_CKGEN_RESET, 1),
];

const DCODE_LOW: RoutedField = routed_field!(analog_i2c::rfpll::internal_dcode_0::INTERNAL_DCODE_0);
const DCODE_HIGH: RoutedField =
    routed_field!(analog_i2c::rfpll::internal_dcode_1::INTERNAL_DCODE_1);

/// The longest the clock generator's reset waits: its four field writes'
/// waits, four each.
#[cfg(test)]
pub(crate) const RESET_CKGEN_BOUND: Duration = crate::wait::bound::total([(
    CKGEN.len() as u64 * crate::analog::i2c::FIELD_WRITE_WAITS,
    crate::wait::poll::OBSERVATION.limit(),
)]);

/// The longest a D-code calibration waits: a table frequency, the reset and
/// the two reads' two waits each, for each of the four channels.
#[cfg(test)]
pub(crate) const DCODE_BOUND: Duration = crate::wait::bound::total([
    (
        CHANNELS.len() as u64,
        crate::analog::rfpll::SET_TABLE_FREQUENCY_BOUND,
    ),
    (CHANNELS.len() as u64, RESET_CKGEN_BOUND),
    (
        CHANNELS.len() as u64 * 2 * crate::analog::i2c::COMMAND_WAITS,
        crate::wait::poll::OBSERVATION.limit(),
    ),
]);

/// `phy_reset_ckgen`, whole: the two D-code sources selected off and the
/// clock generator's reset pulsed, each a field write whose waits
/// are each an observation settle.
///
/// # Errors
///
/// [`PhyFault`]: a wait of a write ran out; the record keeps its
/// byte and `site`.
pub(crate) fn reset_ckgen<K: SettleCounter + crate::wait::WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<(), PhyFault> {
    for value in CKGEN {
        write_field(counter, registers, value, record, site)?;
    }
    Ok(())
}

/// `phy_dcode_cal_init`, whole: the eight D-codes, two a channel.
///
/// # Errors
///
/// [`PhyFault`]: a channel's frequency was not ready;
/// [`PhyFault`]: a wait of a bus call ran out. The record
/// keeps `site`.
pub fn dcode<K: SettleCounter + crate::wait::WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<PhyDcodeOutcome, PhyFault> {
    let mut codes = [[0; 2]; CHANNELS.len()];
    for (frequency, pair) in CHANNELS.into_iter().zip(codes.iter_mut()) {
        set_table_frequency::<_>(counter, registers, frequency, record, site)?;
        reset_ckgen(counter, registers, record, site)?;
        for (code, field) in pair.iter_mut().zip([DCODE_LOW, DCODE_HIGH]) {
            *code = read_field(counter, registers, field, record, site)?;
        }
    }
    let [[a, b], [c, d], [e, f], [g, h]] = codes;
    Ok(PhyDcodeOutcome {
        codes: [a, b, c, d, e, f, g, h],
    })
}
