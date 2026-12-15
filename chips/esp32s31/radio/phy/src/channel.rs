//! The channel's values: what a request names, what it tunes, how it
//! fails, and the pure arithmetic of its TX gain image and its
//! frequencies. Its program is `target_port::channel`.
//!
//! The pinned root is `libphy.a[phy_rfpll.o]::phy_chip_set_chan`, size
//! `0x122`.  Its qualified Wi-Fi AP/STA path reaches only channels 1 through
//! 13.  The two vendor PHY-I2C critical-section callbacks are single `ret`
//! instructions in the final image and are intentionally absent: the unique
//! Rust radio owner serializes the complete channel.

use crate::analog::{
    i2c::{Address, analog_i2c},
    rfpll::TableFrequency,
};

pub(crate) const TX_CAP_ADDRESS: Address = analog_i2c::txrf::tx_capacitor_low::ADDRESS;

// ESP32-S31 Wi-Fi gain profile consumed by `phy_wifi_get_tx_tab_new` in
// esp-phy-lib 20f1db053a0e6cb9f1c09d255c43bf42483041d0, libphy.a SHA-256
// 116c7c3a55e2ddfd7937edad2667b5d64717f1967519a0201ca6354246f0b1a2.
// phy_tx_gain.o .rodata offsets 0x6c/0x90/0xb4: 18 little-endian halfwords
// each. LOW/MID are RF/baseband settings; HIGH contains signed gain reference
// values used for interval selection and residual digital correction. Physical
// gain units are not established. These are Wi-Fi coefficients, not BT/154.
// Verification executes the real current callback, never a copied oracle table.
const WIFI_TX_GAIN_TABLE_LOW: [u16; 18] = [
    0x003f, 0x0037, 0x002f, 0x0027, 0x0027, 0x001f, 0x0017, 0x000f, 0x000f, 0x000d, 0x000c, 0x0007,
    0x0006, 0x0005, 0x0004, 0x0003, 0x0002, 0x0001,
];
const WIFI_TX_GAIN_TABLE_MID: [WifiGainRow; 18] = {
    use WifiGainRow::{First, Second, Third};
    [
        Third, Third, Third, Third, Second, Second, Second, Second, First, First, First, First,
        First, First, First, First, First, First,
    ]
};

/// The seed row of a Wi-Fi baseband gain: the three values Wi-Fi's middle
/// table holds (0, 0x80, 0x100). A gain of the 32-bit output's rows (0x20,
/// 0xa0), which neither recovered profile selects, is not among them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WifiGainRow {
    /// Gain 0: the power detector's first row.
    First,
    /// Gain 0x80: its second row.
    Second,
    /// Gain 0x100: its third row.
    Third,
}

impl WifiGainRow {
    /// The gain's halfword, as the image holds it.
    pub(crate) const fn gain(self) -> u16 {
        match self {
            Self::First => 0,
            Self::Second => 0x80,
            Self::Third => 0x100,
        }
    }
}

