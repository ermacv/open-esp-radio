//! The complete cold COEX/PTI transaction.

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::bits::U32;

use super::Mac;
use crate::registers::default_control;

/// One four-bit priority of the Wi-Fi packet-traffic information (PTI). Which
/// work gets which is the coexistence's to say.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Pti(U32<{ default_control::WIFI_DEFAULT_PTI_WIDTH }>);

impl Pti {
    /// The priority `value`, if it is one.
    pub const fn new(value: u32) -> Option<Self> {
        match U32::new(value) {
            Ok(bits) => Some(Self(bits)),
            Err(_) => None,
        }
    }

    /// The priority of a field's bits.
    pub const fn from_bits(bits: U32<{ default_control::WIFI_DEFAULT_PTI_WIDTH }>) -> Self {
        Self(bits)
    }

    /// The priority's number.
    pub const fn get(self) -> u32 {
        self.0.get()
    }

    /// The priority as the PTI fields hold it.
    pub const fn field(self) -> U32<{ default_control::WIFI_DEFAULT_PTI_WIDTH }> {
        self.0
    }
}

/// The three priorities that arbitrate ordinary work and the immediate answer to
/// a frame, as they read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Priorities {
    /// Of a reception.
    pub receive: Pti,
    /// Of the acknowledgement that answers one.
    pub receive_ack: Pti,
    /// Of everything else.
    pub default: Pti,
}

/// The priorities a cold MAC is given.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ColdPriorities {
    /// Of the acknowledgement that answers a reception.
    pub receive_ack: Pti,
    /// Of what has none of its own.
    pub default: Pti,
    /// Of the trigger-based transmissions, by the field's number.
    pub trigger_based: [Pti; 7],
    /// Of the beamforming's exchanges, by the field's number.
    pub beamforming: [Pti; 3],
    /// Of the exchanges with several targets, by the field's number.
    pub multi_target: [Pti; 2],
}

impl<P: Placement> Mac<P> {
    /// The three priorities as they read, each word once.
    pub fn priorities(&self) -> Priorities {
        let receive = self.words.read_rx_pti();
        Priorities {
            receive: Pti(receive.rx_active()),
            receive_ack: Pti(receive.rx_ack()),
            default: Pti(self.words.read_default_control().wifi_default_pti()),
        }
    }

    /// Apply all seventeen fresh-read RMW edges at the COEX tail of `hal_init`.
    ///
    /// SOURCE(esp32s31): complete pinned `libpp.a[hal_mac.o]::hal_init`,
    /// offsets `0x12e..0x190`, and all complete `hal_coex.o`/`hal_mac_ctl.o`
    /// setter leaves reached by that tail.
    pub(crate) fn init_priorities(&mut self, priorities: ColdPriorities) {
        let ColdPriorities {
            receive_ack,
            default,
            trigger_based: [tb0, tb1, tb2, tb3, tb4, tb5, tb6],
            beamforming: [beamforming0, beamforming1, beamforming2],
            multi_target: [target0, target1],
        } = priorities;
        let words = &mut self.words;

        words.modify_default_control(|w| {
            w.set_bit_5_opaque();
        });
        words.modify_default_control(|w| {
            w.set_default_pti_enable();
        });

        // Preserve the separate setter RMWs from complete hal_init.
        words.modify_rx_pti(|w| {
            w.set_rx_active(U32::constant::<0>());
        });
        words.modify_rx_pti(|w| {
            w.set_rx_ack(receive_ack.field());
        });
        words.modify_default_control(|w| {
            w.set_wifi_default_pti(default.field());
        });

        // Complete hal_set_tb_pti uses argument order 0,1,2,3,5,6,4.
        words.modify_ofdma_tb_and_beamforming(|w| {
            w.set_tb_0(tb0.field());
        });
        words.modify_ofdma_tb_and_beamforming(|w| {
            w.set_tb_1(tb1.field());
        });
        words.modify_ofdma_tb_and_beamforming(|w| {
            w.set_tb_2(tb2.field());
        });
        words.modify_ofdma_tb_and_beamforming(|w| {
            w.set_tb_3(tb3.field());
        });
        words.modify_ofdma_tb_and_beamforming(|w| {
            w.set_tb_5(tb5.field());
        });
        words.modify_ofdma_tb_and_beamforming(|w| {
            w.set_tb_6(tb6.field());
        });
        words.modify_ofdma_tb_and_beamforming(|w| {
            w.set_tb_4(tb4.field());
        });

        // Complete hal_set_beamf_pti spans the high nibble of the preceding
        // word and the low two nibbles of the following word.
        words.modify_ofdma_tb_and_beamforming(|w| {
            w.set_beamforming_0(beamforming0.field());
        });
        words.modify_beamforming(|w| {
            w.set_beamforming_1(beamforming1.field());
        });
        words.modify_beamforming(|w| {
            w.set_beamforming_2(beamforming2.field());
        });

        // The complete multi-target setter writes argument one first, then
        // writes argument zero, an octet it does not cut, into a ten-bit field.
        words.modify_beamforming(|w| {
            w.set_multi_target_1(target1.field());
        });
        words.modify_beamforming(|w| {
            w.set_multi_target_0(target0.field().widen());
        });
    }
}

#[cfg(test)]
mod tests;
