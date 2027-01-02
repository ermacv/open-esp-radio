//! A work is told to its port once, as it comes. Over a port of several stations that keeps what it was told to the
//! letter of its contract, a schedule drawn from a seed gives the frames that it gives where every turn tells of all
//! that waits: none is lost, none is late, and none goes before another.

use super::*;
use oer_portable_time_values::Instant;
use oer_protocols_network_contracts_ethernet::{NeverHeld, NoPlace, Priorities, Reaches};
use oer_protocols_network_core::NoTcp;
use oer_protocols_network_core::{Declined, Payload, SendRefusal, TagState, Undelivered};

use crate::{Interest, LocalEnd, Next, Offer, Produce, Producer, Work};

const STATIONS: usize = 3;
const PLACES: usize = 16;
const POOL: usize = 40;
/// The ports of the two sockets, the second of voice, and of the producer.
const SOCKETS: [(u16, u8); 2] = [(5001, 0), (5002, 46)];
const MADE: u16 = 5003;

const fn station(index: usize) -> [u8; 6] {
    [2, 0, 0, 0, 1, index as u8]
}
const fn ip(index: usize) -> [u8; 4] {
    [192, 0, 2, 10 + index as u8]
}

/// What the radio's end put into the lane, in its order.
enum Came {
    Frame(Vec<u8>),
    Link(usize, LinkState),
}

/// Whether the port says at every look that its links changed.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Says {
    WhatChanged,
    /// Each turn then tells of everything, as each did before works were told as they came.
    AlwaysChanged,
}

/// An access point's port: a bit for each station and priority, and one more station, the group.
struct Clients {
    says: Says,
    up: [bool; STATIONS],
    waits: [[bool; 2]; STATIONS + 1],
    lane: VecDeque<Came>,
    changes: u32,
    looks: core::cell::Cell<u32>,
    buffers: usize,
    /// Of the buffers lent next, the one that is too short.
    short: Option<usize>,
    sent: Vec<Vec<u8>>,
}

#[derive(Clone)]
struct Port(Rc<RefCell<Clients>>);

impl Clients {
    /// The links that lie before the next frame.
    fn pull(&mut self) {
        while let Some(Came::Link(at, state)) = self.lane.front() {
            let (at, state) = (*at, *state);
            self.lane.pop_front();
            self.up[at] = state == LinkState::Up;
            self.waits[at] = [false; 2];
            self.changes = self.changes.wrapping_add(1);
        }
    }

    fn of(destination: Eui48) -> Option<usize> {
        if destination.octets()[0] & 1 != 0 {
            return Some(STATIONS);
        }
        (0..STATIONS).find(|at| Eui48::new(station(*at)) == destination)
    }

    fn is_up(&self, at: usize) -> bool {
        self.up.get(at).is_none_or(|up| *up)
    }
}

const VOICE: Priority = Priority::new(oer_portable_values_bounded::bits::U8::constant::<6>());

impl FramePort for Port {
    const STATIONS: usize = 0;
    fn priority(dscp: Dscp) -> Priority {
        if dscp == Dscp::default() {
            Priority::BEST_EFFORT
        } else {
            VOICE
        }
    }

    fn sleeps(&self, _: Eui48) -> Duration {
        Duration::ZERO
    }

    fn raise(&mut self, destination: Eui48, priority: Priority) -> Way {
        let mut port = self.0.borrow_mut();
        let Some(at) = Clients::of(destination).filter(|at| port.is_up(*at)) else {
            return Way::Nowhere;
        };
        port.waits[at][usize::from(priority == VOICE)] = true;
        Way::Raised(asked(at, priority))
    }

