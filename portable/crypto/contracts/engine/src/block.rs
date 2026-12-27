//! The synchronous AES-128 engine under the mode algorithms: one pair of
//! traits, the engine ([`Aes128Engine`]) and its keyed view
//! ([`BlockEngine`]), each block finished on return. An engine names what a
//! block may answer besides its result: nothing for software
//! ([`core::convert::Infallible`]), [`EngineStopped`] for an engine that may
//! stop.

use crate::Aes128Key;

/// One 128-bit cipher block.
pub type Block = [u8; 16];

/// The one refusal of an engine that may stop: it stopped, mid-operation or
/// before it. It carries nothing: what the engine observed is its driver's
/// record, which the driver's holder reads.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EngineStopped;

/// A keyed block engine: one block in place per call, finished on return,
/// or the engine's [`Self::Stop`]. A software engine's is
/// [`core::convert::Infallible`], so its callers have no error path.
pub trait BlockEngine {
    /// What a block may answer besides its result.
    type Stop: Copy;

    fn encrypt(&mut self, block: &mut Block) -> Result<(), Self::Stop>;
    fn decrypt(&mut self, block: &mut Block) -> Result<(), Self::Stop>;
}

/// An AES-128 block engine that is given a key for a run of blocks.
///
/// The key is in the engine for as long as [`Self::with_key`] runs and no longer. Its caller has
/// the keyed engine by reference alone, so there is nothing it could forget.
pub trait Aes128Engine {
    /// What a key or a block may answer besides its result.
    type Stop: Copy;

    /// The engine with its key.
    type Keyed<'a>: BlockEngine<Stop = Self::Stop>
    where
        Self: 'a;

    /// Run `body` over the engine with `key` in it, and erase the key: what `body` answers.
    ///
    /// # Errors
    ///
    /// The engine takes no key, and `body` did not run. What a block answers is `body`'s to say.
    fn with_key<'a, T>(
        &'a mut self,
        key: &Aes128Key,
        body: impl FnOnce(&mut Self::Keyed<'a>) -> T,
    ) -> Result<T, Self::Stop>;
}
