//! The finite Wi-Fi CCMP key-table transactions.

use oer_ip_espressif_wifi_mac_block::MacKeyEntryIndex;
use oer_ip_espressif_wifi_mac_block::registers::{
    CryptoControl, KeyTable, context2_crypto_control, entry_key_word_0, entry_key_word_1,
    entry_key_word_2, entry_key_word_3, entry_key_word_4, entry_key_word_5, entry_key_word_6,
    entry_key_word_7, entry_peer_control, entry_peer_low, interface_control, policy_control,
    word_080c_opaque,
};
use oer_portable_machine_mmio::{Fence, Placement};
use oer_portable_values_bounded::Index;

use super::{MacInterface, MacPlacement, WifiRadioRegisters};
use oer_portable_values_bounded::bits::U32;

const KEY_ENTRY_COUNT: usize = entry_peer_control::COUNT;

/// Hardware authentication of the QoS A-MSDU-present bit for one interface:
/// the model's `SPP_AMSDU` dictionary.
pub use oer_ip_espressif_wifi_mac_block::registers::dictionaries::SppAmsdu as MacSppMode;

/// Semantic identity encoded into one CCMP hardware key-table entry.
///
/// The register image is deliberately not exposed. Peer/control word layout
/// and key-byte packing are private implementation details.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MacCcmpKeyIdentity {
    Pairwise {
        peer: [u8; 6],
    },
    Group {
        /// The address of the entry: a station's holds its BSSID, an access point's the
        /// broadcast address, as the vendor writes each.
        address: [u8; 6],
        key_id: U32<{ entry_peer_control::LOGICAL_KEY_INDEX_WIDTH }>,
    },
}

/// What an interface does with the frames that its keys are for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MacInterfaceCipher {
    /// Nothing: the state of the cold start.
    Bypass,
    /// CCMP, with this authentication of the A-MSDU-present bit.
    Ccmp(MacSppMode),
}

/// The key-table element of a bounded entry index.
fn key_entry(index: MacKeyEntryIndex) -> Index<KEY_ENTRY_COUNT> {
    const {
        if MacKeyEntryIndex::MAX as usize >= KEY_ENTRY_COUNT {
            panic!("the table has every entry");
        }
    }
    // Below the count as it is: the entry is at most the last.
    Index::residue(index.get() as usize)
}

/// The interfaces the crypto block holds a control word for: three, the
/// STA and AP words and context two's. Interface selector three has none.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum MacCryptoInterface {
    Station,
    AccessPoint,
    Context2,
}

impl MacCryptoInterface {
    /// The MAC interface selector this control word serves.
    pub const fn interface(self) -> MacInterface {
        match self {
            Self::Station => MacInterface::Station,
            Self::AccessPoint => MacInterface::AccessPoint,
            Self::Context2 => MacInterface::Context2,
        }
    }
}

/// The crypto interface-control element of an interface.
const fn control_of(interface: MacCryptoInterface) -> Index<3> {
    match interface {
        MacCryptoInterface::Station => Index::constant::<0>(),
        MacCryptoInterface::AccessPoint => Index::constant::<1>(),
        MacCryptoInterface::Context2 => Index::constant::<2>(),
    }
}

fn key_entry_validity<P: Placement>(control: &CryptoControl<P>) -> [bool; KEY_ENTRY_COUNT] {
    let validity = control.read_key_valid_bitmap();
    [
        validity.entry_0_valid(),
        validity.entry_1_valid(),
        validity.entry_2_valid(),
        validity.entry_3_valid(),
        validity.entry_4_valid(),
        validity.entry_5_valid(),
        validity.entry_6_valid(),
        validity.entry_7_valid(),
        validity.entry_8_valid(),
        validity.entry_9_valid(),
        validity.entry_10_valid(),
        validity.entry_11_valid(),
        validity.entry_12_valid(),
        validity.entry_13_valid(),
        validity.entry_14_valid(),
        validity.entry_15_valid(),
        validity.entry_16_valid(),
        validity.entry_17_valid(),
        validity.entry_18_valid(),
        validity.entry_19_valid(),
        validity.entry_20_valid(),
        validity.entry_21_valid(),
        validity.entry_22_valid(),
        validity.entry_23_valid(),
        validity.entry_24_valid(),
    ]
}

