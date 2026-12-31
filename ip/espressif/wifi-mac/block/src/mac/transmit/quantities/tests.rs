//! What each quantity of a queue program is made of.

use super::*;

#[test]
fn a_legacy_length_is_the_mpdu_its_mic_and_its_fcs() {
    assert_eq!(
        MacLegacyLength::of_psdu(TxPsdu::of(Length::<2304>::ZERO, TxMic::None)).get(),
        4
    );
    assert_eq!(
        MacLegacyLength::of_psdu(TxPsdu::of(
            Length::<2304>::constant::<2304>(),
            TxMic::Ccmp128
        ))
        .get(),
        2316
    );
}

#[test]
fn an_aggregate_counts_its_head_and_the_rest() {
    assert_eq!(MacTxDescriptorCount::ONE.get(), 1);
    assert_eq!(
        MacTxDescriptorCount::of_head_and(Length::<63>::ZERO).get(),
        1
    );
    assert_eq!(
        MacTxDescriptorCount::of_head_and(Length::<63>::constant::<63>()).get(),
        64
    );
}

#[test]
fn a_timeout_is_its_time_units_whole() {
    assert_eq!(MacTxTimeout::time_units(U16::<9>::constant::<1>()).get(), 1);
    assert_eq!(
        MacTxTimeout::time_units(U16::<9>::constant::<500>()).get(),
        500
    );
    assert_eq!(
        MacTxTimeout::time_units(U16::<12>::constant::<0xfff>()).get(),
        0xfff
    );
}

#[test]
fn the_contention_values_are_their_slots_whole() {
    // A value narrower than its field is held too.
    assert_eq!(MacAifsn::slots(U8::<3>::constant::<5>()).get(), 5);
    assert_eq!(MacBackoff::slots(U16::<9>::constant::<300>()).get(), 300);
    assert_eq!(MacAifsn::slots(U8::<4>::constant::<15>()).get(), 15);
    assert_eq!(MacBackoff::slots(U16::<10>::constant::<1023>()).get(), 1023);
}

#[test]
fn an_ht_length_fills_the_wider_ht40_field_with_the_same_octets() {
    let length = MacHtLength::octets(NonZeroU16::MAX);
    assert_eq!(length.get(), u16::MAX);
    assert_eq!(length.ht40_field().get(), u32::from(u16::MAX));
}

#[test]
fn a_key_names_its_entry_and_the_field_holds_it() {
    let last = MacKeyEntryIndex::constant::<24>();
    assert_eq!(MacTxKey::entry(last).field().get(), 24);
}

/// An S-MPDU is one A-MPDU subframe whose padding does not count, at every
/// remainder of its PSDU by four: the MPDU, its FCS and the delimiter.
#[test]
fn an_he_single_s_length_is_its_psdu_and_a_delimiter() {
    for (mpdu, apep) in [
        (0, 8),
        (21, 29),
        (22, 30),
        (23, 31),
        (24, 32),
        (249, 257),
        (250, 258),
        (251, 259),
        (252, 260),
        (2_304, 2_312),
    ] {
        let mpdu = Length::<2304>::new(mpdu).expect("the buffer holds it");
        let psdu = TxPsdu::of(mpdu, TxMic::None);
        assert_eq!(MacHeApepLength::of_smpdu(psdu).get(), apep, "{mpdu:?}");
    }
}

#[test]
fn an_ampdu_s_length_is_its_octets_up_to_the_field_s_longest() {
    for (octets, held) in [
        (1, 1),
        (9_262, 9_262),
        (65_535, 65_535),
        (65_536, 65_535),
        (u32::MAX, 65_535),
    ] {
        assert_eq!(MacHtLength::of_ampdu(octets).get(), held);
        assert_eq!(MacHeApepLength::of_ampdu(octets).get(), held);
    }
}

/// The longest buffer whose every PSDU a length holds builds; its last PSDU is
/// the field's most.
#[test]
fn the_longest_buffer_s_psdu_fills_the_length() {
    let legacy = TxPsdu::of(Length::<4_083>::constant::<4_083>(), TxMic::Ccmp128);
    assert_eq!(MacLegacyLength::of_psdu(legacy).get(), 4_095);
    let ht = TxPsdu::of(Length::<65_523>::constant::<65_523>(), TxMic::Ccmp128);
    assert_eq!(MacHtLength::of_psdu(ht).get(), 65_535);
    let ht = TxPsdu::of(Length::<2_304>::constant::<100>(), TxMic::None);
    assert_eq!(MacHtLength::of_psdu(ht).get(), 104);
    let he = TxPsdu::of(Length::<65_519>::constant::<65_519>(), TxMic::Ccmp128);
    assert_eq!(MacHeApepLength::of_smpdu(he).get(), 65_535);
}

/// HE's lanes hold the octets asked, HT's no fewer than the vendor's least.
#[test]
fn a_least_length_is_its_octets_and_ht_s_at_least_twenty() {
    for (octets, ht) in [(0, 20), (19, 20), (20, 20), (21, 21), (300, 300)] {
        let length = MacMinimumMpduLength::octets(U32::new(octets).expect("the field holds it"));
        assert_eq!(length.get(), octets);
        assert_eq!(length.field().get(), octets);
        assert_eq!(length.ht_field().get(), ht);
    }
}
