//! `phy_dcode_cal_init` and its `phy_reset_ckgen`, whole.
//!
//! SOURCE: rev0 ROM `phy_dcode_cal_init` at `0x2f82_b8da`, size 128: for
//! Wi-Fi channels 1, 5, 10 and 14, the table frequency, the clock
//! generator's four field writes, and the two six-bit D-codes.

use oer_portable_time_contracts_settle::SettleCounter;
use oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyAccess;

use super::{ChannelDcodes, DcodePair};
use crate::{
    analog::{
        i2c::{FieldValue, RoutedField, analog_i2c, read_field, write_field},
        rfpll::{set_table_frequency, table_frequency},
    },
    fault::PhyFault,
    record::{PhyRecord, WaitSite},
};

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

/// `phy_dcode_cal_init`, whole: the eight D-codes, two a channel, over the channels of its
/// four-byte table.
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
) -> Result<ChannelDcodes, PhyFault> {
    let mut read = |frequency| {
        set_table_frequency::<_>(counter, registers, frequency, record, site)?;
        reset_ckgen(counter, registers, record, site)?;
        Ok::<_, PhyFault>(DcodePair::read(
            read_field(counter, registers, DCODE_LOW, record, site)?,
            read_field(counter, registers, DCODE_HIGH, record, site)?,
        ))
    };
    Ok(ChannelDcodes {
        channel_1: read(table_frequency!(1))?,
        channel_5: read(table_frequency!(5))?,
        channel_10: read(table_frequency!(10))?,
        channel_14: read(table_frequency!(14))?,
    })
}
