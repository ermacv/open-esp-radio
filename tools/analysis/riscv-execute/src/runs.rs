//! The extensions a machine runs, beside the base it always runs.

use oer_tools_analysis_riscv_decode::{Extension, Extensions};

/// An extension this machine implements: only these can enter a [`Runs`],
/// so a set holding one it does not implement does not compile.
///
/// ```compile_fail
/// use oer_tools_analysis_riscv_decode::Extension;
/// use oer_tools_analysis_riscv_execute::Runs;
/// // The A extension is decoded, but this machine does not run it.
/// const RUNS: Runs = Runs::base().with(Extension::A);
/// ```
pub trait Implemented: Copy + sealed::Sealed {
    /// The decoder's member of the extension.
    const EXTENSION: Extension;
}

mod sealed {
    pub trait Sealed {}
    impl Sealed for super::M {}
    impl Sealed for super::C {}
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

/// The set a machine runs: the RV32I base and the implemented extensions
/// it was built with, as a const item at its caller,
/// `const RUNS: Runs = Runs::base().with(M).with(C);`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Runs(Extensions);

impl Runs {
    /// The RV32I base alone.
    pub const fn base() -> Self {
        Self(Extensions::EMPTY)
    }

    /// This set and `extension`.
    #[must_use]
    pub const fn with<E: Implemented>(self, _extension: E) -> Self {
        Self(self.0.union(E::EXTENSION.set()))
    }

    /// The decoder's set: exactly these extensions.
    pub(crate) const fn extensions(self) -> Extensions {
        self.0
    }
}
