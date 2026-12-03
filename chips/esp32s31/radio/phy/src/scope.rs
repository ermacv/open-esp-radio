//! A level whose life is one call and whose stop does not wait: two
//! operations, its set-up and its take-down, run by one scope
//! ([`within`]). No procedure holds such a level's guard: the scope makes
//! it before the set-up's first write and its destructor is the take-down,
//! which runs exactly once on every way out (the body's end, the body's
//! failure, a set-up that failed in its middle). What the take-down
//! observed goes into a place the scope lent the guard, which the scope
//! reads after the guard has gone.
//!
//! A level that waits in its stop, or that an application holds between
//! its calls, is not of this kind.

use crate::fault::PhyFault;

/// A level of hardware run by [`within`]: what it borrows for the scope's
/// life, its set-up and its take-down.
pub(crate) trait Level {
    /// The level's writes. A fault ends the set-up where it happened; the
    /// take-down follows it all the same, so it writes known values only.
    fn set_up(&mut self) -> Result<(), PhyFault>;

    /// The level's stop: every write runs, without a wait but its bounded
    /// settles. The first fault it met, none when it met none; each one it
    /// met is in the record already, written at its site.
    fn take_down(&mut self) -> Option<PhyFault>;
}

/// The scope's guard: the level, and the place for what its take-down
/// observed.
struct Guard<'o, L: Level> {
    level: L,
    observed: &'o mut Option<PhyFault>,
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
pub(crate) fn within<L: Level, T>(
    level: L,
    body: impl FnOnce(&mut L) -> Result<T, PhyFault>,
) -> Result<T, PhyFault> {
    let mut observed = None;
    let answer = {
        // The guard before the set-up's first write.
        let mut guard = Guard {
            level,
            observed: &mut observed,
        };
        match guard.level.set_up() {
            Ok(()) => body(&mut guard.level),
            Err(fault) => Err(fault),
        }
    };
    match (answer, observed) {
        (Err(fault), _) | (Ok(_), Some(fault)) => Err(fault),
        (Ok(answer), None) => Ok(answer),
    }
}

#[cfg(test)]
mod tests;
