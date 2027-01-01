//! Unsigned numbers of exactly `WIDTH` bits, in five raw widths: a
//! protocol structure stores the narrowest that holds its field, a
//! register word the 32-bit one, an architectural register of the
//! machine's width (XLEN) the machine word. A number is made by its checked
//! constructor, a constant checked when it is built, a conversion that
//! loses nothing, or the cut of a field out of a word by its geometry:
//! none keeps the low bits of any value.
//!
//! A field's geometry is the convention of both carriers, a register
//! word and the octets of a frame: its bits counted from the least
//! significant, `START` the lowest, `WIDTH` of them, checked where it is
//! monomorphized.

/// A value wider than its field.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ValueError<T> {
    /// The refused value.
    pub value: T,
    /// The field's width in bits.
    pub width: u32,
}

macro_rules! number {
    ($(#[$meta:meta])* $name:ident, $raw:ty) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
        #[repr(transparent)]
        pub struct $name<const WIDTH: u32>($raw);

        impl<const WIDTH: u32> Default for $name<WIDTH> {
            fn default() -> Self {
                Self::ZERO
            }
        }

        impl<const WIDTH: u32> $name<WIDTH> {
            /// The largest value of the width.
            pub const MAX: $raw = const {
                if !(WIDTH >= 1 && WIDTH <= <$raw>::BITS) {
                    panic!("a number is 1 to its raw type's bits wide");
                }
                <$raw>::MAX.wrapping_shr(<$raw>::BITS.wrapping_sub(WIDTH))
            };

            /// Zero.
            pub const ZERO: Self = Self::constant::<0>();

            /// Every bit of the width one: the largest value.
            pub const ONES: Self = Self(Self::MAX);

            /// The value `value`, if it fits `WIDTH` bits.
            #[optimize(speed)] pub const fn new(value: $raw) -> Result<Self, ValueError<$raw>> {
                if value <= Self::MAX {
                    Ok(Self(value))
                } else {
                    Err(ValueError {
                        value,
                        width: WIDTH,
                    })
                }
            }

            /// The value `V`, checked at compile time.
            pub const fn constant<const V: $raw>() -> Self {
                const {
                    if !(V <= Self::MAX) {
                        panic!("the value fits the width");
                    }
                };
                Self(V)
            }

            /// The value.
            pub const fn get(self) -> $raw {
                self.0
            }

            /// The same value as a number of the wider width `NEW`.
            pub const fn widen<const NEW: u32>(self) -> $name<NEW> {
                const {
                    if !(NEW >= WIDTH && NEW <= <$raw>::BITS) {
                        panic!("the new width holds the old one");
                    }
                };
                $name(self.0)
            }

            /// The field of `WIDTH` bits at `START` of `word`: shifted down,
            /// then masked, as a register's literal accessor reads it.
            #[inline]
            #[optimize(speed)] pub const fn field<const START: u32>(word: $raw) -> Self {
                const {
                    if !(START as u64 + WIDTH as u64 <= <$raw>::BITS as u64) {
                        panic!("the field lies in the word");
                    }
                };
                Self(word.wrapping_shr(START) & Self::MAX)
            }

            /// `word` with this value at `START`: the field's bits cleared
            /// by its mask, then the value placed, every other bit kept.
            #[inline]
            #[optimize(speed)] pub const fn place<const START: u32>(self, word: $raw) -> $raw {
                const {
                    if !(START as u64 + WIDTH as u64 <= <$raw>::BITS as u64) {
                        panic!("the field lies in the word");
                    }
                };
                (word & !Self::MAX.wrapping_shl(START)) | self.0.wrapping_shl(START)
            }
        }

        impl<const WIDTH: u32> From<$name<WIDTH>> for $raw {
            fn from(number: $name<WIDTH>) -> Self {
                number.0
            }
        }
    };
}

