//! What the baseband holds of a channel: its width and the frequency of its receiver. The MAC holds
//! where the primary channel lies ([`PhyChannelWidth::primary_offset`]), and the front end the rest.

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::bits::U32;

use crate::registers::Channel;

/// A channel's width as the vendor's channel procedures take it: the
/// argument `cbw` of `phy_chip_set_chan`, `phy_bb_bss_cbw40` and
/// `phy_bb_cbw_chan_cfg`, of which each variant names one code. The channel
/// tuned at 40 MHz is its centre, the primary's frequency moved 10 MHz
/// toward the secondary.
///
/// SOURCE(esp32s31): pinned `libnet80211.a`, `chm_set_current_channel`: a secondary
/// channel above (its second byte 1) with a primary of 1 to 9 passes the
/// primary's frequency plus 10 MHz and code 2; below (2) with a primary of
/// 5 to 13, minus 10 MHz and code 3; any other, the primary's frequency and
/// code 0 when `g_osi_funcs_p`'s second entry (`_env_is_chip`) answers
/// true, 1 when it answers false (an FPGA, which has no width here). Its
/// call reaches `phy_chip_set_chan` through `chm_phy_change_channel`,
/// `phy_change_channel` and `phy_set_chanfreq`. Codes of 16 and above,
/// which `phy_bb_cbw_chan_cfg` reads too, no 2.4-GHz caller passes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyChannelWidth {
    /// 20 MHz: code 0.
    Mhz20,
    /// 40 MHz, the secondary channel above the primary: code 2.
    Mhz40SecondaryAbove,
    /// 40 MHz, the secondary channel below the primary: code 3.
    Mhz40SecondaryBelow,
}

impl PhyChannelWidth {
    /// The vendor's `cbw` argument this width names: the value a call of
    /// the vendor's own code passes for it (the vendor run's arguments).
    pub const fn vendor_code(self) -> u8 {
        match self {
            Self::Mhz20 => 0,
            Self::Mhz40SecondaryAbove => 2,
            Self::Mhz40SecondaryBelow => 3,
        }
    }

    /// The primary 20 MHz channel's place that `phy_bb_bss_cbw40` writes in the MAC: 2 for the
    /// secondary above, 1 below, 0 at 20 MHz. No meaning of the field's codes is established beyond
    /// these images.
    ///
    /// SOURCE(esp32s31): ROM_REV0_PHY_FREQUENCY_CHANNEL (`phy_bb_bss_cbw40`: code 2 gives 2, code 3
    /// gives 1, any other 0).
    #[must_use]
    pub const fn bss_primary_offset(self) -> U32<4> {
        match self {
            Self::Mhz20 => U32::constant::<0>(),
            Self::Mhz40SecondaryAbove => U32::constant::<2>(),
            Self::Mhz40SecondaryBelow => U32::constant::<1>(),
        }
    }

    /// The primary 20 MHz channel's place that `phy_bb_cbw_chan_cfg` writes in the MAC, before its
    /// three fields here ([`Channel::configure_width`]): the code less two, saturating.
    ///
    /// SOURCE(esp32s31): ROM_REV0_PHY_FREQUENCY_CHANNEL.
    #[must_use]
    pub const fn primary_offset(self) -> U32<4> {
        match self {
            Self::Mhz20 | Self::Mhz40SecondaryAbove => U32::constant::<0>(),
            Self::Mhz40SecondaryBelow => U32::constant::<1>(),
        }
    }
}

/// The baseband's three fields of a width.
struct WidthFields {
    position: U32<2>,
    mode: U32<3>,
    width: U32<2>,
}

