//! The owner of the curve's engine, a task of the application's level, and what those that ask it have.
//!
//! The engine has several askers: the station's authentication, the access point's exchanges with its
//! clients and the derivation of a network's password token. Each has an [`Exchange`] of its own, so
//!
//! - **one computation of an asker's type is out at a time by the types**: asking spends the asker's end,
//!   and the answer gives it back;
//! - **the order is the order of the list** that [`serve`] is given, asked anew behind each operation: a
//!   handshake, for which a peer waits, before a token, for which nobody does. An operation that runs is
//!   not broken off, so whoever is first waits for one of another's at the most;
//! - **nobody waits for ever**: a question stays in its place until it is answered, so an owner that is let
//!   go gives it back, and its asker spends it as the engine's stop ([`Question::stopped`]).
//!
//! [`Exchange`]: oer_portable_memory_hand_over::exchange::Exchange

use core::future::poll_fn;
use core::task::{Context, Poll};

use oer_portable_crypto_contracts_engine::curve::{Completion, Engine, Question};
use oer_portable_crypto_contracts_engine::engines::Engines;
use oer_portable_memory_hand_over::QueueNotify;
use oer_portable_memory_hand_over::exchange::{Answering, Asking, LetGo};
use oer_protocols_ieee80211_core_security_rsn::sae::SaePassword;
use oer_protocols_ieee80211_core_security_rsn::sae::computation::{SaeFailure, StoppedEngine};
use oer_protocols_ieee80211_core_security_rsn::sae::token::{
    SaeNetworkToken, SaeTokenDerivation, SaeTokenProgress, TokenAsker,
};

/// The asking end of the asker `A`, whose owner's end is told by `N` and which is told by `M`.
pub type Asks<'e, A, N, M> = Asking<'e, Question<A>, Completion<A>, N, M>;
/// The owner's end of that exchange.
pub type Answers<'e, A, N, M> = Answering<'e, Question<A>, Completion<A>, N, M>;

/// The owner's ends of those that ask the engine, the first of them served first: `(first, (second, ()))`.
pub trait Askers {
    /// Ready once one asks; else `cx` is woken by the next that does.
    fn poll_asked(&mut self, cx: &mut Context<'_>) -> Poll<()>;

    /// Answer the first that asks, if one does.
    fn serve_first<E: Engine>(&mut self, engine: &mut E) -> impl Future<Output = ()>;
}

/// Nobody.
impl Askers for () {
    fn poll_asked(&mut self, _: &mut Context<'_>) -> Poll<()> {
        Poll::Pending
    }

    async fn serve_first<E: Engine>(&mut self, _: &mut E) {}
}

impl<A, N: QueueNotify, M: QueueNotify, Behind: Askers> Askers for (Answers<'_, A, N, M>, Behind) {
    fn poll_asked(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        let (first, behind) = self;
        // Each is looked at, for each registers what wakes this task.
        let first = first.poll_arrived(cx);
        let behind = behind.poll_asked(cx);
        if first.is_ready() { first } else { behind }
    }

    async fn serve_first<E: Engine>(&mut self, engine: &mut E) {
        let (first, behind) = self;
        match first.try_next() {
            Some(reply) => {
                let ended = reply
                    .look(|question| engine.start(question.operation()))
                    .await;
                reply.answer(|question| (question.answered(ended), ()));
            }
            None => behind.serve_first(engine).await,
        }
    }
}

/// Own `engine` and serve `askers` for good.
pub async fn serve<E: Engine, L: Askers>(engine: &mut E, askers: &mut L) -> ! {
    loop {
        poll_fn(|cx| askers.poll_asked(cx)).await;
        askers.serve_first(engine).await;
    }
}

/// Derive the password token of the network `ssid`: its values are hashed on `engines`, and the curve is
/// asked behind `asks`, which comes back for the next one.
///
/// # Errors
///
/// There is no token: an engine stopped, or the curve's owner is gone, or the password names no point. Whether
/// it is begun again is the caller's.
pub async fn derive<'e, E: Engines, N: QueueNotify, M: QueueNotify>(
    mut asks: Asks<'e, TokenAsker, N, M>,
    ssid: &[u8],
    (password, identifier): (&SaePassword, Option<&[u8]>),
    engines: &mut E,
) -> (
    Result<SaeNetworkToken, SaeFailure>,
    Asks<'e, TokenAsker, N, M>,
) {
    let mut derivation = match SaeTokenDerivation::new(ssid, password, identifier, engines) {
        Ok(derivation) => derivation,
        Err(why) => return (Err(why), asks),
    };
    // One that goes on owes an operation.
    while let Some(operation) = derivation.operation() {
        let (came, end) = asks.ask(Question::of(operation)).answered().await;
        asks = end;
        let completion = came.unwrap_or_else(|LetGo(question)| question.stopped());
        match derivation.completed(completion) {
            Ok(SaeTokenProgress::Going) => {}
            Ok(SaeTokenProgress::Derived(token)) => return (Ok(token), asks),
            Err(why) => return (Err(why), asks),
        }
    }
    (Err(SaeFailure::EngineStopped(StoppedEngine::Curve)), asks)
}

#[cfg(test)]
mod tests;