/// Make the entry `index` valid or not, in one read and one write; every other keeps what it is.
///
/// SOURCE: complete `libpp.a[hal_crypto.o]::hal_crypto_clr_key_entry`, whose first two accesses
/// these are, and the store of `hal_crypto_set_key_entry`.
fn publish_key_entry_validity<P: Placement>(
    control: &mut CryptoControl<P>,
    index: Index<KEY_ENTRY_COUNT>,
    valid: bool,
) {
    control.modify_key_valid_bitmap(|w| {
        let mut validity = [
            w.entry_0_valid(),
            w.entry_1_valid(),
            w.entry_2_valid(),
            w.entry_3_valid(),
            w.entry_4_valid(),
            w.entry_5_valid(),
            w.entry_6_valid(),
            w.entry_7_valid(),
            w.entry_8_valid(),
            w.entry_9_valid(),
            w.entry_10_valid(),
            w.entry_11_valid(),
            w.entry_12_valid(),
            w.entry_13_valid(),
            w.entry_14_valid(),
            w.entry_15_valid(),
            w.entry_16_valid(),
            w.entry_17_valid(),
            w.entry_18_valid(),
            w.entry_19_valid(),
            w.entry_20_valid(),
            w.entry_21_valid(),
            w.entry_22_valid(),
            w.entry_23_valid(),
            w.entry_24_valid(),
        ];
        *index.slot(&mut validity) = valid;
        let [
            v0,
            v1,
            v2,
            v3,
            v4,
            v5,
            v6,
            v7,
            v8,
            v9,
            v10,
            v11,
            v12,
            v13,
            v14,
            v15,
            v16,
            v17,
            v18,
            v19,
            v20,
            v21,
            v22,
            v23,
            v24,
        ] = validity;
        w.assign_entry_0_valid(v0)
            .assign_entry_1_valid(v1)
            .assign_entry_2_valid(v2)
            .assign_entry_3_valid(v3)
            .assign_entry_4_valid(v4)
            .assign_entry_5_valid(v5)
            .assign_entry_6_valid(v6)
            .assign_entry_7_valid(v7)
            .assign_entry_8_valid(v8)
            .assign_entry_9_valid(v9)
            .assign_entry_10_valid(v10)
            .assign_entry_11_valid(v11)
            .assign_entry_12_valid(v12)
            .assign_entry_13_valid(v13)
            .assign_entry_14_valid(v14)
            .assign_entry_15_valid(v15)
            .assign_entry_16_valid(v16)
            .assign_entry_17_valid(v17)
            .assign_entry_18_valid(v18)
            .assign_entry_19_valid(v19)
            .assign_entry_20_valid(v20)
            .assign_entry_21_valid(v21)
            .assign_entry_22_valid(v22)
            .assign_entry_23_valid(v23)
            .assign_entry_24_valid(v24);
    });
}

/// The fields of one interface-control store, the others zero.
#[derive(Clone, Copy)]
struct InterfaceControl {
    bits_0_1: U32<2>,
    bit_8: U32<1>,
    spp_amsdu: MacSppMode,
    /// The two are one value in every store of ours.
    bits_16_17: U32<1>,
}

/// The interface's word with no cipher.
const fn bypass(bits_16_17: U32<1>) -> InterfaceControl {
    InterfaceControl {
        bits_0_1: U32::ZERO,
        bit_8: U32::ZERO,
        spp_amsdu: MacSppMode::Unauthenticated,
        bits_16_17,
    }
}

