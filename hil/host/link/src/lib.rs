//! The host end of the HIL link: one board's serial line, the protocol's
//! frames on it, the boot they belong to and the request/response exchange.
//!
//! The link knows the framework's `base` module and nothing else: every
//! other message is a header, a key and a payload, which a call decodes as
//! its request's response type. It stores nothing; the device's diagnostic lines
//! come back as text for the caller to print.
//!
//! A boot is named by the `boot_id` every frame carries. The boot's first
//! frame is its Hello; [`Link::boot`] also asks a running boot for it again
//! (`base::GetHello`), which answers with the same boot's Hello. A frame of
//! another boot means the device restarted, and every request of the earlier
//! boot ended with it.
//!
//! A request reserves the slot of its response before it is sent. A device
//! message that is neither the boot's Hello nor the answer a slot waits for
//! is counted in the boot's [`BootStats::unawaited`] and dropped. Every
//! queue is bounded: the host's frames wait in [`OUTBOUND_CAPACITY`] places
//! and a full queue refuses a request before it leaves.
#![expect(
    clippy::arithmetic_side_effects,
    reason = "the sites are the host line's debt"
)]
#![expect(let_underscore_drop, reason = "the sites are the host line's debt")]
#![expect(
    clippy::let_underscore_must_use,
    reason = "the sites are the host line's debt"
)]
#![forbid(unsafe_code)]

use std::{
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc,
    },
    task::{Wake, Waker},
    thread,
    time::Duration,
};

use oer_os_clock::{WaitClock, span};
use oer_portable_time_values::Instant;
use oer_protocols_hil_protocol::{
    DecodeCounters, Endpoint, Envelope, Frame, FrameEncoder, Key, Message,
    base::{GetHello, Hello, Rejected},
};
use state::State;
use zeroize::Zeroizing;

mod error;
mod notes;
mod state;
mod target;
mod transport;
mod worker;

pub use error::{CallError, LinkError, NotSent};
pub use state::{MAX_PENDING, NOTES_CAPACITY, PAST_BOOTS};
pub use target::SerialLine;

/// Host frames waiting for the worker to write them.
pub const OUTBOUND_CAPACITY: usize = 64;

/// How often a waiting caller looks at cancellation.
const CANCEL_POLL: Duration = Duration::from_millis(100);

/// One device message: its header, its key and its payload.
pub(crate) struct Received {
    pub(crate) boot_id: u64,
    pub(crate) message_sequence: u32,
    pub(crate) session_id: u64,
    pub(crate) request_id: u32,
    pub(crate) key: Key,
    payload: Vec<u8>,
}

impl Drop for Received {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.payload);
    }
}

impl Received {
    fn from_frame(frame: &Frame<'_>) -> Self {
        Self {
            boot_id: frame.boot_id,
            message_sequence: frame.message_sequence,
            session_id: frame.session_id,
            request_id: frame.request_id,
            key: frame.key,
            payload: frame.payload.to_vec(),
        }
    }

    /// This message as `M`: `None` when its key is another type's, an error
    /// when its key is `M`'s but its payload does not decode as `M`.
    pub(crate) fn decode<M: Message>(&self) -> Option<Result<M, CallError>> {
        (self.key == M::KEY).then(|| {
            postcard::from_bytes(&self.payload).map_err(|_| CallError::Payload { path: M::PATH })
        })
    }
}

/// The running boot, as its Hello describes it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Boot {
    pub boot_id: u64,
    pub hello: Hello,
}

/// What the link observed of the wire.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Health {
    /// The host decoder's counters over the whole line.
    pub counters: DecodeCounters,
    /// Boots seen on the line.
    pub boots: u32,
    /// The running boot's counters.
    pub running: Option<BootStats>,
    /// The counters of the last [`PAST_BOOTS`] boots that ended, oldest
    /// first.
    pub past: Vec<BootStats>,
    /// Diagnostic lines displaced before anyone took them.
    pub notes_lost: u64,
}

/// How many times [`Link::boot`] asks `base::GetHello` within its
/// timeout when no Hello came: frames are lost around a reset, and a boot
/// that answered only a later ask is counted, not hidden
/// ([`BootStats::hello_asks`]).
pub const HELLO_ASKS: u32 = 4;

