//! Compile-time declarations of the contexts that raise a signal.

use core::marker::PhantomData;

use oer_portable_machine_riscv::HartId;

use crate::{Entry, InterruptSource};

use super::SignalExecutor;

/// An interrupt table handler strictly above the receiving executor.
pub struct FromHandler<E>(PhantomData<E>);

mod sealed {
    pub trait Sealed {}
    impl<E: crate::Entry> Sealed for super::FromHandler<E> {}
    impl<A: super::Raisers, B: super::Raisers> Sealed for (A, B) {}
}

/// The declared raising contexts: a handler, or a pair of these.
/// Pairs can be nested when several contexts raise the same signal.
pub trait Raisers: sealed::Sealed {
    #[doc(hidden)]
    const CONTEXTS: Raising;
}

/// Const-only scheduling metadata for a signal's declared raisers.
#[doc(hidden)]
pub enum Raising {
    /// A handler, on this hart.
    Handler(HartId),
    Pair(&'static Raising, &'static Raising),
}

impl<E: Entry> Raisers for FromHandler<E> {
    const CONTEXTS: Raising = Raising::Handler(E::HART);
}

impl<A: Raisers, B: Raisers> Raisers for (A, B) {
    const CONTEXTS: Raising = Raising::Pair(&A::CONTEXTS, &B::CONTEXTS);
}

/// The hart executor `X`'s tasks run on, through its wake entry `E`: the entry must
/// name `X`'s own software interrupt.
pub(super) const fn executor_hart<X: SignalExecutor, E: Entry>() -> Result<HartId, &'static str>
where
    E::Part: InterruptSource,
{
    if !<E::Part as InterruptSource>::SOURCE.is(X::SOURCE) {
        return Err("an executor's entry must name its software interrupt");
    }
    Ok(E::HART)
}

impl Raising {
    /// Whether each raiser may raise a signal of an executor on `hart`. A
    /// handler is above every executor, which polls below the handlers.
    pub(super) const fn check(&self, hart: HartId) -> Result<(), &'static str> {
        match self {
            Self::Handler(from) => {
                if !from.is(hart) {
                    return Err("a signal and its raiser must share a hart");
                }
            }
            Self::Pair(a, b) => {
                if let Err(why) = a.check(hart) {
                    return Err(why);
                }
                return b.check(hart);
            }
        }
        Ok(())
    }
}
