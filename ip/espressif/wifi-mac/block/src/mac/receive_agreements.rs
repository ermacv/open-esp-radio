//! The receive Block Ack agreements: the ordinary bank's entries and those of the access point's
//! second bank, which one window of words stages; and what the MAC says of an entry and of its
//! own Block Ack.

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::{Index, bits::U32};

use super::{Mac, MacAddress};
use crate::registers::{
    MacWords, control_sequence, dictionaries::Interface, extra_softap_rx_block_ack_control,
    rx_block_ack_agreement_update::ExtraSoftapReadbackLatch, rx_block_ack_entry_control,
    rx_block_ack_entry_current_sequence, rx_block_ack_entry_peer_tail_and_policy,
};

/// The entries of one bank.
const ENTRIES: usize = rx_block_ack_entry_control::COUNT;

/// An entry of either receive agreements' bank, in the vendor's order.
pub type MacRxAgreementIndex = Index<ENTRIES>;

/// The window that an agreement is given: never zero.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacRxAgreementWindow(U32<{ rx_block_ack_entry_peer_tail_and_policy::WINDOW_WIDTH }>);

impl MacRxAgreementWindow {
    /// The window `window`, of one and more.
    pub const fn new(
        window: U32<{ rx_block_ack_entry_peer_tail_and_policy::WINDOW_WIDTH }>,
    ) -> Option<Self> {
        if window.get() == 0 {
            None
        } else {
            Some(Self(window))
        }
    }
}

/// The last Block Ack that the MAC sent by itself.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacInternalTxBlockAck {
    pub bitmap: u64,
    pub fragment_number: U32<{ control_sequence::FRAGMENT_NUMBER_WIDTH }>,
    pub starting_sequence: U32<{ control_sequence::STARTING_SEQUENCE_WIDTH }>,
    pub tid: U32<{ control_sequence::TID_WIDTH }>,
}

/// An entry of the ordinary bank as its words say it. What the MAC keeps up and what software
/// loads stand apart, as the MAC has them.
///
/// SOURCE(esp32s31): complete `libpp[hal_ampdu.o]::hal_ba_session_store` takes the words that the
/// MAC keeps up, and `hal_ba_session_restore` gives them back through the words of the load beside
/// them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacRxAgreement {
    pub enabled: bool,
    pub tid: U32<{ rx_block_ack_entry_control::TID_WIDTH }>,
    pub peer: MacAddress,
    pub interface: Interface,
    /// Zero in an entry that nobody wrote.
    pub window: U32<{ rx_block_ack_entry_peer_tail_and_policy::WINDOW_WIDTH }>,
    pub current_sequence: U32<{ rx_block_ack_entry_current_sequence::SEQUENCE_WIDTH }>,
    pub loaded_start_sequence: U32<{ rx_block_ack_entry_current_sequence::SEQUENCE_WIDTH }>,
    pub bitmap_status: u64,
    pub bitmap_load: u64,
}

const fn block_ack_bitmap(bitmap_low: u32, bitmap_high: u32) -> u64 {
    let low = bitmap_low.to_le_bytes();
    let high = bitmap_high.to_le_bytes();
    u64::from_le_bytes([
        low[0], low[1], low[2], low[3], high[0], high[1], high[2], high[3],
    ])
}

/// The element of the ordinary receive BlockAck arrays that holds the
/// vendor's entry `hardware_index`: the banks are reverse-addressed, so
/// element `i` is the vendor's entry `7 − i`. This is the one place the
/// index is translated.
fn rx_block_ack_element(entry: MacRxAgreementIndex) -> Index<ENTRIES> {
    // Below the count as it is: the entry is at most the last.
    Index::residue(const { ENTRIES - 1 }.saturating_sub(entry.get()))
}

/// The bit of `ORDINARY_ENTRY_UPDATE` that publishes the vendor's entry
/// `hardware_index`: the update field counts entries in vendor order.
const fn rx_block_ack_update_bit(hardware_index: MacRxAgreementIndex) -> u8 {
    const {
        if ENTRIES > 8 {
            panic!("an entry's bit lies in the field");
        }
    }
    1_u8.wrapping_shl(hardware_index.to_u32())
}

/// The extra-SoftAP staging index field of a bounded entry index.
const fn extra_softap_index(
    hardware_index: MacRxAgreementIndex,
) -> U32<{ extra_softap_rx_block_ack_control::INDEX_WIDTH }> {
    const {
        if ENTRIES > 1 << extra_softap_rx_block_ack_control::INDEX_WIDTH {
            panic!("the field names every entry");
        }
    }
    U32::field::<0>(hardware_index.to_u32())
}

