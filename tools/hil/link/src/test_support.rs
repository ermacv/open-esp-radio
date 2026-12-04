//! A simulated device for the link's and its users' tests: it writes frames
//! of its own boot and sequence and reads the host's requests. Its link
//! runs on virtual time ([`VirtualTime`]), which moves only when the device
//! lets a wait of the link go unanswered.

#![allow(
    clippy::expect_used,
    clippy::indexing_slicing,
    reason = "test support: a test may panic"
)]

use std::{
    collections::VecDeque,
    io::{Read, Write},
    os::unix::net::UnixStream,
    sync::{Arc, Mutex, PoisonError},
    task::Waker,
};

use oer_portable_clock::Clock as _;
use oer_portable_time::Instant;
use oer_portable_time_virtual::VirtualClock;
use oer_protocols_hil_protocol::{
    Envelope, FrameDecoder, FrameEncoder, Key, Message, WireKind, base::Hello,
};

use crate::{Link, LinkClock, Shared};

/// How long a wait of the link blocks without its device saying it will not
/// be answered, in the host's time, before the virtual time gives it up and
/// moves to its deadline: the bound that only ends a hung test.
pub const PATIENCE: std::time::Duration = std::time::Duration::from_secs(30);

/// Virtual time for one link: it stands still until the device declares a
/// wait of the link unanswered ([`VirtualTime::unanswered`]), which moves it
/// to that wait's deadline. Answered waits never see their deadline: a
/// test's timeouts are what the code passes, in virtual time.
pub struct VirtualTime {
    inner: Mutex<Inner>,
}

struct Inner {
    clock: VirtualClock<1>,
    /// The waits that block now, one a waker.
    waits: Vec<Blocked>,
    /// Unanswered waits declared before they blocked: each ends the next
    /// wait that blocks at its deadline.
    unanswered: usize,
}

struct Blocked {
    waker: Waker,
    deadline: Instant,
    /// When, in the host's time, the wait first blocked for this deadline.
    since: std::time::Instant,
}

impl VirtualTime {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(Inner {
                clock: VirtualClock::new(),
                waits: Vec::new(),
                unanswered: 0,
            }),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The device will answer what the link waits for now with nothing:
    /// time moves to the deadline of the wait that blocks, or, when none
    /// blocks yet, to the deadline of the next one that does.
    pub fn unanswered(&self) {
        let woken = {
            let mut inner = self.lock();
            let now = inner.clock.now();
            let Some(deadline) = inner
                .waits
                .iter()
                .map(|wait| wait.deadline)
                .filter(|deadline| *deadline > now)
                .min()
            else {
                inner.unanswered += 1;
                return;
            };
            inner.clock.advance_to(deadline);
            let (woken, waiting) = std::mem::take(&mut inner.waits)
                .into_iter()
                .partition::<Vec<_>, _>(|wait| wait.deadline <= deadline);
            inner.waits = waiting;
            woken
        };
        // Outside the lock: a waker takes its link's state, whose holder
        // may be asking this clock.
        for wait in woken {
            wait.waker.wake();
        }
    }
}

impl oer_portable_clock::Clock for VirtualTime {
    fn now(&self) -> Instant {
        self.lock().clock.now()
    }
}

impl LinkClock for VirtualTime {
    /// Wakes no one: its own caller holds its link's state, which a waker
    /// takes. A wait it moves time for returns at once and looks again.
    fn wake_at(&self, deadline: Instant, waker: &Waker) -> std::time::Duration {
        let mut inner = self.lock();
        if inner.clock.now() >= deadline {
            return std::time::Duration::ZERO;
        }
        if inner.unanswered > 0 {
            inner.unanswered -= 1;
            inner.clock.advance_to(deadline);
            return std::time::Duration::ZERO;
        }
        let since = match inner
            .waits
            .iter()
            .position(|wait| wait.waker.will_wake(waker))
        {
            Some(index) => {
                let wait = inner.waits.swap_remove(index);
                if wait.deadline == deadline {
                    wait.since
                } else {
                    std::time::Instant::now()
                }
            }
            None => std::time::Instant::now(),
        };
        let blocked = since.elapsed();
        if blocked >= PATIENCE {
            inner.clock.advance_to(deadline);
            return std::time::Duration::ZERO;
        }
        inner.waits.push(Blocked {
            waker: waker.clone(),
            deadline,
            since,
        });
        PATIENCE - blocked
    }

    fn ended(&self, waker: &Waker) {
        self.lock()
            .waits
            .retain(|wait| !wait.waker.will_wake(waker));
    }
}

/// The Hello of an image that serves no keys.
pub const HELLO: Hello = Hello {
    keys: 0,
    keys_digest: 0,
    image_crc32: 0,
};

