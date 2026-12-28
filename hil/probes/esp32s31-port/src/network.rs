//! What stands behind the engine in a network's place, on the application's level: over the bridge's port it
//! writes the frames that the host asked for and reads those that came. It answers every buffer that it is
//! lent, with a frame or unused: one that is not answered holds its category for every peer of the radio.

use core::{
    future::{Future as _, poll_fn},
    task::{Context, Poll},
};

use oer_hil_agent::lent;
use oer_hil_services_wifi_port::{self as service, Category, Forwarded, FromPeer, Pace, Queues};
use oer_portable_memory_placement::pinned;
use oer_portable_time_contracts_clock::{Clock as _, Timer as _};
use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_bounded::{Index, bits::U8};
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_network_contracts_ethernet::{
    Answer, Asked, CopyPlace, EthernetFrame as _, EthernetFrameView, FramePort as _,
    FrameSource as _, Holding, Keep, Lent, More, PortWakes as _, Priority, Slot, Taken,
};
use oer_soc_espressif_esp32s31_composition::start::Timer;

use crate::ask::To;
use crate::memory::{Behind, Block, COPIES, Held, NetPort, SIDES, STAGING, UNITS};
use crate::radio::Identity;

/// The address of a group's frames.
const EVERYBODY: [u8; 6] = [0xff; 6];
/// An Ethernet header's octets.
const HEADER: usize = 14;
/// The frames that wait at the most to be forwarded, of one peer.
///
/// A peer sends one in 2 ms, and a chain waits for the channel while others hold it: the longest such
/// pause that was seen is 17.3 ms, nine frames (`HW_WIFIMAC_PRIMARY_BUSY_HAS_OWN_FRAMES_20261228`).
const WAITING: usize = 16;
/// Those of them that wait where the hardware wrote them. The others are copied, so that the ring
/// has its places: a network of its own would copy or refuse them too.
const HELD: usize = 0;
const _: () = {
    // The two ways', those on their way to the network, and the place that the engine leaves free.
    if HELD * 2 + UNITS + 1 >= STAGING {
        panic!("the ring has a place for the next unit");
    }
};
/// A measure: the turns of the network, and those that read a frame.
pub(crate) static TURNS: [core::sync::atomic::AtomicU32; 2] =
    [const { core::sync::atomic::AtomicU32::new(0) }; 2];

/// The bound of a wait, far above the time of the frames of one request.
const BOUND: Duration = Duration::from_secs(5);

/// What the console's task asks of the network.
#[derive(Clone, Copy)]
pub(crate) enum Order {
    /// The peer `at` has this address from now on, or no link.
    Peer { at: u8, is: Option<[u8; 6]> },
    /// Nobody has a link, nothing waits, and the counts begin anew.
    Rest,
    /// Frames for `to`, whose address is `address`.
    Offer(Offer),
    /// Nothing waits any more.
    Withdraw,
    /// Wait until every offered frame is written.
    Written,
    /// The counts, which begin anew.
    Take,
    /// Wait until so many whole frames more came.
    Receives(u16),
    /// Frames of each of the two go on to the other from now on.
    Relay { over: Queues, between: [[u8; 6]; 2] },
    /// No more, once what came is written.
    EndRelay,
    /// Each frame of this address is answered.
    Echo([u8; 6]),
    /// So many frames to it, each answered.
    Ping {
        to: [u8; 6],
        frames: u16,
        micros: u16,
    },
}

/// The frames that the host asked for.
#[derive(Clone, Copy)]
pub(crate) struct Offer {
    pub(crate) to: To,
    pub(crate) address: [u8; 6],
    pub(crate) first: u16,
    pub(crate) frames: u16,
    pub(crate) pace: Pace,
    pub(crate) category: Category,
    /// A stream's payload, or zero.
    pub(crate) octets: usize,
}

