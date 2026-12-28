use std::vec::Vec;

use oer_portable_crypto_contracts_engine::block::EngineStopped;

use super::super::whole::{SaePasswordToken, element_bytes, reduce_wide, sswu};
use super::*;
use crate::sae::computation::StoppedEngine;
use crate::test_engine::software;

/// An engine that stops at the operation `stop`, counted from zero, and
/// keeps the kinds it was asked for.
pub(in super::super) struct Curve {
    pub stop: Option<usize>,
    pub asked: Vec<&'static str>,
}

impl Curve {
    pub const fn new(stop: Option<usize>) -> Self {
        Self {
            stop,
            asked: Vec::new(),
        }
    }

    pub fn run<A>(&mut self, operation: Operation<'_, A>) -> Completion<A> {
        let stops = self.stop == Some(self.asked.len());
        self.asked.push(match &operation {
            Operation::Multiply { .. } => "multiply",
            Operation::Check { .. } => "check",
            Operation::Add { .. } => "add",
            Operation::Map { .. } => "map",
            Operation::Decompress { .. } => "decompress",
        });
        if !stops {
            return oer_portable_crypto_software_curve::run(operation);
        }
        match operation {
            Operation::Multiply { asked, .. } => asked.stopped(EngineStopped),
            Operation::Check { asked, .. } => asked.stopped(EngineStopped),
            Operation::Add { asked, .. } => asked.stopped(EngineStopped),
            Operation::Map { asked, .. } => asked.stopped(EngineStopped),
            Operation::Decompress { asked, .. } => asked.stopped(EngineStopped),
        }
    }
}

/// The operation `derivation` owes, computed on `curve`: one is out at a
/// time.
fn compute(derivation: &mut SaeTokenDerivation, curve: &mut Curve) -> Completion<TokenAsker> {
    let completion = curve.run(derivation.operation().expect("an operation is owed"));
    assert!(derivation.operation().is_none(), "one is out at a time");
    completion
}

/// The token of `ssid` and `password` on `curve`.
pub(in super::super) fn derive(
    ssid: &[u8],
    password: &[u8],
    identifier: Option<&[u8]>,
    curve: &mut Curve,
) -> Result<SaeNetworkToken, SaeFailure> {
    let password = SaePassword::new(password).unwrap();
    let mut derivation =
        SaeTokenDerivation::new(ssid, &password, identifier, &mut software()).unwrap();
    loop {
        let completion = compute(&mut derivation, curve);
        if let SaeTokenProgress::Derived(token) = derivation.completed(completion)? {
            return Ok(token);
        }
    }
}

/// The coordinates of `point`, x then y.
fn octets(point: &Point) -> Vec<u8> {
    [&point.x().octets()[..], point.y().octets()].concat()
}

const SEQUENCE: [&str; 3] = ["map", "map", "add"];

/// Against the derivation with whole points inside one step, for names, passwords and an identifier.
#[test]
fn a_token_is_the_one_of_whole_points_and_asks_the_same_of_every_password() {
    for (ssid, password, identifier) in [
        (
            &b"byteme"[..],
            &b"mekmitasdigoat"[..],
            Some(&b"psk4internet"[..]),
        ),
        (b"byteme", b"mekmitasdigoat", None),
        (b"a", b"1", None),
        (b"another network", &[0xff; 63], None),
    ] {
        let mut curve = Curve::new(None);
        let token = derive(ssid, password, identifier, &mut curve).unwrap();
        let station = SaePasswordToken::derive(ssid, password, identifier).unwrap();
        assert_eq!(
            octets(token.point()),
            element_bytes(&station.0.to_affine()).unwrap()
        );
        assert_eq!(curve.asked, SEQUENCE);
    }
}

#[test]
fn a_stop_at_any_operation_ends_the_derivation_and_another_one_begins_anew() {
    for stop in 0..SEQUENCE.len() {
        let mut curve = Curve::new(Some(stop));
        assert_eq!(
            derive(b"ssid", b"password", None, &mut curve).err(),
            Some(SaeFailure::EngineStopped(StoppedEngine::Curve))
        );
        // Nothing is asked again after the stop.
        assert_eq!(curve.asked, SEQUENCE[..=stop]);
    }
    assert!(derive(b"ssid", b"password", None, &mut Curve::new(None)).is_ok());
}

/// An ended derivation, with a token or by a stop, owes nothing.
#[test]
fn a_derivation_asks_nothing_after_its_end() {
    let password = SaePassword::new(b"password").unwrap();
    for stop in [None, Some(0), Some(1)] {
        let mut derivation =
            SaeTokenDerivation::new(b"ssid", &password, None, &mut software()).unwrap();
        let mut curve = Curve::new(stop);
        loop {
            let completion = compute(&mut derivation, &mut curve);
            if !matches!(
                derivation.completed(completion),
                Ok(SaeTokenProgress::Going)
            ) {
                break;
            }
        }
        assert!(derivation.operation().is_none());
    }
}

/// Against the map of whole points: the exceptional value, small ones and
/// the greatest, which is above p.
#[test]
fn the_map_of_any_value_is_the_one_of_whole_points() {
    let small = |value| {
        let mut octets = [0; MAP_LEN];
        octets[MAP_LEN - 1] = value;
        octets
    };
    for octets in (0..24).map(small).chain([[0xff; MAP_LEN]]) {
        let value = Value(Zeroizing::new(octets));
        let asked = value.ask((), &TokenAsker(())).into_operation();
        let point = oer_portable_crypto_software_curve::run(asked)
            .answer(&value)
            .unwrap();
        let expected: Option<p256::ProjectivePoint> = sswu(&reduce_wide(&octets).unwrap()).into();
        let expected = element_bytes(&expected.unwrap().to_affine()).unwrap();
        assert_eq!(self::octets(&point), expected);
    }
}

/// A completion that comes while no operation is out changes nothing: before
/// one is asked, and after the end.
#[test]
fn a_completion_that_nobody_waits_for_changes_nothing() {
    let password = SaePassword::new(b"password").unwrap();
    let foreign = || {
        let mut other =
            SaeTokenDerivation::new(b"other", &password, None, &mut software()).unwrap();
        oer_portable_crypto_software_curve::run(other.operation().unwrap())
    };
    let mut derivation =
        SaeTokenDerivation::new(b"network", &password, None, &mut software()).unwrap();
    let token = loop {
        // Nothing is asked yet: this answer is of nothing here.
        assert!(matches!(
            derivation.completed(foreign()),
            Ok(SaeTokenProgress::Going)
        ));
        let completion = oer_portable_crypto_software_curve::run(derivation.operation().unwrap());
        match derivation.completed(completion).unwrap() {
            SaeTokenProgress::Going => {}
            SaeTokenProgress::Derived(token) => break token,
        }
    };
    assert!(matches!(
        derivation.completed(foreign()),
        Ok(SaeTokenProgress::Going)
    ));
    assert!(derivation.operation().is_none());
    let mut alone = SaeTokenDerivation::new(b"network", &password, None, &mut software()).unwrap();
    let expected = loop {
        let completion = oer_portable_crypto_software_curve::run(alone.operation().unwrap());
        if let SaeTokenProgress::Derived(token) = alone.completed(completion).unwrap() {
            break token;
        }
    };
    assert_eq!(token.point().x().octets(), expected.point().x().octets());
}
