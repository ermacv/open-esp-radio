//! The computer's half of the host link: one board's serial line, the
//! frames on it, the boot they belong to and the exchange of requests and answers.
//!
//! The link knows what every program over it is asked by itself and nothing else: every
//! other message is a number and a payload, which a call reads as
//! its request's response type. It stores nothing; what the device says beside its answers
//! comes back for the caller to print, read by the one [`Console`].
//!
//! A boot is named by its Hello, the first frame of its start; [`Link::boot`] also asks a
//! running boot for it again. Each frame carries the low octet of its start's number, so a
//! restart shows by the first frame that comes of it, and its Hello says who runs now. Every
//! request of the earlier boot ended with it.
//!
//! A request reserves the slot of its response before it is sent. A device
//! message that is neither the boot's Hello nor what a slot waits for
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
    num::NonZeroU16,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU16, Ordering},
        mpsc,
    },
    task::{Wake, Waker},
    thread,
    time::Duration,
};

use oer_os_clock::{WaitClock, span};
use oer_portable_time_values::Instant;
use oer_protocols_host_link_wire::{
    Asked, Broken, Credit, Endpoint, Full, Head, Hello, Message, Opens, PLACE, RequestNumber,
    Whole, base::GetHello, read, write_asked, write_request,
};
use serde::Deserialize;
use state::{Runs, Said, State, Streamed};
use zeroize::Zeroizing;

mod beside;
mod console;
mod error;
mod log;
mod naming;
mod state;
mod target;
mod transport;
mod worker;

pub use beside::REOPENED;
pub use console::{Came, Console, Noted};
pub use error::{CallError, LinkError, NotSent};
pub use log::{Heard, Held, LineShown, Said as SaidLine, SaidValue, Voice};
pub use naming::{MAX_WAITING, Naming};
pub use state::{MAX_PENDING, NOTES_CAPACITY, PAST_BOOTS};
pub use target::SerialLine;

/// Host frames waiting for the worker to write them.
pub const OUTBOUND_CAPACITY: usize = 64;

/// How often a waiting caller looks at cancellation.
const CANCEL_POLL: Duration = Duration::from_millis(100);

/// The running boot, as its Hello describes it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Boot {
    pub boot_id: u64,
    /// The low octet of the number of its start, which its frames carry.
    pub start: u8,
    pub hello: Hello,
}

/// What came over the whole line, piece by piece between its zeros.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Counters {
    /// The device's whole frames.
    pub frames: u32,
    /// Whole frames that came again.
    pub repeated: u32,
    /// Pieces of text, or parts of one: the ROM's and the device's lines beside its frames.
    pub text: u32,
    /// Other pieces that end in the middle of a frame.
    pub torn: u32,
    /// Pieces whose check is another.
    pub corrupt: u32,
    /// Parts of pieces that are longer than any frame.
    pub overlong: u32,
    /// Whole frames of a kind that the link does not know.
    pub undecoded: u32,
}

impl Counters {
    fn count(&mut self, broken: Broken, octets: &[u8]) {
        let text = |octet: &u8| matches!(octet, b' '..=b'~' | b'\r' | b'\n' | b'\t' | 0x1b);
        let count = match broken {
            Broken::Torn | Broken::Corrupt | Broken::Overlong if octets.iter().all(text) => {
                &mut self.text
            }
            Broken::Torn => &mut self.torn,
            Broken::Corrupt => &mut self.corrupt,
            Broken::Overlong => &mut self.overlong,
            Broken::Version(_) | Broken::Kind(_) => &mut self.undecoded,
        };
        *count = count.saturating_add(1);
    }
}

/// What the link observed of the wire.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Health {
    pub counters: Counters,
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

/// How many times [`Link::boot`] asks [`GetHello`] within its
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
    /// Which boot; none while its Hello did not come.
    pub boot_id: Option<u64>,
    /// The [`GetHello`] asks [`Link::boot`] made before this boot's
    /// Hello reached it; 0 when the boot's own Hello did.
    pub hello_asks: u32,
    /// Device messages missing from the boot's sequence.
    pub missing: u64,
    /// Device messages no request waited for, dropped: a late answer to a
    /// forgotten request, or one the device sent unasked other than its Hello.
    pub unawaited: u64,
}

