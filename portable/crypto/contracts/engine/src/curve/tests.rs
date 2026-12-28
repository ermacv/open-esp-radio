use super::*;

struct Asker;

/// `value` changed by `change` in its last octet.
fn last(mut value: [u8; LEN], change: impl Fn(u8) -> u8) -> [u8; LEN] {
    value[LEN - 1] = change(value[LEN - 1]);
    value
}

#[test]
fn a_scalar_is_one_to_n_minus_one_and_an_element_is_below_p() {
    let one = last([0; LEN], |_| 1);
    for (octets, scalar, element) in [
        ([0; LEN], false, true),
        (one, true, true),
        (last(ORDER, |octet| octet - 1), true, true),
        (ORDER, false, true),
        (last(ORDER, |octet| octet + 1), false, true),
        // p is above n: the first octets differ first in the seventh.
        (last(PRIME, |octet| octet - 1), false, true),
        (PRIME, false, false),
        ([0xff; LEN], false, false),
    ] {
        assert_eq!(Scalar::new(&octets).is_some(), scalar, "{octets:02x?}");
        assert_eq!(
            FieldElement::new(&octets).is_some(),
            element,
            "{octets:02x?}"
        );
    }
    assert_eq!(Scalar::new(&one).unwrap().octets(), &one);
}

#[test]
fn a_reduced_number_is_itself_below_p_and_less_p_from_p_on() {
    let one = last([0; LEN], |_| 1);
    let below = last(PRIME, |octet| octet - 1);
    for (octets, expected) in [
        ([0; LEN], [0; LEN]),
        (one, one),
        (below, below),
        (PRIME, [0; LEN]),
        ([0xff; LEN], subtract(&[0xff; LEN], &PRIME).0),
    ] {
        assert_eq!(FieldElement::reduced(&octets).octets(), &expected);
    }
}

/// Each borrow runs through every octet above it.
#[test]
fn a_subtraction_borrows_through_every_octet() {
    let zero = [0; LEN];
    let one = last(zero, |_| 1);
    assert_eq!(subtract(&zero, &one), ([0xff; LEN], 1));
    assert_eq!(subtract(&one, &one), (zero, 0));
    let mut high = zero;
    high[0] = 1;
    let mut expected = [0xff; LEN];
    expected[0] = 0;
    assert_eq!(subtract(&high, &one), (expected, 0));
    // A borrow into an octet that is equal on both sides borrows again.
    let mut left = zero;
    left[30] = 5;
    let mut right = left;
    right[31] = 1;
    let (difference, borrow) = subtract(&left, &right);
    assert_eq!((difference, borrow), ([0xff; LEN], 1));
}

#[test]
fn a_negated_point_has_the_same_x_and_negates_back() {
    let negated = Point::GENERATOR.negated();
    assert_eq!(negated.x().octets(), Point::GENERATOR.x().octets());
    assert_ne!(negated.y().octets(), Point::GENERATOR.y().octets());
    assert!(FieldElement::new(negated.y().octets()).is_some());
    // y + (p - y) is p.
    let (sum, _) = subtract(&PRIME, negated.y().octets());
    assert_eq!(&sum, Point::GENERATOR.y().octets());
}

/// The remainder of a sum by both ways it can pass the modulus: over it, and
/// over 2^256.
#[test]
fn a_sum_modulo_n_and_a_hash_modulo_n_less_one_take_the_modulus_off_once() {
    let of = |octets: &[u8; LEN]| Scalar::new(octets).unwrap();
    let small = |value| last([0; LEN], |_| value);
    let less = |by: u8| last(ORDER, |octet| octet - by);
    for (first, second, expected) in [
        (small(1), small(2), small(3)),
        (less(1), small(1), small(0)),
        (less(2), small(1), less(1)),
        (less(1), small(3), small(2)),
        // Above 2^256.
        (less(1), less(1), less(2)),
    ] {
        assert_eq!(of(&first).sum(&of(&second)), expected);
    }
    for (hash, expected) in [
        (small(0), small(1)),
        (small(7), small(8)),
        (less(2), less(1)),
        (less(1), small(1)),
        (ORDER, small(2)),
        (
            [0xff; LEN],
            sum(&subtract(&[0xff; LEN], &less(1)).0, &small(1)).0,
        ),
    ] {
        let scalar = Scalar::of_hash(&hash);
        assert_eq!(scalar.octets(), &expected);
        assert!(Scalar::new(scalar.octets()).is_some());
    }
}

#[test]
fn a_sum_and_a_difference_modulo_p_are_below_p() {
    let of = |octets: [u8; LEN]| FieldElement::new(&octets).unwrap();
    let small = |value| of(last([0; LEN], |_| value));
    let less = |by: u8| of(last(PRIME, |octet| octet - by));
    for (first, second, sum, difference) in [
        (small(2), small(1), small(3), small(1)),
        (small(1), small(2), small(3), less(1)),
        (less(1), small(1), small(0), less(2)),
        (less(1), less(1), less(2), small(0)),
        (small(0), less(1), less(1), small(1)),
    ] {
        assert_eq!(first.plus(&second).octets(), sum.octets());
        assert_eq!(first.minus(&second).octets(), difference.octets());
    }
}