/// The zero-based `rx_block_ack_peer_head`, `rx_block_ack_peer_tail_and_policy`
/// stores of one ordinary entry: peer head, then peer tail with interface
/// and window, bits 31:25 zero.
fn store_rx_block_ack_peer<P: Placement>(
    block: &mut MacWords<P>,
    entry: Index<ENTRIES>,
    interface: Interface,
    peer: MacAddress,
    window: MacRxAgreementWindow,
) {
    let (head, tail) = peer.words();
    block.modify_rx_block_ack_entry_peer_head(entry, |w| {
        w.set_peer_address_head(head);
    });
    block.modify_rx_block_ack_entry_peer_tail_and_policy(entry, |w| {
        w.set_peer_address_tail(tail)
            .set_interface(interface)
            .set_window(window.0)
            .set_bits_25_31_opaque(U32::constant::<0>());
    });
}

/// Zero both bitmap load words of one ordinary entry: the
/// `clear_rx_block_ack_bitmap_low_load` and `..._high_load` zero writes.
fn clear_rx_block_ack_bitmap_load<P: Placement>(block: &mut MacWords<P>, entry: Index<ENTRIES>) {
    block.modify_rx_block_ack_entry_bitmap_low_load(entry, |w| {
        w.set_bitmap(0);
    });
    block.modify_rx_block_ack_entry_bitmap_high_load(entry, |w| {
        w.set_bitmap(0);
    });
}

/// The `clear_rx_block_ack_entry_control` zero write of one ordinary entry.
fn clear_rx_block_ack_entry_control<P: Placement>(block: &mut MacWords<P>, entry: Index<ENTRIES>) {
    block.modify_rx_block_ack_entry_control(entry, |w| {
        w.clear_enable()
            .set_bits_1_11_opaque(U32::constant::<0>())
            .set_tid(U32::constant::<0>())
            .set_bits_16_29_opaque(U32::constant::<0>())
            .clear_write()
            .clear_valid();
    });
}

/// The `request_rx_block_ack_entry_update` indexed bit set.
fn request_rx_block_ack_entry_update<P: Placement>(
    block: &mut MacWords<P>,
    hardware_index: MacRxAgreementIndex,
) {
    let bit = rx_block_ack_update_bit(hardware_index);
    // REDUNDANT: the update of the other entries, read and stored again. The field read 0 behind
    // each agreement begun and ended (HW_WIFIMAC_WORDS_OF_THREE_RUNS_20261227). How soon it falls
    // is not known, and so the vendor's `or` stays.
    block.modify_rx_block_ack_agreement_update(|w| {
        let update = w.ordinary_entry_update();
        w.set_ordinary_entry_update(update | bit);
    });
}

/// The zero-based `rx_block_ack_active_control` store: enable, TID, write
/// and valid set, every opaque field zero.
fn publish_rx_block_ack_active_control<P: Placement>(
    block: &mut MacWords<P>,
    entry: Index<ENTRIES>,
    tid: U32<{ rx_block_ack_entry_control::TID_WIDTH }>,
) {
    block.modify_rx_block_ack_entry_control(entry, |w| {
        w.set_enable()
            .set_bits_1_11_opaque(U32::constant::<0>())
            .set_tid(tid)
            .set_bits_16_29_opaque(U32::constant::<0>())
            .set_write()
            .set_valid();
    });
}

/// Zero both extra-SoftAP staging bitmap words: the
/// `clear_extra_softap_rx_block_ack_bitmap_low` and `..._high` zero writes.
fn clear_extra_softap_bitmap<P: Placement>(block: &mut MacWords<P>) {
    block.modify_extra_softap_rx_block_ack_bitmap_low(|w| {
        w.set_bitmap(0);
    });
    block.modify_extra_softap_rx_block_ack_bitmap_high(|w| {
        w.set_bitmap(0);
    });
}

/// Select one extra-SoftAP entry in the staging window.
fn select_extra_softap_entry<P: Placement>(
    block: &mut MacWords<P>,
    index: U32<{ extra_softap_rx_block_ack_control::INDEX_WIDTH }>,
) {
    block.modify_extra_softap_rx_block_ack_control(|w| {
        w.set_index(index);
    });
}

/// Set or release the extra-SoftAP readback latch.
fn set_extra_softap_latch<P: Placement>(block: &mut MacWords<P>, latch: ExtraSoftapReadbackLatch) {
    block.modify_rx_block_ack_agreement_update(|w| {
        w.set_extra_softap_readback_latch(latch);
    });
}

/// Pulse the extra-SoftAP commit bit: set, then clear.
fn commit_extra_softap_entry<P: Placement>(block: &mut MacWords<P>) {
    block.modify_rx_block_ack_agreement_update(|w| {
        w.set_extra_softap_commit();
    });
    block.modify_rx_block_ack_agreement_update(|w| {
        w.clear_extra_softap_commit();
    });
}