/// What the device said beside its answers since the last [`Link::take_notes`].
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct DeviceNotes {
    /// Its lines in their order, for a [`Naming`] to give each its image.
    pub said: Vec<Noted>,
    /// How many of them were displaced before this call took them.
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
pub struct Posted<E: Whole> {
    request: RequestNumber,
    response: core::marker::PhantomData<fn() -> E>,
}

impl<E: Whole> Posted<E> {
    /// The request's number on its link.
    pub const fn request_id(&self) -> u16 {
        self.request.0
    }
}

/// A stream that [`Link::open`] opened. [`Link::next`] gives its events; once this is dropped,
/// what still comes of it is unawaited.
#[must_use = "a stream's events are taken by Link::next"]
pub struct Stream<E: Opens> {
    request: RequestNumber,
    /// The most events that may be on their way.
    window: NonZeroU16,
    /// The events taken that no credit was given for again.
    owed: u16,
    shared: Arc<Shared>,
    events: core::marker::PhantomData<fn() -> E>,
}

impl<E: Opens> Drop for Stream<E> {
    fn drop(&mut self) {
        self.shared.lock().leave(self.request);
    }
}

/// An answer's or an event's message as it came, for one that borrows its octets.
pub struct Told(Zeroizing<Vec<u8>>);

impl Told {
    /// The message, which borrows from here.
    ///
    /// # Errors
    /// [`CallError::Payload`]: it is none of the response's.
    pub fn read<'a, M: Message + Deserialize<'a>>(&'a self) -> Result<M, CallError> {
        read(&self.0).map_err(|_| CallError::Payload { path: M::PATH })
    }
}

fn whole<E: Whole>(payload: &[u8]) -> Result<E::Response<'static>, CallError> {
    read(payload).map_err(|_| CallError::Payload {
        path: <E::Response<'static> as Message>::PATH,
    })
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
    /// The number of the next request, and of the next frame.
    next_request: AtomicU16,
    next_frame: Mutex<u16>,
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
                .name("host-link".to_owned())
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
            next_request: AtomicU16::new(1),
            next_frame: Mutex::new(0),
        })
    }

    /// The running boot: its own Hello, or, when the link missed it, the
    /// one that it says to [`GetHello`], asked [`HELLO_ASKS`] times at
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
                let request = self.number();
                self.send(None, request, &GetHello).map_err(|error| {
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

    fn number(&self) -> RequestNumber {
        // ORDERING: a counter alone: each caller needs a number that no other has, and nothing
        // else is read by it.
        RequestNumber(self.next_request.fetch_add(1, Ordering::Relaxed))
    }

    /// Ask `boot` for its Hello again: it answers, and is who it was.
    ///
    /// # Errors
    /// As [`Link::call`].
    pub fn hello_again(&self, boot: &Boot, timeout: Duration) -> Result<Hello, CallError> {
        let waiting = self.waiting();
        let deadline = waiting.clock.now().saturating_add(span(timeout));
        let request = self.number();
        let before = {
            let mut state = self.shared.lock();
            if !state.expect(request) {
                return Err(CallError::NotSent(NotSent::PendingFull));
            }
            state.hellos()
        };
        let sent = self.send(Some(boot), request, &GetHello);
        let heard = sent.and_then(|()| {
            self.until(&waiting, boot, request, deadline, |state| {
                // The Hello of another boot is no answer of this one.
                if state.runs(boot.boot_id) != Runs::NoOther {
                    return None;
                }
                match state.said(request) {
                    Some(Said::Refusal(reason)) => Some(Err(CallError::Rejected(reason))),
                    Some(Said::Answer(_)) | None if state.hellos() > before => {
                        state.hello().map(|boot| Ok(boot.hello))
                    }
                    Some(Said::Answer(_)) | None => None,
                }
            })
        });
        self.shared.lock().forget(request);
        heard
    }

    /// Send `request` to `boot` and wait up to `timeout` for its response.
    /// The response's slot is reserved before the request leaves.
    pub fn call<E: Whole>(
        &self,
        boot: &Boot,
        request: E,
        timeout: Duration,
    ) -> Result<E::Response<'static>, CallError> {
        let posted = self.post(boot, request)?;
        self.wait(boot, posted, timeout)
    }

    /// As [`Link::call`], for an endpoint whose response borrows its octets: it is read from
    /// what is given back.
    ///
    /// # Errors
    /// As [`Link::call`].
    pub fn call_told<E: Endpoint>(
        &self,
        boot: &Boot,
        request: E,
        timeout: Duration,
    ) -> Result<Told, CallError> {
        let number = self.sent(boot, &request)?;
        let told = self.answer(boot, number, timeout);
        self.shared.lock().forget(number);
        told.map(Told)
    }

    /// Send `request` to `boot`, its answer's slot reserved before it leaves.
    fn sent<E: Endpoint>(&self, boot: &Boot, request: &E) -> Result<RequestNumber, CallError> {
        let number = self.number();
        if !self.shared.lock().expect(number) {
            return Err(CallError::NotSent(NotSent::PendingFull));
        }
        if let Err(error) = self.send(Some(boot), number, request) {
            self.shared.lock().forget(number);
            return Err(error);
        }
        Ok(number)
    }

    /// Send `request` to `boot` without waiting: its response's slot is
    /// reserved before it leaves, and [`Link::wait`] takes the response.
    /// Meanwhile the link serves other requests to this device.
    ///
    /// # Errors
    /// The request was not sent: [`CallError::NotSent`].
    pub fn post<E: Whole>(&self, boot: &Boot, request: E) -> Result<Posted<E>, CallError> {
        Ok(Posted {
            request: self.sent(boot, &request)?,
            response: core::marker::PhantomData,
        })
    }

    /// Wait up to `timeout` for the response to `posted`, a request this
    /// link sent to `boot`. Without one, the request is unconfirmed. Either
    /// way its slot is released: a later answer to it is unawaited.
    ///
    /// # Errors
    /// As [`Link::call`].
    pub fn wait<E: Whole>(
        &self,
        boot: &Boot,
        posted: Posted<E>,
        timeout: Duration,
    ) -> Result<E::Response<'static>, CallError> {
        let request = posted.request;
        let result = self.answer(boot, request, timeout);
        self.shared.lock().forget(request);
        whole::<E>(&result?)
    }

    /// Ask `request` of `boot`, whose answer opens a stream, and give it credit for `window`
    /// events; as they are taken the credit is given again, so no more are kept here. Whether the
    /// stream is open the answer says.
    ///
    /// # Errors
    /// As [`Link::call`].
    pub fn open<E: Opens + Whole>(
        &self,
        boot: &Boot,
        request: E,
        window: NonZeroU16,
        timeout: Duration,
    ) -> Result<(E::Response<'static>, Stream<E>), CallError> {
        let number = self.number();
        let stream = Stream {
            request: number,
            window,
            owed: 0,
            shared: Arc::clone(&self.shared),
            events: core::marker::PhantomData,
        };
        {
            let mut state = self.shared.lock();
            if !state.expect(number) {
                return Err(CallError::NotSent(NotSent::PendingFull));
            }
            state.follow(number, window.get());
        }
        let answer = self
            .send(Some(boot), number, &request)
            // It arrives behind the opening, in the order of the line.
            .and_then(|()| self.credit(boot, number, window.get()))
            .and_then(|()| self.answer(boot, number, timeout));
        self.shared.lock().forget(number);
        Ok((whole::<E>(&answer?)?, stream))
    }

    /// The next event of `stream`, which `boot` gives; none where none came `within`.
    ///
    /// # Errors
    /// The stream has ended: [`CallError::Gap`] behind the last event before the gap, or as
    /// [`Link::call`].
    pub fn next<E: Opens>(
        &self,
        boot: &Boot,
        stream: &mut Stream<E>,
        within: Duration,
    ) -> Result<Option<Told>, CallError> {
        let waiting = self.waiting();
        let deadline = waiting.clock.now().saturating_add(span(within));
        let request = stream.request;
        let next = self.until(&waiting, boot, request, deadline, |state| {
            state.next(request).map(|came| match came {
                Streamed::Event(payload) => Ok(payload),
                Streamed::Gap(missed) => Err(CallError::Gap {
                    missed: missed.get(),
                }),
            })
        });
        let event = match next {
            Ok(event) => event,
            Err(CallError::Unconfirmed { .. }) => return Ok(None),
            Err(error) => return Err(error),
        };
        stream.owed = stream.owed.saturating_add(1);
        // By halves of the window: a credit an event would be as many frames again.
        if stream.owed >= stream.window.get().div_ceil(2) {
            let more = std::mem::take(&mut stream.owed);
            self.shared.lock().give(request, more);
            self.credit(boot, request, more)?;
        }
        Ok(Some(Told(event)))
    }

    /// Give `boot` credit for `events` more of the stream that `request` opened.
    fn credit(&self, boot: &Boot, request: RequestNumber, events: u16) -> Result<(), CallError> {
        let credit = Asked::Credit(Credit { request, events });
        self.queue(boot.start, |place, head| write_asked(place, head, &credit))
    }

    /// Wait up to `slice` for the response to `posted`, for a caller that has
    /// work between its waits; without one the request stays posted.
    ///
    /// # Errors
    /// No response yet: the posted request, whose last wait is
    /// [`Link::wait`]'s. Inside, as [`Link::call`].
    pub fn poll<E: Whole>(
        &self,
        boot: &Boot,
        posted: Posted<E>,
        slice: Duration,
    ) -> Result<Result<E::Response<'static>, CallError>, Posted<E>> {
        let request = posted.request;
        let result = self.answer(boot, request, slice);
        if matches!(result, Err(CallError::Unconfirmed { .. })) {
            return Err(posted);
        }
        self.shared.lock().forget(request);
        Ok(result.and_then(|payload| whole::<E>(&payload)))
    }

    fn answer(
        &self,
        boot: &Boot,
        request: RequestNumber,
        timeout: Duration,
    ) -> Result<Zeroizing<Vec<u8>>, CallError> {
        let waiting = self.waiting();
        let deadline = waiting.clock.now().saturating_add(span(timeout));
        self.until(&waiting, boot, request, deadline, |state| {
            state.said(request).map(|said| match said {
                Said::Answer(payload) => Ok(payload),
                Said::Refusal(reason) => Err(CallError::Rejected(reason)),
            })
        })
    }

    /// Wait until `look` finds what `request` to `boot` came to, or it is known that nothing
    /// will.
    fn until<T>(
        &self,
        waiting: &Waiting<'_>,
        boot: &Boot,
        request: RequestNumber,
        deadline: Instant,
        mut look: impl FnMut(&mut State) -> Option<Result<T, CallError>>,
    ) -> Result<T, CallError> {
        let mut state = self.shared.lock();
        loop {
            if let Some(found) = look(&mut state) {
                return found;
            }
            if let Some(error) = state.failure() {
                return Err(error.clone().into());
            }
            if let Runs::Another { boot_id } = state.runs(boot.boot_id) {
                return Err(CallError::Rebooted { boot_id });
            }
            if waiting.clock.now() >= deadline {
                return Err(CallError::Unconfirmed {
                    request_id: request.0,
                });
            }
            state = self.wait_for(waiting, state, deadline)?;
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
            if state.failure().is_some() || state.runs(boot_id) != Runs::NoOther {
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

    /// The device's diagnostic lines since the last call, as text, those of its log, and how
    /// many were lost.
    pub fn take_notes(&self) -> DeviceNotes {
        self.shared.lock().take_notes()
    }

    /// Queue `message` for the worker without waiting: an error means the
    /// frame did not leave the host. Without a boot it is to whoever runs.
    fn send<M: Message>(
        &self,
        boot: Option<&Boot>,
        request: RequestNumber,
        message: &M,
    ) -> Result<(), CallError> {
        let start = boot.map_or(0, |boot| boot.start);
        let boot = boot.map_or(0, |boot| boot.boot_id);
        self.queue(start, |place, head| {
            write_request(place, head, boot, request, message)
        })
    }

    /// Queue the next frame, which `make` makes, to the start `start`.
    fn queue(
        &self,
        start: u8,
        make: impl FnOnce(&mut [u8], Head) -> Result<&[u8], Full>,
    ) -> Result<(), CallError> {
        // The frames leave in the order of their numbers: the queue is entered under the lock.
        let mut number = self
            .next_frame
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let head = Head {
            start,
            number: *number,
        };
        let mut place = Zeroizing::new([0; PLACE]);
        let frame = Zeroizing::new(
            make(place.as_mut_slice(), head)
                .map_err(|Full| CallError::NotSent(NotSent::Encode))?
                .to_vec(),
        );
        self.outbound.try_send(frame).map_err(|error| {
            CallError::NotSent(match error {
                mpsc::TrySendError::Full(_) => NotSent::QueueFull,
                mpsc::TrySendError::Disconnected(_) => NotSent::LinkEnded,
            })
        })?;
        *number = number.wrapping_add(1);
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
