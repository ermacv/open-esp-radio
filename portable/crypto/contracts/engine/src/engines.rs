//! The set of engines that a step of a protocol is lent: AES-128's and both hashes'.

use crate::{
    block::Aes128Engine,
    hash::{HashEngine, Sha1, Sha256},
};

/// What a step of a protocol computes by, lent for the call. Every engine of it stops in one way, so
/// a step has one end for a stop, whichever it was: what stopped is its driver's record.
pub trait Engines {
    /// What an operation of either engine may answer besides its result.
    type Stop: Copy;
    type Aes: Aes128Engine<Stop = Self::Stop>;
    type Hash: HashEngine<Sha1, Stop = Self::Stop> + HashEngine<Sha256, Stop = Self::Stop>;

    fn aes(&mut self) -> &mut Self::Aes;
    fn hash(&mut self) -> &mut Self::Hash;
}

/// The set of two engines that stand by themselves.
pub struct Pair<A, H> {
    pub aes: A,
    pub hash: H,
}

impl<S, A, H> Engines for Pair<A, H>
where
    S: Copy,
    A: Aes128Engine<Stop = S>,
    H: HashEngine<Sha1, Stop = S> + HashEngine<Sha256, Stop = S>,
{
    type Stop = S;
    type Aes = A;
    type Hash = H;

    fn aes(&mut self) -> &mut A {
        &mut self.aes
    }

    fn hash(&mut self) -> &mut H {
        &mut self.hash
    }
}
