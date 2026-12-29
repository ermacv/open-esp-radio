//! A clock that a block asks for, by its role `R`, and the proof that it runs.
//!
//! The clock's switch is a field in a word of another block, whose owner alone writes it. The block
//! switches no clock on and does not say that it is on: it names the roles that it needs, and asks
//! for a value that shows each ([`ClockedBy`]).

use crate::Placement;

/// A placement whose clock of the role `R` runs as long as a value of `C` exists. The owner of the
/// clock's word makes such a value, and says here of which instance it is the proof.
///
/// ```
/// use oer_portable_machine_mmio::{At, ClockedBy, Instance, Placement};
/// /// The role that the block names.
/// enum Bus {}
/// struct Engine;
/// impl Instance for Engine { const BASE: usize = 0x2000_0000; const BYTES: usize = 0x1000; }
/// /// What the clock's owner makes when it has switched the clock on.
/// struct Running(());
/// impl ClockedBy<Bus, Running> for At<Engine> {}
/// fn reached<P: ClockedBy<Bus, C>, C>(_clock: &C) {}
/// reached::<At<Engine>, _>(&Running(()));
/// ```
///
/// Another value shows nothing of it:
///
/// ```compile_fail,E0277
/// # use oer_portable_machine_mmio::{At, ClockedBy, Instance, Placement};
/// # enum Bus {}
/// # struct Engine;
/// # impl Instance for Engine { const BASE: usize = 0x2000_0000; const BYTES: usize = 0x1000; }
/// # struct Running(());
/// # impl ClockedBy<Bus, Running> for At<Engine> {}
/// # fn reached<P: ClockedBy<Bus, C>, C>(_clock: &C) {}
/// reached::<At<Engine>, _>(&());
/// ```
pub trait ClockedBy<R, C>: Placement {}