/// Of several, one after another, the first point is kept, and none becomes
/// none again.
#[test]
fn a_candidate_keeps_the_first_point_of_several() {
    let of = |octet, is_point| Candidate {
        x: element(octet),
        y: element(octet + 1),
        is_point,
    };
    let mut found = Candidate::NONE;
    assert!(found.point().is_none());
    found.or(&of(1, Mask::NO));
    assert!(found.point().is_none());
    found.or(&of(3, Mask::YES));
    found.or(&of(5, Mask::YES));
    found.or(&of(7, Mask::NO));
    let point = found.point().unwrap();
    assert_eq!(coordinates(&point), ([3; LEN], [4; LEN]));
}

#[test]
fn two_numbers_are_equal_in_every_octet() {
    let zero = [0; LEN];
    assert!(Mask::equal(&zero, &zero).is_yes());
    for at in 0..LEN {
        for bit in 0..8 {
            let mut other = zero;
            other[at] = 1 << bit;
            assert!(!Mask::equal(&zero, &other).is_yes());
        }
    }
}

fn element(octet: u8) -> FieldElement {
    FieldElement::new(&[octet; LEN]).unwrap()
}

/// A step of each kind.
struct Times(Scalar, Point);
struct IsPoint(FieldElement, FieldElement);
struct Twice(Point);
struct Mapped([u8; MAP_LEN]);
struct Of([u8; LEN], Parity);

impl Step for Times {
    type Kind = Multiply;
    type Lent<'a> = ();
    fn ask<'a, A>(&'a self, (): (), by: &A) -> Request<'a, A, Multiply> {
        Request::multiply(by, &self.0, &self.1)
    }
}

impl Step for IsPoint {
    type Kind = Check;
    type Lent<'a> = ();
    fn ask<'a, A>(&'a self, (): (), by: &A) -> Request<'a, A, Check> {
        Request::check(by, &self.0, &self.1)
    }
}

impl Step for Twice {
    type Kind = Add;
    type Lent<'a> = ();
    fn ask<'a, A>(&'a self, (): (), by: &A) -> Request<'a, A, Add> {
        Request::add(by, &self.0, &self.0)
    }
}

impl Step for Mapped {
    type Kind = Map;
    type Lent<'a> = ();
    fn ask<'a, A>(&'a self, (): (), by: &A) -> Request<'a, A, Map> {
        Request::map(by, &self.0)
    }
}

impl Step for Of {
    type Kind = Decompress;
    type Lent<'a> = ();
    fn ask<'a, A>(&'a self, (): (), by: &A) -> Request<'a, A, Decompress> {
        Request::decompress(by, &self.0, &self.1)
    }
}

/// An engine that answers what a test says, whatever the operands.
fn engine(operation: Operation<'_, Asker>, verdict: Verdict) -> Completion<Asker> {
    let (x, y) = (element(1), element(2));
    match operation {
        Operation::Multiply { asked, .. } => asked.product(x, y),
        Operation::Check { asked, .. } => asked.verdict(verdict),
        Operation::Add { asked, .. } => asked.sum(match verdict {
            Verdict::OnCurve => Some((x, y)),
            Verdict::Off => None,
        }),
        Operation::Map { asked, .. } => asked.mapped(&Point { x, y }),
        Operation::Decompress { asked, .. } => asked.decompressed(match verdict {
            Verdict::OnCurve => Candidate {
                x,
                y,
                is_point: Mask::YES,
            },
            Verdict::Off => Candidate::NONE,
        }),
    }
}

fn answered<'s, S>(step: &'s S, verdict: Verdict) -> <S::Kind as Kind>::Answer
where
    S: Step<Lent<'s> = ()>,
{
    match engine(step.ask((), &Asker).into_operation(), verdict).answer(step) {
        Ok(answer) => answer,
        Err(EngineStopped) => panic!("this engine does not stop"),
    }
}

fn coordinates(point: &Point) -> ([u8; LEN], [u8; LEN]) {
    (*point.x().octets(), *point.y().octets())
}