/// What the network answers.
#[derive(Clone, Copy)]
pub(crate) enum Said {
    Done,
    /// Not within the bound; nothing waits any more.
    Hung,
    Took(Came),
    /// It forwarded so, by these queues.
    Relayed {
        over: Queues,
        of: [Forwarded; 2],
    },
    /// It forwards nothing.
    NoRelay,
    Pinged {
        answered: u16,
        sum: u32,
        longest: u32,
    },
}

/// What came since it was asked last.
#[derive(Clone, Copy, Default)]
pub(crate) struct Came {
    pub(crate) from: [FromPeer; service::PEERS],
    pub(crate) group: FromPeer,
    /// The frames that were read where the hardware wrote them, and those that were copied.
    pub(crate) lent: u16,
    pub(crate) copied: u16,
}

/// The answering end of the network's orders.
pub(crate) type Orders = lent::Asks<'static, 'static, Order, Said>;

/// One interface's port, and the board's address there.
pub(crate) struct Side {
    pub(crate) port: &'static mut NetPort,
    pub(crate) own: [u8; 6],
}

/// The network of the board's interfaces.
pub(crate) struct Network {
    sides: [Side; SIDES],
    /// The places to copy into that are here.
    spare: heapless::Vec<Block, { SIDES * COPIES }>,
    peers: [Option<[u8; 6]>; service::PEERS],
    work: Work,
    /// The frames that go on, by the peer that they are of.
    ways: &'static mut [Way; 2],
    came: Came,
}

/// What it has to send.
enum Work {
    Nothing,
    Offers(Offers),
    Relays(Relays),
    Echoes(Echoes),
    Pings(Pings),
}

/// The numbers that are to be answered.
struct Echoes {
    to: [u8; 6],
    waiting: heapless::Deque<u16, 8>,
}

/// The frames that ask for an answer.
struct Pings {
    to: [u8; 6],
    number: u16,
    left: u16,
    every: Duration,
    due: Instant,
    out: Option<(u16, Instant)>,
    answered: u16,
    sum: u32,
    longest: u32,
}

impl Pings {
    fn write(&mut self, own: [u8; 6], slot: &mut Slot<'_>, now: Instant) -> Answer {
        if self.left == 0 || self.due > now {
            return Answer::Unused;
        }
        self.number = self.number.wrapping_add(1);
        self.left = self.left.saturating_sub(1);
        self.out = Some((self.number, now));
        self.due = now.saturating_add(self.every);
        write_of(
            slot,
            (self.to, own),
            (self.number, service::SHORT),
            More::No,
        )
    }

    fn came(&mut self, number: u16, now: Instant) {
        if let Some((_, went)) = self.out.take_if(|(of, _)| *of == number) {
            let took = now.saturating_duration_since(went).as_micros();
            let took = u32::try_from(took).unwrap_or(u32::MAX);
            self.answered = self.answered.saturating_add(1);
            self.sum = self.sum.saturating_add(took);
            self.longest = self.longest.max(took);
        }
    }
}

/// The number of a stream's frame.
fn number_of(payload: &[u8]) -> u16 {
    payload
        .first_chunk()
        .map_or(0, |number| u16::from_le_bytes(*number))
}

/// A frame of `number` and `octets`, by blocks: the network's writing is not what is measured.
fn write_of(
    slot: &mut Slot<'_>,
    (to, own): ([u8; 6], [u8; 6]),
    (number, octets): (u16, usize),
    more: More,
) -> Answer {
    let room = slot.octets();
    let parts: [&[u8]; 5] = [
        &to,
        &own,
        &service::ETHERTYPE,
        &number.to_le_bytes(),
        service::PATTERN.get(2..octets).unwrap_or_default(),
    ];
    let mut at = 0_usize;
    for part in parts {
        let end = at.saturating_add(part.len());
        if let Some(place) = room.get_mut(at..end) {
            place.copy_from_slice(part);
        }
        at = end;
    }
    match slot.filled(at) {
        Some(frame) => Answer::Written { frame, more },
        None => Answer::Unused,
    }
}

