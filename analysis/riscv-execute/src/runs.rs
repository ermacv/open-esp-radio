//! The extensions a machine runs, beside the base it always runs.

use oer_analysis_riscv_decode::{Extension, Extensions};

/// An extension this machine implements: only these can enter a [`Runs`],
/// so a set holding one it does not implement does not compile.
///
/// ```compile_fail
/// use oer_analysis_riscv_decode::Extension;
/// use oer_analysis_riscv_execute::Runs;
/// // The Zcmt extension is decoded, but this machine does not run it.
/// const RUNS: Runs = Runs::base().with(Extension::Zcmt);
/// ```
pub trait Implemented: Copy + sealed::Sealed {
    /// The decoder's member of the extension.
    const EXTENSION: Extension;
}

mod sealed {
    pub trait Sealed {}
    impl Sealed for super::M {}
    impl Sealed for super::C {}
    impl Sealed for super::A {}
    impl Sealed for super::F {}
    impl Sealed for super::Zba {}
    impl Sealed for super::Zbb {}
    impl Sealed for super::Zbs {}
    impl Sealed for super::Zcb {}
    impl Sealed for super::Zcmp {}
    impl Sealed for super::Zicsr {}
    impl Sealed for super::Zifencei {}
}

/// The M extension: integer multiplication and division (`m.rs`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct M;

impl Implemented for M {
    const EXTENSION: Extension = Extension::M;
}

/// The C extension: 16-bit forms of the base's and M's instructions. It
/// has no semantics of its own: the decoder gives the operation each form
/// encodes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct C;

impl Implemented for C {
    const EXTENSION: Extension = Extension::C;
}

/// The A extension: atomics: a reservation of one word, held by one hart, and the read-modify-writes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct A;

impl Implemented for A {
    const EXTENSION: Extension = Extension::A;
}

/// The F extension in part: `flw`, `fsw`, `fcvt.s.w`, `fsub.s`, `fdiv.s` and `flt.s`, rounded to
/// nearest, ties to even. Every other operation and rounding stops the run by its name.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct F;

impl Implemented for F {
    const EXTENSION: Extension = Extension::F;
}

/// The Zba extension: address computations.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Zba;

impl Implemented for Zba {
    const EXTENSION: Extension = Extension::Zba;
}

/// The Zbb extension: basic bit manipulation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Zbb;

impl Implemented for Zbb {
    const EXTENSION: Extension = Extension::Zbb;
}

/// The Zbs extension: single-bit operations.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Zbs;

impl Implemented for Zbs {
    const EXTENSION: Extension = Extension::Zbs;
}

/// The Zcb extension: 16-bit forms of other extensions.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Zcb;

impl Implemented for Zcb {
    const EXTENSION: Extension = Extension::Zcb;
}

/// The Zcmp extension: stack forms: a list of registers stored or loaded, and `sp` moved.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Zcmp;

impl Implemented for Zcmp {
    const EXTENSION: Extension = Extension::Zcmp;
}

/// The Zicsr extension: accesses of the control registers, which are the bus's.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Zicsr;

impl Implemented for Zicsr {
    const EXTENSION: Extension = Extension::Zicsr;
}

/// The Zifencei extension: `fence.i`, which changes nothing: a fetch sees every store.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Zifencei;

impl Implemented for Zifencei {
    const EXTENSION: Extension = Extension::Zifencei;
}

/// The set a machine runs: the RV32I base and the implemented extensions
/// it was built with, as a const item at its caller,
/// `const RUNS: Runs = Runs::base().with(M).with(C);`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Runs {
    extensions: Extensions,
    misaligned: Misaligned,
}

/// What the machine does with a load or a store of a half or a word off its alignment, which the
/// ISA leaves to the execution environment.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Misaligned {
    /// It stops.
    Stops,
    /// It gives what the octets there are.
    Runs,
}

impl Runs {
    /// The RV32I base alone, which stops at a misaligned access.
    pub const fn base() -> Self {
        Self {
            extensions: Extensions::EMPTY,
            misaligned: Misaligned::Stops,
        }
    }

    /// This set and `extension`.
    #[must_use]
    pub const fn with<E: Implemented>(self, _extension: E) -> Self {
        Self {
            extensions: self.extensions.union(E::EXTENSION.set()),
            misaligned: self.misaligned,
        }
    }

    /// This set, of a hart that loads and stores misaligned halves and words of its memory. An
    /// address of the bus is reached at its own width all the same, and so is an atomic's.
    #[must_use]
    pub const fn with_misaligned(self) -> Self {
        Self {
            misaligned: Misaligned::Runs,
            ..self
        }
    }

    /// The decoder's set: exactly these extensions.
    pub(crate) const fn extensions(self) -> Extensions {
        self.extensions
    }

    pub(crate) const fn misaligned(self) -> Misaligned {
        self.misaligned
    }
}
