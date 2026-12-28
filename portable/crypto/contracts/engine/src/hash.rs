//! The compression of a hash of blocks of 512 bits, SHA-1's and SHA-256's, lent for a run of
//! blocks ([`HashEngine`], [`HashRun`]). The hash itself, HMAC and what stands on it are
//! `oer-portable-crypto-modes`'.
//!
//! **The words.** A block and a state are their octets, four a word, the first of them the
//! least significant: as the memory of the hart holds them and as an engine takes them. So a
//! digest that goes back in as a message is stored as it was read, and only an engine that computes with
//! the standard's big-endian words turns them.
//!
//! What an engine answers it writes into its caller's place: a state is a secret as often as
//! not, and one that is returned leaves a copy that nobody erases.

use zeroize::Zeroize;

/// The octets of a block.
pub const BLOCK: usize = 64;
/// The words of a block.
pub const BLOCK_WORDS: usize = 16;

/// A block's words.
pub type BlockWords = [u32; BLOCK_WORDS];

mod sealed {
    pub trait Sealed {}
}

/// A hash of blocks of 512 bits: [`Sha1`] or [`Sha256`].
pub trait Hash: sealed::Sealed {
    /// Its state between two blocks, which is the digest behind the last.
    type State: AsRef<[u32]> + AsMut<[u32]> + Default + Zeroize;
}

/// SHA-1 (FIPS 180-4, 6.1): five words of state.
pub enum Sha1 {}
/// SHA-256 (FIPS 180-4, 6.2): eight words of state.
pub enum Sha256 {}

impl sealed::Sealed for Sha1 {}
impl sealed::Sealed for Sha256 {}

impl Hash for Sha1 {
    type State = [u32; 5];
}
impl Hash for Sha256 {
    type State = [u32; 8];
}

/// The state that a block is hashed from.
pub enum Origin<'s, S> {
    /// The hash's initial one: the block is a message's first.
    Initial,
    /// This one, which stays its owner's.
    Given(&'s S),
    /// The one that lies in the place of the answer: the block goes on behind the one before.
    InPlace,
}

/// An engine that hashes runs of blocks by `H`.
///
/// What a run was given and what it answered are in the engine for as long as
/// [`Self::with_run`] runs and no longer. Its caller has the run by reference alone, so there
/// is nothing it could forget.
pub trait HashEngine<H: Hash> {
    /// What a run or a block may answer besides its result.
    type Stop: Copy;

    /// The engine, lent for a run.
    type Run<'a>: HashRun<H, Stop = Self::Stop>
    where
        Self: 'a;

    /// Run `body` over a run whose block is zeros, and erase what the run left in the engine:
    /// what `body` answers.
    ///
    /// # Errors
    ///
    /// The engine takes no run, and `body` did not run. What a block answers is `body`'s to say.
    fn with_run<'a, T>(
        &'a mut self,
        body: impl FnOnce(&mut Self::Run<'a>) -> T,
    ) -> Result<T, Self::Stop>;
}

/// A run of blocks by `H`, one hashed on return, or the engine's [`Self::Stop`]. A software
/// engine's is [`core::convert::Infallible`], so its callers have no error path.
pub trait HashRun<H: Hash> {
    /// What a block may answer besides its result.
    type Stop: Copy;

    /// Write the first `N` words of the block; the others stay as the run has them, zeros or
    /// what it wrote before, behind a hashed block too. More words than a block has do not
    /// compile ([`within_a_block`]).
    fn write<const N: usize>(&mut self, first: &[u32; N]);

    /// Hash the block from `origin`: the state behind it is in `state`.
    ///
    /// # Errors
    ///
    /// The engine stopped, `state` is as it was, and every later block of the run answers the
    /// stop.
    fn compress(
        &mut self,
        origin: Origin<'_, H::State>,
        state: &mut H::State,
    ) -> Result<(), Self::Stop>;
}

/// Refuse at compile time more words than a block has: what each [`HashRun::write`] begins with.
///
/// ```compile_fail,E0080
/// oer_portable_crypto_contracts_engine::hash::within_a_block::<17>();
/// ```
pub const fn within_a_block<const N: usize>() {
    const {
        if N > BLOCK_WORDS {
            panic!("a block has sixteen words");
        }
    }
}
