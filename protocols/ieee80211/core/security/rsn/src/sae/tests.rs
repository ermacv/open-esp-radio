use super::whole::{
    SaeCommit, SaeCommitSecret, SaePasswordElement, SaePasswordToken, WholeError, element_bytes,
    peer_element, point, sswu,
};
use super::*;
use crate::test_engine::{Unstopped, software};
use oer_protocols_ieee80211_wire::sae::{SAE_COMMIT_LEN, SaeOfferedCommit};
use p256::{
    FieldElement, ProjectivePoint,
    elliptic_curve::{
        group::Group,
        subtle::{Choice, CtOption},
    },
};

// IEEE Std 802.11-2024 Annex J.10, as hostap's `sae_tests` carries it.
pub(super) const ADDR1: [u8; 6] = [0x4d, 0x3f, 0x2f, 0xff, 0xe3, 0x87];
pub(super) const ADDR2: [u8; 6] = [0xa5, 0xd8, 0xaa, 0x95, 0x8e, 0x3c];
const PASSWORD: &[u8] = b"mekmitasdigoat";

pub(super) fn hex<const N: usize>(text: &str) -> [u8; N] {
    let text: std::string::String = text.split_whitespace().collect();
    core::array::from_fn(|index| {
        u8::from_str_radix(text.get(2 * index..2 * index + 2).unwrap(), 16).unwrap()
    })
}

pub(super) const LOCAL_RAND: &str =
    "992465fd3daa3c60aa6565b7f62a2a7f2e12dd12f198faf4fbed89d7ff1ace94";
pub(super) const LOCAL_MASK: &str =
    "9507a90f777a044d6a0830b91ea3d5dd70bece44e1acffb86983b5e1bf9fb322";
pub(super) const LOCAL_COMMIT: &str =
    "1300 2e2c0f0db52440ad146d967114ce005ce1eab0aa2c2e5c2871b774f6c2575c65
    d5ad9e00829707aa36ba8b859738fc961d08243505f47c035376d7ac4bc8d7b95083bf43827d0fc31ed778dd3671
    fd21a46d1091d64b6f9a1e1272621325dbe1";
pub(super) const PEER_COMMIT: &str =
    "1300 591b96f3397fb945100848e7b550543b6720d88337ee93fc49fd6df7e08b5223
    e71b9bb048d3873f20556953a96c91536fd8ee6ca9b4a68a148b056a909be03e83ae208f60f8ef5537858074db06
    68703239986299 9b511e0a1552a5fea317c2";
pub(super) const KCK: &str = "1e733f6d9bd5325628730433883 1b09a39406d121017073a5c30db36f36cb81a";
pub(super) const PMK: &str = "4e4dfab1a2dd8ac1a91790f953faaa452ae5c6873ab75b63605ba663f8a7fe59";
pub(super) const PMKID: &str = "8747a600eea3f9f22475df58ca1e5498";

#[test]
fn hunting_and_pecking_matches_annex_j10() {
    let pwe =
        SaePasswordElement::hunting_and_pecking(PASSWORD, Eui48::new(ADDR1), Eui48::new(ADDR2))
            .unwrap();
    let commit = SaeCommit::new(
        &pwe,
        &SaeCommitSecret::new(hex(LOCAL_RAND)),
        &SaeCommitSecret::new(hex(LOCAL_MASK)),
    )
    .unwrap();
    let mut body = [0; SAE_COMMIT_LEN];
    assert_eq!(
        commit
            .values()
            .encode(
                oer_protocols_ieee80211_wire::sae::SaeCommitBeside::nameless(
                    oer_protocols_ieee80211_wire::security::SaePwe::HuntingAndPecking,
                    None
                ),
                &mut body
            )
            .map(|body| body.len()),
        Ok(SAE_COMMIT_LEN)
    );
    assert_eq!(body, hex::<SAE_COMMIT_LEN>(LOCAL_COMMIT));
    let peer = SaeOfferedCommit::parse(
        &hex::<SAE_COMMIT_LEN>(PEER_COMMIT),
        oer_protocols_ieee80211_wire::security::SaePwe::HuntingAndPecking,
    )
    .unwrap()
    .values;
    let keys = commit.process(peer).unwrap();
    assert_eq!(keys.kck.0, hex(KCK));
    assert_eq!(keys.pmk.as_bytes(), &hex(PMK));
    assert_eq!(keys.pmkid, hex(PMKID));
}

#[test]
fn hash_to_element_matches_annex_j10() {
    let token = SaePasswordToken::derive(b"byteme", PASSWORD, Some(b"psk4internet")).unwrap();
    let pwe = token.password_element(
        Eui48::new([0x00, 0x09, 0x5b, 0x66, 0xec, 0x1e]),
        Eui48::new([0x00, 0x0b, 0x6b, 0xd9, 0x02, 0x46]),
    );
    let expected: [u8; 64] = hex(
        "c93049b9e64000f848201649e999f2b5c22dea69b5632c9df4d633b8aa1f6c1e
         73634e94b53d82e7383a8d258199d9dc1a5ee8269d060382ccbf33e614ff59a0",
    );
    assert_eq!(element_bytes(&pwe.0.to_affine()), Ok(expected));
}

