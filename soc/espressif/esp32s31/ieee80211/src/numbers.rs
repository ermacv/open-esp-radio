//! What the image chose of its radio's memory, in `[package.metadata.open-radio.radio]` of its manifest. The rest
//! of [`memory`](crate::memory) follows from it.

use oer_protocols_ieee80211_core_datapath::engine::{OneShare, Shares, TwoShares};

/// When the next chain is gathered: the image's `Gathers` is one of the two below.
pub trait Gathering {
    /// The chains that have buffers at once.
    const CHAINS: usize;
    /// What the engine is told of it.
    type Shares: Shares;
    const SHARES: Self::Shares;
}
/// While one is on the air, in buffers of its own.
pub struct BesideTheAir;
impl Gathering for BesideTheAir {
    const CHAINS: usize = 2;
    type Shares = TwoShares;
    const SHARES: TwoShares = TwoShares;
}
/// Behind it, in the same buffers.
pub struct BehindTheAir;
impl Gathering for BehindTheAir {
    const CHAINS: usize = 1;
    type Shares = OneShare;
    const SHARES: OneShare = OneShare;
}

include!(concat!(env!("OUT_DIR"), "/numbers.rs"));

// SOURCE: IEEE Std 802.11-2024, 9.3.1.8: a BlockAck of a station without HE tells of 64 frames.
const LONGEST: usize = 64;
const _: () = {
    if WINDOW == 0 || WINDOW > LONGEST {
        panic!("receive-window of the image's radio is 1 to 64 frames");
    }
    if CHAIN == 0 || CHAIN > LONGEST {
        panic!("longest-chain of the image's radio is 1 to 64 frames");
    }
    // One is with the network, and one is kept back.
    if LONG < 2 {
        panic!("units-over-buffers of the image's radio is 2 places at the least");
    }
};