number!(
    /// A number of exactly `WIDTH` bits, stored in a byte.
    U8,
    u8
);
number!(
    /// A number of exactly `WIDTH` bits, stored in a halfword.
    U16,
    u16
);
number!(
    /// A number of exactly `WIDTH` bits, stored in a word: a register's
    /// field.
    U32,
    u32
);
number!(
    /// A number of exactly `WIDTH` bits, stored in a doubleword.
    U64,
    u64
);
number!(
    /// A number of exactly `WIDTH` bits, stored in a machine word: a field
    /// of an architectural register as wide as the machine (XLEN).
    Usize,
    usize
);

impl<const WIDTH: u32> U64<WIDTH> {
    /// The value in 32 bits. It is lossless: a width of at most 32 bits is
    /// checked when `WIDTH` is chosen.
    pub const fn to_u32(self) -> u32 {
        const {
            if WIDTH > u32::BITS {
                panic!("the number fits 32 bits");
            }
        };
        // `self.0` has `WIDTH <= 32` bits: the low four octets are all of it.
        let [.., a, b, c, d] = self.0.to_be_bytes();
        u32::from_be_bytes([a, b, c, d])
    }
}

/// The cut of a field out of a wider raw word into a narrower number: the
/// field's `WIDTH` bits at `START`, checked where it is monomorphized to lie
/// in the word and to fit the narrower raw type. The masked value fits it,
/// so the narrowing through the word's octets loses nothing.
macro_rules! cut {
    ($name:ident, $raw:ty, $method:ident, $wide:ty, [$($kept:ident),+]) => {
        impl<const WIDTH: u32> $name<WIDTH> {
            /// The field of `WIDTH` bits at `START` of the wider `word`.
            #[inline]
            pub const fn $method<const START: u32>(word: $wide) -> Self {
                const {
                    if !(START as u64 + WIDTH as u64 <= <$wide>::BITS as u64) {
                        panic!("the field lies in the word");
                    }
                    if !(WIDTH >= 1 && WIDTH <= <$raw>::BITS) {
                        panic!("the field fits the narrower raw type");
                    }
                };
                let wide = word.wrapping_shr(START) & <$wide>::MAX.wrapping_shr(<$wide>::BITS.wrapping_sub(WIDTH));
                // `wide` has at most `WIDTH` bits, all in the low octets
                // the pattern keeps.
                let [$($kept),+, ..] = wide.to_le_bytes();
                Self(<$raw>::from_le_bytes([$($kept),+]))
            }
        }
    };
}

cut!(U8, u8, field_u16, u16, [b0]);
cut!(U8, u8, field_u32, u32, [b0]);
cut!(U8, u8, field_u64, u64, [b0]);
cut!(U8, u8, field_usize, usize, [b0]);
cut!(U16, u16, field_u32, u32, [b0, b1]);
cut!(U16, u16, field_u64, u64, [b0, b1]);
cut!(U16, u16, field_usize, usize, [b0, b1]);
cut!(U32, u32, field_u64, u64, [b0, b1, b2, b3]);
cut!(U32, u32, field_usize, usize, [b0, b1, b2, b3]);

impl<const WIDTH: u32> U32<WIDTH> {
    /// The value in 16 bits. It is lossless: a width of at most 16 bits is
    /// checked where it is monomorphized.
    #[inline]
    #[optimize(speed)] pub const fn to_u16(self) -> u16 {
        U16::<WIDTH>::field_u32::<0>(self.0).get()
    }

    /// The value in 8 bits. It is lossless: a width of at most 8 bits is
    /// checked where it is monomorphized.
    #[inline]
    pub const fn to_u8(self) -> u8 {
        U8::<WIDTH>::field_u32::<0>(self.0).get()
    }
}

