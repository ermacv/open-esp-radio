//! The line that holds a block in its reset, by its role `R`.
//!
//! The line is a field in a word of another block. The word's owner lends it as a type
//! of its own, and the block's instance says which type that is ([`Resets`]). So the
//! block's own code pulses its reset, and asks through its place for its own line
//! ([`ResetBy`]): no other line fits, whoever names it.

use crate::{Instance, Placement};

/// A lent line that holds a block in its reset of the role `R`. Each operation is one
/// read-modify-write that keeps what else the word holds.
pub trait ResetLine<R> {
    /// Hold the block in its reset.
    fn assert(&self);
    /// Let the block go.
    fn release(&self);
}

/// An instance whose reset of the role `R` a line holds: `Line` is that line's one type.
pub trait Resets<R>: Instance {
    /// The line, lent for `'a`.
    type Line<'a>: ResetLine<R>;
}

/// A placement whose reset of the role `R` the line `L` holds: at an instance its own
/// ([`Resets::Line`]), over a test's memory any, which the test names.
///
/// ```
/// use oer_portable_machine_mmio::{At, Instance, ResetBy, ResetLine, Resets};
/// enum Whole {}
/// struct Engine;
/// struct EngineLine;
/// impl ResetLine<Whole> for EngineLine {
///     fn assert(&self) {}
///     fn release(&self) {}
/// }
/// impl Instance for Engine { const BASE: usize = 0x2000_0000; const BYTES: usize = 0x1000; }
/// impl Resets<Whole> for Engine { type Line<'a> = EngineLine; }
/// fn takes<L, P: ResetBy<Whole, L>>() {}
/// takes::<EngineLine, At<Engine>>();
/// ```
///
/// Another line is not the instance's, whoever names it:
///
/// ```compile_fail,E0271
/// # use oer_portable_machine_mmio::{At, Instance, ResetBy, ResetLine, Resets};
/// # enum Whole {}
/// # struct Engine;
/// # struct EngineLine;
/// # impl ResetLine<Whole> for EngineLine {
/// #     fn assert(&self) {}
/// #     fn release(&self) {}
/// # }
/// # impl Instance for Engine { const BASE: usize = 0x2000_0000; const BYTES: usize = 0x1000; }
/// # impl Resets<Whole> for Engine { type Line<'a> = EngineLine; }
/// # fn takes<L, P: ResetBy<Whole, L>>() {}
/// struct Mine;
/// impl ResetLine<Whole> for Mine {
///     fn assert(&self) {}
///     fn release(&self) {}
/// }
/// takes::<Mine, At<Engine>>();
/// ```
///
/// and nobody adds one to it:
///
/// ```compile_fail,E0271
/// # use oer_portable_machine_mmio::{At, Instance, ResetBy, ResetLine, Resets};
/// # enum Whole {}
/// # struct Engine;
/// # struct EngineLine;
/// # impl ResetLine<Whole> for EngineLine {
/// #     fn assert(&self) {}
/// #     fn release(&self) {}
/// # }
/// # impl Instance for Engine { const BASE: usize = 0x2000_0000; const BYTES: usize = 0x1000; }
/// # impl Resets<Whole> for Engine { type Line<'a> = EngineLine; }
/// struct Mine;
/// impl ResetBy<Whole, Mine> for At<Engine> {}
/// ```
pub trait ResetBy<R, L>: Placement + held::Held<R, L> {}
impl<R, L, P: Placement + held::Held<R, L>> ResetBy<R, L> for P {}

/// Whose line holds a placement is said here alone, as [`Reaches`](crate::Reaches)'s
/// memory is.
mod held {
    use super::Resets;
    use crate::{At, Host};

    pub trait Held<R, L> {}
    impl<'a, R, I: Resets<R>> Held<R, I::Line<'a>> for At<I> {}
    impl<R, L> Held<R, L> for Host<'_> {}
    impl<R, L, P: Held<R, L>> Held<R, L> for crate::On<'_, P> {}
    #[cfg(any(test, feature = "test-support"))]
    impl<R, L, H: crate::hook::Hook, I: crate::Instance> Held<R, L> for crate::hook::Hooked<'_, H, I> {}
}
