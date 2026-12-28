//! The channel's values: what a request names, what it tunes, how it
//! fails, and the pure arithmetic of its TX gain image and its
//! frequencies. Its program is `target_port::channel`.
//!
//! The pinned root is `libphy.a[phy_rfpll.o]::phy_chip_set_chan`, size
//! `0x122`.  Its qualified Wi-Fi AP/STA path reaches only channels 1 through
//! 13.  The two vendor PHY-I2C critical-section callbacks are single `ret`
//! instructions in the final image and are intentionally absent: the unique
//! Rust radio owner serializes the complete channel.

use crate::{
    analog::{
        i2c::{Address, analog_i2c},
        rfpll::TableFrequency,
    },
    tx::{
        gain::{self, BasebandGain, Gain, GainAdjustment, GainBase},
        power::GainCurve,
    },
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
const WIFI_TX_GAIN_TABLE_MID: [BasebandGain; 18] = {
    use BasebandGain::{Full, Half, Zero};
    [
        Full, Full, Full, Full, Half, Half, Half, Half, Zero, Zero, Zero, Zero, Zero, Zero, Zero,
        Zero, Zero, Zero,
    ]
};

const WIFI_TX_GAIN_TABLE_HIGH: [i16; 18] = [
    27, 24, 21, 14, 6, 0, -10, -23, -31, -41, -48, -55, -60, -66, -72, -80, -91, -105,
];

/// What a Wi-Fi gain table is generated from, but its seed and its configuration.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct WifiTxGainRequest {
    pub frequency: TableFrequency,
    pub curve: GainCurve,
    pub adjustment: GainAdjustment,
    pub base: GainBase,
}

/// The entries of Wi-Fi's gain table.
pub(crate) const WIFI_TX_GAINS: usize = 32;

/// Wi-Fi's gain table before its publication.
pub(crate) type WifiTxGainImage = gain::Image<WIFI_TX_GAINS>;

/// Current S31 Wi-Fi coefficient profile and pure translation of rev0 ROM
/// `phy_wifi_get_tx_gain` (`0x2f826ff8`,
/// 258 bytes), including its `phy_set_chan_cal_interp` and
/// `phy_get_tx_gain_value` children.
///
/// The debug-only `ets_printf` branch is omitted. The reference caller always
/// supplies mode zero, and formatting is outside the radio algorithm. All
/// inputs and outputs are ordinary values; there is no MMIO, ROM ABI, global
/// state, allocation, callback, or wait.
pub(crate) fn calculate_wifi_tx_gain(request: WifiTxGainRequest) -> [Gain; WIFI_TX_GAINS] {
    let mut generator = begin_wifi_tx_gain(request);
    let mut gains = [Gain::UNSET; WIFI_TX_GAINS];
    for gain in &mut gains {
        *gain = next_wifi_tx_gain(&mut generator);
    }
    gains
}

pub(crate) const fn begin_wifi_tx_gain(request: WifiTxGainRequest) -> gain::Generator {
    gain::Generator {
        // The ROM's 16-bit arithmetic: two bytes and a constant, no wrap.
        target: (request.base.get() as i16)
            .wrapping_add(0x54)
            .wrapping_sub(request.adjustment.get() as i16),
        interpolation: request.curve.at(ChannelNumber::of(request.frequency)),
        table_index: gain::GainPosition::FIRST,
    }
}

#[inline(always)]
pub(crate) fn next_wifi_tx_gain(generator: &mut gain::Generator) -> Gain {
    let index = gain::select_gain_position(
        &WIFI_TX_GAIN_TABLE_HIGH,
        generator.table_index,
        generator.target,
    );
    generator.table_index = index;
    let residual = generator
        .target
        .wrapping_sub(index.read(&WIFI_TX_GAIN_TABLE_HIGH));
    let gain = Gain {
        radio: index.read(&WIFI_TX_GAIN_TABLE_LOW),
        baseband: index.read(&WIFI_TX_GAIN_TABLE_MID),
        // The ROM's byte store of the residual.
        digital: crate::calibration::math::low_u8(i32::from(
            residual.wrapping_sub(i16::from(generator.interpolation)),
        )),
    };
    generator.target = generator.target.wrapping_sub(4);
    gain
}

/// A channel as the PHY tunes it: a frequency of its table and the
/// bandwidth image to program. A caller holding a channel of its own kind
/// converts it to a [`TableFrequency`] where it holds it; the PHY names no
/// such kind. Four bytes, passed by value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChannelRequest {
    pub frequency: TableFrequency,
    pub width: oer_soc_espressif_esp32s31_hal::radio::phy::frequency::PhyChannelWidth,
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
    width: oer_soc_espressif_esp32s31_hal::radio::phy::frequency::PhyChannelWidth::Mhz20,
};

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
            (crate::calibration::math::low_i8((mhz.wrapping_sub(2_407) / 5) as i32) as i16)
                .cast_unsigned()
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
/// `base`: the TX power's curve and its adjustment.
pub(crate) const fn wifi_tx_gain_request(
    tx: &crate::tx::chain::TxResults,
    frequency: TableFrequency,
    base: GainBase,
) -> WifiTxGainRequest {
    let power = tx.power();
    WifiTxGainRequest {
        frequency,
        curve: power.power_curve,
        adjustment: power.power_adjustment,
        base,
    }
}

/// The Wi-Fi gain image of `frequency` from the TX chain's places, at
/// `base`: [`wifi_tx_gain_request`]'s gains, the TX DC's power
/// detector rows as its seed, TX IQ's first word as its configuration.
pub(crate) fn wifi_tx_gain_image(
    tx: &crate::tx::chain::TxResults,
    frequency: TableFrequency,
    base: GainBase,
) -> WifiTxGainImage {
    gain::Image {
        seed: tx.dc().power_detector_rows(),
        gains: calculate_wifi_tx_gain(wifi_tx_gain_request(tx, frequency, base)),
        config: tx.iq().coefficient[0],
    }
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