    fn lend(&mut self, write: impl FnOnce(Asked, &mut Slot<'_>) -> Answer) -> Lent {
        let mut port = self.0.borrow_mut();
        port.pull();
        let next = [true, false].into_iter().find_map(|voice| {
            let at = (0..=STATIONS).find(|at| port.waits[*at][usize::from(voice)])?;
            Some((at, voice))
        });
        let Some((at, voice)) = next.filter(|_| port.buffers != 0) else {
            return Lent::None;
        };
        port.waits[at][usize::from(voice)] = false;
        let room = match port.short.as_mut() {
            Some(0) => {
                port.short = None;
                20
            }
            Some(left) => {
                *left -= 1;
                BUFFER
            }
            None => BUFFER,
        };
        let mut buffer = std::vec![0; room];
        let priority = if voice { VOICE } else { Priority::BEST_EFFORT };
        if let Answer::Written { frame, more } =
            write(asked(at, priority), &mut Slot::new(&mut buffer))
        {
            buffer.truncate(frame.octets());
            port.buffers -= 1;
            port.sent.push(buffer);
            if more != More::NONE {
                port.waits[at][usize::from(voice)] = true;
            }
        }
        Lent::One
    }
}

fn asked(at: usize, priority: Priority) -> Asked {
    Asked {
        reaches: if at < STATIONS {
            Reaches::Station(Eui48::new(station(at)))
        } else {
            Reaches::Groups
        },
        priorities: Priorities::NONE.with(priority),
    }
}

impl PortWakes for Port {
    fn register(&mut self, _: &mut Context<'_>) -> Poll<()> {
        // The test polls after each step, and a turn that finds nothing changes nothing.
        Poll::Ready(())
    }
}

impl FrameSource for Port {
    const BRINGER: oer_protocols_network_contracts_ethernet::Bringer =
        oer_protocols_network_contracts_ethernet::Bringer::TakesTheHart;
    type Held = NeverHeld;
    type CopyPlace = NoPlace;

    fn take_places(&mut self, _: impl FnMut() -> Option<NoPlace>) {}

    fn poll_home(&mut self, _: &mut Context<'_>, _: impl FnMut(NoPlace)) -> Poll<()> {
        Poll::Ready(())
    }

    fn take_frame(
        &mut self,
        read: impl FnOnce(EthernetFrameView<'_>, Holding) -> Keep,
    ) -> Taken<NeverHeld> {
        let came = {
            let mut port = self.0.borrow_mut();
            port.pull();
            port.lane.pop_front()
        };
        let Some(Came::Frame(frame)) = came else {
            return Taken::Empty;
        };
        let (header, payload) = EthernetHeader::parse(&frame).unwrap();
        let view = EthernetFrameView {
            destination: header.destination,
            source: header.source,
            ether_type: header.ether_type,
            payload,
        };
        let _keep = read(view, Holding::Copied(CopyReason::Format));
        Taken::Read
    }

    fn link(&self) -> LinkSnapshot {
        let port = self.0.borrow();
        port.looks.set(port.looks.get().wrapping_add(1));
        LinkSnapshot {
            state: LinkState::Up,
            epoch: 1,
            changes: match port.says {
                Says::WhatChanged => port.changes,
                Says::AlwaysChanged => port.looks.get(),
            },
        }
    }
}

/// A producer whose data is its number, and which declines what it is told to.
#[derive(Clone, Default)]
struct Makes(Rc<RefCell<Made>>);
/// What waits to be offered, and what is declined.
type Made = (VecDeque<(u8, Remote)>, Vec<u8>);

impl Produce for Makes {
    type Tag = u8;

