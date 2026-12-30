//! The MAC whole: each of its devices over the next, and below them all the models of what is no
//! device of its own.

use oer_portable_machine_model::{Answers, Region, host_idle::HostIdle};

use crate::activity::{BusyFor, MacActivityModel};
use crate::edge::MacReadyEdge;
use crate::interrupts::MacInterruptBank;
use crate::transmit::{MacTransmitQueues, Unrecorded};
use crate::walker::{MacReceiveWalker, Reached};

/// The MAC whose receive walker reaches the memory `R`, over the models `A`: its transmit queues first,
/// then its activity, its walker, its ready edge and its first interrupt bank. Each owns words of its own.
pub type Mac<R, A> = MacTransmitQueues<MacActivityModel<Receiver<R, A>>>;

/// The walker of a [`Mac`], over the devices below it.
pub type Receiver<R, A> = MacReceiveWalker<R, MacReadyEdge<MacInterruptBank<A>>>;

impl<R: Reached, A: Answers> Mac<R, A> {
    /// The MAC at its reset, its block at `region`, which goes idle `busy` after a stop is asked for
    /// and starts when it is asked to; `unrecorded` is [`MacTransmitQueues::new`]'s, and `rest` answers for
    /// every other word.
    pub fn at_reset(
        region: Region,
        memory: R,
        busy: BusyFor,
        unrecorded: Unrecorded,
        rest: A,
    ) -> Self {
        let edge = MacReadyEdge::new(
            region,
            HostIdle::AtFirstRead,
            MacInterruptBank::at_reset(region, rest),
        );
        let walker = MacReceiveWalker::new(region, memory, edge);
        Self::new(
            region,
            unrecorded,
            MacActivityModel::new(region, busy, walker),
        )
    }

    /// Its activity.
    pub const fn activity(&self) -> &MacActivityModel<Receiver<R, A>> {
        &self.rest
    }

    /// Its receive walker.
    pub const fn receiver(&self) -> &Receiver<R, A> {
        &self.rest.rest
    }

    /// Its ready edge.
    pub const fn ready(&self) -> &MacReadyEdge<MacInterruptBank<A>> {
        &self.rest.rest.rest
    }

    /// Its first interrupt bank.
    pub const fn interrupts(&self) -> &MacInterruptBank<A> {
        &self.ready().rest
    }
}

#[cfg(test)]
mod tests;
