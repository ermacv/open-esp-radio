//! The station's three computations against SAE with whole points.

use std::vec::Vec;

use oer_portable_crypto_contracts_engine::random::RandomRefused;
use oer_protocols_ieee80211_wire::sae::SAE_ELEMENT_LEN;

use super::super::token::tests::{Curve, derive};
use super::super::whole::{SaeCommit, SaeCommitSecret, SaePasswordElement, SaePasswordToken};
use super::super::{SAE_PRIME_LEN, SaePassword};
use super::*;
use crate::sae::computation::StoppedEngine;
use crate::test_engine::{Unstopped, software};

const SSID: &[u8] = b"byteme";
const PASSWORD: &[u8] = b"mekmitasdigoat";
const STATION: Eui48 = Eui48::new([2, 0, 0, 0, 0, 1]);
const AP: Eui48 = Eui48::new([2, 0, 0, 0, 0, 0xa0]);
const METHODS: [SaePwe; 2] = [SaePwe::HashToElement, SaePwe::HuntingAndPecking];

/// Draws of one octet each, or a source that gives none.
struct Random(Option<u8>);

impl RandomSource for Random {
    fn fill(&mut self, octets: &mut [u8]) -> Result<(), RandomRefused> {
        let next = self.0.as_mut().ok_or(RandomRefused)?;
        *next += 1;
        octets.fill(*next);
        Ok(())
    }
}

fn credential() -> SaeCredential {
    SaeCredential {
        password: SaePassword::new(PASSWORD).unwrap(),
        token: derive(SSID, PASSWORD, None, &mut Curve::new(None)).unwrap(),
    }
}

/// The operation `committing` owes, computed on `curve`: one is out at a
/// time.
fn own_step(
    committing: &mut SaeCommitting,
    credential: &SaeCredential,
    curve: &mut Curve,
) -> Completion<StationAsker> {
    assert_eq!(committing.computing(), SaeComputing::Owed);
    let completion = curve.run(committing.operation(credential).unwrap());
    assert_eq!(committing.computing(), SaeComputing::Out);
    assert!(committing.operation(credential).is_none());
    completion
}

fn committed(method: SaePwe, curve: &mut Curve) -> Result<SaeCommitted, SaeFailure> {
    let credential = credential();
    let mut committing = SaeCommitting::new(&credential, method, (STATION, AP), &mut software())?;
    loop {
        let completion = own_step(&mut committing, &credential, curve);
        match committing.completed(
            completion,
            &credential,
            (&mut software(), &mut Random(Some(0x20))),
        )? {
            Progress::Next(next) => committing = next,
            Progress::Done(committed) => return Ok(committed),
        }
    }
}

/// The same of the keys.
fn key_step(
    keying: &mut SaeKeying,
    own: &SaeCommitted,
    curve: &mut Curve,
) -> Completion<StationAsker> {
    assert_eq!(keying.computing(), SaeComputing::Owed);
    let completion = curve.run(keying.operation(own).unwrap());
    assert_eq!(keying.computing(), SaeComputing::Out);
    assert!(keying.operation(own).is_none());
    completion
}

fn keyed(own: &SaeCommitted, claim: SaeClaim, curve: &mut Curve) -> Result<SaeKeys, SaeFailure> {
    let mut keying = own.keying(claim);
    loop {
        let completion = key_step(&mut keying, own, curve);
        if let Some(keys) = keying.completed(own, completion, &mut software())? {
            return Ok(keys);
        }
    }
}

/// The access point, which computes with whole points.
fn access_point(method: SaePwe) -> SaeCommit {
    let element = match method {
        SaePwe::HashToElement => SaePasswordToken::derive(SSID, PASSWORD, None)
            .unwrap()
            .password_element(AP, STATION),
        SaePwe::HuntingAndPecking => {
            SaePasswordElement::hunting_and_pecking(PASSWORD, AP, STATION).unwrap()
        }
    };
    let secret = |octet| SaeCommitSecret::new([octet; 32]);
    SaeCommit::new(&element, &secret(0x40), &secret(0x41)).unwrap()
}

/// The Commit of `values` that names no group as rejected.
const fn answer(values: SaeCommitValues) -> SaeOfferedCommit<'static> {
    SaeOfferedCommit {
        values,
        identifier: None,
        rejected_groups: &[],
    }
}

/// The groups that the access point names as rejected are the salt of the keyseed on both sides, in their order and
/// whatever their length (IEEE Std 802.11-2024, 12.4.5.4), and under zeros it would be another key.
#[test]
fn the_groups_that_an_access_point_names_are_the_keyseeds_salt() {
    let method = SaePwe::HashToElement;
    for groups in [&[20_u8, 0][..], &[21, 0, 20, 0], &[7; 100]] {
        let committed = committed(method, &mut Curve::new(None)).unwrap();
        let peer = access_point(method);
        let ours = *committed.values();
        let named = SaeOfferedCommit {
            values: peer.values(),
            identifier: None,
            rejected_groups: groups,
        };
        let claim = committed.offered(named, &mut software()).unwrap();
        let keys = keyed(&committed, claim, &mut Curve::new(None)).unwrap();
        let theirs = peer.process_behind(ours, groups).unwrap();
        assert_eq!(keys.pmk().as_bytes(), theirs.pmk().as_bytes());
        assert_eq!(
            keys.verify_peer_confirm(
                &theirs.own_confirm(1, &mut software()).done(),
                &mut software()
            ),
            Ok(1)
        );
        let zeros = peer.process(ours).unwrap();
        assert_ne!(keys.pmk().as_bytes(), zeros.pmk().as_bytes());
    }
}

