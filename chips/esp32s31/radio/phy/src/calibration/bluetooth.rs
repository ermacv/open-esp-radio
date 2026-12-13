//! Shared PHY operations used by the ESP32-S31 Bluetooth calibration graph.
//!
//! Bluetooth-specific state and table publication remain explicitly named;
//! they are not folded into the Wi-Fi channel layer. The first recovered
//! leaves are the complete rev0 ROM conversions used by
//! `phy_bt_tx_gain_init`.

/// Convert the three Bluetooth gain indices to their baseband encodings.
///
/// Basis: complete rev0 ROM `phy_bt_index_to_bb` at `0x2f82_6b1a`, size
/// `0x1c`. All values outside the two nonzero indices map to zero.
#[inline]
pub const fn bluetooth_gain_index_to_baseband(index: u32) -> u32 {
    match index {
        1 => 0x80,
        2 => 0x100,
        _ => 0,
    }
}

/// Convert a Bluetooth baseband gain encoding back to its table index.
///
/// Basis: complete rev0 ROM `phy_bt_bb_to_index` at `0x2f82_6b36`, size
/// `0x1c`. Noncanonical encodings map to index zero exactly as in ROM.
#[inline]
#[cfg(test)]
pub const fn bluetooth_baseband_to_gain_index(baseband: u32) -> u32 {
    match baseband {
        0x80 => 1,
        0x100 => 2,
        _ => 0,
    }
}

// ESP32-S31 BT/154 gain profile from `phy_bt_get_tx_tab_new` in esp-phy-lib
// 20f1db053a0e6cb9f1c09d255c43bf42483041d0, libphy.a SHA-256
// 116c7c3a55e2ddfd7937edad2667b5d64717f1967519a0201ca6354246f0b1a2.
// phy_tx_gain.o .rodata offsets 0/0x24/0x48: 18 little-endian halfwords each.
// LOW/MID encode RF/baseband settings; HIGH contains signed gain references.
// Physical gain units are not established. This profile retains subtractive
// attenuation and is independent of the current Wi-Fi profile and adjustment.
const BLUETOOTH_TX_GAIN_TABLE_LOW: [u16; 18] = [
    0x003f, 0x002f, 0x001f, 0x0016, 0x000f, 0x000e, 0x000d, 0x000d, 0x000c, 0x000b, 0x0005, 0x0004,
    0x0003, 0x0002, 0x0001, 0x0001, 0x0000, 0x0000,
];
/// A Bluetooth baseband gain: each has a row of the image's seed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyBluetoothBasebandGain {
    Zero,
    Half,
    Full,
}

impl PhyBluetoothBasebandGain {
    /// The gain's hardware encoding.
    pub const fn word(self) -> u16 {
        match self {
            Self::Zero => 0,
            Self::Half => 0x0080,
            Self::Full => 0x0100,
        }
    }
}

const BLUETOOTH_TX_GAIN_TABLE_MID: [PhyBluetoothBasebandGain; 18] = {
    use PhyBluetoothBasebandGain::{Full, Half, Zero};
    [
        Full, Full, Full, Full, Full, Full, Full, Half, Half, Half, Half, Half, Half, Half, Half,
        Zero, Half, Zero,
    ]
};
const BLUETOOTH_TX_GAIN_TABLE_HIGH: [u16; 18] = [
    0x002f, 0x0027, 0x001a, 0x000c, 0x0005, 0x0000, 0xfffb, 0xfff3, 0xffed, 0xffe5, 0xffda, 0xffd4,
    0xffcc, 0xffc2, 0xffb3, 0xffab, 0xff9b, 0xff93,
];

/// The attenuation the Bluetooth gain table subtracts from its base.
///
/// SOURCE: `phy_param[8]`, 0 in the pinned `phy_init.o`'s
/// `.data.phy_param`; its one access in libphy and the rev0 ROM is the
/// load in `phy_bt_get_tx_tab_new` (+86), the subtrahend of
/// `phy_param[0x124] - phy_param[8]`, and nothing writes it (Blobray
/// `field-accesses --offset 8 --width 1`, pins `esp32s31/libphy` and
/// `esp32s31/rom`, `--abi riscv-integer --call-summaries`;
/// oer-notes/research/671-registration-path-table-2026-12-13.md,
/// section 3). The analysis leaves 2 544 accesses with an unknown address,
/// so a write it cannot place is not excluded.
const TX_GAIN_ATTENUATION: u8 = 0;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyBluetoothTxGainParameters {
    pub seed: [u32; 6],
    pub config: u16,
    pub calibration_curve: [u8; 3],
    pub correction: i8,
    pub base: u8,
}