/// The spacing of [`Link::boot`]'s asks within `timeout`: the timeout in
/// [`HELLO_ASKS`] + 1 equal steps, the first ask after the first step and
/// the last one step before the deadline.
pub fn hello_ask_spacing(timeout: Duration) -> Duration {
    timeout / (HELLO_ASKS + 1)
}

/// One boot's message counters.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct BootStats {
    pub boot_id: u64,
    /// The `base::GetHello` asks [`Link::boot`] made before this boot's
    /// Hello reached it; 0 when the boot's own Hello did.
    pub hello_asks: u32,
    /// Device messages missing from the boot's sequence.
    pub missing: u64,
    /// Device messages no request waited for, dropped: a late answer to a
    /// forgotten request, an answer of another key or another session, or
    /// one the device sent unasked other than its Hello.
    pub unawaited: u64,
}

/// The device's diagnostic lines since the last [`Link::take_notes`].
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct DeviceNotes {
    /// Each line rendered as text.
    pub lines: Vec<String>,
    /// Lines displaced before this call took them.
    pub lost: u64,
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

impl Shared {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// A clock wakes a waiting caller as a frame does: through the state's
/// lock, so the notification cannot fall between a caller's look at the
/// state and its block.
impl Wake for Shared {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        let _state = self.lock();
        self.changed.notify_all();
    }
}

/// A caller's wait on the link's clock: the clock wakes it until it ends.
struct Waiting<'a> {
    clock: &'a dyn WaitClock,
    waker: &'a Waker,
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.clock.ended(self.waker);
    }
}

/// A request [`Link::post`] sent, whose response [`Link::wait`] takes.
#[must_use = "a posted request's response is taken by Link::wait"]
pub struct Posted<E: Endpoint> {
    request_id: u32,
    response: core::marker::PhantomData<fn() -> E>,
}

impl<E: Endpoint> Posted<E> {
    /// The request's identity on its link.
    pub const fn request_id(&self) -> u32 {
        self.request_id
    }
}

/// The link to one board: a worker thread owns its serial line.
pub struct Link {
    shared: Arc<Shared>,
    /// The time every wait of a caller is bounded by.
    clock: Arc<dyn WaitClock>,
    /// Wakes a caller that waits on [`Self::clock`].
    waker: Waker,
    outbound: mpsc::SyncSender<Zeroizing<Vec<u8>>>,
    wake: Arc<mio::Waker>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
    encoder: Mutex<FrameEncoder>,
    next_request: AtomicU32,
    next_sequence: AtomicU32,
}

impl Link {
    /// Start reading and writing `line`, bounding every wait of a caller by
    /// `clock`. A line the caller opened with a reset shows the boot from
    /// its first byte.
    pub fn start(line: Box<dyn SerialLine>, clock: Arc<dyn WaitClock>) -> Result<Self, LinkError> {
        let shared = Arc::new(Shared {
            state: Mutex::new(State::default()),
            changed: Condvar::new(),
        });
        let stop = Arc::new(AtomicBool::new(false));
        let (outbound, commands) = mpsc::sync_channel(OUTBOUND_CAPACITY);
        let poll = transport::events::EventPoll::new().map_err(|error| {
            LinkError::Transport(format!("cannot poll the serial line: {error}"))
        })?;
        let wake = poll.waker();
        let serial = worker::nonblocking(line)?;
        let worker = {
            let shared = Arc::clone(&shared);
            let stop = Arc::clone(&stop);
            thread::Builder::new()
                .name("hil-link".to_owned())
                .spawn(move || worker::run(serial, poll, &shared, &stop, commands))
                .map_err(|error| LinkError::Transport(format!("cannot start the link: {error}")))?
        };
        Ok(Self {
            waker: Waker::from(Arc::clone(&shared)),
            shared,
            clock,
            outbound,
            wake,
            stop,
            worker: Some(worker),
            encoder: Mutex::new(FrameEncoder::new()),
            next_request: AtomicU32::new(1),
            next_sequence: AtomicU32::new(0),
        })
    }

