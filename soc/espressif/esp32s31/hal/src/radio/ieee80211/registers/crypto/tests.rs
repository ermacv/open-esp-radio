//! The CCMP key-table transactions over host memory.

use oer_ip_espressif_wifi_mac_block::MacKeyEntryIndex;
use oer_ip_espressif_wifi_mac_block::registers::{
    context2_crypto_control, entry_key_word_0, entry_key_word_1, entry_key_word_2,
    entry_key_word_3, entry_key_word_4, entry_key_word_5, entry_key_word_6, entry_key_word_7,
    entry_peer_control, entry_peer_low, interface_control, key_valid_bitmap, policy_control,
    word_080c_opaque,
};
use oer_portable_machine_model::{AsWritten, Direction, JournalLog, Unmarked};
use oer_portable_values_bounded::{Index, bits::U32};

use super::{MacCcmpKeyIdentity, MacCryptoInterface, MacInterfaceCipher, MacSppMode};
use crate::radio::ieee80211::registers::journal::with_mac;
use crate::radio::ieee80211::registers::{HostWords, MacInterface, WifiRadioRegisters};
use crate::radio::phy::registers::journal::{JournalPlacement, RadioMemories};
use oer_soc_espressif_esp32s31_testing_models::regions;

const PEER: [u8; 6] = [0x02, 0x11, 0x22, 0x33, 0x44, 0x55];
const KEY: [u8; 16] = [
    0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e, 0x0f,
];

fn entry(index: u32) -> MacKeyEntryIndex {
    MacKeyEntryIndex::new(index).expect("a key-table entry")
}

/// The (part, offset) of each changed word.
fn changed(before: &HostWords, after: &HostWords) -> std::vec::Vec<(&'static str, usize)> {
    before
        .changes(after)
        .into_iter()
        .map(|(part, offset, _)| (part, offset))
        .collect()
}

/// The ten word offsets of key entry `index`, in table order.
fn entry_words(index: usize) -> [usize; 10] {
    [
        entry_peer_low::OFFSET,
        entry_peer_control::OFFSET,
        entry_key_word_0::OFFSET,
        entry_key_word_1::OFFSET,
        entry_key_word_2::OFFSET,
        entry_key_word_3::OFFSET,
        entry_key_word_4::OFFSET,
        entry_key_word_5::OFFSET,
        entry_key_word_6::OFFSET,
        entry_key_word_7::OFFSET,
    ]
    .map(|offset| offset + index * entry_peer_low::STRIDE)
}

#[test]
fn the_cold_bypass_stores_each_interface_control_then_clears_two_words() {
    let mut words = HostWords::filled(u32::MAX);
    let before = words.clone();
    words.owners().registers.initialize_mac_crypto_bypass();
    assert_eq!(
        changed(&before, &words),
        [
            ("wifi_mac_crypto_control", interface_control::OFFSET),
            ("wifi_mac_crypto_control", interface_control::OFFSET + 4),
            ("wifi_mac_crypto_control", context2_crypto_control::OFFSET),
            ("wifi_mac_crypto_control", word_080c_opaque::OFFSET),
            ("wifi_mac_crypto_control", policy_control::OFFSET),
        ]
    );
    let owners = words.owners();
    let control = &owners.registers.mac.crypto_control;
    for position in 0..interface_control::COUNT {
        let word = control.read_interface_control(Index::new(position).expect("an interface"));
        assert_eq!(word.bits_0_1_opaque().get(), 0);
        assert!(!(word.bit_8_opaque() || word.wep_mode()));
        assert_eq!(
            word.spp_amsdu(),
            oer_ip_espressif_wifi_mac_block::registers::dictionaries::SppAmsdu::Unauthenticated
        );
        assert!(word.bit_16_opaque() && word.mgmt_rx_crypto_enabled());
        assert!(!(word.bit_30_opaque() || word.sms4_mode()));
    }
    let context2 = control.read_context2_crypto_control();
    assert_eq!(context2.bits_0_1_opaque().get(), 0);
    assert!(!(context2.bit_16_opaque() || context2.bit_17_opaque()));
    assert!(!(context2.bit_8_opaque() || context2.wep_mode()));
    assert_eq!(
        context2.spp_amsdu(),
        oer_ip_espressif_wifi_mac_block::registers::dictionaries::SppAmsdu::Unauthenticated
    );
    assert!(!(context2.bit_30_opaque() || context2.sms4_mode()));
    assert_eq!(control.read_word_080c_opaque().bits_0_31_opaque(), 0);
    assert_eq!(control.read_policy_control().bits_6_21_opaque(), 0);
}

