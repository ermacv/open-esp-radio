//! Shared PHY operations used by the ESP32-S31 Bluetooth calibration graph.
//!
//! Bluetooth-specific state and table publication remain explicitly named;
//! they are not folded into the Wi-Fi channel layer. The first recovered
//! leaves are the complete rev0 ROM conversions used by
//! `phy_bt_tx_gain_init`.

use crate::tx::gain::GainReference;
use crate::tx::{
    gain::{
        BasebandGain, Gain, GainAdjustment, GainBase, GainPosition, Generator, select_gain_position,
    },
    power::GainCurve,
};

/// The baseband encodings of the three Bluetooth gain indices, in order.
///
/// Basis: complete rev0 ROM `phy_bt_index_to_bb` at `0x2f82_6b1a`, size
/// `0x1c`: indices one and two encode 0x80 and 0x100, every other zero; its
/// callers pass the three indices.
pub(crate) const BLUETOOTH_GAIN_BASEBAND: [u16; 3] = [
    BasebandGain::Zero.word().get(),
    BasebandGain::Half.word().get(),
    BasebandGain::Full.word().get(),
];

// ESP32-S31 BT/154 gain profile from `phy_bt_get_tx_tab_new` in esp-phy-lib
// 20f1db053a0e6cb9f1c09d255c43bf42483041d0, libphy.a SHA-256
// 116c7c3a55e2ddfd7937edad2667b5d64717f1967519a0201ca6354246f0b1a2.
// phy_tx_gain.o .rodata offsets 0/0x24/0x48: 18 little-endian halfwords each.
// LOW/MID encode RF/baseband settings; HIGH contains signed gain references.
// Physical gain units are not established. This profile retains subtractive
// attenuation and is independent of the current Wi-Fi profile and adjustment.
const BLUETOOTH_TX_GAIN_TABLE_LOW: [oer_portable_values_bounded::bits::U8<6>; 18] = crate::tx::gain::radio_gains![
    0x3f, 0x2f, 0x1f, 0x16, 0x0f, 0x0e, 0x0d, 0x0d, 0x0c, 0x0b, 0x05, 0x04, 0x03, 0x02, 0x01, 0x01,
    0x00, 0x00,
];
const BLUETOOTH_TX_GAIN_TABLE_MID: [BasebandGain; 18] = {
    use BasebandGain::{Full, Half, Zero};
    [
        Full, Full, Full, Full, Full, Full, Full, Half, Half, Half, Half, Half, Half, Half, Half,
        Zero, Half, Zero,
    ]
};
const BLUETOOTH_TX_GAIN_TABLE_HIGH: [GainReference; 18] = GainReference::table([
    47, 39, 26, 12, 5, 0, -5, -13, -19, -27, -38, -44, -52, -62, -77, -85, -101, -109,
]);

/// The attenuation the Bluetooth gain table subtracts from its base.
///
/// SOURCE: `phy_param[8]`, 0 in the initial data
/// (BLOB_LIBPHY_PHY_PARAM_INITIAL_20261223); its one access is the load in
/// `phy_bt_get_tx_tab_new`, the subtrahend of `phy_param[0x124] -
/// phy_param[8]`, and no writer of it was found
/// (BLOB_LIBPHY_PHY_PARAM_READERS_20261213, with what that reading leaves
/// open).
const TX_GAIN_ATTENUATION: i8 = 0;

/// What a Bluetooth gain table is generated from, but its seed and its configuration.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct BluetoothTxGainRequest {
    pub curve: GainCurve,
    pub adjustment: GainAdjustment,
    pub base: GainBase,
}

/// The entries of Bluetooth's gain table.
pub(crate) const BLUETOOTH_TX_GAINS: usize = 16;

/// Pure Rust translation of archive `phy_bt_get_tx_tab_new` and complete ROM
/// children `phy_bt_get_tx_gain`, `phy_get_data_sat` and
/// `phy_get_tx_gain_value`.
///
/// The debug-print argument used by the vendor caller is zero and is omitted.
/// Arithmetic retains the vendor's signed 8/16-bit domains explicitly.
pub(crate) fn calculate_bluetooth_tx_gain(
    request: BluetoothTxGainRequest,
) -> [Gain; BLUETOOTH_TX_GAINS] {
    let mut generator = begin_bluetooth_tx_gain(request);
    let mut gains = [Gain::UNSET; BLUETOOTH_TX_GAINS];
    for entry in oer_portable_values_bounded::Index::every() {
        *entry.slot(&mut gains) = next_bluetooth_tx_gain(&mut generator, entry);
    }
    gains
}

pub(crate) const fn begin_bluetooth_tx_gain(request: BluetoothTxGainRequest) -> Generator {
    Generator {
        target: GainReference::new(
            (request.base.get().wrapping_sub(TX_GAIN_ATTENUATION) as i16)
                .wrapping_sub(request.adjustment.get() as i16),
        ),
        interpolation: request.curve.channel_6,
        table_index: GainPosition::FIRST,
    }
}

#[inline(always)]
pub(crate) fn next_bluetooth_tx_gain(
    generator: &mut Generator,
    entry: oer_portable_values_bounded::Index<BLUETOOTH_TX_GAINS>,
) -> Gain {
    // The ROM's 16-bit arithmetic: an entry below sixteen, no wrap.
    let driver = i16::from(entry.to_u8()).wrapping_mul(12).wrapping_sub(96);
    let target = generator
        .target
        .moved(crate::calibration::math::saturate_i16(
            i32::from(driver),
            80,
            -72,
        ));
    let index = select_gain_position(&BLUETOOTH_TX_GAIN_TABLE_HIGH, generator.table_index, target);
    generator.table_index = index;
    let residual = target
        .above(index.read(&BLUETOOTH_TX_GAIN_TABLE_HIGH))
        .wrapping_sub(i16::from(generator.interpolation.get()));
    Gain {
        radio: index.read(&BLUETOOTH_TX_GAIN_TABLE_LOW),
        baseband: index.read(&BLUETOOTH_TX_GAIN_TABLE_MID),
        // The ROM's byte store of the saturated residual.
        digital: crate::calibration::math::low_u8(crate::calibration::math::saturate_signed(
            i32::from(residual),
            24,
            -60,
        )),
    }
}

/// What the Bluetooth step reads of its TX power: the curve and the
/// adjustment, four bytes, read from the procedure's place.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyBluetoothTxPowerOutcome {
    pub power_curve: GainCurve,
    pub power_adjustment: GainAdjustment,
}

impl PhyBluetoothTxPowerOutcome {
    /// The step's part of the TX power's `place`.
    pub const fn of(place: &crate::tx::power::PhyTxPowerOutcome) -> Self {
        Self {
            power_curve: place.power_curve,
            power_adjustment: place.power_adjustment,
        }
    }
}

#[cfg(test)]
mod tests;