impl<P: Placement> Mac<P> {
    /// Program one ordinary receive BlockAck entry.
    ///
    /// SOURCE(esp32s31): complete `libpp[hal_ampdu.o]::hal_agreement_add_rx_ba`, size `0x12e`.
    ///
    /// The eight entries are direct reverse-addressed banks, not the shared
    /// extra-SoftAP staging window at `0x2010_4ea4`. Logical index zero lives
    /// at `0x2010_4274`; each successive index subtracts `0x24`.
    pub fn program_rx_block_ack_entry(
        &mut self,
        hardware_index: MacRxAgreementIndex,
        interface: Interface,
        peer: MacAddress,
        tid: U32<{ rx_block_ack_entry_control::TID_WIDTH }>,
        starting_sequence: U32<{ rx_block_ack_entry_current_sequence::SEQUENCE_WIDTH }>,
        window: MacRxAgreementWindow,
    ) {
        let words = &mut self.words;
        let entry = rx_block_ack_element(hardware_index);
        store_rx_block_ack_peer(words, entry, interface, peer, window);
        words.modify_rx_block_ack_entry_start_sequence_load(entry, |w| {
            w.set_sequence(starting_sequence);
        });
        words.modify_rx_block_ack_entry_control(entry, |w| {
            w.clear_valid();
        });
        clear_rx_block_ack_bitmap_load(words, entry);
        request_rx_block_ack_entry_update(words, hardware_index);
        publish_rx_block_ack_active_control(words, entry, tid);
    }

    /// Delete one ordinary receive BlockAck entry.
    ///
    /// SOURCE(esp32s31): complete `libpp[hal_ampdu.o]::hal_agreement_del_rx_ba`, size `0x72`.
    pub fn delete_rx_block_ack_entry(&mut self, hardware_index: MacRxAgreementIndex) {
        let words = &mut self.words;
        let entry = rx_block_ack_element(hardware_index);
        words.modify_rx_block_ack_entry_control(entry, |w| {
            w.clear_valid();
        });
        clear_rx_block_ack_bitmap_load(words, entry);
        words.modify_rx_block_ack_entry_control(entry, |w| {
            w.set_valid();
        });
        // The final full-word zero is a distinct observable edge in the blob.
        clear_rx_block_ack_entry_control(words, entry);
    }

    /// Program one extra-SoftAP receive BlockAck entry through the shared
    /// staging window.
    ///
    /// SOURCE(esp32s31): complete `libpp[hal_ampdu.o]::hal_agreement_add_extra_softap_rx_ba`, size `0x130`.
    ///
    /// This transaction is distinct from the eight direct ordinary banks.
    /// The selected entry is staged, committed through update bit eight,
    /// latched for the vendor's readback sequence through bit nine, and then
    /// released. The diagnostic log call is intentionally outside the HAL;
    /// its ordered volatile readback is retained here.
    pub fn program_extra_softap_rx_block_ack_entry(
        &mut self,
        hardware_index: MacRxAgreementIndex,
        interface: Interface,
        peer: MacAddress,
        tid: U32<{ rx_block_ack_entry_control::TID_WIDTH }>,
        starting_sequence: U32<{ rx_block_ack_entry_current_sequence::SEQUENCE_WIDTH }>,
        window: MacRxAgreementWindow,
    ) {
        let words = &mut self.words;
        let index = extra_softap_index(hardware_index);
        let (peer_head, peer_tail) = peer.words();

        select_extra_softap_entry(words, index);
        words.modify_extra_softap_rx_block_ack_peer_head(|w| {
            w.set_peer_address_head(peer_head);
        });
        words.modify_extra_softap_rx_block_ack_peer_tail_and_policy(|w| {
            w.set_peer_address_tail(peer_tail)
                .set_interface(interface)
                .set_window(window.0)
                .set_bits_25_31_opaque(U32::constant::<0>());
        });
        words.modify_extra_softap_rx_block_ack_start_sequence(|w| {
            w.set_sequence(starting_sequence);
        });
        clear_extra_softap_bitmap(words);
        // The zero-based `extra_softap_rx_block_ack_active_control` store.
        words.modify_extra_softap_rx_block_ack_control(|w| {
            w.set_enable()
                .set_bits_1_4_opaque(U32::constant::<0>())
                .set_index(index)
                .set_bits_10_11_opaque(U32::constant::<0>())
                .set_tid(tid)
                .set_bits_16_29_opaque(U32::constant::<0>())
                .set_write()
                .set_valid();
        });

        commit_extra_softap_entry(words);
        set_extra_softap_latch(words, ExtraSoftapReadbackLatch::Latched);

        // REDUNDANT: five reads of the entry just committed, in the vendor's order. Their values
        // feed his wifi_log alone (complete `hal_agreement_add_extra_softap_rx_ba`, the source
        // above). Whether the entry is whole without the reads under the latch no run has shown,
        // so they stay.
        let _ = words.read_extra_softap_rx_block_ack_peer_tail_and_policy();
        let _ = words.read_extra_softap_rx_block_ack_peer_head();
        let _ = words.read_extra_softap_rx_block_ack_start_sequence();
        let _ = words.read_extra_softap_rx_block_ack_peer_tail_and_policy();
        let _ = words.read_extra_softap_rx_block_ack_control();

        set_extra_softap_latch(words, ExtraSoftapReadbackLatch::Released);
    }