fn peers(derive: impl Fn([u8; 6], [u8; 6]) -> SaePasswordElement) -> (SaeKeys, SaeKeys) {
    let station = SaeCommit::new(
        &derive(ADDR1, ADDR2),
        &SaeCommitSecret::new([0x11; 32]),
        &SaeCommitSecret::new([0x22; 32]),
    )
    .unwrap();
    let access_point = SaeCommit::new(
        &derive(ADDR2, ADDR1),
        &SaeCommitSecret::new([0x33; 32]),
        &SaeCommitSecret::new([0x44; 32]),
    )
    .unwrap();
    (
        station.process(access_point.values()).unwrap(),
        access_point.process(station.values()).unwrap(),
    )
}

#[test]
fn both_peers_derive_one_pmk_and_verify_each_confirm() {
    for (station, access_point) in [
        peers(|local, peer| {
            SaePasswordElement::hunting_and_pecking(PASSWORD, Eui48::new(local), Eui48::new(peer))
                .unwrap()
        }),
        peers(|local, peer| {
            SaePasswordToken::derive(b"byteme", PASSWORD, None)
                .unwrap()
                .password_element(Eui48::new(local), Eui48::new(peer))
        }),
    ] {
        assert_eq!(station.pmk.as_bytes(), access_point.pmk.as_bytes());
        assert_eq!(station.pmkid, access_point.pmkid);
        assert_eq!(
            access_point.verify_peer_confirm(
                &station.own_confirm(1, &mut software()).done(),
                &mut software()
            ),
            Ok(1)
        );
        assert_eq!(
            station.verify_peer_confirm(
                &access_point.own_confirm(7, &mut software()).done(),
                &mut software()
            ),
            Ok(7)
        );
        let mut forged = station.own_confirm(1, &mut software()).done();
        forged[5] ^= 1;
        assert_eq!(
            access_point.verify_peer_confirm(&forged, &mut software()),
            Err(SaeUnread::Refused(SaeError::ConfirmMismatch))
        );
    }
}

#[test]
fn a_wrong_password_fails_the_confirm() {
    let station = SaeCommit::new(
        &SaePasswordElement::hunting_and_pecking(PASSWORD, Eui48::new(ADDR1), Eui48::new(ADDR2))
            .unwrap(),
        &SaeCommitSecret::new([0x11; 32]),
        &SaeCommitSecret::new([0x22; 32]),
    )
    .unwrap();
    let access_point = SaeCommit::new(
        &SaePasswordElement::hunting_and_pecking(
            b"another password",
            Eui48::new(ADDR2),
            Eui48::new(ADDR1),
        )
        .unwrap(),
        &SaeCommitSecret::new([0x33; 32]),
        &SaeCommitSecret::new([0x44; 32]),
    )
    .unwrap();
    let station_keys = station.process(access_point.values()).unwrap();
    let access_point_keys = access_point.process(station.values()).unwrap();
    assert_eq!(
        access_point_keys.verify_peer_confirm(
            &station_keys.own_confirm(1, &mut software()).done(),
            &mut software()
        ),
        Err(SaeUnread::Refused(SaeError::ConfirmMismatch))
    );
}

#[test]
fn invalid_commits_are_refused() {
    let pwe =
        SaePasswordElement::hunting_and_pecking(PASSWORD, Eui48::new(ADDR1), Eui48::new(ADDR2))
            .unwrap();
    assert!(
        SaeCommit::new(
            &pwe,
            &SaeCommitSecret::new([0; 32]),
            &SaeCommitSecret::new([0x22; 32])
        )
        .is_err()
    );
    assert!(
        SaeCommit::new(
            &pwe,
            &SaeCommitSecret::new([0xff; 32]),
            &SaeCommitSecret::new([0x22; 32])
        )
        .is_err()
    );
    let commit = SaeCommit::new(
        &pwe,
        &SaeCommitSecret::new([0x11; 32]),
        &SaeCommitSecret::new([0x22; 32]),
    )
    .unwrap();
    assert_eq!(
        commit.process(commit.values()).err(),
        Some(WholeError::Reflection)
    );
    let mut off_curve = commit.values();
    off_curve.element[63] ^= 1;
    off_curve.scalar[31] ^= 1;
    assert_eq!(
        commit.process(off_curve).err(),
        Some(WholeError::InvalidElement)
    );
    // A body the wire format refuses keeps its kind as an SAE error.
    assert_eq!(
        SaeError::from(SaeBodyError::UnsupportedGroup(SaeGroup::new(20))),
        SaeError::UnsupportedGroup(SaeGroup::new(20))
    );
    assert_eq!(SaeError::from(SaeBodyError::Malformed), SaeError::Malformed);
}

