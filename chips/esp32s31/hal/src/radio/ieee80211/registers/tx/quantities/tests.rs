//! What each quantity of a queue program is made of.

use super::*;

#[test]
fn a_legacy_length_is_the_mpdu_its_mic_and_its_fcs() {
    use crate::radio::ieee80211::dma::transmit::{TxMic, TxPsdu};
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
    assert_eq!(
        MacHeDescriptorCount::of_head_and(Length::<31>::constant::<31>()).get(),
        32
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
    let last = MacKeyEntryIndex::new(MacKeyEntryIndex::MAX).expect("the last entry");
    assert_eq!(MacTxKey::entry(last).field().get(), MacKeyEntryIndex::MAX);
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
    }
}
