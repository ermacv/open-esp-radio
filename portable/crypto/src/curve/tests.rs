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

/// The exponents against p itself: 4 e = p + 1, and e = p - 2.
#[test]
fn the_exponents_are_of_the_prime() {
    let mut four_times = [0_u8; LEN];
    let mut carry = 0_u16;
    for (to, octet) in four_times.iter_mut().zip(Exponent::Root.octets()).rev() {
        let value = u16::from(octet) * 4 + carry;
        *to = value as u8;
        carry = value >> 8;
    }
    assert_eq!(carry, 0);
    let one = last([0; LEN], |_| 1);
    assert_eq!(subtract(&four_times, &one), (PRIME, 0));
    let two = last([0; LEN], |_| 2);
    assert_eq!(subtract(&PRIME, &two), (Exponent::Inverse.octets(), 0));
}

fn element(octet: u8) -> FieldElement {
    FieldElement::new(&[octet; LEN]).unwrap()
}

/// A step of each kind.
struct Times(Scalar, Point);
struct IsPoint(FieldElement, FieldElement);
struct Twice(Point);
struct Root(FieldElement);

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

impl Step for Root {
    type Kind = Power;
    type Lent<'a> = ();
    fn ask<'a, A>(&'a self, (): (), by: &A) -> Request<'a, A, Power> {
        Request::power(by, &self.0, Exponent::Root)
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
        Operation::Power { asked, .. } => asked.power(x),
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
    let root = Root(element(3));
    assert_eq!(answered(&root, Verdict::OnCurve).octets(), &[1; LEN]);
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
            Operation::Power { asked, .. } => asked.stopped(EngineStopped),
        };
        matches!(completion.answer(step), Err(EngineStopped))
    }
    assert!(stopped(&Times(
        Scalar::new(&[1; LEN]).unwrap(),
        Point::GENERATOR
    )));
    assert!(stopped(&IsPoint(element(3), element(4))));
    assert!(stopped(&Twice(Point::GENERATOR)));
    assert!(stopped(&Root(element(3))));
}

#[test]
fn operands_and_answers_erase_themselves() {
    fn wipes_on_drop<T: ZeroizeOnDrop>() {}
    wipes_on_drop::<Scalar>();
    wipes_on_drop::<FieldElement>();
    wipes_on_drop::<Point>();
    wipes_on_drop::<Held>();
    let mut point = Point::GENERATOR;
    point.zeroize();
    assert_eq!(point.x().octets(), &[0; LEN]);
    assert_eq!(point.y().octets(), &[0; LEN]);
}