/// A generated Wi-Fi gain and the seed row its middle gain selects.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct WifiTxGain {
    pub value: crate::tx::gain::Value,
    pub row: WifiGainRow,
}
const WIFI_TX_GAIN_TABLE_HIGH: [u16; 18] = [
    0x001b, 0x0018, 0x0015, 0x000e, 0x0006, 0x0000, 0xfff6, 0xffe9, 0xffe1, 0xffd7, 0xffd0, 0xffc9,
    0xffc4, 0xffbe, 0xffb8, 0xffb0, 0xffa5, 0xff97,
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyWifiTxGainRequest {
    pub frequency: TableFrequency,
    pub calibration_curve: [u8; 6],
    pub correction: i8,
    pub base_and_delta: i8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyWifiTxGainImage {
    pub seed: [u32; 6],
    pub output_32: [u32; 8],
    pub output_64: [u32; 16],
    pub output_72: [u32; 16],
    pub config: u16,
}

/// The ROM's 32-bit arithmetic: bytes and a channel's difference, no wrap,
/// on the number of `frequency`'s channel.
const fn interpolate_tx_gain_curve(frequency: TableFrequency, curve: [u8; 6]) -> i8 {
    let channel_index = ChannelNumber::of(frequency).number().wrapping_sub(1);
    let value = if channel_index <= 5 {
        let low = curve[0] as i8 as i32;
        let high = curve[1] as i8 as i32;
        (high.wrapping_sub(low).wrapping_mul(channel_index as i32) / 5).wrapping_add(low)
    } else if channel_index <= 10 {
        let low = curve[1] as i8 as i32;
        let high = curve[2] as i8 as i32;
        (high
            .wrapping_sub(low)
            .wrapping_mul(channel_index.wrapping_sub(5) as i32)
            / 5)
        .wrapping_add(low)
    } else {
        (curve[2] as i8 as i32).wrapping_add(2)
    };
    // The ROM's byte store of its 32-bit interpolation.
    crate::calibration::math::low_i8(value)
}

/// Two halfwords packed into one word, the first in the low half.
const fn packed_halfwords(first: u16, second: u16) -> u32 {
    (first as u32) | ((second as u32) << 16)
}

/// Current S31 Wi-Fi coefficient profile and pure translation of rev0 ROM
/// `phy_wifi_get_tx_gain` (`0x2f826ff8`,
/// 258 bytes), including its `phy_set_chan_cal_interp` and
/// `phy_get_tx_gain_value` children.
///
/// The debug-only `ets_printf` branch is omitted. The reference caller always
/// supplies mode zero, and formatting is outside the radio algorithm. All
/// inputs and outputs are ordinary values; there is no MMIO, ROM ABI, global
/// state, allocation, callback, or wait.
pub fn calculate_wifi_tx_gain(request: PhyWifiTxGainRequest) -> PhyWifiTxGainImage {
    let mut generator = begin_wifi_tx_gain(request);
    let mut image = PhyWifiTxGainImage {
        seed: [0; 6],
        output_32: [0; 8],
        output_64: [0; 16],
        output_72: [0; 16],
        config: 0,
    };
    // Two generated values a word of each halfword image, in the order
    // they are generated; their bytes fill half of a byte image's word.
    for half in oer_portable_bounded::Index::<16>::every() {
        let first = next_wifi_tx_gain(&mut generator).value;
        let second = next_wifi_tx_gain(&mut generator).value;
        let word_32 = half.coarse::<8>().slot(&mut image.output_32);
        let [b0, b1, b2, b3] = word_32.to_le_bytes();
        *word_32 = u32::from_le_bytes(if half.get() & 1 == 0 {
            [first.gain_32, second.gain_32, b2, b3]
        } else {
            [b0, b1, first.gain_32, second.gain_32]
        });
        *half.slot(&mut image.output_64) = packed_halfwords(first.gain_64, second.gain_64);
        *half.slot(&mut image.output_72) = packed_halfwords(first.gain_72, second.gain_72);
    }
    image
}

pub(crate) const fn begin_wifi_tx_gain(
    request: PhyWifiTxGainRequest,
) -> crate::tx::gain::Generator {
    crate::tx::gain::Generator {
        // The ROM's 16-bit arithmetic: two bytes and a constant, no wrap.
        target: (request.base_and_delta as i16)
            .wrapping_add(0x54)
            .wrapping_sub(request.correction as i16),
        interpolation: interpolate_tx_gain_curve(request.frequency, request.calibration_curve),
        table_index: crate::tx::gain::GainPosition::FIRST,
    }
}

#[inline(always)]
pub(crate) fn next_wifi_tx_gain(generator: &mut crate::tx::gain::Generator) -> WifiTxGain {
    let index = crate::tx::gain::select_gain_position(
        &WIFI_TX_GAIN_TABLE_HIGH,
        generator.table_index,
        generator.target,
    );
    generator.table_index = index;
    let residual = generator
        .target
        .wrapping_sub(index.read(&WIFI_TX_GAIN_TABLE_HIGH) as i16);
    let row = index.read(&WIFI_TX_GAIN_TABLE_MID);
    let value = crate::tx::gain::Value {
        gain_72: index.read(&WIFI_TX_GAIN_TABLE_LOW),
        gain_64: row.gain(),
        // The ROM's byte store of the residual.
        gain_32: crate::calibration::math::low_u8(i32::from(
            residual.wrapping_sub(i16::from(generator.interpolation)),
        )),
    };
    generator.target = generator.target.wrapping_sub(4);
    WifiTxGain { value, row }
}

/// A channel as the PHY tunes it: a frequency of its table and the
/// bandwidth image to program. A caller holding a channel of its own kind
/// converts it to a [`TableFrequency`] where it holds it; the PHY names no
/// such kind. Four bytes, passed by value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChannelRequest {
    pub frequency: TableFrequency,
    pub width: oer_chips_esp32s31_hal::radio::phy::frequency::PhyChannelWidth,
}

/// Channel 14's frequency, 2 484 MHz, where channel 14's branch writes its
/// field and caps the power.
pub(crate) const CHANNEL_14: TableFrequency = crate::analog::rfpll::table_frequency!(14);

/// The channel the registration tunes, as the vendor's: channel 11,
/// bandwidth image 0.
///
/// SOURCE: the pinned `libphy.a`, `phy_bb_init`: `li a1, 0x0; li a0, 0xb`
/// before its call of `phy_chip_set_chan`.
pub const REGISTRATION_CHANNEL: ChannelRequest = ChannelRequest {
    frequency: crate::analog::rfpll::table_frequency!(11),
    width: oer_chips_esp32s31_hal::radio::phy::frequency::PhyChannelWidth::Mhz20,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyChipChannelFailure {
    /// The temperature read; the record keeps
    /// [`crate::record::WaitSite::ChannelTemperature`].
    Temperature(crate::fault::PhyFault),
    /// The frequency's step; the record keeps
    /// [`crate::record::WaitSite::ChannelFrequency`].
    Frequency(crate::fault::PhyFault),
    /// The TX capacitance's write or read on the analog bus; the record
    /// keeps [`crate::record::WaitSite::ChannelTxCap`].
    TxCap(crate::fault::PhyFault),
}

/// The number of a frequency's channel, as rev0 ROM `phy_mhz2ieee` gives
/// it: the vendor's arithmetic of the TX gain's curve and of the TX
/// capacitance's group works on it, and the diagnostic record carries it.
/// A frequency between the grid's centres has the number it truncates
/// to; 2 400 to 2 406 MHz the ROM's byte of a negative quotient.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChannelNumber(u16);

impl ChannelNumber {
    /// The number of `frequency`'s channel: rev0 ROM `phy_mhz2ieee`.
    pub const fn of(frequency: TableFrequency) -> Self {
        let mhz = frequency.mhz();
        // SOURCE: rev0 ROM `phy_mhz2ieee` numbers frequencies above 2 483 MHz
        // other than 2 484 as 5 GHz channels; the table has none of them.
        Self(if mhz == 2_484 {
            14
        } else {
            // The ROM's byte of the quotient, read signed and widened.
            (crate::calibration::math::low_i8((mhz.wrapping_sub(2_407) / 5) as i32)) as u16
        })
    }

    /// The number, as the ROM's 16-bit word: what the diagnostic record and
    /// the vendor's argument carry.
    pub const fn number(self) -> u16 {
        self.0
    }

    /// The centre of the channel in MHz, as rev0 ROM `phy_chan_to_freq`
    /// gives it for the number.
    pub(crate) const fn centre_mhz(self) -> u16 {
        rom_code_mhz(self.0)
    }
}

/// rev0 ROM `phy_chan_to_freq` over its argument word, in which a channel
/// number (up to 14) and a frequency in MHz (above 14) share one number:
/// the frequency the word names. [`TableFrequency::new`] reads its constant
/// as this word.
pub(crate) const fn rom_code_mhz(code: u16) -> u16 {
    if code > 14 {
        code
    } else if code == 14 {
        2_484
    } else {
        2_407_u16.wrapping_add(code.wrapping_mul(5))
    }
}

/// The Wi-Fi gain request of `frequency` from the TX chain's places, at
/// `gain_base`: the TX power's curve, its corrections and its adjustment.
pub(crate) const fn wifi_tx_gain_request(
    tx: &crate::tx::chain::TxResults,
    frequency: TableFrequency,
    gain_base: i8,
) -> PhyWifiTxGainRequest {
    let power = tx.power();
    PhyWifiTxGainRequest {
        frequency,
        calibration_curve: [
            power.power_curve[0] as u8,
            power.power_curve[1] as u8,
            power.power_curve[2] as u8,
            power.point_corrections[0] as u8,
            power.point_corrections[1] as u8,
            power.point_corrections[2] as u8,
        ],
        correction: power.power_adjustment,
        base_and_delta: gain_base,
    }
}

/// The Wi-Fi gain image of `frequency` from the TX chain's places, at
/// `gain_base`: [`wifi_tx_gain_request`]'s image, the TX DC's power
/// detector rows as its seed, TX IQ's first word as its configuration.
pub(crate) fn wifi_tx_gain_image(
    tx: &crate::tx::chain::TxResults,
    frequency: TableFrequency,
    gain_base: i8,
) -> PhyWifiTxGainImage {
    let mut image = calculate_wifi_tx_gain(wifi_tx_gain_request(tx, frequency, gain_base));
    image.seed = packed_seed(&tx.dc().power_detector_rows());
    image.config = tx.iq().coefficient[0];
    image
}

/// Three power detector rows as the gain image's six seed words, two
/// halfwords a word.
pub(crate) const fn packed_seed(rows: &[[u16; 4]; 3]) -> [u32; 6] {
    let [[a0, a1, a2, a3], [b0, b1, b2, b3], [c0, c1, c2, c3]] = *rows;
    [
        packed_halfwords(a0, a1),
        packed_halfwords(a2, a3),
        packed_halfwords(b0, b1),
        packed_halfwords(b2, b3),
        packed_halfwords(c0, c1),
        packed_halfwords(c2, c3),
    ]
}

pub(crate) const fn tx_cap_value(frequency: TableFrequency, capacitance: [u8; 6]) -> u8 {
    let channel = ChannelNumber::of(frequency).number();
    let selected = if channel <= 3 {
        capacitance[0]
    } else if channel <= 8 {
        capacitance[2]
    } else {
        capacitance[4]
    };
    selected | 0xc0
}

/// Recreate the two-nibble TX-cap image restored by retained wake.
///
/// Complete ROM `phy_set_txcap_reset` selects the low/high pair for the
/// current channel group. This deliberately differs from [`tx_cap_value`],
/// whose upper two bits select the ordinary channel-programming command.
pub(crate) const fn retained_tx_cap_value(frequency: TableFrequency, capacitance: [u8; 6]) -> u8 {
    let channel = ChannelNumber::of(frequency).number();
    let [c0, c1, c2, c3, c4, c5] = capacitance;
    let (low, high) = if channel <= 3 {
        (c0, c1)
    } else if channel <= 8 {
        (c2, c3)
    } else {
        (c4, c5)
    };
    low | high.wrapping_shl(4)
}

#[cfg(test)]
pub(crate) mod tests;