/// The offered frames that are not written yet.
struct Offers {
    side: usize,
    to: [u8; 6],
    priority: Priority,
    number: u16,
    left: u16,
    pace: Pace,
    /// The next goes no sooner.
    due: Instant,
    octets: usize,
}

/// The two peers whose frames go on to each other.
struct Relays {
    over: Queues,
    between: [[u8; 6]; 2],
}

/// The frames of one of the two that wait for the other's buffers.
pub(crate) struct Way {
    waiting: heapless::Deque<Waits, WAITING>,
    counts: Forwarded,
}

impl Way {
    /// No frame waits, and none was counted.
    pub(crate) const fn new() -> Self {
        Self {
            waiting: heapless::Deque::new(),
            counts: Forwarded {
                came: 0,
                copied: 0,
                deepest: 0,
                dropped: 0,
            },
        }
    }

    /// The frames that wait go home, and the counts begin anew: what they were.
    fn ends(&mut self) -> Forwarded {
        self.waiting.clear();
        core::mem::take(&mut self.counts)
    }

    /// Whether one more may wait where it lies.
    fn may_hold(&self) -> bool {
        let held = |waits: &&Waits| matches!(waits, Waits::Held(_));
        self.waiting.iter().filter(held).count() < HELD
    }

    /// A frame of `payload` waits copied; one that is none of a relay's is dropped.
    fn copies(&mut self, payload: &[u8]) {
        match payload.first_chunk::<{ service::PAYLOAD }>() {
            Some(octets) if payload.len() == octets.len() => self.put(Waits::Copied(*octets)),
            _ => self.counts.dropped = self.counts.dropped.saturating_add(1),
        }
    }

    /// `waits` goes behind the others, or is dropped.
    fn put(&mut self, waits: Waits) {
        if self.waiting.push_back(waits).is_err() {
            self.counts.dropped = self.counts.dropped.saturating_add(1);
        }
        let deep = u16::try_from(self.waiting.len()).unwrap_or(u16::MAX);
        self.counts.deepest = self.counts.deepest.max(deep);
    }
}

/// A frame that waits to be forwarded.
enum Waits {
    /// In the unit that it came in.
    Held(Held),
    /// Its payload, copied.
    Copied([u8; service::PAYLOAD]),
}

/// The priority `number` of a frame.
const fn priority(number: U8<3>) -> Priority {
    Priority::new(number)
}

/// The priority of a frame of `category`.
const fn priority_of(category: Category) -> Priority {
    match category {
        Category::BestEffort => Priority::BEST_EFFORT,
        Category::Background => priority(U8::constant::<1>()),
        Category::Video => priority(U8::constant::<5>()),
        Category::Voice => priority(U8::constant::<6>()),
    }
}

/// The priority of a frame that is forwarded to the first or the second of the two.
fn relayed_as(over: Queues, to: Index<2>) -> Priority {
    match over {
        Queues::One => Priority::BEST_EFFORT,
        Queues::Two if to == Index::FIRST => priority_of(Category::Voice),
        Queues::Two => priority_of(Category::Video),
    }
}

/// The interface whose peers have the host's number of `to`: of a radio that is both, peer zero is the
/// station's.
const fn side_of(to: To) -> usize {
    match to {
        To::Peer(0) => 0,
        To::Peer(_) | To::Group => SIDES - 1,
    }
}

/// `payload` behind the header of a frame from `own` to `to`, in the room that was lent for it.
fn write(slot: &mut Slot<'_>, (to, own): ([u8; 6], [u8; 6]), payload: &[u8], more: More) -> Answer {
    let header = to.into_iter().chain(own).chain(service::ETHERTYPE);
    let octets = header.chain(payload.iter().copied());
    for (room, octet) in slot.octets().iter_mut().zip(octets) {
        *room = octet;
    }
    match slot.filled(HEADER.saturating_add(payload.len())) {
        Some(frame) => Answer::Written { frame, more },
        // Longer than a frame here: it goes nowhere.
        None => Answer::Unused,
    }
}