/// Each kind's answer is read from where its maker laid it, and a verdict
/// against the coordinates or a sum of infinity is no point.
#[test]
fn a_step_is_answered_by_its_own_kind() {
    let times = Times(Scalar::new(&[1; LEN]).unwrap(), Point::GENERATOR);
    let of_engine = ([1; LEN], [2; LEN]);
    assert_eq!(coordinates(&answered(&times, Verdict::OnCurve)), of_engine);
    let twice = Twice(Point::GENERATOR);
    let sum = answered(&twice, Verdict::OnCurve).unwrap();
    assert_eq!(coordinates(&sum), of_engine);
    assert!(answered(&twice, Verdict::Off).is_none());
    let mapped = Mapped([3; MAP_LEN]);
    assert_eq!(coordinates(&answered(&mapped, Verdict::OnCurve)), of_engine);
    let of = Of([3; LEN], Parity::of(&[1; LEN]));
    let found = answered(&of, Verdict::OnCurve).point().unwrap();
    assert_eq!(coordinates(&found), of_engine);
    assert!(answered(&of, Verdict::Off).point().is_none());
    // The checked point has the coordinates that were asked about.
    let is_point = IsPoint(element(3), element(4));
    let point = answered(&is_point, Verdict::OnCurve).unwrap();
    assert_eq!(coordinates(&point), ([3; LEN], [4; LEN]));
    assert!(answered(&is_point, Verdict::Off).is_none());
}

/// Any operation may end in the engine's stop, which its step reads.
#[test]
fn a_stop_is_no_answer_of_any_kind() {
    fn stopped<'s, S>(step: &'s S) -> bool
    where
        S: Step<Lent<'s> = ()>,
    {
        let completion = match step.ask((), &Asker).into_operation() {
            Operation::Multiply { asked, .. } => asked.stopped(EngineStopped),
            Operation::Check { asked, .. } => asked.stopped(EngineStopped),
            Operation::Add { asked, .. } => asked.stopped(EngineStopped),
            Operation::Map { asked, .. } => asked.stopped(EngineStopped),
            Operation::Decompress { asked, .. } => asked.stopped(EngineStopped),
        };
        matches!(completion.answer(step), Err(EngineStopped))
    }
    assert!(stopped(&Times(
        Scalar::new(&[1; LEN]).unwrap(),
        Point::GENERATOR
    )));
    assert!(stopped(&IsPoint(element(3), element(4))));
    assert!(stopped(&Twice(Point::GENERATOR)));
    assert!(stopped(&Mapped([3; MAP_LEN])));
    assert!(stopped(&Of([3; LEN], Parity::of(&[1; LEN]))));
}

#[test]
fn operands_and_answers_erase_themselves() {
    fn wipes_on_drop<T: ZeroizeOnDrop>() {}
    wipes_on_drop::<Scalar>();
    wipes_on_drop::<FieldElement>();
    wipes_on_drop::<Point>();
    wipes_on_drop::<Candidate>();
    wipes_on_drop::<Parity>();
    let mut point = Point::GENERATOR;
    point.zeroize();
    assert_eq!(point.x().octets(), &[0; LEN]);
    assert_eq!(point.y().octets(), &[0; LEN]);
}

/// What each kind of operation is asked with, and what its answer is made of, crosses whole.
#[test]
fn a_question_asks_what_its_operation_asked_and_answers_its_asker() {
    let scalar = Scalar::new(&last([0; LEN], |_| 7)).unwrap();
    let element = |number| FieldElement::new(&last([0; LEN], |_| number)).unwrap();
    let points = [(1, 2), (3, 4)].map(|(x, y)| Point {
        x: element(x),
        y: element(y),
    });
    let [first, second] = &points;
    let same = |one: &Point, other: &Point| {
        one.x.octets() == other.x.octets() && one.y.octets() == other.y.octets()
    };

    let asked = Request::multiply(&Asker, &scalar, first).into_operation();
    let question = Question::of(asked);
    let Operation::Multiply {
        scalar: factor,
        point,
        asked,
    } = question.operation()
    else {
        panic!("a product");
    };
    assert!(factor.octets() == scalar.octets() && same(point, first));
    let ended = asked.product(element(5), element(6));
    let point = Multiply::read(question.answered(ended).end.ok().unwrap());
    assert!(point.x.octets() == element(5).octets() && point.y.octets() == element(6).octets());

    let (x, y) = (element(8), element(9));
    let question = Question::of(Request::check(&Asker, &x, &y).into_operation());
    let Operation::Check { x: a, y: b, asked } = question.operation() else {
        panic!("a check");
    };
    assert!(a.octets() == x.octets() && b.octets() == y.octets());
    let ended = asked.verdict(Verdict::Off);
    assert!(Check::read(question.answered(ended).end.ok().unwrap()).is_none());

    let question = Question::of(Request::add(&Asker, first, second).into_operation());
    let Operation::Add {
        first: a,
        second: b,
        ..
    } = question.operation()
    else {
        panic!("a sum");
    };
    assert!(same(a, first) && same(b, second));

    let value = [0x5a; MAP_LEN];
    let question = Question::of(Request::map(&Asker, &value).into_operation());
    assert!(matches!(question.operation(), Operation::Map { value: of, .. } if *of == value));

    let (x, odd) = ([0xa5; LEN], Parity(1));
    let question = Question::of(Request::decompress(&Asker, &x, &odd).into_operation());
    assert!(
        matches!(question.operation(), Operation::Decompress { x: of, y, .. } if *of == x && y.0 == 1)
    );
    assert!(question.stopped().end.is_err());
}
