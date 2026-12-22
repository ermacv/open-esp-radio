//! The registers an encoding names: an integer register and a float
//! register, each one of 32, made only from the encoding.
use core::fmt;
use oer_portable_values_bounded::bits::{U8, U32};
use oer_portable_values_bounded::{Index, IndexError};

/// The register a compressed form's three-bit field at bit `AT` names:
/// the eighth to the fifteenth, of either file.
fn prime<const AT: u32>(word: u32) -> Index<32> {
    match U8::<3>::field_u32::<AT>(word).get() {
        0 => Index::constant::<8>(),
        1 => Index::constant::<9>(),
        2 => Index::constant::<10>(),
        3 => Index::constant::<11>(),
        4 => Index::constant::<12>(),
        5 => Index::constant::<13>(),
        6 => Index::constant::<14>(),
        _ => Index::constant::<15>(),
    }
}

macro_rules! register {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(Index<32>);

        impl $name {
            /// Register `N`, checked by the build: a number of 32 or more
            /// does not compile.
            pub const fn constant<const N: usize>() -> Self {
                Self(Index::constant::<N>())
            }

            /// The register the five-bit field of `word` at bit `AT`
            /// names: every value of five bits is one of the 32.
            pub(crate) const fn field<const AT: u32>(word: u32) -> Self {
                Self(Index::of_number(U32::<5>::field::<AT>(word)))
            }

            /// The register a compressed form's three-bit field at bit
            /// `AT` names.
            pub(crate) fn prime<const AT: u32>(word: u32) -> Self {
                Self(prime::<AT>(word))
            }

            /// The register a record or a file names by `number`.
            ///
            /// # Errors
            ///
            /// The number is 32 or more: no register has it.
            pub fn of_number(number: u8) -> Result<Self, IndexError> {
                Index::new(usize::from(number)).map(Self)
            }

            /// The number, as the index into a table of 32 registers.
            pub const fn get(self) -> usize {
                self.0.get()
            }

            /// The number, 0 to 31.
            pub const fn number(self) -> u8 {
                self.0.to_u8()
            }

            /// Every register, from 0 up.
            pub fn every() -> [Self; 32] {
                Index::every().map(Self)
            }
        }

        /// The bare number, as a register field's `u8` printed: the
        /// decoder's golden digests of `Debug` hold across the type.
        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::Debug::fmt(&self.number(), f)
            }
        }
    };
}

register! {
    /// An integer register, `x0` to `x31`.
    Reg
}

register! {
    /// A float register, `f0` to `f31`.
    FReg
}

impl Reg {
    pub const ZERO: Self = Self::constant::<0>();
    pub const RA: Self = Self::constant::<1>();
    pub const SP: Self = Self::constant::<2>();
    pub const T0: Self = Self::constant::<5>();
    pub const A0: Self = Self::constant::<10>();
    pub const A1: Self = Self::constant::<11>();
    pub const A2: Self = Self::constant::<12>();
    pub const A3: Self = Self::constant::<13>();
}

#[cfg(test)]
impl Reg {
    /// Integer register `number` in a test, which states its number as data.
    pub(crate) fn x(number: u8) -> Self {
        Self::every()[usize::from(number)]
    }
}

#[cfg(test)]
impl FReg {
    /// Float register `number` in a test.
    pub(crate) fn f(number: u8) -> Self {
        Self::every()[usize::from(number)]
    }
}

const ABI: [&str; 32] = [
    "zero", "ra", "sp", "gp", "tp", "t0", "t1", "t2", "s0", "s1", "a0", "a1", "a2", "a3", "a4",
    "a5", "a6", "a7", "s2", "s3", "s4", "s5", "s6", "s7", "s8", "s9", "s10", "s11", "t3", "t4",
    "t5", "t6",
];

/// The ABI name of integer register `register` (`x0`..`x31`).
pub fn register_name(register: Reg) -> &'static str {
    ABI[register.get()]
}

#[cfg(test)]
mod number_tests {
    use super::*;

    #[test]
    fn a_number_names_a_register_below_32_and_no_other() {
        assert_eq!(Reg::of_number(0), Ok(Reg::ZERO));
        assert_eq!(Reg::of_number(10), Ok(Reg::A0));
        assert_eq!(Reg::of_number(31).map(Reg::number), Ok(31));
        assert_eq!(
            Reg::of_number(32),
            Err(IndexError {
                index: 32,
                count: 32
            })
        );
        assert_eq!(FReg::of_number(31).map(FReg::number), Ok(31));
        assert!(FReg::of_number(32).is_err());
    }
}