#[test]
fn an_association_enables_ccmp_with_its_spp_decision() {
    let mut words = HostWords::filled(0);
    let before = words.clone();
    words
        .owners()
        .registers
        .configure_mac_ccmp_association(MacCryptoInterface::AccessPoint, MacSppMode::Authenticated);
    assert_eq!(
        changed(&before, &words),
        [("wifi_mac_crypto_control", interface_control::OFFSET + 4)]
    );
    let owners = words.owners();
    let word = owners
        .registers
        .mac
        .crypto_control
        .read_interface_control(Index::constant::<1>());
    assert_eq!(word.bits_0_1_opaque().get(), 3);
    assert!(word.bit_8_opaque());
    assert_eq!(
        word.spp_amsdu(),
        oer_ip_espressif_wifi_mac_block::registers::dictionaries::SppAmsdu::Authenticated
    );
    assert!(word.bit_16_opaque() && word.mgmt_rx_crypto_enabled());
    assert!(!(word.wep_mode() || word.bit_30_opaque() || word.sms4_mode()));
}

#[test]
fn a_context_two_association_keeps_the_station_and_ap_profiles() {
    let mut words = HostWords::filled(u32::MAX);
    let (station, ap) = {
        let owners = words.owners();
        let control = &owners.registers.mac.crypto_control;
        (
            control.read_interface_control(Index::constant::<0>()),
            control.read_interface_control(Index::constant::<1>()),
        )
    };
    words
        .owners()
        .registers
        .configure_mac_ccmp_association(MacCryptoInterface::Context2, MacSppMode::Authenticated);
    let owners = words.owners();
    let control = &owners.registers.mac.crypto_control;
    assert_eq!(
        control.read_interface_control(Index::constant::<0>()),
        station
    );
    assert_eq!(control.read_interface_control(Index::constant::<1>()), ap);
    let context2 = control.read_context2_crypto_control();
    assert!(context2.bit_8_opaque());
    assert_eq!(
        context2.spp_amsdu(),
        oer_ip_espressif_wifi_mac_block::registers::dictionaries::SppAmsdu::Authenticated
    );
    assert_eq!(context2.bits_0_1_opaque().get(), 3);
    assert!(context2.bit_16_opaque() && context2.bit_17_opaque());
    assert!(!(context2.wep_mode() || context2.bit_30_opaque() || context2.sms4_mode()));
}

#[test]
fn a_pairwise_station_key_is_written_validated_and_enabled() {
    let mut words = HostWords::filled(0);
    let before = words.clone();
    words.owners().registers.install_ccmp_key_entry(
        MacCryptoInterface::Station,
        entry(2),
        MacCcmpKeyIdentity::Pairwise { peer: PEER },
        &KEY,
        MacInterfaceCipher::Ccmp(MacSppMode::Unauthenticated),
    );

    let [peer_low, peer_control, k0, k1, k2, k3, ..] = entry_words(2);
    let changes = before.changes(&words);
    assert_eq!(
        changed(&before, &words),
        [
            ("wifi_mac_crypto_control", interface_control::OFFSET),
            ("wifi_mac_crypto_control", key_valid_bitmap::OFFSET),
            ("wifi_mac_key_table", peer_low),
            ("wifi_mac_key_table", peer_control),
            ("wifi_mac_key_table", k0),
            ("wifi_mac_key_table", k1),
            ("wifi_mac_key_table", k2),
            ("wifi_mac_key_table", k3),
        ]
    );
    let values: std::vec::Vec<u32> = changes.iter().map(|change| change.2).collect();
    assert_eq!(
        values.get(2..),
        Some(
            [
                0x3322_1102,
                values.get(3).copied().unwrap_or_default(),
                0x0302_0100,
                0x0706_0504,
                0x0b0a_0908,
                0x0f0e_0d0c,
            ]
            .as_slice()
        )
    );
    let owners = words.owners();
    let table = &owners.registers.mac.key_table;
    let control = table.read_entry_peer_control(Index::constant::<2>());
    assert_eq!(control.peer_high(), 0x5544);
    assert_eq!(control.algorithm().get(), 3);
    assert_eq!(control.direction().get(), 3);
    assert_eq!(control.interface(), MacInterface::Station);
    assert!(control.logical_index_not_three());
    assert_eq!(control.logical_key_index().get(), 0);
    assert!(!(control.wep104() || control.bit_17_opaque() || control.gcmp_256_bit_key()));
    assert!(owners.registers.mac_key_entry_is_valid(entry(2)));
    let interface = owners
        .registers
        .mac
        .crypto_control
        .read_interface_control(Index::constant::<0>());
    assert_eq!(interface.bits_0_1_opaque().get(), 3);
    assert!(interface.bit_8_opaque());
    assert_eq!(
        interface.spp_amsdu(),
        oer_ip_espressif_wifi_mac_block::registers::dictionaries::SppAmsdu::Unauthenticated
    );
}