    /// The running boot: its own Hello, or, when the link missed it, the
    /// answer to `base::GetHello`, asked [`HELLO_ASKS`] times at
    /// [`hello_ask_spacing`]. The asks it took are counted in the boot's
    /// [`BootStats::hello_asks`]; no answer to any gives
    /// [`LinkError::NoHello`] once, at the deadline after the last.
    pub fn boot(&self, timeout: Duration) -> Result<Boot, LinkError> {
        let waiting = self.waiting();
        let start = waiting.clock.now();
        let deadline = start.saturating_add(span(timeout));
        let spacing = hello_ask_spacing(timeout);
        let mut asks = 0_u32;
        let mut state = self.shared.lock();
        loop {
            if let Some(error) = state.failure() {
                return Err(error.clone());
            }
            if let Some(boot) = state.hello() {
                state.count_hello_asks(asks);
                return Ok(boot);
            }
            let now = waiting.clock.now();
            if now >= deadline {
                return Err(LinkError::NoHello);
            }
            let next_ask = (asks < HELLO_ASKS).then(|| {
                start.saturating_add(span(spacing.saturating_mul(asks.saturating_add(1))))
            });
            if next_ask.is_some_and(|ask_at| now >= ask_at) {
                drop(state);
                // Discovery names no boot: any running boot answers it.
                let request_id = self.next_request.fetch_add(1, Ordering::Relaxed);
                self.send(0, request_id, GetHello).map_err(|error| {
                    LinkError::Transport(format!("GetHello was not sent: {error}"))
                })?;
                asks = asks.saturating_add(1);
                state = self.shared.lock();
                continue;
            }
            state = self.wait_for(
                &waiting,
                state,
                next_ask.map_or(deadline, |ask_at| deadline.min(ask_at)),
            )?;
        }
    }

    /// Send `request` to `boot` and wait up to `timeout` for its response.
    /// The response's slot is reserved before the request leaves.
    pub fn call<E: Endpoint>(
        &self,
        boot: &Boot,
        request: E,
        timeout: Duration,
    ) -> Result<E::Response, CallError> {
        let posted = self.post(boot, request)?;
        self.wait(boot, posted, timeout)
    }

    /// Send `request` to `boot` without waiting: its response's slot is
    /// reserved before it leaves, and [`Link::wait`] takes the response.
    /// Meanwhile the link serves other requests to this device.
    ///
    /// # Errors
    /// The request was not sent: [`CallError::NotSent`].
    pub fn post<E: Endpoint>(&self, boot: &Boot, request: E) -> Result<Posted<E>, CallError> {
        let request_id = self.next_request.fetch_add(1, Ordering::Relaxed);
        if !self
            .shared
            .lock()
            .expect(boot.boot_id, request_id, <E::Response as Message>::KEY)
        {
            return Err(CallError::NotSent(NotSent::PendingFull));
        }
        if let Err(error) = self.send(boot.boot_id, request_id, request) {
            self.shared.lock().forget(request_id);
            return Err(error);
        }
        Ok(Posted {
            request_id,
            response: core::marker::PhantomData,
        })
    }

    /// Wait up to `timeout` for the response to `posted`, a request this
    /// link sent to `boot`. Without one, the request is unconfirmed. Either
    /// way its slot is released: a later answer to it is unawaited.
    ///
    /// # Errors
    /// As [`Link::call`].
    pub fn wait<E: Endpoint>(
        &self,
        boot: &Boot,
        posted: Posted<E>,
        timeout: Duration,
    ) -> Result<E::Response, CallError> {
        let request_id = posted.request_id;
        let result = self.answer::<E>(boot, request_id, timeout);
        self.shared.lock().forget(request_id);
        result
    }

    /// Wait up to `slice` for the response to `posted`, for a caller that has
    /// work between its waits; without one the request stays posted.
    ///
    /// # Errors
    /// No response yet: the posted request, whose last wait is
    /// [`Link::wait`]'s. Inside, as [`Link::call`].
    pub fn poll<E: Endpoint>(
        &self,
        boot: &Boot,
        posted: Posted<E>,
        slice: Duration,
    ) -> Result<Result<E::Response, CallError>, Posted<E>> {
        let request_id = posted.request_id;
        let result = self.answer::<E>(boot, request_id, slice);
        if matches!(result, Err(CallError::Unconfirmed { .. })) {
            return Err(posted);
        }
        self.shared.lock().forget(request_id);
        Ok(result)
    }

