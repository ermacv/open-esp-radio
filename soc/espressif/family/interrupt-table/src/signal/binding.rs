//! Compile-time declarations of the contexts that raise a signal.

use core::marker::PhantomData;

use crate::{Entry, InterruptSource, SourceNumber};

use super::SignalExecutor;

/// An interrupt table handler strictly above the receiving executor.
pub struct FromHandler<E>(PhantomData<E>);

/// A task of the receiving executor `X` itself, whose wake entry is `E`. It
/// cannot preempt that executor's round: its facts are
/// serviced by the next round, which the raise pends.
pub struct FromOwnTask<X, E>(PhantomData<(X, E)>);

mod sealed {
    pub trait Sealed {}
    impl<E: crate::Entry> Sealed for super::FromHandler<E> {}
    impl<X: super::SignalExecutor, E: crate::Entry> Sealed for super::FromOwnTask<X, E> where
        E::Part: crate::InterruptSource
    {
    }
    impl<A: super::Raisers, B: super::Raisers> Sealed for (A, B) {}
}

/// The declared raising contexts: a handler, a task, or a pair of these.
/// Pairs can be nested when several contexts raise the same signal.
pub trait Raisers: sealed::Sealed {
    #[doc(hidden)]
    const CONTEXTS: Raising;
}

/// Const-only scheduling metadata for a signal's declared raisers.
#[doc(hidden)]
pub enum Raising {
    /// A handler, on this hart.
    Handler(u8),
    /// A task of the executor of this source.
    OwnTask(SourceNumber),
    Pair(&'static Raising, &'static Raising),
}

impl<E: Entry> Raisers for FromHandler<E> {
    const CONTEXTS: Raising = Raising::Handler(E::HART);
}

impl<X: SignalExecutor, E: Entry> Raisers for FromOwnTask<X, E>
where
    E::Part: InterruptSource,
{
    const CONTEXTS: Raising = match executor_hart::<X, E>() {
        Ok(_) => Raising::OwnTask(X::SOURCE),
        Err(why) => panic!("{}", why),
    };
}

impl<A: Raisers, B: Raisers> Raisers for (A, B) {
    const CONTEXTS: Raising = Raising::Pair(&A::CONTEXTS, &B::CONTEXTS);
}

/// The hart executor `X`'s tasks run on, through its wake entry `E`: the entry must
/// name `X`'s own software interrupt.
pub(super) const fn executor_hart<X: SignalExecutor, E: Entry>() -> Result<u8, &'static str>
where
    E::Part: InterruptSource,
{
    if !<E::Part as InterruptSource>::SOURCE.is(X::SOURCE) {
        return Err("an executor's entry must name its software interrupt");
    }
    Ok(E::HART)
}

impl Raising {
    /// Whether each raiser may raise a signal of the executor of `source` on `hart`. A
    /// handler is above every executor, which polls below the handlers.
    pub(super) const fn check(&self, hart: u8, source: SourceNumber) -> Result<(), &'static str> {
        match self {
            Self::Handler(from) => {
                if *from != hart {
                    return Err("a signal and its raiser must share a hart");
                }
            }
            Self::OwnTask(own) => {
                if !own.is(source) {
                    return Err("an own-task raiser must be a task of its receiving executor");
                }
            }
            Self::Pair(a, b) => {
                if let Err(why) = a.check(hart, source) {
                    return Err(why);
                }
                return b.check(hart, source);
            }
        }
        Ok(())
    }
}
