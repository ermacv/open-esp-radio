//! What the baseband, the MAC and the analog bus hold of a channel's frequency and width; the front
//! end's part is its own unit's.

#![forbid(unsafe_code)]

use crate::radio::phy::frequency::PhyChannelWidth;
use crate::radio::phy::registers::{FrequencyRegisters, PhyPlacement};
use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::Index;
use oer_portable_values_bounded::bits::U32;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ChannelCbwFields {
    pub(crate) tx_offset: U32<4>,
    pub(crate) control_0: U32<2>,
    pub(crate) control_1_high: U32<3>,
    pub(crate) control_1_low: U32<2>,
}

/// `phy_bb_bss_cbw40`'s primary-20 offset of `width`: 2 for the secondary
/// above, 1 below, 0 at 20 MHz. No meaning of the field's codes is
/// established beyond these images.
///
/// SOURCE: ROM_REV0_PHY_FREQUENCY_CHANNEL (`phy_bb_bss_cbw40`: code 2
/// gives 2, code 3 gives 1, any other 0); the codes of each width are
/// [`PhyChannelWidth`]'s.
pub(crate) const fn bss_tx_offset(width: PhyChannelWidth) -> U32<4> {
    match width {
        PhyChannelWidth::Mhz20 => U32::constant::<0>(),
        PhyChannelWidth::Mhz40SecondaryAbove => U32::constant::<2>(),
        PhyChannelWidth::Mhz40SecondaryBelow => U32::constant::<1>(),
    }
}

/// `phy_bb_cbw_chan_cfg`'s four field images of `width`, cited
/// configuration: no meaning of the fields' codes is established.
///
/// SOURCE: ROM_REV0_PHY_FREQUENCY_CHANNEL (`phy_bb_cbw_chan_cfg`, its
/// path for codes below 16: with `n` the code less two, saturating, the
/// offset and control 0 are `n`, control 1's high field is 1 for a nonzero
/// code and its low field 1 for a code of 2 or more). Its path for codes of
/// 16 and above and code 1 (the FPGA's 20 MHz) have no width here.
pub(crate) const fn channel_cbw_fields(width: PhyChannelWidth) -> ChannelCbwFields {
    match width {
        PhyChannelWidth::Mhz20 => ChannelCbwFields {
            tx_offset: U32::constant::<0>(),
            control_0: U32::constant::<0>(),
            control_1_high: U32::constant::<0>(),
            control_1_low: U32::constant::<0>(),
        },
        PhyChannelWidth::Mhz40SecondaryAbove => ChannelCbwFields {
            tx_offset: U32::constant::<0>(),
            control_0: U32::constant::<0>(),
            control_1_high: U32::constant::<1>(),
            control_1_low: U32::constant::<1>(),
        },
        PhyChannelWidth::Mhz40SecondaryBelow => ChannelCbwFields {
            tx_offset: U32::constant::<1>(),
            control_0: U32::constant::<1>(),
            control_1_high: U32::constant::<1>(),
            control_1_low: U32::constant::<1>(),
        },
    }
}

pub(crate) const fn rv32_signed_div(dividend: i32, divisor: i32) -> i32 {
    match dividend.checked_div(divisor) {
        Some(quotient) => quotient,
        None if divisor == 0 => -1,
        // The one quotient past the word, -2^31 over -1, is the dividend.
        None => dividend,
    }
}

/// Complete rev0 ROM `phy_nrx_freq_set`'s signed quotient, as its word:
/// the field's vendor cut keeps its low 24 bits.
///
/// SOURCE: ROM_REV0_PHY_FREQUENCY_CHANNEL.
pub(crate) fn nrx_frequency_quotient(shift: u32, frequency: u32) -> u32 {
    let numerator = 0x50_u32
        .wrapping_mul(2_u32.wrapping_pow(shift % 32))
        .cast_signed();
    rv32_signed_div(numerator, frequency.cast_signed()).cast_unsigned()
}

/// Apply complete rev0 ROM `phy_nrx_freq_set`.
pub fn configure_nrx_frequency<P: PhyPlacement>(
    frequency_registers: &mut FrequencyRegisters<P>,
    frequency: u32,
) {
    configure_nrx_frequency_between_samples(frequency_registers, frequency, |_| {});
}

