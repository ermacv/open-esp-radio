//! The host: its core, its port, and the pump between them and the wire.

use std::collections::VecDeque;
use std::mem::MaybeUninit;
use std::num::NonZeroU16;
use std::sync::mpsc::{Receiver, Sender, channel};

use oer_hil_services_ethernet::{Give, Given, Part, Rest, Worked, parts};
use oer_portable_time_values::{Duration, Instant};
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_network_contracts_ethernet::{
    Answer, Asked, FramePort, Lent, More, Priority, Slot, Way,
};
use oer_protocols_network_core::{
    BlockStorage, Brand, ConnectionStorage, Connections, CoreRoom, Interface, Ipv4, LeaseTable,
    LeaseTime, Link, NetworkOwner, PrefixLength, Probe, Secret, Server, Servers, Serving,
    ServingMtu, TcpTerms, Terms, claim_with_tcp, with_local_network,
};
use oer_protocols_network_wire::address::Ipv4Address;
use oer_protocols_network_wire::ip::Dscp;

/// Longer than any of these tests: what a work's age does has tests of its own.
const AGE: oer_protocols_network_core::Age =
    match oer_protocols_network_core::Age::new(Duration::from_secs(86400)) {
        Some(age) => age,
        None => panic!("it is some time"),
    };
/// What the host leases the device: its only address, so the same in each case.
pub const ADDRESS: Ipv4Address = Ipv4Address::new([192, 0, 2, 100]);
pub(crate) const OURS: Ipv4Address = Ipv4Address::new([192, 0, 2, 1]);
pub(crate) const STATION: Eui48 = Eui48::new([2, 0, 0, 0, 0, 0xFE]);

/// A block holds a frame's packet.
pub const SIZE: usize = 1536;
const POOL: usize = 48;
/// Datagrams the host hears in one pass: more than the device keeps for it, and what is on its
/// way.
const RECEIVED: usize = 32;
/// The most parts of the device's frames that may be on their way.
pub const ON_THE_WAY: NonZeroU16 = NonZeroU16::new(8).unwrap();
/// Our window, in blocks.
pub const WINDOW: usize = 8;
const GIVEN: usize = 8;

/// The other end of the wire, whose stream of frames is open, and the time both live in.
pub trait Device {
    /// Why it did not answer.
    type Failure;

