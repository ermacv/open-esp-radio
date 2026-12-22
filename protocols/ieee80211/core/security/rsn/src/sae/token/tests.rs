use std::vec::Vec;

use oer_portable_crypto::block::EngineStopped;

use super::super::whole::{SaePasswordToken, element_bytes, sswu};
use super::*;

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
            Operation::Power {
                exponent: Exponent::Root,
                ..
            } => "root",
            Operation::Power {
                exponent: Exponent::Inverse,
                ..
            } => "inverse",
        });
        if !stops {
            return oer_portable_curve_software::run(operation);
        }
        match operation {
            Operation::Multiply { asked, .. } => asked.stopped(EngineStopped),
            Operation::Check { asked, .. } => asked.stopped(EngineStopped),
            Operation::Add { asked, .. } => asked.stopped(EngineStopped),
            Operation::Power { asked, .. } => asked.stopped(EngineStopped),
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
    let mut derivation = SaeTokenDerivation::new(ssid, &password, identifier);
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

const SEQUENCE: [&str; 9] = [
    "inverse", "root", "root", "check", "inverse", "root", "root", "check", "add",
];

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
            Some(SaeFailure::EngineStopped)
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
    for stop in [None, Some(0), Some(4)] {
        let mut derivation = SaeTokenDerivation::new(b"ssid", &password, None);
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

/// The map's exceptional value, whose number to invert is zero, and values
/// whose first candidate has a root and has none.
#[test]
fn the_map_of_any_value_is_the_one_of_whole_points() {
    let map = |u: FieldElement| {
        let engine = |base: FieldElement, exponent| {
            let base = operand(&base);
            let asker = TokenAsker(());
            let run = |operation| oer_portable_curve_software::run(operation);
            let power = match exponent {
                Exponent::Inverse => {
                    let step = Inverse(base);
                    run(step.ask((), &asker).into_operation()).answer(&step)
                }
                Exponent::Root => {
                    let step = Root(base);
                    run(step.ask((), &asker).into_operation()).answer(&step)
                }
            };
            field(&power.unwrap())
        };
        let candidates = Candidates::new(&u, &engine(to_invert(&u), Exponent::Inverse));
        let y1 = engine(candidates.gx1, Exponent::Root);
        let y2 = engine(candidates.gx2, Exponent::Root);
        candidates.select(&u, &y1, &y2)
    };
    for value in 0..24 {
        let u = FieldElement::from_u64(value);
        let (x, y) = map(u);
        let expected: Option<p256::ProjectivePoint> = sswu(&u).into();
        let expected = element_bytes(&expected.unwrap().to_affine()).unwrap();
        assert_eq!([x.to_bytes(), y.to_bytes()].concat(), expected, "{value}");
    }
}

/// A completion that comes while no operation is out changes nothing: before
/// one is asked, and after the end.
#[test]
fn a_completion_that_nobody_waits_for_changes_nothing() {
    let password = SaePassword::new(b"password").unwrap();
    let foreign = || {
        let mut other = SaeTokenDerivation::new(b"other", &password, None);
        oer_portable_curve_software::run(other.operation().unwrap())
    };
    let mut derivation = SaeTokenDerivation::new(b"network", &password, None);
    let token = loop {
        // Nothing is asked yet: this answer is of nothing here.
        assert!(matches!(
            derivation.completed(foreign()),
            Ok(SaeTokenProgress::Going)
        ));
        let completion = oer_portable_curve_software::run(derivation.operation().unwrap());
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
    let mut alone = SaeTokenDerivation::new(b"network", &password, None);
    let expected = loop {
        let completion = oer_portable_curve_software::run(alone.operation().unwrap());
        if let SaeTokenProgress::Derived(token) = alone.completed(completion).unwrap() {
            break token;
        }
    };
    assert_eq!(token.point().x().octets(), expected.point().x().octets());
}