    fn answer<E: Endpoint>(
        &self,
        boot: &Boot,
        request_id: u32,
        timeout: Duration,
    ) -> Result<E::Response, CallError> {
        let waiting = self.waiting();
        let deadline = waiting.clock.now().saturating_add(span(timeout));
        let mut state = self.shared.lock();
        loop {
            if let Some(message) = state.response(request_id) {
                if let Some(rejected) = message.decode::<Rejected>() {
                    return Err(CallError::Rejected(rejected?.0));
                }
                return message
                    .decode::<E::Response>()
                    .unwrap_or(Err(CallError::Payload {
                        path: <E::Response as Message>::PATH,
                    }));
            }
            if let Some(error) = state.failure() {
                return Err(error.clone().into());
            }
            if let Some(boot_id) = state.boot_id()
                && boot_id != boot.boot_id
            {
                return Err(CallError::Rebooted { boot_id });
            }
            if waiting.clock.now() >= deadline {
                return Err(CallError::Unconfirmed { request_id });
            }
            state = self.wait_for(&waiting, state, deadline)?;
        }
    }

    /// The boot whose frames the link sees now, once a frame showed it,
    /// without asking the device.
    pub fn running_boot_id(&self) -> Option<u64> {
        self.shared.lock().boot_id()
    }

    /// Wait up to `timeout` for the device to leave the boot `boot_id`: its line ends, or a
    /// frame shows another boot. How long that took; none while it is there still.
    ///
    /// # Errors
    /// The run is cancelled.
    pub fn left(&self, boot_id: u64, timeout: Duration) -> Result<Option<Duration>, LinkError> {
        let waiting = self.waiting();
        let began = waiting.clock.now();
        let deadline = began.saturating_add(span(timeout));
        let mut state = self.shared.lock();
        loop {
            let now = waiting.clock.now();
            if state.failure().is_some() || state.boot_id().is_some_and(|seen| seen != boot_id) {
                let took = now.saturating_duration_since(began);
                return Ok(Some(Duration::from_micros(took.as_micros())));
            }
            if now >= deadline {
                return Ok(None);
            }
            state = self.wait_for(&waiting, state, deadline)?;
        }
    }

    /// What the link observed of the wire so far.
    pub fn health(&self) -> Health {
        self.shared.lock().health()
    }

    /// The device's diagnostic lines since the last call, as text, and how
    /// many were lost.
    pub fn take_notes(&self) -> DeviceNotes {
        self.shared.lock().take_notes()
    }

    /// Queue `message` for the worker without waiting: an error means the
    /// frame did not leave the host.
    fn send<M: Message>(&self, boot_id: u64, request_id: u32, message: M) -> Result<(), CallError> {
        let sequence = self.next_sequence.fetch_add(1, Ordering::Relaxed);
        let envelope = Envelope::new(boot_id, sequence, 0, request_id, message);
        let frame = {
            let mut encoder = self
                .encoder
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            Zeroizing::new(
                encoder
                    .encode(&envelope)
                    .map_err(|_| CallError::NotSent(NotSent::Encode))?
                    .to_vec(),
            )
        };
        self.outbound.try_send(frame).map_err(|error| {
            CallError::NotSent(match error {
                mpsc::TrySendError::Full(_) => NotSent::QueueFull,
                mpsc::TrySendError::Disconnected(_) => NotSent::LinkEnded,
            })
        })?;
        // The frame is queued: from here on its outcome is unknown.
        self.wake
            .wake()
            .map_err(|error| LinkError::Transport(format!("cannot wake the link: {error}")))?;
        Ok(())
    }

    /// A wait of a caller on the link's clock.
    fn waiting(&self) -> Waiting<'_> {
        Waiting {
            clock: &*self.clock,
            waker: &self.waker,
        }
    }

    /// Wait for a change until `deadline` of `waiting`'s clock, looking at
    /// cancellation.
    fn wait_for<'a>(
        &self,
        waiting: &Waiting<'_>,
        state: std::sync::MutexGuard<'a, State>,
        deadline: Instant,
    ) -> Result<std::sync::MutexGuard<'a, State>, LinkError> {
        if oer_os_process::cancellation_requested() {
            return Err(LinkError::Cancelled);
        }
        let timeout = waiting
            .clock
            .wake_at(deadline, waiting.waker)
            .min(CANCEL_POLL);
        Ok(self
            .shared
            .changed
            .wait_timeout(state, timeout)
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .0)
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.wake.wake();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
#[cfg(test)]
mod tests;