    /// # Errors
    /// It did not answer.
    fn give(&mut self, part: Give<'_>) -> Result<Given, Self::Failure>;
    /// The next part of its frames that came; none while none did.
    ///
    /// # Errors
    /// Its stream has ended.
    fn part<T>(&mut self, told: impl FnOnce(Part<'_>) -> T) -> Result<Option<T>, Self::Failure>;
    /// What its network counted since this was asked last.
    ///
    /// # Errors
    /// It did not answer.
    fn work(&mut self) -> Result<Worked, Self::Failure>;
    fn now(&mut self) -> Instant;
    /// Nothing is under way: let some time pass.
    fn rest(&mut self);
    /// The device broke what the case expects of it.
    fn broke(&self, what: String) -> Self::Failure;
}

/// The core of the host, over storage of the case.
type Core<'s, B> = NetworkOwner<
    's,
    B,
    SIZE,
    1,
    4,
    RECEIVED,
    2,
    (),
    Server<'s>,
    &'s mut Connections<'s, 's, B, SIZE>,
>;

/// The core's port: what it writes goes to the host, which puts it on the wire. It always has
/// room for a frame, so it lends one for each that is raised.
pub struct Outbox {
    out: Sender<Vec<u8>>,
    raised: Raised,
}

/// Whether the core said that something waits, since a place was lent last.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Raised {
    Nothing,
    Something,
}

/// The octets of the longest frame.
const LONGEST: usize = 1514;

impl Outbox {
    const fn new(out: Sender<Vec<u8>>) -> Self {
        Self {
            out,
            raised: Raised::Nothing,
        }
    }
}

impl FramePort for Outbox {
    fn priority(_: Dscp) -> Priority {
        Priority::BEST_EFFORT
    }

    fn sleeps(&self, _: Eui48) -> Duration {
        Duration::ZERO
    }

    fn raise(&mut self, _: Eui48, _: Priority) -> Way {
        self.raised = Raised::Something;
        Way::Raised(Asked::ANY)
    }

    fn lend(&mut self, write: impl FnOnce(Asked, &mut Slot<'_>) -> Answer) -> Lent {
        if self.raised == Raised::Nothing {
            return Lent::None;
        }
        self.raised = Raised::Nothing;
        let mut place = vec![0; LONGEST];
        if let Answer::Written { frame, more } = write(Asked::ANY, &mut Slot::new(&mut place)) {
            place.truncate(frame.octets());
            // The host lives as long as its core, and hears every frame.
            let _heard = self.out.send(place);
            if more != More::NONE {
                self.raised = Raised::Something;
            }
        }
        Lent::One
    }
}

/// The host in the midst of a case.
pub struct Host<'d, 's, B, D> {
    device: &'d mut D,
    pub net: Core<'s, B>,
    port: Outbox,
    written: Receiver<Vec<u8>>,
    /// What came of the device's next frame.
    coming: Vec<u8>,
    /// Frames for the device, oldest first.
    out: VecDeque<Vec<u8>>,
    /// Frames the case asked for by itself ([`Self::frames`]).
    heard: Vec<Vec<u8>>,
    given: u32,
    taken: u32,
}

/// What a case does with the host.
pub trait Case<D: Device> {
    /// What it measured.
    type Measured;

    /// # Errors
    /// The device did not do what the case expects, or did not answer.
    fn run<'s, B: Brand + 's>(
        &self,
        host: &mut Host<'_, 's, B, D>,
    ) -> Result<Self::Measured, D::Failure>;
}

/// Run `case` with a new host on `device`'s wire.
///
/// # Errors
/// As the case's.
pub fn with_host<D: Device, C: Case<D>>(
    device: &mut D,
    case: &C,
) -> Result<C::Measured, D::Failure> {
    with_host_of([0x0862, 0x0724], device, case)
}

/// As [`with_host`], by a host whose connections begin from `secret`: another secret, another
/// port and another first number, as those of a host that started again.
///
/// # Errors
/// As [`with_host`]'s.
pub fn with_host_of<D: Device, C: Case<D>>(
    secret: [u64; 2],
    device: &mut D,
    case: &C,
) -> Result<C::Measured, D::Failure> {
    with_local_network(|right| {
        let mut table = LeaseTable::<1>::new(terms());
        let mut blocks = BlockStorage::<SIZE, POOL>::uninit();
        let mut storage = MaybeUninit::uninit();
        let table_of_tcp: &mut ConnectionStorage<'_, '_, _, SIZE, 1, GIVEN, WINDOW, 16, 1, 1> =
            ConnectionStorage::place(&mut storage);
        let ((pool, brand), (tcp, _)) = claim_with_tcp(
            right,
            &mut blocks,
            table_of_tcp,
            tcp_terms(),
            Secret::new(secret),
        );
        let interface = Interface::serving(STATION, ServingMtu::ETHERNET, AGE, table.server());
        let (writes, written) = channel();
        let mut room = CoreRoom::uninit();
        let net = NetworkOwner::with_tcp(&mut room, brand, interface, pool.plain(), tcp);
        let mut host = Host {
            device,
            net,
            port: Outbox::new(writes),
            written,
            coming: Vec::new(),
            out: VecDeque::new(),
            heard: Vec::new(),
            given: 0,
            taken: 0,
        };
        case.run(&mut host)
    })
}

/// One address for a day, offered at once, by the only server there is.
const fn terms() -> Terms<1> {
    const TERMS: Terms<1> = {
        let Ok(address) = Ipv4::new(OURS, PrefixLength::constant::<24>(), None) else {
            panic!("the host's address is one");
        };
        let Some(lease) = LeaseTime::from_secs(86_400) else {
            panic!("a day is a lease");
        };
        match Terms::new(Serving {
            address,
            first: ADDRESS,
            router: Some(OURS),
            servers: Servers::of([]),
            lease,
            offer: Duration::from_secs(30),
            kept: Duration::from_secs(20),
            declined: Duration::from_secs(60),
            probe: Probe::Never,
            link: Link::WeAloneServe,
        }) {
            Ok(terms) => terms,
            Err(_) => panic!("the terms go together"),
        }
    };
    TERMS
}

const fn tcp_terms() -> TcpTerms {
    const TERMS: TcpTerms = match TcpTerms::new(Duration::from_millis(40), Duration::from_secs(60))
    {
        Ok(terms) => terms,
        Err(_) => panic!("the terms go together"),
    };
    TERMS
}

impl<'s, B: Brand + 's, D: Device> Host<'_, 's, B, D> {
    pub fn now(&mut self) -> Instant {
        self.device.now()
    }

    /// Frames given to the device and taken from it so far.
    pub const fn frames(&self) -> (u32, u32) {
        (self.given, self.taken)
    }

    /// The device broke what the case expects of it.
    pub fn broke(&self, what: String) -> D::Failure {
        self.device.broke(what)
    }

    /// What the device's network counted since this was asked last.
    ///
    /// # Errors
    /// The device did not answer.
    pub fn work(&mut self) -> Result<Worked, D::Failure> {
        self.device.work()
    }

    /// Put `frame` on the wire, beside what the host's core sends.
    pub fn send_frame(&mut self, frame: Vec<u8>) {
        self.out.push_back(frame);
    }

    /// The device's frames since this was asked last.
    pub fn frames_heard(&mut self) -> Vec<Vec<u8>> {
        std::mem::take(&mut self.heard)
    }

    /// Carry frames both ways until `done` answers, for `within` at most.
    ///
    /// # Errors
    /// The device did not answer, or `what` did not come.
    pub fn until<R>(
        &mut self,
        what: &str,
        within: Duration,
        mut done: impl FnMut(&mut Self, Instant) -> Option<R>,
    ) -> Result<R, D::Failure> {
        let deadline = self.now().saturating_add(within);
        loop {
            let now = self.now();
            if let Some(result) = done(self, now) {
                return Ok(result);
            }
            if now >= deadline {
                return Err(self.broke(format!("no {what}")));
            }
            let moved = self.carry(now)?;
            if moved == Moved::Nothing {
                self.device.rest();
            }
        }
    }

    /// Give the device all the host has for it, and take nothing: what the device
    /// answers fills its wire.
    ///
    /// # Errors
    /// The device did not answer, or took no more.
    pub fn pour(&mut self) -> Result<(), D::Failure> {
        let now = self.now();
        self.write(now);
        // A device that has room for one more has it at once.
        for _ in 0..64 {
            self.give(&mut Moved::Nothing)?;
            if self.out.is_empty() {
                return Ok(());
            }
            self.device.rest();
        }
        Err(self.broke(format!("{} frames that go to nobody", self.out.len())))
    }

    /// One pass both ways.
    fn carry(&mut self, now: Instant) -> Result<Moved, D::Failure> {
        self.write(now);
        let mut moved = Moved::Nothing;
        self.give(&mut moved)?;
        while let Some(frame) = take(self.device, &mut self.coming)? {
            self.taken = self.taken.wrapping_add(1);
            self.net.input(now, &frame, &mut ());
            self.heard.push(frame);
            moved = Moved::Some;
        }
        Ok(moved)
    }

    /// Have the host's core write what it owes.
    fn write(&mut self, now: Instant) {
        self.net.tick(&self.port, now, &mut ());
        while let Some(demand) = self.net.poll_demand(now) {
            // The outbox has a place for every frame.
            if self
                .net
                .transmit(
                    &mut self.port,
                    now,
                    &mut Some(demand.grant()),
                    |_, (), _| Ok(()),
                    |_| true,
                    &(),
                )
                .is_err()
            {
                break;
            }
        }
        self.out.extend(self.written.try_iter());
    }

    /// Give the device frames while it takes them.
    fn give(&mut self, moved: &mut Moved) -> Result<(), D::Failure> {
        while let Some(frame) = self.out.front() {
            if give(self.device, frame)? == Went::NoRoom {
                break;
            }
            self.out.pop_front();
            self.given = self.given.wrapping_add(1);
            *moved = Moved::Some;
        }
        Ok(())
    }
}

/// Whether a pass carried a frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Moved {
    Nothing,
    Some,
}

/// Whether a frame reached the device.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Went {
    Whole,
    /// It goes again from its first part, later.
    NoRoom,
}

/// Give `frame` to the device.
fn give<D: Device>(device: &mut D, frame: &[u8]) -> Result<Went, D::Failure> {
    for part in parts(frame) {
        match device.give(Give(part))? {
            Given::Taken => {}
            Given::Full => return Ok(Went::NoRoom),
            refused @ (Given::Gap { .. } | Given::TooLong) => {
                return Err(device.broke(format!("a part of {}: {refused:?}", frame.len())));
            }
        }
    }
    Ok(Went::Whole)
}

/// The device's next frame, once all its parts came; `coming` has those that did.
fn take<D: Device>(device: &mut D, coming: &mut Vec<u8>) -> Result<Option<Vec<u8>>, D::Failure> {
    loop {
        let rest = device.part(|part| {
            if usize::from(part.before) != coming.len() {
                return Err(format!("behind {} octets came {part:?}", coming.len()));
            }
            coming.extend_from_slice(part.octets);
            Ok(part.rest)
        })?;
        match rest {
            None => return Ok(None),
            Some(Ok(Rest::None)) => return Ok(Some(std::mem::take(coming))),
            Some(Ok(Rest::Follows)) => {}
            Some(Err(broken)) => return Err(device.broke(broken)),
        }
    }
}