#[test]
fn secret_owners_wipe_and_redact_debug() {
    fn wipes_on_drop<T: ZeroizeOnDrop>() {}
    wipes_on_drop::<SaePassword>();
    wipes_on_drop::<SaePasswordElement>();
    wipes_on_drop::<SaePasswordToken>();
    wipes_on_drop::<SaeKeys>();

    let mut password = SaePassword::new(PASSWORD).unwrap();
    assert_eq!(std::format!("{password:?}"), "SaePassword(<redacted>)");
    password.zeroize();
    assert!(password.as_bytes().is_empty());
    assert!(password.bytes.is_empty());

    let mut token = SaePasswordToken::derive(b"byteme", PASSWORD, None).unwrap();
    assert_eq!(std::format!("{token:?}"), "SaePasswordToken(<redacted>)");
    let mut element = token.password_element(Eui48::new(ADDR1), Eui48::new(ADDR2));
    assert_eq!(
        std::format!("{element:?}"),
        "SaePasswordElement(<redacted>)"
    );
    token.zeroize();
    element.zeroize();
    assert!(bool::from(token.0.is_identity()));
    assert!(bool::from(element.0.is_identity()));

    let (mut keys, _) = peers(|a, b| {
        SaePasswordElement::hunting_and_pecking(PASSWORD, Eui48::new(a), Eui48::new(b)).unwrap()
    });
    assert_eq!(std::format!("{keys:?}"), "SaeKeys(<redacted>)");
    keys.zeroize();
    assert_eq!(keys.kck(), &[0; SAE_KEY_LEN]);
    assert_eq!(keys.pmk().as_bytes(), &[0; SAE_KEY_LEN]);
    assert_eq!(keys.pmkid().octets(), &[0; RSN_PMKID_LEN]);
}

#[test]
fn a_wiped_password_element_cannot_panic_when_reused_for_a_commit() {
    let mut pwe = SaePasswordToken::derive(b"byteme", PASSWORD, None)
        .unwrap()
        .password_element(Eui48::new(ADDR1), Eui48::new(ADDR2));
    pwe.zeroize();
    assert!(matches!(
        SaeCommit::new(
            &pwe,
            &SaeCommitSecret::new([0x11; 32]),
            &SaeCommitSecret::new([0x22; 32])
        ),
        Err(WholeError::InfiniteSecret)
    ));
}

#[test]
fn sae_password_lengths_are_admitted_before_copying_and_wiping_keeps_a_valid_empty_view() {
    assert!(SaePassword::new(&[]).is_none());
    assert!(SaePassword::new(&[0xff; SAE_PASSWORD_MAX_LEN + 1]).is_none());
    for length in [1, SAE_PASSWORD_MAX_LEN] {
        let bytes = [0xff; SAE_PASSWORD_MAX_LEN];
        let mut password = SaePassword::new(&bytes[..length]).unwrap();
        assert_eq!(password.as_bytes(), &bytes[..length]);
        password.zeroize();
        assert!(password.as_bytes().is_empty());
    }
}

#[test]
fn failed_h2e_maps_return_crypto_errors_after_evaluating_both_elements() {
    for failed_call in [1, 2] {
        let mut calls = 0;
        let result = SaePasswordToken::derive_with_map(b"ssid", PASSWORD, None, |_| {
            calls += 1;
            CtOption::new(
                ProjectivePoint::GENERATOR,
                Choice::from(u8::from(calls != failed_call)),
            )
        });
        assert!(matches!(result, Err(WholeError::Crypto)));
        assert_eq!(calls, 2);
    }
}

#[test]
fn invalid_curve_coordinates_keep_their_validity_bit() {
    let invalid = point(&FieldElement::ZERO, &FieldElement::ZERO);
    assert!(bool::from(invalid.is_none()));
    assert!(peer_element(&[0; SAE_ELEMENT_LEN]).is_none());
    let pwe = SaePasswordToken::derive(b"ssid", PASSWORD, None)
        .unwrap()
        .password_element(Eui48::new(ADDR1), Eui48::new(ADDR2));
    let encoded = element_bytes(&pwe.0.to_affine()).unwrap();
    assert!(peer_element(&encoded).is_some());
    let mut changed = encoded;
    changed[SAE_ELEMENT_LEN - 1] ^= 2;
    assert!(peer_element(&changed).is_none());
    for value in [
        FieldElement::ZERO,
        FieldElement::ONE,
        FieldElement::from_u64(10),
    ] {
        assert!(bool::from(sswu(&value).is_some()));
    }
}

/// A commit's random number is erased by its owner: the array it was given
/// by value before was never erased.
#[test]
fn a_commit_secret_erases_its_octets() {
    let mut secret = SaeCommitSecret::new([0x11; 32]);
    secret.octets_mut()[0] = 0x12;
    assert_eq!(secret.0[0], 0x12);
    secret.zeroize();
    assert_eq!(secret.0, [0; 32]);
}

/// Why octets are no identifier is said where the application makes one.
#[test]
fn an_identifier_has_an_octet_and_no_more_than_thirty_two() {
    let of = |octets: &[u8]| SaePasswordIdentifier::new(octets).map(|made| made.as_bytes().len());
    assert_eq!(of(b""), Err(SaePasswordIdentifierError::Empty));
    assert_eq!(of(&[b'a'; 32]), Ok(32));
    assert_eq!(
        of(&[b'a'; 33]),
        Err(SaePasswordIdentifierError::TooLong(33))
    );
}