impl Offers {
    fn new(offer: &Offer, now: Instant) -> Self {
        Self {
            side: side_of(offer.to),
            to: offer.address,
            priority: priority_of(offer.category),
            number: offer.first,
            left: offer.frames,
            pace: offer.pace,
            due: now,
            octets: offer.octets,
        }
    }

    /// Whether the next frame may go at `now`.
    fn goes(&self, now: Instant) -> bool {
        self.left > 0 && self.due <= now
    }

    fn write(&mut self, own: [u8; 6], asked: Asked, slot: &mut Slot<'_>, now: Instant) -> Answer {
        if !self.goes(now) || !asked.has(Eui48::new(self.to), self.priority) {
            return Answer::Unused;
        }
        let number = self.number;
        self.number = self.number.wrapping_add(1);
        self.left = self.left.saturating_sub(1);
        if let Pace::Every { micros } = self.pace {
            self.due = now.saturating_add(Duration::from_micros(micros.into()));
        }
        let more = if self.goes(now) { More::Yes } else { More::No };
        if self.octets > 0 {
            return write_of(slot, (self.to, own), (number, self.octets), more);
        }
        write(slot, (self.to, own), &service::payload(number), more)
    }
}

impl Relays {
    /// The way of a frame from `source`.
    fn of<'w>(&self, source: Eui48, ways: &'w mut [Way; 2]) -> Option<&'w mut Way> {
        let from = |of: &[u8; 6]| Eui48::new(*of) == source;
        let at = self.between.iter().position(from)?;
        ways.get_mut(at)
    }

    /// Each way that has a frame, with the address and the priority that it goes to.
    fn waits(&self, ways: &[Way; 2]) -> impl Iterator<Item = (Index<2>, [u8; 6], Priority)> {
        Index::<2>::every().filter_map(|from| {
            let to = Index::<2>::every().find(|to| *to != from)?;
            (!from.entry(ways).waiting.is_empty())
                .then(|| (from, to.read(&self.between), relayed_as(self.over, to)))
        })
    }

    fn write(
        &self,
        ways: &mut [Way; 2],
        own: [u8; 6],
        asked: Asked,
        slot: &mut Slot<'_>,
    ) -> Answer {
        let mut waits = self.waits(ways);
        let Some((from, to, _)) =
            waits.find(|(_, to, priority)| asked.has(Eui48::new(*to), *priority))
        else {
            return Answer::Unused;
        };
        drop(waits);
        let way = from.slot(ways);
        let Some(mut first) = way.waiting.pop_front() else {
            return Answer::Unused;
        };
        let more = if way.waiting.is_empty() {
            More::No
        } else {
            More::Yes
        };
        let payload = match &mut first {
            Waits::Held(held) => match held.view() {
                Ok(frame) => frame.payload,
                Err(_) => return Answer::Unused,
            },
            Waits::Copied(payload) => payload.as_slice(),
        };
        way.counts.copied = way.counts.copied.saturating_add(1);
        write(slot, (to, own), payload, more)
    }
}

impl Work {
    fn write(
        &mut self,
        ways: &mut [Way; 2],
        (own, asked): ([u8; 6], Asked),
        slot: &mut Slot<'_>,
        now: Instant,
    ) -> Answer {
        match self {
            Self::Nothing => Answer::Unused,
            Self::Offers(offers) => offers.write(own, asked, slot, now),
            Self::Relays(relays) => relays.write(ways, own, asked, slot),
            Self::Echoes(echoes) => {
                if !asked.has(Eui48::new(echoes.to), Priority::BEST_EFFORT) {
                    return Answer::Unused;
                }
                match echoes.waiting.pop_front() {
                    Some(number) => {
                        write_of(slot, (echoes.to, own), (number, service::SHORT), More::No)
                    }
                    None => Answer::Unused,
                }
            }
            Self::Pings(pings) => {
                if !asked.has(Eui48::new(pings.to), Priority::BEST_EFFORT) {
                    return Answer::Unused;
                }
                pings.write(own, slot, now)
            }
        }
    }