/// Canonical 16-entry Bluetooth gain table before its PAC-backed publication.
///
/// The three arrays correspond to semantic gain components, not to a C stack
/// layout. Keeping them separate lets the Rust implementation reuse the
/// shared hardware encoder without exposing the vendor's temporary buffers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyBluetoothTxGainImage {
    pub seed: [u32; 6],
    pub output_32: [u8; 16],
    pub output_64: [PhyBluetoothBasebandGain; 16],
    pub output_72: [u16; 16],
    pub config: u16,
}

/// Pure Rust translation of archive `phy_bt_get_tx_tab_new` and complete ROM
/// children `phy_bt_get_tx_gain`, `phy_get_data_sat` and
/// `phy_get_tx_gain_value`.
///
/// The debug-print argument used by the vendor caller is zero and is omitted.
/// Arithmetic retains the vendor's signed 8/16-bit domains explicitly.
pub fn calculate_bluetooth_tx_gain(
    parameters: PhyBluetoothTxGainParameters,
) -> PhyBluetoothTxGainImage {
    let mut image = PhyBluetoothTxGainImage {
        seed: parameters.seed,
        output_32: [0; 16],
        output_64: [PhyBluetoothBasebandGain::Zero; 16],
        output_72: [0; 16],
        config: parameters.config,
    };
    let mut generator = begin_bluetooth_tx_gain(parameters);
    // The sixteen entries in order, each written into its three images.
    for (entry, ((word_72, word_64), word_32)) in (0_u8..).zip(
        image
            .output_72
            .iter_mut()
            .zip(image.output_64.iter_mut())
            .zip(image.output_32.iter_mut()),
    ) {
        let (value, gain) = next_bluetooth_tx_gain(&mut generator, entry);
        *word_72 = value.gain_72;
        *word_64 = gain;
        *word_32 = value.gain_32;
    }
    image
}

pub(crate) const fn begin_bluetooth_tx_gain(
    parameters: PhyBluetoothTxGainParameters,
) -> crate::tx::gain::Generator {
    crate::tx::gain::Generator {
        target: (parameters.base.wrapping_sub(TX_GAIN_ATTENUATION) as i8 as i16)
            .wrapping_sub(parameters.correction as i16),
        interpolation: parameters.calibration_curve[1] as i8,
        table_index: crate::tx::gain::GainPosition::FIRST,
    }
}

#[inline(always)]
pub(crate) fn next_bluetooth_tx_gain(
    generator: &mut crate::tx::gain::Generator,
    entry: u8,
) -> (crate::tx::gain::Value, PhyBluetoothBasebandGain) {
    // The ROM's 16-bit arithmetic: an entry below sixteen, no wrap.
    let driver = i16::from(entry).wrapping_mul(12).wrapping_sub(96);
    let target = generator
        .target
        .wrapping_add(crate::calibration::math::saturate_signed(i32::from(driver), 80, -72) as i16);
    let index = crate::tx::gain::select_gain_position(
        &BLUETOOTH_TX_GAIN_TABLE_HIGH,
        generator.table_index,
        target,
    );
    generator.table_index = index;
    let residual = target
        .wrapping_sub(index.read(&BLUETOOTH_TX_GAIN_TABLE_HIGH) as i16)
        .wrapping_sub(i16::from(generator.interpolation));
    let gain = index.read(&BLUETOOTH_TX_GAIN_TABLE_MID);
    (
        crate::tx::gain::Value {
            gain_72: index.read(&BLUETOOTH_TX_GAIN_TABLE_LOW),
            gain_64: gain.word(),
            gain_32: crate::calibration::math::saturate_signed(i32::from(residual), 24, -60) as u8,
        },
        gain,
    )
}

/// What the Bluetooth step reads of its TX power: the curve and the
/// adjustment, four bytes, read from the procedure's place.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyBluetoothTxPowerOutcome {
    pub power_curve: [i8; 3],
    pub power_adjustment: i8,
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyBluetoothTxPowerFailure {
    PbusTimedOut(crate::analog::pbus::ForceTest),
    /// The TX calibration's environment or the TX power; the record keeps
    /// the site.
    Calibration(crate::fault::PhyFault),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyBluetoothTxGainInitFailure {
    /// The table frequency; the record keeps
    /// [`crate::record::WaitSite::BluetoothTxGainFrequency`].
    Rfpll(crate::fault::PhyFault),
    /// Channel six's TX capacitance; the record keeps
    /// [`crate::record::WaitSite::TxCalibrationField`].
    TxCap(crate::fault::PhyFault),
    /// The TX DC offset; the record keeps
    /// [`crate::record::WaitSite::TxDcOffset`].
    TxDc(crate::fault::PhyFault),
    TxPower(PhyBluetoothTxPowerFailure),
    /// The TX DC through the power detector; the record keeps
    /// [`crate::record::WaitSite::TxDcPowerDetector`] or its search's.
    TxDcPwdet(crate::fault::PhyFault),
}

#[cfg(test)]
mod tests;
