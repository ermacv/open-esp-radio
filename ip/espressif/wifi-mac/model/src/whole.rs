//! The MAC whole: each of its devices over the next, and over them all the words as they were
//! written.

use oer_portable_machine_model::{AsWritten, Region};

use crate::activity::{BusyFor, MacActivityModel};
use crate::edge::MacReadyEdge;
use crate::transmit::MacTransmitQueues;
use crate::walker::{MacReceiveWalker, Reached};

/// The MAC whose receive walker reaches the memory `R`: its transmit queues first, then its activity,
/// its walker and its ready edge. Each owns words of its own.
pub type Mac<R> = MacTransmitQueues<MacActivityModel<MacReceiveWalker<R, MacReadyEdge<AsWritten>>>>;

impl<R: Reached> Mac<R> {
    /// The MAC at its reset, its block at `region`, which goes idle `busy` after a stop is asked for
    /// and starts when it is asked to.
    pub fn at_reset(region: Region, memory: R, busy: BusyFor) -> Self {
        let edge = MacReadyEdge::new(region, AsWritten);
        let walker = MacReceiveWalker::new(region, memory, edge);
        Self::new(region, MacActivityModel::new(region, busy, walker))
    }

    /// Its activity.
    pub const fn activity(
        &self,
    ) -> &MacActivityModel<MacReceiveWalker<R, MacReadyEdge<AsWritten>>> {
        &self.rest
    }

    /// Its receive walker.
    pub const fn receiver(&self) -> &MacReceiveWalker<R, MacReadyEdge<AsWritten>> {
        &self.rest.rest
    }

    /// Its ready edge.
    pub const fn ready(&self) -> &MacReadyEdge<AsWritten> {
        &self.rest.rest.rest
    }
}