/// Store one interface-control word whole, not read before.
///
/// SOURCE: `BLOB_COLD_START_WHOLE_STORES_20261224`; complete
/// `libpp[hal_crypto.o]::hal_crypto_enable`, whose first store (+0x34) is of
/// this word.
fn store_interface_control<P: Placement>(
    control: &mut CryptoControl<P>,
    index: Index<3>,
    value: InterfaceControl,
) {
    let InterfaceControl {
        bits_0_1,
        bit_8,
        spp_amsdu,
        bits_16_17,
    } = value;
    // The three-word selector is partitioned into STA/AP and context two.
    // Only STA/AP have a vendor getter identifying management-RX bit 17.
    match Index::new(index.get()) {
        Ok(sta_ap) => control.store_interface_control(
            sta_ap,
            interface_control::Whole {
                bits_0_1_opaque: bits_0_1,
                bits_2_7_opaque: U32::ZERO,
                bit_8_opaque: bit_8,
                spp_amsdu,
                bits_10_15_opaque: U32::ZERO,
                bit_16_opaque: bits_16_17,
                mgmt_rx_crypto_enabled: bits_16_17,
                bits_18_27_opaque: U32::ZERO,
                wep_mode: U32::ZERO,
                bit_29_opaque: U32::ZERO,
                bit_30_opaque: U32::ZERO,
                sms4_mode: U32::ZERO,
            },
        ),
        Err(_) => control.store_context2_crypto_control(context2_crypto_control::Whole {
            bits_0_1_opaque: bits_0_1,
            bits_2_7_opaque: U32::ZERO,
            bit_8_opaque: bit_8,
            spp_amsdu,
            bits_10_15_opaque: U32::ZERO,
            bit_16_opaque: bits_16_17,
            bit_17_opaque: bits_16_17,
            bits_18_27_opaque: U32::ZERO,
            wep_mode: U32::ZERO,
            bit_29_opaque: U32::ZERO,
            bit_30_opaque: U32::ZERO,
            sms4_mode: U32::ZERO,
        }),
    }
}

/// The fields of one key entry's peer-control store, the others zero.
#[derive(Clone, Copy)]
struct PeerControl {
    peer_high: u16,
    algorithm: U32<{ entry_peer_control::ALGORITHM_WIDTH }>,
    direction: U32<{ entry_peer_control::DIRECTION_WIDTH }>,
    interface: MacInterface,
    logical_index_not_three: bool,
    logical_key_index: U32<{ entry_peer_control::LOGICAL_KEY_INDEX_WIDTH }>,
}

/// Store one key entry's peer-control word whole, its other bits zero.
///
/// SOURCE: `BLOB_KEY_ENTRY_WHOLE_STORES_20261224`.
fn store_peer_control<P: Placement>(
    table: &mut KeyTable<P>,
    index: Index<KEY_ENTRY_COUNT>,
    value: PeerControl,
) {
    let PeerControl {
        peer_high,
        algorithm,
        direction,
        interface,
        logical_index_not_three,
        logical_key_index,
    } = value;
    table.store_entry_peer_control(
        index,
        entry_peer_control::Whole {
            peer_high,
            wep104: U32::ZERO,
            bit_17_opaque: U32::ZERO,
            algorithm,
            direction,
            interface,
            gcmp_256_bit_key: U32::ZERO,
            logical_index_not_three: U32::field::<0>(u32::from(logical_index_not_three)),
            bits_28_29_opaque: U32::ZERO,
            logical_key_index,
        },
    );
}

/// Store the four key words of one entry, each whole.
fn store_key_words<P: Placement>(
    table: &mut KeyTable<P>,
    index: Index<KEY_ENTRY_COUNT>,
    words: [u32; 4],
) {
    let [k0, k1, k2, k3] = words;
    table.store_entry_key_word_0(index, entry_key_word_0::Whole { value: k0 });
    table.store_entry_key_word_1(index, entry_key_word_1::Whole { value: k1 });
    table.store_entry_key_word_2(index, entry_key_word_2::Whole { value: k2 });
    table.store_entry_key_word_3(index, entry_key_word_3::Whole { value: k3 });
}

/// Zero all ten words of one key entry, in the vendor's order, none of them read.
///
/// SOURCE: `BLOB_KEY_ENTRY_WHOLE_STORES_20261224`.
fn clear_key_entry_words<P: Placement>(table: &mut KeyTable<P>, index: Index<KEY_ENTRY_COUNT>) {
    table.store_entry_peer_low(index, entry_peer_low::Whole { peer_low: 0 });
    store_peer_control(
        table,
        index,
        PeerControl {
            peer_high: 0,
            algorithm: U32::constant::<0>(),
            direction: U32::constant::<0>(),
            interface: MacInterface::Station,
            logical_index_not_three: false,
            logical_key_index: U32::constant::<0>(),
        },
    );
    store_key_words(table, index, [0; 4]);
    table.store_entry_key_word_4(index, entry_key_word_4::Whole { value: 0 });
    table.store_entry_key_word_5(index, entry_key_word_5::Whole { value: 0 });
    table.store_entry_key_word_6(index, entry_key_word_6::Whole { value: 0 });
    table.store_entry_key_word_7(index, entry_key_word_7::Whole { value: 0 });
}