#[test]
fn a_group_key_has_the_address_it_is_given_and_its_key_id() {
    let mut words = HostWords::filled(0);
    words.owners().registers.install_ccmp_key_entry(
        MacCryptoInterface::AccessPoint,
        entry(1),
        MacCcmpKeyIdentity::Group {
            address: PEER,
            key_id: U32::constant::<3>(),
        },
        &KEY,
        MacInterfaceCipher::Ccmp(MacSppMode::Unauthenticated),
    );
    let owners = words.owners();
    let table = &owners.registers.mac.key_table;
    assert_eq!(
        table.read_entry_peer_low(Index::constant::<1>()).peer_low(),
        u32::from_le_bytes([0x02, 0x11, 0x22, 0x33])
    );
    let control = table.read_entry_peer_control(Index::constant::<1>());
    assert_eq!(control.peer_high(), u16::from_le_bytes([0x44, 0x55]));
    assert_eq!(control.direction().get(), 6);
    assert_eq!(control.interface(), MacInterface::AccessPoint);
    // Logical key index three carries no flag.
    assert!(!control.logical_index_not_three());
    assert_eq!(control.logical_key_index().get(), 3);
}

/// A key written while its interface is bypassed lies in its entry, and the interface's word is
/// untouched. The word is the cold start's again as the cipher ends, whatever it held.
#[test]
fn a_bypassed_interface_keeps_its_word_and_an_ended_cipher_leaves_the_cold_one() {
    let mut words = HostWords::filled(0);
    let before = words.clone();
    words.owners().registers.install_ccmp_key_entry(
        MacCryptoInterface::Station,
        entry(4),
        MacCcmpKeyIdentity::Pairwise { peer: PEER },
        &KEY,
        MacInterfaceCipher::Bypass,
    );
    assert!(words.owners().registers.mac_key_entry_is_valid(entry(4)));
    let control = ("wifi_mac_crypto_control", interface_control::OFFSET);
    assert!(!changed(&before, &words).contains(&control));
    for (interface, offset, cold) in [
        (
            MacCryptoInterface::Station,
            interface_control::OFFSET,
            0x0003_0000,
        ),
        (
            MacCryptoInterface::AccessPoint,
            interface_control::OFFSET + 4,
            0x0003_0000,
        ),
        (
            MacCryptoInterface::Context2,
            context2_crypto_control::OFFSET,
            0,
        ),
    ] {
        assert_eq!(
            accesses(|registers| registers.bypass_mac_crypto(interface)),
            [(Direction::Write, offset, cold)]
        );
    }
}

#[test]
fn clearing_an_entry_invalidates_it_and_zeroes_its_ten_words() {
    let mut words = HostWords::filled(u32::MAX);
    let before = words.clone();
    words.owners().registers.clear_mac_key_entry(entry(7));
    let mut expected = std::vec![("wifi_mac_crypto_control", key_valid_bitmap::OFFSET)];
    expected.extend(entry_words(7).map(|offset| ("wifi_mac_key_table", offset)));
    assert_eq!(changed(&before, &words), expected);
    let owners = words.owners();
    assert!(!owners.registers.mac_key_entry_is_valid(entry(7)));
    assert!(owners.registers.mac_key_entry_is_valid(entry(6)));
    assert!(owners.registers.mac_key_entry_is_valid(entry(24)));
    let table = &owners.registers.mac.key_table;
    assert_eq!(
        table.read_entry_peer_low(Index::constant::<7>()).peer_low(),
        0
    );
    assert_eq!(
        table.read_entry_key_word_3(Index::constant::<7>()).value(),
        0
    );
    assert_eq!(
        table.read_entry_key_word_7(Index::constant::<7>()).value(),
        0
    );
}

#[test]
fn an_erased_table_holds_no_word_of_any_entry_and_nothing_else_is_written() {
    let mut words = HostWords::filled(u32::MAX);
    let before = words.clone();
    words.owners().registers.erase_mac_key_table();
    let expected: std::vec::Vec<_> = (0..entry_peer_low::COUNT)
        .flat_map(entry_words)
        .map(|offset| ("wifi_mac_key_table", offset))
        .collect();
    assert_eq!(changed(&before, &words), expected);
    assert!(
        before
            .changes(&words)
            .iter()
            .all(|(_, _, after)| *after == 0)
    );
}

