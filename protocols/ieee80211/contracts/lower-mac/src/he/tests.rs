//! The HE settings' values stay within their fields.

use super::{BssColorScope, BssColorUse, HeAssociation, HeAssociationError, HeBssColor};
use oer_protocols_ieee80211_wire::he::{
    BssColor, DefaultPeDuration, HeOperation, HeOperationFields, HePacketPadding, HePacketPaddings,
    HePeerState, MaxCoHostedBssidIndicator,
};
use oer_protocols_ieee80211_wire::ht::MinimumMpduStartSpacing;

fn aid(value: u16) -> oer_protocols_ieee80211_wire::management::AidField {
    oer_protocols_ieee80211_wire::management::AidField::from_bytes(value.to_le_bytes())
}

/// An HE Operation of default PE 4, BSS color 42 (partial) and the basic
/// set `0xfffc`.
fn operation_fields() -> HeOperationFields {
    HeOperationFields::from_bytes([0; 6])
        .with_default_pe(DefaultPeDuration::Us16)
        .with_bss_color(oer_portable_values_bounded::bits::U8::constant::<42>())
        .with_basic_mcs_nss(0xfffc)
        .with_partial_bss_color(true)
}

fn peer() -> HePeerState {
    HePeerState {
        capability_prefix: [0; 24],
        packet_padding: HePacketPaddings::all(HePacketPadding::Us16),
        operation: operation_fields().with_er_su_disabled(true),
        max_co_hosted_bssid_indicator: Some(MaxCoHostedBssidIndicator::new(3)),
    }
}

#[test]
fn an_association_keeps_the_peer_values_it_was_made_of() {
    let association =
        HeAssociation::new(&peer(), aid(1), MinimumMpduStartSpacing::Us16).expect("in range");
    assert_eq!(association.association_id().value(), 1);
    assert_eq!(
        association.minimum_mpdu_start_spacing(),
        MinimumMpduStartSpacing::Us16
    );
    assert_eq!(
        association.packet_padding(),
        HePacketPaddings::all(HePacketPadding::Us16)
    );
    assert_eq!(
        association.default_packet_extension(),
        DefaultPeDuration::Us16
    );
    assert_eq!(
        association.max_co_hosted_bssid_indicator(),
        Some(MaxCoHostedBssidIndicator::new(3))
    );
    assert_eq!(
        association.color().get(),
        (
            BssColor::new(42).unwrap(),
            BssColorUse::Enabled,
            BssColorScope::Partial
        )
    );
    assert!(association.extended_range_single_user_disabled());
}

#[test]
fn a_bss_color_is_the_scan_s_and_a_disabled_one_is_transmitted_all_the_same() {
    let mut operation = HeOperation {
        fields: operation_fields().with_partial_bss_color(false),
    };
    let color = HeBssColor::of(&operation);
    assert_eq!(
        color.get(),
        (
            BssColor::new(42).unwrap(),
            BssColorUse::Enabled,
            BssColorScope::Full
        )
    );
    assert_eq!(color.transmit_color().get(), 42);
    operation.fields = operation.fields.with_bss_color_disabled(true);
    let disabled = HeBssColor::of(&operation);
    assert_eq!(disabled.get().1, BssColorUse::Disabled);
    assert_eq!(disabled.transmit_color().get(), 42);
}

#[test]
fn values_outside_their_fields_make_no_association() {
    assert_eq!(
        HeAssociation::new(&peer(), aid(0), MinimumMpduStartSpacing::NoRestriction),
        Err(HeAssociationError::AssociationId(aid(0)))
    );
    assert_eq!(
        HeAssociation::new(&peer(), aid(2008), MinimumMpduStartSpacing::NoRestriction),
        Err(HeAssociationError::AssociationId(aid(2008)))
    );
    let mut hosted = peer();
    hosted.max_co_hosted_bssid_indicator = Some(MaxCoHostedBssidIndicator::new(9));
    assert_eq!(
        HeAssociation::new(&hosted, aid(1), MinimumMpduStartSpacing::NoRestriction),
        Err(HeAssociationError::MaxCoHostedBssidIndicator(
            MaxCoHostedBssidIndicator::new(9)
        ))
    );
}

#[test]
fn an_association_in_another_color_is_the_same_but_for_the_color() {
    let association =
        HeAssociation::new(&peer(), aid(1), MinimumMpduStartSpacing::Us16).expect("in range");
    let named = operation_fields()
        .with_bss_color(oer_portable_values_bounded::bits::U8::constant::<7>())
        .with_bss_color_disabled(true)
        .with_partial_bss_color(false)
        .color_information();
    let other = association.in_color(HeBssColor::named(named));
    assert_eq!(
        other.color().get(),
        (
            BssColor::new(7).unwrap(),
            BssColorUse::Disabled,
            BssColorScope::Full
        )
    );
    assert_eq!(other.in_color(association.color()), association);
}