// Complete ordinary CCMP enable leaf. Each key installation passes the
// association's SPP decision, as wDev_Insert_KeyEntry passes it to
// hal_crypto_enable.
fn enable_ccmp<P: Placement>(control: &mut CryptoControl<P>, index: Index<3>, spp: MacSppMode) {
    store_interface_control(
        control,
        index,
        InterfaceControl {
            bits_0_1: U32::constant::<3>(),
            bit_8: U32::constant::<1>(),
            spp_amsdu: spp,
            bits_16_17: U32::constant::<1>(),
        },
    );
    control.modify_policy_control(|w| {
        w.set_bits_6_21_opaque(0);
    });
    match Index::new(index.get()) {
        Ok(sta_ap) => control.modify_interface_control(sta_ap, |w| {
            w.clear_bit_30_opaque().clear_sms4_mode();
        }),
        Err(_) => control.modify_context2_crypto_control(|w| {
            w.clear_bit_30_opaque().clear_sms4_mode();
        }),
    }
}

impl<M: MacPlacement> WifiRadioRegisters<M> {
    /// Report whether one bounded hardware key-table entry is currently valid.
    pub fn mac_key_entry_is_valid(&self, index: MacKeyEntryIndex) -> bool {
        let validity = key_entry_validity(&self.mac.crypto_control);
        validity.get(index.get() as usize).copied().unwrap_or(false)
    }

    /// Establish the common cold hardware-crypto bypass state.
    ///
    /// SOURCE: complete pinned
    /// `libpp.a[hal_crypto.o]::hal_crypto_init`: five stores of whole words.
    pub fn initialize_mac_crypto_bypass(&mut self) {
        let control = &mut self.mac.crypto_control;
        for (interface, bits_16_17) in [
            (MacCryptoInterface::Station, U32::constant::<1>()),
            (MacCryptoInterface::AccessPoint, U32::constant::<1>()),
            (MacCryptoInterface::Context2, U32::ZERO),
        ] {
            store_interface_control(control, control_of(interface), bypass(bits_16_17));
        }
        control.store_word_080c_opaque(word_080c_opaque::Whole {
            bits_0_31_opaque: 0,
        });
        control.store_policy_control(policy_control::Whole {
            bits_0_5_opaque: U32::ZERO,
            bits_6_21_opaque: 0,
            bits_22_31_opaque: U32::ZERO,
        });
    }

    /// Apply an association's SPP mode before installing any of its keys.
    /// The driver establishes removal of every previous key before changing
    /// this per-interface field; each installation passes the same decision.
    ///
    /// Context2 uses the bit-17-set profile. The vendor NAN key profile clears
    /// that bit independently of bit 16; this method does not implement that
    /// separate policy. SOURCE: `BLOB_MAC_CRYPTO_INTERFACE_PROFILES_20261104`.
    ///
    /// SOURCE: complete `libpp[hal_crypto.o]::hal_crypto_enable` consumes
    /// SPP from `libpp[wdev.o]::wDev_Insert_KeyEntry` at +0x2e..+0x34.
    pub fn configure_mac_ccmp_association(
        &mut self,
        interface: MacCryptoInterface,
        mode: MacSppMode,
    ) {
        enable_ccmp(&mut self.mac.crypto_control, control_of(interface), mode);
        self.mac.crypto_control.order(Fence::All);
    }

    /// End the interface's cipher: its word is the cold start's again, whose value of bits 16 and
    /// 17 the station's and the access point's share. The interface has no key left.
    /// No frame that was sealed goes open for it, and open ones go on
    /// (`HW_WIFIMAC_CIPHER_ENDS_WITH_THE_INTERFACE_20261225`).
    ///
    /// SOURCE: the value of complete `libpp.a[hal_crypto.o]::hal_crypto_init`.
    pub fn bypass_mac_crypto(&mut self, interface: MacCryptoInterface) {
        let bits_16_17 = match interface {
            MacCryptoInterface::Station | MacCryptoInterface::AccessPoint => U32::constant::<1>(),
            MacCryptoInterface::Context2 => U32::ZERO,
        };
        let control = &mut self.mac.crypto_control;
        store_interface_control(control, control_of(interface), bypass(bits_16_17));
        control.order(Fence::All);
    }

