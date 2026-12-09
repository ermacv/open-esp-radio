//! The registers an encoding names: an integer register and a float
//! register, each one of 32, made only from the encoding.
use core::fmt;
use oer_portable_bounded::Index;
use oer_portable_bounded::bits::U8;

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
            /// names. The field is below 32, so its residue by 32 is
            /// itself.
            pub(crate) fn field<const AT: u32>(word: u32) -> Self {
                Self(Index::residue(usize::from(U8::<5>::field_u32::<AT>(word).get())))
            }

            /// The register a compressed form's three-bit field at bit
            /// `AT` names.
            pub(crate) fn prime<const AT: u32>(word: u32) -> Self {
                Self(prime::<AT>(word))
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