    /// Delete one extra-SoftAP receive BlockAck entry.
    ///
    /// SOURCE(esp32s31): complete `libpp[hal_ampdu.o]::hal_agreement_del_extra_softap_rx_ba`, size `0x94`.
    pub fn delete_extra_softap_rx_block_ack_entry(&mut self, hardware_index: MacRxAgreementIndex) {
        let words = &mut self.words;
        select_extra_softap_entry(words, extra_softap_index(hardware_index));
        // REDUNDANT: the latch, a read of the selected entry's control word under it and the
        // latch's release. The value's bits 15:12 feed the vendor's wifi_log alone (complete
        // `hal_agreement_del_extra_softap_rx_ba`, the source above, 0x2c to 0x5e). Whether the entry
        // goes as well without them no run has shown, so they stay.
        set_extra_softap_latch(words, ExtraSoftapReadbackLatch::Latched);
        let _ = words.read_extra_softap_rx_block_ack_control();
        set_extra_softap_latch(words, ExtraSoftapReadbackLatch::Released);
        words.modify_extra_softap_rx_block_ack_control(|w| {
            w.clear_valid();
        });
        clear_extra_softap_bitmap(words);
        commit_extra_softap_entry(words);
    }

    /// Sample both hardware-maintained and software-load words of one entry.
    pub fn rx_block_ack_entry_snapshot(
        &self,
        hardware_index: MacRxAgreementIndex,
    ) -> MacRxAgreement {
        let words = &self.words;
        let entry = rx_block_ack_element(hardware_index);
        let control = words.read_rx_block_ack_entry_control(entry);
        let [h0, h1, h2, h3] = words
            .read_rx_block_ack_entry_peer_head(entry)
            .peer_address_head()
            .to_le_bytes();
        let peer_tail_and_policy = words.read_rx_block_ack_entry_peer_tail_and_policy(entry);
        let [t0, t1] = peer_tail_and_policy.peer_address_tail().to_le_bytes();
        let bitmap_status = block_ack_bitmap(
            words
                .read_rx_block_ack_entry_bitmap_low_status(entry)
                .bitmap(),
            words
                .read_rx_block_ack_entry_bitmap_high_status(entry)
                .bitmap(),
        );
        let bitmap_load = block_ack_bitmap(
            words
                .read_rx_block_ack_entry_bitmap_low_load(entry)
                .bitmap(),
            words
                .read_rx_block_ack_entry_bitmap_high_load(entry)
                .bitmap(),
        );
        MacRxAgreement {
            enabled: control.enable(),
            tid: control.tid(),
            peer: MacAddress::new([h0, h1, h2, h3, t0, t1]),
            interface: peer_tail_and_policy.interface(),
            window: peer_tail_and_policy.window(),
            current_sequence: words
                .read_rx_block_ack_entry_current_sequence(entry)
                .sequence(),
            loaded_start_sequence: words
                .read_rx_block_ack_entry_start_sequence_load(entry)
                .sequence(),
            bitmap_status,
            bitmap_load,
        }
    }

    /// Sample the standalone internal WDEVTXBA result.
    ///
    /// SOURCE(esp32s31): complete `libpp[hal_debug.o]::dbg_read_internal_txba`; the bitmap and control fields are exact. The
    /// two unqualified transmitter-address words remain evidence-only until
    /// their byte ordering is established and are not exposed by production.
    pub fn internal_tx_block_ack_snapshot(&self) -> MacInternalTxBlockAck {
        let words = &self.words;
        let control = words.read_control_sequence();
        MacInternalTxBlockAck {
            bitmap: block_ack_bitmap(
                words.read_bitmap_low().bitmap(),
                words.read_bitmap_high().bitmap(),
            ),
            fragment_number: control.fragment_number(),
            starting_sequence: control.starting_sequence(),
            tid: control.tid(),
        }
    }
}

#[cfg(test)]
mod tests;