impl<const WIDTH: u32> U32<WIDTH> {
    /// The value as its low `LOW` bits and its high `HIGH` bits, the
    /// two fields one number is written to: `LOW + HIGH` is the
    /// width, checked where it is monomorphized, so no bit is lost.
    pub const fn split<const LOW: u32, const HIGH: u32>(self) -> (U32<LOW>, U32<HIGH>) {
        const {
            if LOW == 0 || HIGH == 0 || LOW as u64 + HIGH as u64 != WIDTH as u64 {
                panic!("the two parts are the whole value");
            }
        };
        (
            U32::<LOW>::field::<0>(self.0),
            U32::<HIGH>::field::<LOW>(self.0),
        )
    }

    /// `SCALE · index + BIAS`: a constant times a bounded number plus a
    /// constant, whose largest value the width holds, checked where it is
    /// monomorphized. A width too narrow refuses to build.
    pub const fn affine<const SCALE: u32, const BIAS: u32, const COUNT: usize>(
        index: crate::Index<COUNT>,
    ) -> Self {
        const {
            if COUNT == 0 || COUNT as u64 > 1_u64 << 32 {
                panic!("an index type has a number and its numbers are 32-bit");
            }
            let largest = (COUNT as u64 - 1) * SCALE as u64 + BIAS as u64;
            if largest > Self::MAX as u64 {
                panic!("the width holds the largest value");
            }
        };
        // The sum fits by the check above.
        Self(index.to_u32().wrapping_mul(SCALE).wrapping_add(BIAS))
    }

    /// The little-endian bytes `bytes` as one value: `8 · N` bits, which
    /// the width holds, checked where it is monomorphized.
    pub fn from_le_bytes<const N: usize>(bytes: [u8; N]) -> Self {
        const {
            if N == 0 || N > 4 || (N as u64) * 8 > WIDTH as u64 {
                panic!("the width holds every byte");
            }
        };
        let mut word = [0_u8; 4];
        for (to, from) in word.iter_mut().zip(bytes) {
            *to = from;
        }
        Self(u32::from_le_bytes(word))
    }
}

/// A byte into a number of at least eight bits: every value fits, so the
/// conversion loses nothing. A narrower width refuses to build.
impl<const WIDTH: u32> From<u8> for U32<WIDTH> {
    #[optimize(speed)] fn from(value: u8) -> Self {
        const {
            if !(WIDTH >= 8 && WIDTH <= 32) {
                panic!("a byte fits a width of 8 to 32 bits");
            }
        };
        Self(u32::from(value))
    }
}

/// A halfword into a number of at least sixteen bits: every value fits. A
/// narrower width refuses to build.
impl<const WIDTH: u32> From<u16> for U32<WIDTH> {
    fn from(value: u16) -> Self {
        const {
            if !(WIDTH >= 16 && WIDTH <= 32) {
                panic!("a halfword fits a width of 16 to 32 bits");
            }
        };
        Self(u32::from(value))
    }
}

/// An index below `COUNT` into a number that holds every index: `COUNT` is
/// at most `2^WIDTH`. A width too narrow for the array refuses to build.
impl<const COUNT: usize, const WIDTH: u32> From<crate::Index<COUNT>> for U32<WIDTH> {
    fn from(index: crate::Index<COUNT>) -> Self {
        const {
            if !(WIDTH >= 1 && WIDTH <= 32) {
                panic!("a number is 1 to 32 bits wide");
            }
            if !(COUNT as u64 <= 1_u64 << WIDTH) {
                panic!("the width holds every index of the array");
            }
        };
        Self(index.to_u32())
    }
}

/// A length of at most `MAX` into a field that holds every such length:
/// `MAX` is at most the width's largest value. A width too narrow for the
/// maximum refuses to build.
///
/// ```compile_fail,E0080
/// // A length up to 16 does not fit four bits.
/// let _ = oer_portable_values_bounded::bits::U16::<4>::from(oer_portable_values_bounded::Length::<16>::ZERO);
/// ```
impl<const MAX: usize, const WIDTH: u32> From<crate::Length<MAX>> for U16<WIDTH> {
    fn from(length: crate::Length<MAX>) -> Self {
        const {
            if !(MAX <= Self::MAX as usize) {
                panic!("the width holds every length up to the maximum");
            }
        };
        // `length <= MAX <= Self::MAX <= u16::MAX`: the low halfword is the
        // whole value.
        let [.., high, low] = length.get().to_be_bytes();
        Self(u16::from_be_bytes([high, low]))
    }
}