/// [`configure_nrx_frequency`] with `between` run once between the ROM's two
/// samples of the word, where a test changes the word to tell them apart.
///
/// The ROM samples the word twice: the first sample supplies the eight-bit
/// shift selector, the second the high fields its single store keeps. The
/// second sample is the read of the field update.
pub(crate) fn configure_nrx_frequency_between_samples<P: PhyPlacement>(
    frequency_registers: &mut FrequencyRegisters<P>,
    frequency: u32,
    between: impl FnOnce(&mut FrequencyRegisters<P>),
) {
    let first = frequency_registers.wifi_bb.read_nrx_frequency_control();
    let shift = first.frequency_numerator_shift().get() | (first.bits_29_31_opaque().get() << 5);
    between(frequency_registers);
    let quotient = nrx_frequency_quotient(shift, frequency);
    frequency_registers
        .wifi_bb
        .modify_nrx_frequency_control(|w| {
            w.set_nrx_quotient_low_bits(quotient);
        });
}

/// Apply the two NRX writes inside complete rev0 ROM `phy_bb_reg_init`.
pub fn initialize_nrx_baseband<P: PhyPlacement>(frequency: &mut FrequencyRegisters<P>) {
    // The complete ROM body replaces the twenty-four-bit multifunction field
    // with this bounded initialization image.
    // SOURCE: ROM_REV0_PHY_FREQUENCY_CHANNEL, S31_ESP_PACS_SVD.
    frequency.wifi_bb.modify_nrx_frequency_control(|w| {
        w.set_frequency_reciprocal(U32::constant::<0x433af>());
    });
    // SOURCE: ROM_REV0_PHY_FREQUENCY_CHANNEL, S31_ESP_PACS_SVD.
    frequency.wifi_bb.modify_nrx_frequency_control(|w| {
        w.set_frequency_numerator_shift(U32::constant::<0x17>());
    });
}

/// Publish the channel-offset prefix of complete `phy_bb_bss_cbw40`.
pub fn configure_bss_cbw_prefix<P: PhyPlacement>(
    frequency: &mut FrequencyRegisters<P>,
    width: PhyChannelWidth,
) {
    let offset = bss_tx_offset(width);
    frequency.wifi_mac.modify_channel_tx_offset_control(|w| {
        w.set_primary_20_channel_offset(offset);
    });
}

/// Apply the four fresh-read replacements of complete `phy_bb_cbw_chan_cfg`.
pub fn configure_channel_cbw<P: PhyPlacement>(
    frequency: &mut FrequencyRegisters<P>,
    width: PhyChannelWidth,
) {
    let fields = channel_cbw_fields(width);
    let ChannelCbwFields {
        control_0,
        control_1_high,
        control_1_low,
        ..
    } = fields;
    write_channel_tx_offset(&mut frequency.wifi_mac, width);
    frequency.wifi_bb.modify_channel_cbw_control_0(|w| {
        w.set_primary_position(control_0);
    });
    frequency.wifi_bb.modify_channel_cbw_control_1(|w| {
        w.set_width_mode(control_1_high);
    });
    frequency.wifi_bb.modify_channel_cbw_control_1(|w| {
        w.set_channel_width(control_1_low);
    });
}

/// The first of [`configure_channel_cbw`]'s writes alone: the channel's
/// offset nibble of `CHANNEL_TX_OFFSET_CONTROL`, inside the `WIFI_MAC`
/// block, from `channel_cbw_fields(width).tx_offset`. The radio domain writes
/// it back after the MAC's block reset, which clears it; the baseband's
/// words are outside that block.
pub(crate) fn write_channel_tx_offset<P: oer_portable_machine_mmio::Placement>(
    wifi_mac: &mut oer_ip_espressif_wifi_mac_block::registers::ChannelOffset<P>,
    width: PhyChannelWidth,
) {
    let tx_offset = channel_cbw_fields(width).tx_offset;
    // Channel offset owns only the low nibble. Preserve the adjacent
    // minimum-power setting, as both ROM channel setters do.
    wifi_mac.modify_channel_tx_offset_control(|w| {
        w.set_primary_20_channel_offset(tx_offset);
    });
}

/// Publish the TX-cap readback into command-memory entry one.
///
/// SOURCE: ROM_REV0_PHY_I2C. ROM `phy_i2c_master_mem_txcap` stores TXRF
/// register 2 with the readback in command slot one.
pub(crate) fn publish_tx_cap<P: Placement, R: Placement>(
    bus: &mut oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::AnalogBus<P, R>,
    value: u8,
) {
    bus.write_command_slot(
        Index::constant::<1>(),
        oer_soc_espressif_esp32s31_pac::analog_i2c::Address::new(
            oer_soc_espressif_esp32s31_pac::analog_i2c::blocks::TXRF.code(),
            2,
        ),
        value,
    );
}

#[cfg(test)]
mod tests;
