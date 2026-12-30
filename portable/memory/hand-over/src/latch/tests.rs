extern crate std;

use super::*;
use std::boxed::Box;

/// A set of three facts, as a driver's would be.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Facts(u32);

impl LatchSet for Facts {
    fn word(self) -> u32 {
        self.0
    }
    fn of_word(word: u32) -> Self {
        Self(word & 0b111)
    }
}

fn latch() -> (LatchRaise<'static, Facts>, LatchTake<'static, Facts>) {
    Box::leak(Box::new(Latch::new())).split()
}

#[test]
fn a_take_holds_every_raise_since_the_last_take_and_empties_the_latch() {
    let (raise, mut take) = latch();
    assert_eq!(take.take(), Facts(0), "nothing raised");
    raise.raise(Facts(0b001));
    raise.raise(Facts(0b100));
    raise.raise(Facts(0b001));
    assert_eq!(take.take(), Facts(0b101), "the union of the raises");
    assert_eq!(take.take(), Facts(0), "the take emptied it");
    raise.raise(Facts(0b010));
    assert_eq!(
        take.take(),
        Facts(0b010),
        "a raise after a take is the next take's"
    );
}

#[test]
fn each_latch_of_a_table_has_its_own_ends() {
    let latches = Box::leak(Box::new([Latch::new(), Latch::new()]));
    let ([first, second], [mut of_first, mut of_second]) = Latch::split_each(latches);
    first.raise(Facts(0b001));
    second.raise(Facts(0b010));
    assert_eq!(of_first.take(), Facts(0b001));
    assert_eq!(of_second.take(), Facts(0b010));
}

/// A second pair of ends begins as the first: what the pair before it raised and nobody took is forgotten.
#[test]
fn a_second_split_begins_with_nothing_raised() {
    let mut one = Latch::new();
    let mut table = [Latch::new(), Latch::new()];
    for _ in 0..2 {
        let (raise, mut take) = one.split();
        let (raises, mut takes) = Latch::split_each(&mut table);
        assert_eq!(take.take(), Facts(0));
        assert!(takes.iter_mut().all(|take| take.take() == Facts(0)));
        raise.raise(Facts(0b001));
        assert_eq!(take.take(), Facts(0b001));
        // Left for nobody.
        raise.raise(Facts(0b010));
        raises.iter().for_each(|raise| raise.raise(Facts(0b100)));
    }
}

#[test]
fn a_raiser_on_another_thread_loses_no_fact_to_the_reader() {
    let (raise, mut take) = latch();
    let raiser = std::thread::spawn(move || {
        for round in 0..30_000_u32 {
            raise.raise(Facts(1 << (round % 3)));
        }
    });
    let mut seen = Facts(0);
    while !raiser.is_finished() {
        seen = Facts(seen.0 | take.take().0);
    }
    raiser.join().expect("the raiser ends");
    seen = Facts(seen.0 | take.take().0);
    assert_eq!(seen, Facts(0b111));
}

oer_portable_values_bounded::members! {
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum Cause {
        Receive,
        Transmit,
    }
}

/// A latch of an enum's set takes and gives the set itself: the raises'
/// union, and nothing after the take.
#[test]
fn a_latch_of_a_set_gives_the_union_of_its_raises() {
    let (raise, mut take) = Box::leak(Box::new(Latch::new())).split();
    raise.raise(Cause::Transmit.set());
    raise.raise(Cause::Receive.set());
    assert_eq!(
        take.take(),
        Cause::Receive.set().union(Cause::Transmit.set())
    );
    assert_eq!(take.take(), oer_portable_values_bounded::Set::EMPTY);
}
