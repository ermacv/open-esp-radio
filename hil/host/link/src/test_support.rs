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
    sync::{Arc, PoisonError},
};

use oer_portable_time_contracts_clock::Clock as _;
use oer_portable_time_values::Instant;
use oer_protocols_hil_protocol::{
    Envelope, FrameDecoder, FrameEncoder, Key, Message, WireKind, base::Hello,
};

use oer_os_clock::{VirtualTime, WaitClock};

use crate::{Link, Shared};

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
        let link = Link::start(Box::new(host), Arc::clone(&time) as Arc<dyn WaitClock>)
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

    /// The next request the host wrote, as the case expects it: a request
    /// that has not come when the host closes the line fails the case with
    /// that statement. A case closes the line once the host's call it
    /// serves returned (it lets its link go), so this read ends by itself.
    pub fn expect_request(&mut self) -> Request {
        self.request()
            .expect("the host's request did not come: the line closed without it")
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
