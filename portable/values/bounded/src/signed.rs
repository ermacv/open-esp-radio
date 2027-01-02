//! A number that is written as its sign and its magnitude.

use crate::bits::U32;

/// A signed number as a word has it that keeps the sign in a bit of its own beside a magnitude of `WIDTH` bits. It has two
/// zeros, and both are the number 0.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SignMagnitude<const WIDTH: u32> {
    /// The sign's bit is clear.
    Plus(U32<WIDTH>),
    /// It is set.
    Minus(U32<WIDTH>),
}

impl<const WIDTH: u32> SignMagnitude<WIDTH> {
    /// The number. It is lossless: a magnitude of at most 31 bits is checked where it is monomorphized.
    pub const fn value(self) -> i32 {
        const {
            if WIDTH > 31 {
                panic!("a magnitude of more than 31 bits has no i32");
            }
        }
        match self {
            Self::Plus(magnitude) => magnitude.get().cast_signed(),
            Self::Minus(magnitude) => magnitude.get().cast_signed().wrapping_neg(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_has_the_sign_it_was_written_with() {
        let most = U32::constant::<15>();
        assert_eq!(SignMagnitude::<4>::Plus(most).value(), 15);
        assert_eq!(SignMagnitude::<4>::Minus(most).value(), -15);
        assert_eq!(SignMagnitude::<4>::Minus(U32::constant::<0>()).value(), 0);
        let widest = U32::constant::<{ i32::MAX as u32 }>();
        assert_eq!(SignMagnitude::<31>::Minus(widest).value(), -i32::MAX);
    }
}