    /// When the next frame may go, if not at `now`.
    fn due(&self, now: Instant) -> Option<Instant> {
        match self {
            Self::Offers(offers) if offers.left > 0 && offers.due > now => Some(offers.due),
            Self::Pings(pings) if pings.due > now => Some(pings.due),
            _ => None,
        }
    }

    /// Whether every frame that was offered is written.
    const fn is_written(&self) -> bool {
        match self {
            Self::Offers(offers) => offers.left == 0,
            _ => true,
        }
    }
}

impl Came {
    /// `frame` came to the board's address `own`.
    fn read(
        &mut self,
        peers: &[Option<[u8; 6]>; service::PEERS],
        own: [u8; 6],
        frame: &EthernetFrameView<'_>,
    ) {
        let from = peers
            .iter()
            .position(|of| of.is_some_and(|of| Eui48::new(of) == frame.source));
        let known = from.is_some();
        let to_all = frame.destination.octets() == EVERYBODY;
        let of = if to_all {
            &mut self.group
        } else {
            // One of nobody's is counted as the first's, which it is not of.
            match self.from.get_mut(from.unwrap_or(0)) {
                Some(of) => of,
                None => return,
            }
        };
        let number = match frame.payload.first_chunk() {
            Some(number) => u16::from_le_bytes(*number),
            None => 0,
        };
        let sent = known
            && (to_all || frame.destination.octets() == own)
            && frame.ether_type.octets() == service::ETHERTYPE
            && (frame.payload == service::payload(number)
                || [service::FULL, service::SHORT].contains(&frame.payload.len())
                    && frame.payload.get(2..18) == service::PATTERN.get(2..18));
        if sent {
            of.came(number);
        } else {
            of.mismatched = of.mismatched.saturating_add(1);
        }
    }

    /// The whole frames of every peer.
    fn whole(&self) -> u16 {
        let of = |sum: u16, of: &FromPeer| sum.saturating_add(of.whole);
        self.from.iter().fold(0, of)
    }
}

impl Network {
    pub(crate) fn new(
        identity: &Identity,
        Behind {
            ports,
            blocks,
            ways,
        }: Behind,
    ) -> Self {
        let mut owns = crate::role::owns(identity).into_iter();
        Self {
            sides: ports.map(|port| Side {
                port,
                // An address a side.
                own: owns.next().unwrap_or(EVERYBODY),
            }),
            spare: blocks.iter_mut().map(Block).collect(),
            peers: [None; service::PEERS],
            work: Work::Nothing,
            ways,
            came: Came::default(),
        }
    }

    /// Read what came and answer what is lent, until neither port has anything: each wakes `cx` for what
    /// comes next.
    fn turn(&mut self, cx: &mut Context<'_>, now: Instant) {
        let read = &mut 0_u32;
        let Self {
            sides,
            spare,
            peers,
            work,
            ways,
            came,
        } = self;
        for (at, side) in sides.iter_mut().enumerate() {
            let own = side.own;
            loop {
                side.port.take_places(|| spare.pop());
                while reads(side, (peers, work, ways, came), spare, now) {
                    *read = read.saturating_add(1);
                }
                match work {
                    Work::Offers(offers) if offers.side == at && offers.goes(now) => {
                        let _way = side.port.raise(Eui48::new(offers.to), offers.priority);
                    }
                    Work::Relays(relays) => {
                        for (_, to, priority) in relays.waits(ways) {
                            let _way = side.port.raise(Eui48::new(to), priority);
                        }
                    }
                    Work::Echoes(echoes) if !echoes.waiting.is_empty() => {
                        let _way = side
                            .port
                            .raise(Eui48::new(echoes.to), Priority::BEST_EFFORT);
                    }
                    Work::Pings(pings) if pings.left > 0 && pings.due <= now => {
                        let _way = side.port.raise(Eui48::new(pings.to), Priority::BEST_EFFORT);
                    }
                    _ => {}
                }
                while side
                    .port
                    .lend(|asked, slot| work.write(ways, (own, asked), slot, now))
                    == Lent::One
                {}
                side.port.flush();
                if side.port.register(cx).is_pending() {
                    break;
                }
            }
        }
        let [turns, reads] = &TURNS;
        turns.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        reads.fetch_add(u32::from(*read > 0), core::sync::atomic::Ordering::Relaxed);
    }

