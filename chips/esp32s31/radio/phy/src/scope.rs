//! A level whose life is one call and whose stop does not wait: two
//! operations, its set-up and its take-down, run by one scope
//! ([`within`]). No procedure holds such a level's guard: the scope makes
//! it before the set-up's first write and its destructor is the take-down,
//! which runs exactly once on every way out (the body's end, the body's
//! failure, a set-up that failed in its middle). What the take-down
//! observed goes into a place the scope lent the guard, which the scope
//! reads after the guard has gone.
//!
//! A level whose body waits (a timer's settle inside it) and whose stop
//! does not is run the same way by [`within_waiting`]: its guard lives in
//! the future, so a future let go takes the level down too.
//!
//! A level that waits in its stop, or that an application holds between
//! its calls, is not of this kind.

/// A level of hardware run by [`within`]: what it borrows for the scope's
/// life, its set-up and its take-down.
pub trait Level {
    /// What its set-up can meet: [`crate::fault::PhyFault`] where its
    /// writes wait, [`core::convert::Infallible`] where they are plain.
    type SetUpFault;

    /// What its take-down can meet: [`crate::fault::PhyFault`] where its
    /// writes wait, [`core::convert::Infallible`] where they are plain.
    type TakeDownFault;

    /// The level's writes. A fault ends the set-up where it happened; the
    /// take-down follows it all the same, so it writes known values only.
    fn set_up(&mut self) -> Result<(), Self::SetUpFault>;

    /// The level's stop: every write runs, without a wait but its bounded
    /// settles. The first fault it met, `Ok` when it met none; each one it
    /// met is in the record already, written at its site.
    fn take_down(&mut self) -> Result<(), Self::TakeDownFault>;
}

/// The scope's guard: the level, and the place for what its take-down
/// observed.
struct Guard<'o, L: Level> {
    level: L,
    observed: &'o mut Result<(), L::TakeDownFault>,
}

impl<L: Level> Drop for Guard<'_, L> {
    fn drop(&mut self) {
        *self.observed = self.level.take_down();
    }
}

/// `level` set up for `body` and taken down once on every way out, in the
/// reverse of a nesting's set-up when scopes nest. The answer: the
/// set-up's fault; else the body's; else the take-down's; else the body's
/// answer.
pub fn within<L: Level, T, E: From<L::SetUpFault> + From<L::TakeDownFault>>(
    level: L,
    body: impl FnOnce(&mut L) -> Result<T, E>,
) -> Result<T, E> {
    let mut observed = Ok(());
    let answer = {
        // The guard before the set-up's first write.
        let mut guard = Guard {
            level,
            observed: &mut observed,
        };
        match guard.level.set_up() {
            Ok(()) => body(&mut guard.level),
            Err(fault) => Err(E::from(fault)),
        }
    };
    match (answer, observed) {
        (Err(error), _) => Err(error),
        (Ok(_), Err(fault)) => Err(E::from(fault)),
        (Ok(answer), Ok(())) => Ok(answer),
    }
}

/// `level` set up for `body`, which may wait, and taken down once on every
/// way out: the body's end, its failure, a set-up that failed in its
/// middle, and the future let go, whose guard's destructor is the
/// take-down. The take-down itself does not wait. The answer, as
/// [`within`]'s: the set-up's fault; else the body's; else the
/// take-down's; else the body's answer.
pub(crate) async fn within_waiting<L: Level, T, E: From<L::SetUpFault> + From<L::TakeDownFault>>(
    level: L,
    body: impl AsyncFnOnce(&mut L) -> Result<T, E>,
) -> Result<T, E> {
    let mut observed = Ok(());
    let answer = {
        // The guard before the set-up's first write.
        let mut guard = Guard {
            level,
            observed: &mut observed,
        };
        match guard.level.set_up() {
            Ok(()) => body(&mut guard.level).await,
            Err(fault) => Err(E::from(fault)),
        }
    };
    match (answer, observed) {
        (Err(error), _) => Err(error),
        (Ok(_), Err(fault)) => Err(E::from(fault)),
        (Ok(answer), Ok(())) => Ok(answer),
    }
}

#[cfg(test)]
mod tests;