    /// Write one CCMP key into its entry, which holds none: its caller owns the entry's place.
    ///
    /// The interface's word is written again with every key, as the vendor writes it; a bypassed
    /// interface keeps its word and opens no frame with the key.
    ///
    /// SOURCE: complete `libpp.a::hal_crypto_clr_key_entry`,
    /// `hal_crypto_set_key_entry`, and the reachable
    /// `hal_crypto_enable` CCMP branch, with the association's SPP decision;
    /// complete `wDev_Insert_KeyEntry` passes interface zero or one to it.
    pub fn install_ccmp_key_entry(
        &mut self,
        interface: MacCryptoInterface,
        index: MacKeyEntryIndex,
        identity: MacCcmpKeyIdentity,
        temporal_key: &[u8; 16],
        cipher: MacInterfaceCipher,
    ) {
        let (peer, direction, logical_key_index) = match identity {
            MacCcmpKeyIdentity::Pairwise { peer } => (
                peer,
                U32::from(entry_peer_control::Direction::Pairwise),
                U32::from(entry_peer_control::LogicalKeyIndex::Pairwise),
            ),
            MacCcmpKeyIdentity::Group { address, key_id } => (
                address,
                U32::from(entry_peer_control::Direction::Group),
                key_id,
            ),
        };
        let entry = key_entry(index);

        let table = &mut self.mac.key_table;
        clear_key_entry_words(table, entry);
        let [a, b, c, d, e, f] = peer;
        table.store_entry_peer_low(
            entry,
            entry_peer_low::Whole {
                peer_low: u32::from_le_bytes([a, b, c, d]),
            },
        );
        store_peer_control(
            table,
            entry,
            PeerControl {
                peer_high: u16::from_le_bytes([e, f]),
                algorithm: entry_peer_control::Algorithm::Ccmp.into(),
                direction,
                interface: interface.interface(),
                logical_index_not_three: logical_key_index
                    != U32::from(entry_peer_control::LogicalKeyIndex::WithoutFlag),
                logical_key_index,
            },
        );
        let [
            a0,
            a1,
            a2,
            a3,
            b0,
            b1,
            b2,
            b3,
            c0,
            c1,
            c2,
            c3,
            d0,
            d1,
            d2,
            d3,
        ] = *temporal_key;
        store_key_words(
            table,
            entry,
            [
                u32::from_le_bytes([a0, a1, a2, a3]),
                u32::from_le_bytes([b0, b1, b2, b3]),
                u32::from_le_bytes([c0, c1, c2, c3]),
                u32::from_le_bytes([d0, d1, d2, d3]),
            ],
        );

        let control = &mut self.mac.crypto_control;
        publish_key_entry_validity(control, entry, true);
        if let MacInterfaceCipher::Ccmp(spp) = cipher {
            enable_ccmp(control, control_of(interface), spp);
        }
        control.order(Fence::All);
    }

    /// Invalidate and zero all ten words of one hardware key entry.
    /// The MAC takes a key as a frame begins: a frame that runs at the clear
    /// still lands after it as plain text, and one that begins later does not
    /// land (HW_RX_KEY_TAKEN_AS_THE_FRAME_BEGINS_20261223).
    pub fn clear_mac_key_entry(&mut self, index: MacKeyEntryIndex) {
        publish_key_entry_validity(&mut self.mac.crypto_control, key_entry(index), false);
        clear_key_entry_words(&mut self.mac.key_table, key_entry(index));
        self.mac.key_table.order(Fence::All);
    }

    /// Zero the ten words of every key entry, the MAC at its reset: no entry is
    /// valid, and the validity bitmap is not touched.
    pub(crate) fn erase_mac_key_table(&mut self) {
        for index in Index::every() {
            clear_key_entry_words(&mut self.mac.key_table, index);
        }
        self.mac.key_table.order(Fence::All);
    }
}

#[cfg(test)]
mod tests;