    fn generation(&self) -> u32 {
        0
    }
    fn state(&self, _: u8) -> TagState {
        TagState::Current
    }
    fn offer(&mut self, _: Instant) -> Result<Offer<u8>, Next> {
        let (tag, remote) = self.0.borrow_mut().0.pop_front().ok_or(Next::Idle)?;
        Ok(Offer {
            remote,
            length: oer_protocols_network_core::DatagramSize::new(1).unwrap(),
            tag,
        })
    }
    fn fill(&mut self, _: Instant, work: Work<u8>, data: &mut Payload<'_>) -> Result<(), Declined> {
        if self.0.borrow().1.contains(&work.tag) {
            return Err(Declined::Unwritable);
        }
        data.put(&[work.tag]).map_err(|_| Declined::Unwritable)
    }
    fn refused(&mut self, _: u8, _: SendRefusal) {}
    fn ended(&mut self, _: Work<u8>, _: Outcome) {}
    fn undelivered(&mut self, _: Undelivered) {}
    fn register(&mut self, _: &mut Context<'_>, _: Interest) -> Poll<()> {
        Poll::Ready(())
    }
}

/// The next of a sequence that a seed gives (xorshift).
struct Draws(u32);

impl Draws {
    fn below(&mut self, bound: u32) -> usize {
        for (left, by) in [(true, 13), (false, 17), (true, 5)] {
            self.0 ^= if left { self.0 << by } else { self.0 >> by };
        }
        (self.0 % bound) as usize
    }
}

/// `at` says that it has the address `of`.
fn says_its_address(at: usize, of: usize) -> Vec<u8> {
    let mut frame = EthernetHeader {
        destination: Eui48::new([0xff; 6]),
        source: Eui48::new(station(at)),
        ether_type: EtherType::ARP,
    }
    .to_bytes()
    .to_vec();
    let mut packet = [0; arp::PACKET_LEN];
    Arp {
        operation: Operation::Request,
        sender_hardware: Eui48::new(station(at)),
        sender_protocol: Ipv4Address::new(ip(of)),
        target_hardware: Eui48::new([0; 6]),
        target_protocol: Ipv4Address::new(OUR_IP),
    }
    .write(&mut packet)
    .unwrap();
    frame.extend_from_slice(&packet);
    frame
}

/// The frames of each pass of the schedule that `seed` draws, `steps` long.
fn schedule(seed: u32, steps: usize, says: Says) -> Vec<Vec<Vec<u8>>> {
    with_local_network(|right| played(right, seed, steps, says))
}

fn played<B: Brand>(
    right: NetworkClaim<B>,
    seed: u32,
    steps: usize,
    says: Says,
) -> Vec<Vec<Vec<u8>>> {
    let mut memory = BlockStorage::<SIZE, POOL>::uninit();
    let (pool, brand) = claim(right, &mut memory);
    let port = Port(Rc::new(RefCell::new(Clients {
        says,
        up: [true; STATIONS],
        waits: [[false; 2]; STATIONS + 1],
        lane: VecDeque::new(),
        changes: 0,
        looks: core::cell::Cell::new(0),
        buffers: 0,
        short: None,
        sent: Vec::new(),
    })));
    let interface = Interface::new(
        Eui48::new(LOCAL),
        Ipv4::new(
            Ipv4Address::new(OUR_IP),
            PrefixLength::constant::<24>(),
            None,
        )
        .unwrap(),
        Mtu::ETHERNET,
        AGE,
    );
    let owner = Parts::new(brand, interface, pool.plain(), port.clone());
    let mut stop = StopLane::empty();
    let (_stop, stopping) = stop.split();
    let (makes, end) = (Makes::default(), LocalEnd::new());
    let mut lanes: [core::mem::MaybeUninit<SocketLanes<'_, '_, B, SIZE, RECEIVED, PLACES>>; 2] =
        [const { core::mem::MaybeUninit::uninit() }; 2];
    let [first, second] = &mut lanes;
    let mut service: Service<
        '_,
        B,
        SIZE,
        3,
        PLACES,
        RECEIVED,
        STATIONS,
        Port,
        NoTcp,
        (),
        Producer<'_, B, Makes, PLACES>,
    > = Service::with_producer(owner, MemoryPolicy::KEEP, stopping, makes.clone(), &end);
    service.bind_local(MADE, Dscp::default()).unwrap();
    let mut sockets = [first, second]
        .into_iter()
        .zip(SOCKETS)
        .map(|(place, (port, dscp))| {
            let dscp = Dscp::new(dscp).unwrap();
            let lanes = SocketLanes::place(place);
            let bound = service.bind(port, dscp, Group::shared(), lanes);
            let mut socket = bound.ok().unwrap();
            socket.reserve_ahead(8);
            socket
        });
    let mut sockets = [sockets.next().unwrap(), sockets.next().unwrap()];
    let clock: VirtualClock = VirtualClock::new();
    let mut cx = Context::from_waker(Waker::noop());
    let (mut draws, mut number, mut frames) = (Draws(seed), 0_u8, Vec::new());
    // A run over the port, and then another over one that has heard of nothing.
    for run in 0..2 {
        port.0.borrow_mut().waits = [[false; 2]; STATIONS + 1];
        let mut events = ();
        let mut serves = pin!(service.run(&clock, &mut events));
        for step in 0..steps {
            let whole = run == 1 && step + 8 >= steps;
            for _ in 0..draws.below(4) {
                number = number.wrapping_add(1);
                let to = Remote {
                    address: Ipv4Address::new(ip(draws.below(STATIONS as u32))),
                    port: 9,
                };
                match draws.below(3) {
                    2 => {
                        let mut makes = makes.0.borrow_mut();
                        makes.0.push_back((number, to));
                        if draws.below(4) == 0 {
                            makes.1.push(number);
                        }
                    }
                    at => {
                        let socket = &mut sockets[at];
                        if let Ok(Some(mut block)) = socket.try_reserve() {
                            block.fill(&[number]).unwrap();
                            drop(socket.send(to, block));
                        }
                    }
                }
            }
            {
                let mut port = port.0.borrow_mut();
                let at = draws.below(STATIONS as u32);
                match draws.below(12) {
                    0 => port.lane.push_back(Came::Link(at, LinkState::Down)),
                    1..=3 => port.lane.push_back(Came::Link(at, LinkState::Up)),
                    // Once in a while another station has the address.
                    4 => {
                        let of = draws.below(STATIONS as u32);
                        port.lane.push_back(Came::Frame(says_its_address(at, of)));
                    }
                    5..=8 => port.lane.push_back(Came::Frame(says_its_address(at, at))),
                    // A known neighbor is one for a minute.
                    9 if draws.below(4) == 0 => {
                        let _at = clock.advance(Duration::from_secs(61));
                    }
                    10 => port.short = Some(draws.below(3)),
                    _ => {}
                }
                port.buffers = [0, 0, 1, 4, 16][draws.below(5)];
                if whole {
                    for at in 0..STATIONS {
                        port.lane.push_back(Came::Link(at, LinkState::Up));
                        port.lane.push_back(Came::Frame(says_its_address(at, at)));
                    }
                    port.buffers = 64;
                }
            }
            for _ in 0..2 {
                assert!(serves.as_mut().poll(&mut cx).is_pending());
                frames.push(core::mem::take(&mut port.0.borrow_mut().sent));
            }
        }
    }
    frames
}

/// The seeds that every run of the tests plays, and those of the wide one.
const SEEDS: core::ops::Range<u32> = 1..40;
const MANY: core::ops::Range<u32> = 1..8_000;

fn told_once_is_told(seeds: core::ops::Range<u32>) {
    let mut sent = 0;
    for seed in seeds {
        let once = schedule(seed, 60, Says::WhatChanged);
        let always = schedule(seed, 60, Says::AlwaysChanged);
        sent += once.iter().flatten().count();
        for (pass, (once, always)) in once.iter().zip(&always).enumerate() {
            assert_eq!(once, always, "seed {seed}, pass {pass}");
        }
    }
    assert!(sent > 1_000, "the schedules send: {sent}");
}

#[test]
fn a_work_told_once_goes_when_and_where_one_told_at_every_turn_goes() {
    told_once_is_told(SEEDS);
}

#[test]
#[ignore = "wide: some minutes"]
fn a_work_told_once_goes_so_in_many_schedules() {
    told_once_is_told(MANY);
}
