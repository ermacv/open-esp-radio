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

/// Every maker gives its own kind, and any of them may end in a stop.
#[test]
fn a_completion_is_the_answer_of_the_operation_it_was_made_from() {
    let scalar = Scalar::new(&[1; LEN]).unwrap();
    let (x, y) = (element(3), element(4));
    let generator = Point::GENERATOR;
    let ask = || {
        [
            Operation::multiply(&Asker, &scalar, &generator),
            Operation::check(&Asker, &x, &y),
            Operation::add(&Asker, &generator, &generator),
            Operation::power(&Asker, &x, Exponent::Root),
        ]
    };
    let answers = ask().map(|operation| {
        match operation {
            Operation::Multiply { asked, .. } => asked.product(element(1), element(2)),
            Operation::Check { asked, .. } => asked.verdict(Verdict::OnCurve),
            Operation::Add { asked, .. } => asked.sum(None),
            Operation::Power { asked, .. } => asked.power(element(5)),
        }
        .into_answer()
    });
    let [
        Ok(Answer::Product(product)),
        // The checked point has the coordinates that were asked about.
        Ok(Answer::Checked(Some(checked))),
        Ok(Answer::Sum(None)),
        Ok(Answer::Power(power)),
    ] = answers
    else {
        panic!("each answer is of its operation's kind");
    };
    assert_eq!(product.x().octets(), &[1; LEN]);
    assert_eq!(product.y().octets(), &[2; LEN]);
    assert_eq!(checked.x().octets(), x.octets());
    assert_eq!(checked.y().octets(), y.octets());
    assert_eq!(power.octets(), &[5; LEN]);
    for operation in ask() {
        let stopped = match operation {
            Operation::Multiply { asked, .. } => asked.stopped(EngineStopped),
            Operation::Check { asked, .. } => asked.stopped(EngineStopped),
            Operation::Add { asked, .. } => asked.stopped(EngineStopped),
            Operation::Power { asked, .. } => asked.stopped(EngineStopped),
        };
        assert!(matches!(stopped.into_answer(), Err(EngineStopped)));
    }
    let Operation::Check { asked, .. } = Operation::check(&Asker, &x, &y) else {
        panic!("a check is one");
    };
    assert!(matches!(
        asked.verdict(Verdict::Off).into_answer(),
        Ok(Answer::Checked(None))
    ));
}

#[test]
fn operands_and_answers_erase_themselves() {
    fn wipes_on_drop<T: ZeroizeOnDrop>() {}
    wipes_on_drop::<Scalar>();
    wipes_on_drop::<FieldElement>();
    wipes_on_drop::<Point>();
    let mut point = Point::GENERATOR;
    point.zeroize();
    assert_eq!(point.x().octets(), &[0; LEN]);
    assert_eq!(point.y().octets(), &[0; LEN]);
}