/// Width, value and geometry are checked during monomorphization.
///
/// ```compile_fail
/// let _ = oer_portable_values_bounded::bits::U8::<4>::constant::<16>();
/// ```
/// ```compile_fail
/// let _ = oer_portable_values_bounded::bits::U8::<0>::new(0);
/// ```
/// ```compile_fail
/// let _ = oer_portable_values_bounded::bits::U8::<9>::constant::<0>();
/// ```
/// ```compile_fail,E0599
/// // No constructor cuts a number to a width.
/// let _ = oer_portable_values_bounded::bits::U8::<4>::from_low_bits(0);
/// ```
/// ```compile_fail
/// let _ = oer_portable_values_bounded::bits::U16::<12>::ZERO.widen::<8>();
/// ```
/// ```compile_fail
/// let _ = oer_portable_values_bounded::bits::U64::<33>::ZERO.to_u32();
/// ```
/// ```compile_fail
/// // A field of four bits at 29 leaves the word.
/// let _ = oer_portable_values_bounded::bits::U32::<4>::field::<29>(0);
/// ```
/// ```compile_fail
/// let _ = oer_portable_values_bounded::bits::U8::<4>::ZERO.place::<5>(0);
/// ```
/// ```compile_fail
/// let _ = oer_portable_values_bounded::bits::U32::<5>::ZERO.split::<2, 2>();
/// ```
/// ```compile_fail
/// // A field of nine bits does not fit a byte.
/// let _ = oer_portable_values_bounded::bits::U8::<9>::field_u32::<0>(0);
/// ```
/// ```compile_fail
/// // A field of eight bits at 60 leaves the doubleword.
/// let _ = oer_portable_values_bounded::bits::U8::<8>::field_u64::<60>(0);
/// ```
/// ```compile_fail
/// // A number of seventeen bits does not fit a halfword.
/// let _ = oer_portable_values_bounded::bits::U32::<17>::ZERO.to_u16();
/// ```
/// ```compile_fail
/// let _ = oer_portable_values_bounded::bits::U32::<9>::ZERO.to_u8();
/// ```
///
/// A conversion that loses nothing refuses to build where the number does
/// not hold every value: a byte into four bits, a halfword into twelve, an
/// index of five into two bits, a scaled index past the width and two
/// bytes into twelve bits.
///
/// ```compile_fail,E0080
/// let field: oer_portable_values_bounded::bits::U32<4> = oer_portable_values_bounded::bits::U32::from(0xff_u8);
/// # let _ = field;
/// ```
/// ```compile_fail,E0080
/// let field: oer_portable_values_bounded::bits::U32<12> = oer_portable_values_bounded::bits::U32::from(0xffff_u16);
/// # let _ = field;
/// ```
/// ```compile_fail,E0080
/// use oer_portable_values_bounded::Index;
/// let field: oer_portable_values_bounded::bits::U32<2> =
///     oer_portable_values_bounded::bits::U32::from(Index::<5>::constant::<4>());
/// # let _ = field;
/// ```
/// ```compile_fail,E0080
/// use oer_portable_values_bounded::Index;
/// let field: oer_portable_values_bounded::bits::U32<4> =
///     oer_portable_values_bounded::bits::U32::affine::<3, 1, 8>(Index::constant::<7>());
/// # let _ = field;
/// ```
/// ```compile_fail,E0080
/// let field: oer_portable_values_bounded::bits::U32<12> =
///     oer_portable_values_bounded::bits::U32::from_le_bytes([1, 2]);
/// # let _ = field;
/// ```
#[cfg(doctest)]
pub struct InvalidNumbers;

#[cfg(test)]
mod tests;
