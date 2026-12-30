use super::*;
use oer_portable_values_bounded::Member;

#[test]
fn basic_selection_keeps_only_flagged_rates_of_both_elements() {
    let basic = of_rate_elements(&[2, 0x84, 0x8b], &[0x8c, 0x98, 0xb0], RateSelection::Basic);
    assert_eq!(
        basic
            .members()
            .map(SupportedRate::rate)
            .collect::<std::vec::Vec<_>>(),
        [
            LegacyRate::Dsss2M(DsssPreamble::Long),
            LegacyRate::Cck5M5(DsssPreamble::Long),
            LegacyRate::Ofdm6M,
            LegacyRate::Ofdm12M,
            LegacyRate::Ofdm24M,
        ]
    );
}

#[test]
fn all_selection_ignores_the_basic_flag_and_unknown_encodings() {
    let all = of_rate_elements(
        &[0x82, 0x84, 0x96, 0xff],
        &[0x0c, 0x30, 0x7f],
        RateSelection::All,
    );
    assert_eq!(
        all.members()
            .map(SupportedRate::rate)
            .collect::<std::vec::Vec<_>>(),
        [
            LegacyRate::Dsss1M,
            LegacyRate::Dsss2M(DsssPreamble::Long),
            LegacyRate::Cck11M(DsssPreamble::Long),
            LegacyRate::Ofdm6M,
            LegacyRate::Ofdm24M,
        ]
    );
    assert!(of_rate_elements(&[0xff], &[], RateSelection::All).is_empty());
}

/// Every rate's code names it back, no other code names a rate, and each
/// rate is its code's rate in kb/s.
#[test]
fn a_rate_and_its_code_name_each_other() {
    for rate in SupportedRate::ALL {
        assert_eq!(SupportedRate::of_units(rate.units()), Some(*rate));
        assert_eq!(
            u32::from(rate.units()) * 500,
            rate.rate().data_rate().kbps()
        );
    }
    let named = (0_u8..=0x7f)
        .filter(|units| SupportedRate::of_units(*units).is_some())
        .count();
    assert_eq!(named, SupportedRate::ALL.len());
}

/// An advertised rate goes as its code, bit seven saying that it is basic, and an element's reader
/// takes the same rate and mark from the octet.
#[test]
fn an_advertised_rate_goes_with_its_mark() {
    assert_eq!(AdvertisedRate::Basic(SupportedRate::Cck5M5).octet(), 0x8b);
    assert_eq!(AdvertisedRate::Other(SupportedRate::Ofdm54M).octet(), 0x6c);
    for &rate in SupportedRate::ALL {
        for (advertised, basic) in [
            (AdvertisedRate::Basic(rate), true),
            (AdvertisedRate::Other(rate), false),
        ] {
            let read = |selection| of_rate_elements(&[advertised.octet()], &[], selection);
            assert_eq!(read(RateSelection::All), rate.set());
            assert_eq!(read(RateSelection::Basic).contains(rate), basic);
        }
    }
}

/// Both elements are read; a rate, basic or not, asks nothing, nor does a value that is not marked; a value
/// that nobody knows is one of those that are asked.
#[test]
fn what_is_basic_and_no_rate_is_asked_of_the_members() {
    let asked = |supported: &[u8], extended: &[u8]| {
        super::membership_selectors(supported, extended)
            .map(super::MembershipSelector::number)
            .collect::<std::vec::Vec<_>>()
    };
    assert_eq!(asked(&[0x82, 0x84, 0x0c, 0x6c], &[0x7f, 0x7a]), []);
    assert_eq!(
        asked(&[0x82, 0xff], &[0xfb, 0xb0, 0xfa, 0xd5]),
        [127, 123, 122, 85]
    );
}
