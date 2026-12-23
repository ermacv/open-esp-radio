//! A request from a task of one executor to a task of an executor on another
//! hart, and its answer: one in-place request slot
//! ([`oer_portable_memory_hand_over::RequestSlot`], which stores no waker)
//! and the two executors' signals, which carry only readiness.
//!
//! The client posts a request with its deadline into the idle slot
//! ([`PeerClient::post`]): a successful post creates the obligation of one
//! answer by that deadline, which the client keeps, not the waiting future.
//! It then raises the server executor's signal, which pends that executor
//! through its software line (`fence w, o`, then the raise). The server's
//! task, woken in its own executor's context, processes the request in place
//! ([`PeerServer::serve`]): the slot is `WORKING` only inside that call,
//! never visible to the client. It publishes `ANSWERED`, then raises the
//! client executor's signal. The client takes the answer
//! ([`PeerClient::answer`]) only when its clock, read after the take, is
//! still before the deadline: an answer it returns was published before the
//! deadline. Otherwise the client ends in the terminal [`PeerError::Expired`]
//! and stays quarantined: every later post and wait returns it, and an
//! answer taken at or after the deadline stays in the client, never
//! returned. A cancelled wait leaves the obligation with the client; the next
//! wait resumes it with the same deadline. The image's record and reset end
//! a quarantined client. No waker crosses harts: each side wakes only
//! through the other executor's signal, which only that executor's handler
//! services.
//!
//! Every channel holds a seat of its executor's obligation table
//! ([`obligation`]), which the client fills before the request reaches the
//! server and empties only for an answer taken in time: the liveness
//! supervisor of the same executor reports a request whose deadline passed,
//! whether or not anyone still waits for it.
//!
//! [`liveness`] builds the durable supervision of a peer hart on one such
//! slot: a periodic request with its own deadline.

use core::{
    convert::Infallible,
    future::{Future, poll_fn},
    pin::pin,
    task::Poll,
};

use oer_portable_memory_hand_over::{InPlaceClient, InPlaceServer, RequestSlot};
use oer_portable_time_contracts_clock::Timer;
use oer_portable_time_values::Instant;
use oer_soc_espressif_family_interrupt_table::signal::{
    self, ForeignContext, IrqSignal, SignalExecutor,
};

/// The fact a raise of the server's signal carries: a request was posted.
pub const POSTED: u32 = 1;
/// The fact a raise of the client's signal carries: the request was answered.
pub const ANSWERED: u32 = 1;

/// Why a client got no answer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PeerError {
    /// The deadline of the client's posted request passed before its answer
    /// was taken; the client is quarantined for good.
    Expired {
        /// The request's deadline.
        deadline: Instant,
    },
    /// The client waited with no request posted.
    NotPosted,
    /// The client's signal was polled outside its executor's context.
    Foreign(ForeignContext),
}

/// Why a post was refused; the new request comes back untouched.
#[derive(Debug, Eq, PartialEq)]
pub enum PostError<Req> {
    /// The client still waits for the answer of an earlier request.
    Occupied(Req),
    /// The client is quarantined after an expired request.
    Expired {
        /// The refused request.
        request: Req,
        /// The expired request's deadline.
        deadline: Instant,
    },
    /// The caller runs outside the client executor's context: nothing was
    /// published.
    Foreign {
        /// The refused request.
        request: Req,
        /// The failed context check.
        error: ForeignContext,
    },
}

/// The client's obligation.
enum Obligation<Req> {
    /// No request is posted.
    Idle,
    /// A request is posted, due by this deadline.
    Posted(Instant),
    /// A request was not answered by its deadline: terminal. An answer
    /// taken at or after the deadline stays here.
    Expired {
        deadline: Instant,
        _late: Option<Req>,
    },
}

/// The requesting side, on the client executor `C`'s hart.
#[must_use = "dropping the client retains the slot's seat"]
pub struct PeerClient<Req: 'static, S: SignalExecutor, C: SignalExecutor> {
    client: InPlaceClient<Req>,
    obligation: Obligation<Req>,
    /// The channel's supervised seat; only the liveness beat, which its own
    /// round supervises, has none.
    watch: Option<Watch<C>>,
    request: &'static IrqSignal<S>,
    reply: &'static IrqSignal<C>,
}

/// The answering side, on the server executor `S`'s hart.
#[must_use = "dropping the server retains the slot's seat"]
pub struct PeerServer<Req: 'static, S: SignalExecutor, C: SignalExecutor> {
    server: InPlaceServer<Req>,
    request: &'static IrqSignal<S>,
    reply: &'static IrqSignal<C>,
}

/// The two ends of a peer: the client and the server.
type Peers<Req, S, C> = (PeerClient<Req, S, C>, PeerServer<Req, S, C>);

/// Claim `slot`'s two endpoints with the server executor's `request` signal
/// and the client executor's `reply` signal; every request the client posts
/// is watched in `watch`, a seat the liveness supervisor of executor `C`
/// issued ([`liveness::Supervisor::watch`]). `None` when the slot was
/// claimed before.
pub fn pair<Req, S: SignalExecutor, C: SignalExecutor>(
    slot: &'static RequestSlot<Req>,
    request: &'static IrqSignal<S>,
    reply: &'static IrqSignal<C>,
    watch: Watch<C>,
) -> Option<Peers<Req, S, C>> {
    claim(slot, request, reply, Some(watch))
}

fn claim<Req, S: SignalExecutor, C: SignalExecutor>(
    slot: &'static RequestSlot<Req>,
    request: &'static IrqSignal<S>,
    reply: &'static IrqSignal<C>,
    watch: Option<Watch<C>>,
) -> Option<Peers<Req, S, C>> {
    let (client, server) = slot.claim_in_place()?;
    Some((
        PeerClient {
            client,
            obligation: Obligation::Idle,
            watch,
            request,
            reply,
        },
        PeerServer {
            server,
            request,
            reply,
        },
    ))
}

