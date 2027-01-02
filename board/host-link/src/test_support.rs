//! A simulated device for the link's and its users' tests: it writes frames
//! of its own boot and sequence and reads the host's requests. Its link
//! runs on virtual time ([`VirtualTime`]), which moves only when the device
//! lets a wait of the link go unanswered.

#![expect(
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
use oer_protocols_host_link_wire::{
    Answer, Asked, Credit, Head, Hello, Key, LaneNames, Message, PLACE, Piece, Receiver, Refusal,
    RejectReason, RequestNumber, Sent, Table, base::KeysSaid, read, write_answer, write_event,
    write_sent,
};
use serde::de::DeserializeOwned;

use oer_host_os_clock::{VirtualTime, WaitClock};

use crate::{Link, Shared};

/// The Hello of an image that serves no keys, of whichever boot sends it.
pub const HELLO: Hello = Hello {
    boot: 0,
    image: 0,
    table: Table(0),
    keys: KeysSaid {
        count: 0,
        digest: 0,
    },
    lanes: LaneNames::NONE,
};

/// The device end of a link.
pub struct Device {
    stream: UnixStream,
    /// The host's frames, across reads, and the requests read but not taken.
    receiver: Receiver<PLACE>,
    requests: VecDeque<Request>,
    credits: VecDeque<Credit>,
    /// The time of the host's link to this device.
    time: Arc<VirtualTime>,
    /// The state of the host's link to this device, which its worker
    /// notifies after every read.
    link: Arc<Shared>,
    /// The frames [`Self::send`] wrote, on the link's count of frames.
    written: u32,
    pub boot_id: u64,
    /// The low octet of the number of its start.
    pub start: u8,
    /// The number of the next frame the device writes.
    pub sequence: u16,
}

/// A request the device read.
pub struct Request {
    pub boot_id: u64,
    pub request_id: u16,
    pub key: Key,
    pub payload: Vec<u8>,
}

impl Request {
    /// The request as `M`, when it is one.
    pub fn decode<M: Message + DeserializeOwned>(&self) -> Option<M> {
        (self.key == M::KEY)
            .then(|| read(&self.payload).ok())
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
            receiver: Receiver::new(),
            requests: VecDeque::new(),
            credits: VecDeque::new(),
            time,
            link: Arc::clone(&link.shared),
            written: 0,
            boot_id,
            start: 1,
            sequence: 0,
        };
        (device, link)
    }

    /// The next frame of the device, made by `make`.
    fn frame(
        &mut self,
        make: impl FnOnce(&mut [u8], Head) -> Result<&[u8], oer_protocols_host_link_wire::Full>,
    ) {
        let head = Head {
            start: self.start,
            number: self.sequence,
        };
        let mut place = [0; PLACE];
        let frame = make(&mut place, head).expect("the frame is made");
        self.sequence = self.sequence.wrapping_add(1);
        self.stream.write_all(frame).expect("the host reads");
        self.written = self.written.saturating_add(1);
    }

    fn say(&mut self, sent: &Sent<'_>) {
        self.frame(|place, head| write_sent(place, head, sent));
    }

    /// Say `hello` as this boot's.
    pub fn hello(&mut self, hello: Hello) {
        let boot = self.boot_id;
        self.say(&Sent::Hello(Hello { boot, ..hello }));
    }

    /// Write `body` as the answer to `request_id`.
    pub fn send<M: Message>(&mut self, request_id: u16, body: &M) {
        self.frame(|place, head| write_answer(place, head, RequestNumber(request_id), body));
    }

    /// Write `body` as an event of the stream that `request_id` opened.
    pub fn event<M: Message>(&mut self, request_id: u16, body: &M) {
        self.frame(|place, head| write_event(place, head, RequestNumber(request_id), body));
    }

    /// Refuse `request_id` for `reason`.
    pub fn refuse(&mut self, request_id: u16, reason: RejectReason) {
        self.say(&Sent::Refusal(Refusal {
            request: RequestNumber(request_id),
            reason,
        }));
    }

    /// Say something that no request asked for: an answer to the number 0, which the link gives
    /// to none.
    pub fn unasked(&mut self) {
        self.say(&Sent::Answer(Answer {
            request: RequestNumber(0),
            payload: &[],
        }));
    }

    /// Restart as boot `boot_id`: its Hello, `hello`, first.
    pub fn reboot(&mut self, boot_id: u64, hello: Hello) {
        self.reboot_without_hello(boot_id);
        self.hello(hello);
    }

    /// Restart as boot `boot_id` whose Hello is lost: its next frame shows
    /// that another start runs, and not which boot it is.
    pub fn reboot_without_hello(&mut self, boot_id: u64) {
        self.boot_id = boot_id;
        self.start = self.start.wrapping_add(1);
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
        self.heard(|device| device.requests.pop_front())
    }

    /// The next credit the host gave, as the case expects it: which stream's, and for how many
    /// events.
    pub fn expect_credit(&mut self) -> (u16, u16) {
        let credit = self
            .heard(|device| device.credits.pop_front())
            .expect("the host's credit did not come: the line closed without it");
        (credit.request.0, credit.events)
    }

    /// What `take` finds among what the host wrote, read on until it does.
    fn heard<T>(&mut self, take: impl Fn(&mut Self) -> Option<T>) -> Option<T> {
        let mut buffer = [0; 256];
        loop {
            if let Some(taken) = take(self) {
                return Some(taken);
            }
            let length = self.stream.read(&mut buffer).ok()?;
            if length == 0 {
                return None;
            }
            let mut octets = &buffer[..length];
            while let Some(piece) = self.receiver.next(&mut octets) {
                let Piece::Frame(frame) = piece else { continue };
                match frame.asked() {
                    Ok(Asked::Request(asked)) => self.requests.push_back(Request {
                        boot_id: asked.boot,
                        request_id: asked.request.0,
                        key: asked.key,
                        payload: asked.payload.to_vec(),
                    }),
                    Ok(Asked::Credit(credit)) => self.credits.push_back(credit),
                    Err(_) => {}
                }
            }
        }
    }
}
