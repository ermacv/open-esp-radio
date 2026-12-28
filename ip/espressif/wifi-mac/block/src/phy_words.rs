//! The two words of this block's aperture that belong to the PHY: the channel's place in them, and the
//! transmit rate's word of the analog bus. They are written while no MAC is up.

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::bits::U32;

use crate::registers::{ChannelOffset, I2cTxRate};

impl<P: Placement> ChannelOffset<P> {
    /// Where the primary 20 MHz channel lies in the tuned one: a code that the baseband's width names.
    /// The field owns the low nibble alone, and the least power beside it is kept, as both ROM channel
    /// setters do (`phy_bb_bss_cbw40`, `phy_bb_cbw_chan_cfg`).
    ///
    /// SOURCE(esp32s31): ROM_REV0_PHY_FREQUENCY_CHANNEL.
    pub fn set_primary(&mut self, offset: U32<4>) {
        self.modify_channel_tx_offset_control(|w| {
            w.set_primary_20_channel_offset(offset);
        });
    }
}

impl<P: Placement> I2cTxRate<P> {
    /// Both fields of the rate, a fresh read each: complete rev0 ROM `phy_i2c_txrate_init` up to its
    /// call of the front end's gain compensation.
    ///
    /// SOURCE(esp32s31): ROM_REV0_PHY_REGISTER_INITIALIZATION.
    pub fn configure(&mut self) {
        self.modify_i2c_tx_rate_control(|w| {
            w.set_bits_18_25_opaque(0x55);
        });
        self.modify_i2c_tx_rate_control(|w| {
            w.set_bits_0_1_opaque(U32::constant::<0x2>());
        });
    }
}

#[cfg(test)]
mod tests {
    use std::vec;

    use oer_portable_values_bounded::bits::U32;

    use crate::registers::{ChannelOffset, I2cTxRate, SIZE};

    /// Each operation changes its fields alone, over a word of no bits and of every bit set.
    #[test]
    fn the_two_words_change_in_their_fields_alone() {
        for fill in [0, u32::MAX] {
            let mut memory = vec![fill; SIZE.div_ceil(4)];
            let mut offset = ChannelOffset::host(&mut memory).expect("the block's words");
            offset.set_primary(U32::constant::<2>());
            drop(offset);
            assert_eq!(changed(&memory, fill), [(0x400, fill & !0xf | 2)]);

            let mut memory = vec![fill; SIZE.div_ceil(4)];
            let mut rate = I2cTxRate::host(&mut memory).expect("the block's words");
            rate.configure();
            drop(rate);
            let word = fill & !(0xff << 18 | 0b11) | 0x55 << 18 | 0b10;
            let [(_, left)] = changed(&memory, fill)[..] else {
                panic!("one word");
            };
            assert_eq!(left, word);
        }
    }

    /// The words that no longer hold `fill`, each with its octet offset.
    fn changed(memory: &[u32], fill: u32) -> vec::Vec<(usize, u32)> {
        memory
            .iter()
            .enumerate()
            .filter(|(_, word)| **word != fill)
            .map(|(index, word)| (index * 4, *word))
            .collect()
    }
}
