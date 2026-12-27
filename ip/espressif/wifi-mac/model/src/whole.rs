//! The MAC whole: each of its devices over the next, and over them all the words as they were
//! written.

use oer_portable_machine_model::{AsWritten, Region};

use crate::activity::{BusyFor, MacActivityModel};
use crate::edge::MacReadyEdge;
use crate::interrupts::MacInterruptBank;
use crate::transmit::MacTransmitQueues;
use crate::walker::{MacReceiveWalker, Reached};

/// The MAC whose receive walker reaches the memory `R`: its transmit queues first, then its activity,
/// its walker, its ready edge and its first interrupt bank. Each owns words of its own.
pub type Mac<R> = MacTransmitQueues<MacActivityModel<Receiver<R>>>;

/// The walker of a [`Mac`], over the devices below it.
pub type Receiver<R> = MacReceiveWalker<R, MacReadyEdge<MacInterruptBank<AsWritten>>>;

impl<R: Reached> Mac<R> {
    /// The MAC at its reset, its block at `region`, which goes idle `busy` after a stop is asked for
    /// and starts when it is asked to.
    pub fn at_reset(region: Region, memory: R, busy: BusyFor) -> Self {
        let edge = MacReadyEdge::new(region, MacInterruptBank::at_reset(region, AsWritten));
        let walker = MacReceiveWalker::new(region, memory, edge);
        Self::new(region, MacActivityModel::new(region, busy, walker))
    }

    /// Its activity.
    pub const fn activity(&self) -> &MacActivityModel<Receiver<R>> {
        &self.rest
    }

    /// Its receive walker.
    pub const fn receiver(&self) -> &Receiver<R> {
        &self.rest.rest
    }

    /// Its ready edge.
    pub const fn ready(&self) -> &MacReadyEdge<MacInterruptBank<AsWritten>> {
        &self.rest.rest.rest
    }

    /// Its first interrupt bank.
    pub const fn interrupts(&self) -> &MacInterruptBank<AsWritten> {
        &self.ready().rest
    }
}