    /// Turn after turn until `over`, or until `until` is past: whether it was over.
    async fn turns(
        &mut self,
        timer: &Timer<'_>,
        until: Option<Instant>,
        mut over: impl FnMut(&Self, &mut Context<'_>) -> bool,
    ) -> bool {
        loop {
            let now = timer.now();
            if until.is_some_and(|until| until <= now) {
                return false;
            }
            let due = self.work.due(now);
            let next = match (due, until) {
                (Some(due), Some(until)) => Some(due.min(until)),
                (one, other) => one.or(other),
            };
            pinned!(
                mut waits = async {
                    match next {
                        Some(next) => timer.wait_until(next).await,
                        None => core::future::pending().await,
                    }
                }
            );
            let is_over = poll_fn(|cx| {
                self.turn(cx, timer.now());
                if over(self, cx) {
                    return Poll::Ready(true);
                }
                // What was written moves the next one's time.
                if self.work.due(timer.now()) != due {
                    return Poll::Ready(false);
                }
                waits.as_mut().poll(cx).map(|()| false)
            })
            .await;
            if is_over {
                return true;
            }
        }
    }

    /// The answer of `order`.
    async fn does(&mut self, order: Order, timer: &Timer<'_>) -> Said {
        let bound = timer.now().checked_add(BOUND);
        match order {
            Order::Peer { at, is } => {
                if let Some(peer) = self.peers.get_mut(usize::from(at)) {
                    *peer = is;
                }
                Said::Done
            }
            Order::Rest => {
                self.peers = [None; service::PEERS];
                self.work = Work::Nothing;
                self.came = Came::default();
                Said::Done
            }
            Order::Offer(offer) => {
                self.work = Work::Offers(Offers::new(&offer, timer.now()));
                Said::Done
            }
            Order::Withdraw => {
                self.work = Work::Nothing;
                Said::Done
            }
            Order::Written => {
                if self
                    .turns(timer, bound, |net, _| net.work.is_written())
                    .await
                {
                    Said::Done
                } else {
                    self.work = Work::Nothing;
                    Said::Hung
                }
            }
            Order::Take => Said::Took(core::mem::take(&mut self.came)),
            Order::Receives(frames) => {
                self.came = Came::default();
                let _came = self
                    .turns(timer, None, |net, _| net.came.whole() >= frames)
                    .await;
                Said::Done
            }
            Order::Relay { over, between } => {
                let _none = self.ways.each_mut().map(Way::ends);
                self.work = Work::Relays(Relays { over, between });
                Said::Done
            }
            Order::EndRelay => {
                let written = |net: &Self, _: &mut Context<'_>| {
                    net.ways.iter().all(|way| way.waiting.is_empty())
                };
                let written = self.turns(timer, bound, written).await;
                // The units that wait go home.
                let of = self.ways.each_mut().map(Way::ends);
                match core::mem::replace(&mut self.work, Work::Nothing) {
                    Work::Relays(relays) if written => Said::Relayed {
                        over: relays.over,
                        of,
                    },
                    Work::Relays(_) => Said::Hung,
                    _ => Said::NoRelay,
                }
            }
            Order::Echo(to) => {
                self.work = Work::Echoes(Echoes {
                    to,
                    waiting: heapless::Deque::new(),
                });
                Said::Done
            }
            Order::Ping { to, frames, micros } => {
                let every = Duration::from_micros(micros.into());
                let now = timer.now();
                self.work = Work::Pings(Pings {
                    to,
                    number: 0,
                    left: frames,
                    every,
                    due: now,
                    out: None,
                    answered: 0,
                    sum: 0,
                    longest: 0,
                });
                let until = now.saturating_add(Duration::from_secs(12));
                let _ended = self
                    .turns(timer, Some(until), |net, _| match &net.work {
                        Work::Pings(pings) => pings.left == 0 && pings.due <= timer.now(),
                        _ => true,
                    })
                    .await;
                match core::mem::replace(&mut self.work, Work::Nothing) {
                    Work::Pings(pings) => Said::Pinged {
                        answered: pings.answered,
                        sum: pings.sum,
                        longest: pings.longest,
                    },
                    _ => Said::Hung,
                }
            }
        }
    }
}