impl<Req, S: SignalExecutor, C: SignalExecutor> PeerClient<Req, S, C> {
    /// Post `request` into the idle slot, due by `deadline`, and pend the
    /// server: the obligation of one answer by that deadline starts here
    /// and stays with the client until the answer or the expiry.
    ///
    /// # Errors
    ///
    /// [`PostError::Occupied`] while an earlier request waits for its
    /// answer; [`PostError::Expired`] once a request expired;
    /// [`PostError::Foreign`] outside the client executor's context.
    pub fn post(&mut self, request: Req, deadline: Instant) -> Result<(), PostError<Req>> {
        let context = match signal::enter::<C>() {
            Ok(context) => context,
            Err(error) => return Err(PostError::Foreign { request, error }),
        };
        match self.obligation {
            Obligation::Idle => {}
            Obligation::Posted(_) => return Err(PostError::Occupied(request)),
            Obligation::Expired { deadline, .. } => {
                return Err(PostError::Expired { request, deadline });
            }
        }
        // The supervisor watches the obligation before the server sees it.
        if let Some(watch) = &self.watch {
            watch.oblige(deadline, &context);
        }
        if let Err(request) = self.client.post(request) {
            if let Some(watch) = &self.watch {
                watch.discharge(&context);
            }
            return Err(PostError::Occupied(request));
        }
        self.obligation = Obligation::Posted(deadline);
        let _pended = self.request.raise(POSTED);
        Ok(())
    }

    /// Wait on `timer` for the answer of the posted request; the slot is
    /// idle again when it returns the answer. A cancelled wait keeps the
    /// request and its deadline; the next wait resumes them.
    ///
    /// # Errors
    ///
    /// [`PeerError::Expired`] when `timer` reads the deadline or later
    /// before an answer is returned, including right after taking it: the
    /// client keeps that answer and refuses every later post and wait.
    /// [`PeerError::NotPosted`] with no request posted.
    /// [`PeerError::Foreign`] when polled outside the client executor's
    /// context.
    pub async fn answer<T: Timer>(&mut self, timer: &T) -> Result<Req, PeerError> {
        let deadline = match self.obligation {
            Obligation::Idle => return Err(PeerError::NotPosted),
            Obligation::Posted(deadline) => deadline,
            Obligation::Expired { deadline, .. } => return Err(PeerError::Expired { deadline }),
        };
        let mut expiry = pin!(timer.wait_until(deadline));
        poll_fn(|cx| {
            // One of the client executor's tasks polls, or nothing is
            // registered or changed.
            let context = match signal::enter_task::<C>(cx) {
                Ok(context) => context,
                Err(error) => return Poll::Ready(Err(PeerError::Foreign(error))),
            };
            // Register before looking at the slot, so an answer published
            // after the look pends this task again.
            if let Poll::Ready(Err(error)) = self.reply.poll_take(cx) {
                return Poll::Ready(Err(PeerError::Foreign(error)));
            }
            let taken = match self.client.try_take_if(|_| Ok::<(), Infallible>(())) {
                Some(Ok(answer)) => Some(answer),
                Some(Err(never)) => match never {},
                None => None,
            };
            // Read the clock after the take: an answer returned below was
            // published before the deadline.
            if timer.now() >= deadline || (taken.is_none() && expiry.as_mut().poll(cx).is_ready()) {
                self.obligation = Obligation::Expired {
                    deadline,
                    _late: taken,
                };
                return Poll::Ready(Err(PeerError::Expired { deadline }));
            }
            match taken {
                Some(answer) => {
                    // Only an answer taken before its deadline discharges
                    // the obligation; an expiry keeps it for the supervisor.
                    if let Some(watch) = &self.watch {
                        watch.discharge(&context);
                    }
                    self.obligation = Obligation::Idle;
                    Poll::Ready(Ok(answer))
                }
                None => Poll::Pending,
            }
        })
        .await
    }
}

impl<Req, S: SignalExecutor, C: SignalExecutor> PeerServer<Req, S, C> {
    /// Serve the client for good, in the server executor's context: wait for
    /// a post, answer it in place with `process` and pend the client.
    ///
    /// # Errors
    ///
    /// Returns only when polled outside its executor's context.
    pub async fn serve(&mut self, mut process: impl FnMut(&mut Req)) -> ForeignContext {
        loop {
            if let Err(error) = self.serve_one(&mut process).await {
                return error;
            }
        }
    }

    /// Serve one request, in the server executor's context: wait for a
    /// post, answer it in place with `process` and pend the client. Work
    /// that waits (a hardware operation under timers) runs between two
    /// calls, on what one answer handed over, never inside `process`.
    ///
    /// # Errors
    ///
    /// [`ForeignContext`] when polled outside its executor's context.
    pub async fn serve_one(
        &mut self,
        process: impl FnOnce(&mut Req),
    ) -> Result<(), ForeignContext> {
        let mut process = Some(process);
        loop {
            self.request.wait().await?;
            // A raise without a post (a fact coalesced into an earlier
            // round) leaves `process` for the next post.
            let answered = self.server.service(|request| {
                if let Some(process) = process.take() {
                    process(request);
                }
            });
            if answered {
                let _pended = self.reply.raise(ANSWERED);
                return Ok(());
            }
        }
    }
}

pub mod liveness;
pub mod obligation;

pub use obligation::{Obligations, Watch};

#[cfg(test)]
#[expect(
    clippy::let_underscore_must_use,
    reason = "a result dropped in a test loses no product's value"
)]
mod tests;