/// The operations of the own Commit, and those of the keys.
fn sequence(method: SaePwe) -> (Vec<&'static str>, [&'static str; 4]) {
    let mut own = Vec::new();
    match method {
        SaePwe::HashToElement => own.push("multiply"),
        SaePwe::HuntingAndPecking => {
            own.extend([const { "decompress" }; 40]);
        }
    }
    own.push("multiply");
    (own, ["check", "multiply", "add", "multiply"])
}

#[test]
fn a_station_shares_its_keys_with_an_access_point_of_whole_points() {
    for method in METHODS {
        let (own, keys) = sequence(method);
        let mut curve = Curve::new(None);
        let committed = committed(method, &mut curve).unwrap();
        assert_eq!(curve.asked, own);
        let peer = access_point(method);
        let theirs = peer.process(*committed.values()).unwrap();
        let claim = committed
            .offered(answer(peer.values()), &mut software())
            .unwrap();
        let mut curve = Curve::new(None);
        let ours = keyed(&committed, claim, &mut curve).unwrap();
        assert_eq!(curve.asked, keys);
        assert_eq!(ours.pmk().as_bytes(), theirs.pmk().as_bytes());
        assert_eq!(ours.pmkid(), theirs.pmkid());
        assert_eq!(
            theirs.verify_peer_confirm(
                &ours.own_confirm(1, &mut software()).done(),
                &mut software()
            ),
            Ok(1)
        );
        assert_eq!(
            ours.verify_peer_confirm(
                &theirs.own_confirm(1, &mut software()).done(),
                &mut software()
            ),
            Ok(1)
        );
    }
}

#[test]
fn a_stop_at_each_operation_ends_the_exchange_and_nothing_is_asked_again() {
    for method in METHODS {
        let (own, keys) = sequence(method);
        for stop in 0..own.len() {
            let mut curve = Curve::new(Some(stop));
            assert_eq!(
                committed(method, &mut curve).err(),
                Some(SaeFailure::EngineStopped(StoppedEngine::Curve))
            );
            assert_eq!(curve.asked, own[..=stop]);
        }
        for stop in 0..keys.len() {
            let committed = committed(method, &mut Curve::new(None)).unwrap();
            let claim = committed
                .offered(answer(access_point(method).values()), &mut software())
                .unwrap();
            let mut curve = Curve::new(Some(stop));
            assert_eq!(
                keyed(&committed, claim, &mut curve).err(),
                Some(SaeFailure::EngineStopped(StoppedEngine::Curve))
            );
            assert_eq!(curve.asked, keys[..=stop]);
        }
    }
}

/// What the access point's Commit is, before an operation is asked for it.
#[test]
fn a_commit_out_of_range_is_refused_and_ones_own_is_known() {
    let committed = committed(SaePwe::HashToElement, &mut Curve::new(None)).unwrap();
    assert_eq!(
        committed
            .offered(answer(*committed.values()), &mut software())
            .err(),
        Some(SaeUnread::Refused(SaeError::Reflection))
    );
    let good = access_point(SaePwe::HashToElement).values();
    let own = *committed.values();
    for half in [
        SaeCommitValues {
            scalar: own.scalar,
            ..good
        },
        SaeCommitValues {
            element: own.element,
            ..good
        },
    ] {
        let refused = committed.offered(answer(half), &mut software()).err();
        assert_eq!(refused, Some(SaeUnread::Refused(SaeError::HalfReflected)));
    }
    for scalar in [[0; SAE_PRIME_LEN], [0xff; SAE_PRIME_LEN]] {
        assert_eq!(
            committed
                .offered(answer(SaeCommitValues { scalar, ..good }), &mut software())
                .err(),
            Some(SaeUnread::Refused(SaeError::InvalidScalar))
        );
    }
    let mut one = [0; SAE_PRIME_LEN];
    one[SAE_PRIME_LEN - 1] = 1;
    assert_eq!(
        committed
            .offered(
                answer(SaeCommitValues {
                    scalar: one,
                    ..good
                }),
                &mut software()
            )
            .err(),
        Some(SaeUnread::Refused(SaeError::InvalidScalar))
    );
    assert_eq!(
        committed
            .offered(
                answer(SaeCommitValues {
                    element: [0xff; SAE_ELEMENT_LEN],
                    ..good
                }),
                &mut software()
            )
            .err(),
        Some(SaeUnread::Refused(SaeError::InvalidElement))
    );
    // A point off the curve costs one check.
    let mut off = good;
    off.element[SAE_ELEMENT_LEN - 1] ^= 1;
    let claim = committed.offered(answer(off), &mut software()).unwrap();
    let mut curve = Curve::new(None);
    assert_eq!(
        keyed(&committed, claim, &mut curve).err(),
        Some(SaeFailure::PointOffCurve)
    );
    assert_eq!(curve.asked, ["check"]);
}

#[test]
fn a_source_without_numbers_makes_no_commit() {
    let credential = credential();
    let mut committing = SaeCommitting::new(
        &credential,
        SaePwe::HashToElement,
        (STATION, AP),
        &mut software(),
    )
    .unwrap();
    let completion = Curve::new(None).run(committing.operation(&credential).unwrap());
    assert_eq!(
        committing
            .completed(
                completion,
                &credential,
                (&mut software(), &mut Random(None))
            )
            .err(),
        Some(SaeFailure::NoRandom)
    );
}
