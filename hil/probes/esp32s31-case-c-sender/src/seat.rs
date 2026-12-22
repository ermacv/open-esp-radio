//! A descriptor's seat as one word: the probe's own format between the
//! receive keeper's task and the probe's, where the report crosses as words.

use oer_hil_services_radio_pair::Seat;
use oer_portable_values_bounded::bits::U32;

/// A seat's kind, at bit 0 of its word: the probe's own format between the
/// keeper's task and the probe's.
const OTHER: U32<2> = U32::constant::<0>();
const ARMED: U32<2> = U32::constant::<1>();
const DONE: U32<2> = U32::constant::<2>();

/// A seat as one word: its kind at bit 0, a done seat's length at bit 2.
pub(crate) fn seat_word(seat: Seat) -> u32 {
    match seat {
        Seat::Other => OTHER.place::<0>(0),
        Seat::Armed => ARMED.place::<0>(0),
        Seat::Done { length } => U32::<16>::from(length).place::<2>(DONE.place::<0>(0)),
    }
}

/// The seat a word of [`seat_word`] holds.
pub(crate) fn seat_of_word(word: u32) -> Seat {
    let kind = U32::<2>::field::<0>(word);
    if kind == DONE {
        // A sixteen-bit field holds a halfword: the conversion keeps it. The
        // refusal arm goes with the lossless narrowing of tasks/639.
        match u16::try_from(U32::<16>::field::<2>(word).get()) {
            Ok(length) => Seat::Done { length },
            Err(_) => Seat::Other,
        }
    } else if kind == ARMED {
        Seat::Armed
    } else {
        Seat::Other
    }
}

#[cfg(test)]
mod tests {
    use super::{Seat, seat_of_word, seat_word};

    #[test]
    fn a_seat_comes_back_from_its_word() {
        for seat in [
            Seat::Other,
            Seat::Armed,
            Seat::Done { length: 0 },
            Seat::Done { length: 268 },
            Seat::Done { length: u16::MAX },
        ] {
            assert_eq!(seat_of_word(seat_word(seat)), seat, "{seat:?}");
        }
    }

    #[test]
    fn the_kinds_and_the_length_lie_apart() {
        assert_eq!(seat_word(Seat::Other), 0);
        assert_eq!(seat_word(Seat::Armed), 1);
        assert_eq!(seat_word(Seat::Done { length: 1 }), 2 | 1 << 2);
        // A word of no kind the format names reads as another seat.
        assert_eq!(seat_of_word(3), Seat::Other);
    }
}