/// The device end of a link.
pub struct Device {
    stream: UnixStream,
    encoder: FrameEncoder,
    /// The host's frames, across reads, and the requests read but not taken.
    decoder: FrameDecoder,
    requests: VecDeque<Request>,
    /// The time of the host's link to this device.
    time: Arc<VirtualTime>,
    /// The state of the host's link to this device, which its worker
    /// notifies after every read.
    link: Arc<Shared>,
    /// The frames [`Self::send`] wrote, on the link's count of frames.
    written: u32,
    pub boot_id: u64,
    /// The sequence number of the next frame the device writes.
    pub sequence: u32,
}

/// A request the device read.
pub struct Request {
    pub boot_id: u64,
    pub request_id: u32,
    pub key: Key,
    pub payload: Vec<u8>,
}

impl Request {
    /// The request as `M`, when it is one.
    pub fn decode<M: Message>(&self) -> Option<M> {
        (self.key == M::KEY)
            .then(|| postcard::from_bytes(&self.payload).ok())
            .flatten()
    }
}

impl Device {
    /// A device of boot `boot_id` and the host's link to it, on virtual
    /// time.
    pub fn new(boot_id: u64) -> (Self, Link) {
        let (device, host) = UnixStream::pair().expect("a socket pair");
        let time = VirtualTime::new();
        let link = Link::start(Box::new(host), Arc::clone(&time) as Arc<dyn LinkClock>)
            .expect("the link starts");
        let device = Self {
            stream: device,
            encoder: FrameEncoder::new(),
            decoder: FrameDecoder::new(),
            requests: VecDeque::new(),
            time,
            link: Arc::clone(&link.shared),
            written: 0,
            boot_id,
            sequence: 0,
        };
        (device, link)
    }

    /// Write `body` as the answer to `request_id` (0: unsolicited).
    pub fn send<M: Message>(&mut self, request_id: u32, body: M) {
        let frame = self
            .encoder
            .encode(&Envelope::new(
                self.boot_id,
                self.sequence,
                0,
                request_id,
                body,
            ))
            .expect("the frame encodes")
            .to_vec();
        self.sequence += 1;
        self.stream.write_all(&frame).expect("the host reads");
        self.written = self.written.saturating_add(1);
    }

    /// Restart as boot `boot_id`: its Hello, `hello`, first.
    pub fn reboot(&mut self, boot_id: u64, hello: Hello) {
        self.boot_id = boot_id;
        self.sequence = 0;
        self.send(0, hello);
    }

    /// Restart as boot `boot_id` whose Hello is lost: its next frame shows
    /// the boot without one.
    pub fn reboot_without_hello(&mut self, boot_id: u64) {
        self.boot_id = boot_id;
        self.sequence = 0;
    }

    /// The device will send nothing for what the link waits for now: a
    /// request it lets go unanswered, or a Hello lost before the link
    /// opened. The link's wait ends at its deadline ([`VirtualTime`]).
    ///
    /// Every frame the device wrote before is taken in by the link first:
    /// time moves only once the link's worker has counted each frame
    /// [`Self::send`] wrote, or the link has ended. Bytes of
    /// [`Self::write`] are not counted.
    pub fn unanswered(&self) {
        {
            // The worker counts a chunk's frames and notifies under the
            // state's lock, and records its failure there when it stops.
            let state = self.link.lock();
            let _taken_in = self
                .link
                .changed
                .wait_while(state, |state| {
                    state.counters.frames < self.written && state.failure().is_none()
                })
                .unwrap_or_else(PoisonError::into_inner);
        }
        // Outside the link's lock: the time wakes the link's waits, whose
        // waker takes it.
        self.time.unanswered();
    }

    /// The link's time now.
    pub fn now(&self) -> Instant {
        self.time.now()
    }

    /// Write raw bytes, such as a diagnostic line.
    pub fn write(&mut self, bytes: &[u8]) {
        self.stream.write_all(bytes).expect("the host reads");
    }

    /// The next request the host wrote; `None` once the host closed.
    /// Requests that arrive in one read are taken one a call, in order.
    pub fn request(&mut self) -> Option<Request> {
        let mut buffer = [0; 256];
        loop {
            if let Some(request) = self.requests.pop_front() {
                return Some(request);
            }
            let length = self.stream.read(&mut buffer).ok()?;
            if length == 0 {
                return None;
            }
            let requests = &mut self.requests;
            self.decoder
                .feed(WireKind::Command, &buffer[..length], |frame| {
                    if let Ok(frame) = frame {
                        requests.push_back(Request {
                            boot_id: frame.boot_id,
                            request_id: frame.request_id,
                            key: frame.key,
                            payload: frame.payload.to_vec(),
                        });
                    }
                });
        }
    }
}