/// A key's installation writes the SPP decision it is given, as the vendor
/// passes the association's: nothing is read back from the interface.
#[test]
fn a_key_installation_writes_the_spp_decision_it_is_given() {
    let mut words = HostWords::filled(0);
    words.owners().registers.install_ccmp_key_entry(
        MacCryptoInterface::Station,
        entry(2),
        MacCcmpKeyIdentity::Pairwise { peer: PEER },
        &KEY,
        MacInterfaceCipher::Ccmp(MacSppMode::Authenticated),
    );
    let owners = words.owners();
    let interface = owners
        .registers
        .mac
        .crypto_control
        .read_interface_control(Index::constant::<0>());
    assert_eq!(interface.spp_amsdu(), MacSppMode::Authenticated);
}

/// What `run` does to the MAC's words over ones, the ones of the key's validity
/// zero: each access's direction, offset and value.
fn accesses(
    run: impl FnOnce(&mut WifiRadioRegisters<JournalPlacement<'_, AsWritten, Unmarked>>),
) -> std::vec::Vec<(Direction, usize, u32)> {
    let mut log = JournalLog::new(AsWritten);
    let memories = RadioMemories::new(&mut log, u32::MAX);
    with_mac(&log, memories, run).expect("the memory holds the block's window");
    log.accesses()
        .into_iter()
        .filter(|access| access.region == regions::wifi_mac::REGION)
        .map(|access| {
            (
                access.direction,
                usize::try_from(access.offset.get()).expect("an offset"),
                access.value,
            )
        })
        .collect()
}

/// The start stores five words whole: over ones nothing is read, and every bit but
/// the two of the management frames' decryption is zero.
#[test]
fn the_cold_bypass_reads_no_word_and_leaves_no_unnamed_bit() {
    let control = interface_control::OFFSET;
    assert_eq!(
        accesses(|registers| registers.initialize_mac_crypto_bypass()),
        [
            (Direction::Write, control, 0x0003_0000),
            (Direction::Write, control + 4, 0x0003_0000),
            (Direction::Write, context2_crypto_control::OFFSET, 0),
            (Direction::Write, word_080c_opaque::OFFSET, 0),
            (Direction::Write, policy_control::OFFSET, 0),
        ]
    );
}

/// A key's installation stores the entry's words and the interface's control word
/// whole. Over an entry of ones no bit of them stays, and none is read.
#[test]
fn a_key_s_installation_reads_no_word_of_its_entry_and_leaves_no_unnamed_bit() {
    let entry_at = entry_words(2);
    let made = accesses(|registers| {
        registers.mac.crypto_control.modify_key_valid_bitmap(|w| {
            w.assign_entry_2_valid(false);
        });
        registers.install_ccmp_key_entry(
            MacCryptoInterface::Station,
            entry(2),
            MacCcmpKeyIdentity::Pairwise { peer: PEER },
            &KEY,
            MacInterfaceCipher::Ccmp(MacSppMode::Unauthenticated),
        );
    });
    let of = |words: &[usize]| -> std::vec::Vec<_> {
        made.iter()
            .filter(|(_, offset, _)| words.contains(offset))
            .copied()
            .collect()
    };
    let write = |offset, value| (Direction::Write, offset, value);
    let mut expected: std::vec::Vec<_> = entry_at.iter().map(|at| write(*at, 0)).collect();
    // The peer's six octets, CCMP, a pairwise key's direction, not logical index three.
    let words = [
        0x3322_1102,
        0x5544 | 3 << 18 | 3 << 21 | 1 << 27,
        0x0302_0100,
        0x0706_0504,
        0x0b0a_0908,
        0x0f0e_0d0c,
    ];
    expected.extend(
        entry_at
            .iter()
            .zip(words)
            .map(|(at, value)| write(*at, value)),
    );
    assert_eq!(of(&entry_at), expected);
    // The interface's word: the store, then the vendor's change of bits 31 and 30,
    // which reads it (complete `hal_crypto_enable`, +0x70).
    let control = (interface_control::OFFSET, 0x0003_0103);
    assert_eq!(
        of(&[interface_control::OFFSET]),
        [Direction::Write, Direction::Read, Direction::Write]
            .map(|direction| (direction, control.0, control.1))
    );
}

/// An entry's end writes ten zeros and reads none of the ten.
#[test]
fn an_entry_s_end_reads_none_of_its_words() {
    let entry_at = entry_words(24);
    let made = accesses(|registers| registers.clear_mac_key_entry(entry(24)));
    let of_the_entry: std::vec::Vec<_> = made
        .into_iter()
        .filter(|(_, offset, _)| entry_at.contains(offset))
        .collect();
    assert_eq!(
        of_the_entry,
        entry_at.map(|at| (Direction::Write, at, 0)).as_slice()
    );
}