/// Show the next received frame of `side`: whether there was one.
fn reads(
    side: &mut Side,
    (peers, work, ways, came): (
        &[Option<[u8; 6]>; service::PEERS],
        &mut Work,
        &mut [Way; 2],
        &mut Came,
    ),
    spare: &mut heapless::Vec<Block, { SIDES * COPIES }>,
    now: Instant,
) -> bool {
    let own = side.own;
    let mut from = Eui48::new(EVERYBODY);
    let taken = side.port.take_frame(|frame, holding| {
        from = frame.source;
        let way = match &mut *work {
            Work::Relays(relays) => relays.of(frame.source, ways),
            Work::Echoes(echoes) => {
                if Eui48::new(echoes.to) == frame.source {
                    let _full = echoes.waiting.push_back(number_of(frame.payload));
                }
                None
            }
            Work::Pings(pings) => {
                if Eui48::new(pings.to) == frame.source {
                    pings.came(number_of(frame.payload), now);
                }
                None
            }
            Work::Nothing | Work::Offers(_) => None,
        };
        let Some(way) = way else {
            came.lent = came.lent.saturating_add(1);
            came.read(peers, own, &frame);
            return Keep::Drop;
        };
        way.counts.came = way.counts.came.saturating_add(1);
        if matches!(holding, Holding::Lendable) && way.may_hold() {
            return Keep::Keep;
        }
        way.copies(frame.payload);
        Keep::Drop
    });
    match taken {
        Taken::Empty => return false,
        Taken::Read => {}
        Taken::Kept(held) => {
            if let Work::Relays(relays) = work
                && let Some(way) = relays.of(from, ways)
            {
                way.put(Waits::Held(held));
            }
        }
        Taken::Copied(mut frame) => {
            came.copied = came.copied.saturating_add(1);
            let length = frame.length.octets();
            let payload = frame.place.octets().get(..length).unwrap_or_default();
            let view = EthernetFrameView {
                destination: frame.destination,
                source: frame.source,
                ether_type: frame.ether_type,
                payload,
            };
            let way = match work {
                Work::Relays(relays) => relays.of(frame.source, ways),
                _ => None,
            };
            match way {
                Some(way) => {
                    way.counts.came = way.counts.came.saturating_add(1);
                    way.copies(view.payload);
                }
                None => came.read(peers, own, &view),
            }
            // It came from here.
            let _full = spare.push(frame.place);
        }
        Taken::Returned(place) => {
            let _full = spare.push(place);
        }
    }
    true
}

/// Serve the ports for good, and each order between two turns.
pub(crate) async fn serve(network: &mut Network, mut orders: Orders, timer: &Timer<'_>) -> ! {
    let mut orders = &mut orders;
    loop {
        {
            pinned!(mut arrived = orders.arrived());
            let _asked = network
                .turns(timer, None, |_, cx| arrived.as_mut().poll(cx).is_ready())
                .await;
        }
        let (order, owes) = lent::next(orders).await;
        let said = network.does(order, timer).await;
        orders = owes.answer(said);
    }
}
