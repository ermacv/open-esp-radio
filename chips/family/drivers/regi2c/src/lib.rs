//! Chip-neutral parallel writes on the analog register bus of the Espressif
//! PHY.
//!
//! The PHY reaches its analog blocks (PLLs, bias, regulators, the RF front
//! end) through byte registers behind an analog I2C master with two hosts.
//! [`ParallelTransition`] is the vendor's `phy_i2c_paral_write_num`: it names
//! the next host-map step, pair or idle wait and accepts its completion,
//! without touching the bus.
//!
//! This crate performs no MMIO and holds no delay or deadline; those belong
//! to the executor that drives the transition.

#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

use oer_chips_family_registers_analog_i2c::Host;

/// A completion the transition cannot accept.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransitionError {
    /// The completed pair has no representable successor index.
    IndexExhausted { index: usize },
}

/// The next step of a parallel write sequence.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ParallelAction<Pair> {
    /// Install the parallel host map.
    SelectParallelMap,
    /// Publish both commands of `pair`.
    StartPair(Pair),
    /// Wait until `host` is idle.
    AwaitIdle(Host),
    /// Restore the normal host map.
    RestoreMap,
    /// The sequence completed.
    Complete,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ParallelPhase {
    Select,
    Start(usize),
    Await(usize, Host),
    Done,
}

/// `phy_i2c_paral_write_num` between a parallel host map and its
/// restoration: for each pair, publish both commands, then wait for the first
/// host idle and the second host idle.
#[derive(Clone, Copy, Debug)]
pub struct ParallelTransition<Pairs> {
    pairs: Pairs,
    phase: ParallelPhase,
}

impl<Pairs> ParallelTransition<Pairs> {
    /// The sequence of the pairs `pairs(0)`, `pairs(1)`, ... up to the first
    /// `None`.
    pub const fn new(pairs: Pairs) -> Self {
        Self {
            pairs,
            phase: ParallelPhase::Select,
        }
    }

    /// The next step.
    pub fn action<Pair>(&self) -> ParallelAction<Pair>
    where
        Pairs: Fn(usize) -> Option<Pair>,
    {
        match self.phase {
            ParallelPhase::Select => ParallelAction::SelectParallelMap,
            ParallelPhase::Start(index) => match (self.pairs)(index) {
                Some(pair) => ParallelAction::StartPair(pair),
                None => ParallelAction::RestoreMap,
            },
            ParallelPhase::Await(_, host) => ParallelAction::AwaitIdle(host),
            ParallelPhase::Done => ParallelAction::Complete,
        }
    }

    /// The index of the pair being published or awaited.
    pub const fn pair_index(&self) -> Option<usize> {
        match self.phase {
            ParallelPhase::Start(index) | ParallelPhase::Await(index, _) => Some(index),
            _ => None,
        }
    }

    /// Record that the current step completed.
    ///
    /// # Errors
    ///
    /// The completed pair has no representable successor index; no state is changed.
    pub fn advance<Pair>(&mut self) -> Result<(), TransitionError>
    where
        Pairs: Fn(usize) -> Option<Pair>,
    {
        self.phase = match self.phase {
            ParallelPhase::Select => ParallelPhase::Start(0),
            ParallelPhase::Start(index) => match (self.pairs)(index) {
                Some(_) => ParallelPhase::Await(index, Host::Host0),
                None => ParallelPhase::Done,
            },
            ParallelPhase::Await(index, Host::Host0) => ParallelPhase::Await(index, Host::Host1),
            ParallelPhase::Await(index, Host::Host1) => ParallelPhase::Start(
                index
                    .checked_add(1)
                    .ok_or(TransitionError::IndexExhausted { index })?,
            ),
            ParallelPhase::Done => ParallelPhase::Done,
        };
        Ok(())
    }
}

#[cfg(test)]
mod tests;