/// `phy_bb_cbw_chan_cfg`'s three images of `width` in the baseband, cited configuration: no meaning
/// of the fields' codes is established.
///
/// SOURCE(esp32s31): ROM_REV0_PHY_FREQUENCY_CHANNEL (`phy_bb_cbw_chan_cfg`, its path for codes below
/// 16: the first field is the code less two, saturating, control 1's high field is 1 for a nonzero
/// code and its low field 1 for a code of 2 or more). Its path for codes of 16 and above and code 1
/// (the FPGA's 20 MHz) have no width here.
const fn width_fields(width: PhyChannelWidth) -> WidthFields {
    match width {
        PhyChannelWidth::Mhz20 => WidthFields {
            position: U32::constant::<0>(),
            mode: U32::constant::<0>(),
            width: U32::constant::<0>(),
        },
        PhyChannelWidth::Mhz40SecondaryAbove => WidthFields {
            position: U32::constant::<0>(),
            mode: U32::constant::<1>(),
            width: U32::constant::<1>(),
        },
        PhyChannelWidth::Mhz40SecondaryBelow => WidthFields {
            position: U32::constant::<1>(),
            mode: U32::constant::<1>(),
            width: U32::constant::<1>(),
        },
    }
}

/// The frequency that the baseband's receiver is told, in whole MHz, as `phy_nrx_freq_set` takes it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReceiverMhz(u16);

impl ReceiverMhz {
    /// The frequency `mhz`.
    #[must_use]
    pub const fn new(mhz: u16) -> Self {
        Self(mhz)
    }
}

/// The quotient of an RV32 `div`, whose division by zero answers -1.
const fn rv32_signed_div(dividend: i32, divisor: i32) -> i32 {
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
/// SOURCE(esp32s31): ROM_REV0_PHY_FREQUENCY_CHANNEL.
fn nrx_frequency_quotient(shift: u32, frequency: u32) -> u32 {
    let numerator = 0x50_u32
        .wrapping_mul(2_u32.wrapping_pow(shift % 32))
        .cast_signed();
    rv32_signed_div(numerator, frequency.cast_signed()).cast_unsigned()
}

impl<P: Placement> Channel<P> {
    /// Apply complete rev0 ROM `phy_nrx_freq_set`.
    ///
    /// The ROM samples the word twice: the first sample supplies the eight-bit shift selector, the
    /// second the high fields that its single store keeps. The second is the field update's read.
    ///
    /// SOURCE(esp32s31): ROM_REV0_PHY_FREQUENCY_CHANNEL.
    pub fn configure_receiver_frequency(&mut self, frequency: ReceiverMhz) {
        let first = self.read_nrx_frequency_control();
        let shift =
            first.frequency_numerator_shift().get() | (first.bits_29_31_opaque().get() << 5);
        let quotient = nrx_frequency_quotient(shift, u32::from(frequency.0));
        self.modify_nrx_frequency_control(|w| {
            w.set_nrx_quotient_low_bits(quotient);
        });
    }

    /// Apply the two NRX writes inside complete rev0 ROM `phy_bb_reg_init`.
    pub fn initialize_receiver_frequency(&mut self) {
        // The complete ROM body replaces the twenty-four-bit multifunction field
        // with this bounded initialization image.
        // SOURCE(esp32s31): ROM_REV0_PHY_FREQUENCY_CHANNEL, S31_ESP_PACS_SVD.
        self.modify_nrx_frequency_control(|w| {
            w.set_frequency_reciprocal(U32::constant::<0x433af>());
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_FREQUENCY_CHANNEL, S31_ESP_PACS_SVD.
        self.modify_nrx_frequency_control(|w| {
            w.set_frequency_numerator_shift(U32::constant::<0x17>());
        });
    }

    /// The baseband's three fresh-read updates of complete `phy_bb_cbw_chan_cfg`, after the MAC's.
    ///
    /// SOURCE(esp32s31): ROM_REV0_PHY_FREQUENCY_CHANNEL.
    pub fn configure_width(&mut self, width: PhyChannelWidth) {
        let WidthFields {
            position,
            mode,
            width,
        } = width_fields(width);
        self.modify_channel_cbw_control_0(|w| {
            w.set_primary_position(position);
        });
        self.modify_channel_cbw_control_1(|w| {
            w.set_width_mode(mode);
        });
        self.modify_channel_cbw_control_1(|w| {
            w.set_channel_width(width);
        });
    }
}

#[cfg(test)]
mod tests;
