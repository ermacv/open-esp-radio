//! Our TCP against smoltcp's, another reading of the same documents, over an
//! air that loses, repeats and reorders: every octet arrives once and in its
//! order, both ways, and both ends agree on the end. All of it lies in
//! memory, and time is the test's.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use oer_portable_time_values::{Duration, Instant};
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_network_contracts_ethernet::{
    Answer, Asked, FramePort, Lent, More, Priority, Slot,
};
use oer_protocols_network_core::{
    BlockStorage, ClosedWindow, Coalesce, ConnectionOptions, ConnectionStorage, End, Ending,
    Interface, Ipv4, KeepAlive, ListenOptions, Mtu, NetworkOwner, NoServer, PrefixLength, Progress,
    Read, Remote, Secret, TcpTerms, WindowBlocks, claim_with_tcp, with_local_network,
};
use oer_protocols_network_wire::address::Ipv4Address;
use oer_protocols_network_wire::checksum::Checksum;
use oer_protocols_network_wire::ip::{Dscp, IpProtocol, Ipv4Fields};
use smoltcp::iface::{Config, SocketSet, SocketStorage};
use smoltcp::phy::{Device, DeviceCapabilities, Medium, RxToken, TxToken};
use smoltcp::socket::tcp;
use smoltcp::wire::{EthernetAddress, HardwareAddress, IpCidr};

#[path = "tcp/datagrams.rs"]
mod datagrams;

/// Longer than any of these tests: what a work's age does has tests of its own.
const AGE: oer_protocols_network_core::Age =
    match oer_protocols_network_core::Age::new(Duration::from_secs(86400)) {
        Some(age) => age,
        None => panic!("it is some time"),
    };
const SIZE: usize = 1536;
const POOL: usize = 24;
const OURS: [u8; 6] = [2, 0, 0, 0, 0, 1];
const THEIRS: [u8; 6] = [2, 0, 0, 0, 0, 2];
const OUR_IP: [u8; 4] = [192, 0, 2, 1];
const THEIR_IP: [u8; 4] = [192, 0, 2, 2];
const HTTP: u16 = 80;
const WINDOW: WindowBlocks = WindowBlocks::new(8).unwrap();

/// How bad the air is, in frames of a hundred.
#[derive(Clone, Copy, Debug)]
struct Air {
    lost: usize,
    twice: usize,
    /// A frame takes up to so many milliseconds, each its own time.
    late: usize,
}

/// The way from us to them.
#[derive(Clone, Copy, Debug)]
enum Way {
    /// As wide as the interface.
    Wide,
    /// A router's next hop takes packets of so many octets, and it says so.
    Narrow(usize),
    /// The same, and it says nothing.
    Silent(usize),
}

/// What the router at 192.0.2.254 says of `frame`, which is too large.
fn too_large(frame: &[u8], limit: usize) -> Vec<u8> {
    let mut message = vec![3, 4, 0, 0, 0, 0];
    message.extend((limit as u16).to_be_bytes());
    message.extend(&frame[14..14 + 28]);
    let sum = Checksum::new().with(&message).finish();
    message[2..4].copy_from_slice(&sum.to_be_bytes());
    let mut packet = OURS.to_vec();
    packet.extend(THEIRS);
    packet.extend([8, 0]);
    let header = Ipv4Fields {
        services: Dscp::default().field(),
        total_length: 20 + message.len() as u16,
        identification: 1,
        time_to_live: 64,
        protocol: IpProtocol::ICMP,
        source: Ipv4Address::new([192, 0, 2, 254]),
        destination: Ipv4Address::new(OUR_IP),
    };
    packet.extend(header.to_bytes());
    packet.extend(message);
    packet
}

/// SplitMix64, by its published constants.
struct Chance(u64);

impl Chance {
    fn below(&mut self, bound: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((mixed ^ (mixed >> 31)) >> 8) as usize % bound
    }
}

/// Our port: what went. It has a buffer for each frame that is raised.
#[derive(Default)]
struct Port {
    went: Rc<RefCell<Vec<Vec<u8>>>>,
    raised: bool,
}

impl FramePort for Port {
    const STATIONS: usize = 0;
    fn priority(_: Dscp) -> Priority {
        Priority::BEST_EFFORT
    }

    fn sleeps(&self, _: Eui48) -> Duration {
        Duration::ZERO
    }

    fn raise(&mut self, _: Eui48, _: Priority) -> oer_protocols_network_contracts_ethernet::Way {
        self.raised = true;
        oer_protocols_network_contracts_ethernet::Way::Raised(Asked::ANY)
    }

    fn lend(&mut self, write: impl FnOnce(Asked, &mut Slot<'_>) -> Answer) -> Lent {
        if !core::mem::take(&mut self.raised) {
            return Lent::None;
        }
        let mut buffer = vec![0; 1514];
        if let Answer::Written { frame, more } = write(Asked::ANY, &mut Slot::new(&mut buffer)) {
            buffer.truncate(frame.octets());
            self.went.borrow_mut().push(buffer);
            self.raised = more != More::NONE;
        }
        Lent::One
    }
}

/// smoltcp's device: one frame in, any number out.
#[derive(Default)]
struct Wire {
    in_: Option<Vec<u8>>,
    out: Vec<Vec<u8>>,
}

struct Received(Vec<u8>);
struct Sent<'a>(&'a mut Vec<Vec<u8>>);

impl RxToken for Received {
    fn consume<R, F: FnOnce(&[u8]) -> R>(self, read: F) -> R {
        read(&self.0)
    }
}

impl TxToken for Sent<'_> {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(self, length: usize, write: F) -> R {
        let mut frame = vec![0; length];
        let result = write(&mut frame);
        self.0.push(frame);
        result
    }
}

impl Device for Wire {
    type RxToken<'a> = Received;
    type TxToken<'a> = Sent<'a>;

    fn receive(
        &mut self,
        _: smoltcp::time::Instant,
    ) -> Option<(Self::RxToken<'_>, Self::TxToken<'_>)> {
        let frame = self.in_.take()?;
        Some((Received(frame), Sent(&mut self.out)))
    }

    fn transmit(&mut self, _: smoltcp::time::Instant) -> Option<Self::TxToken<'_>> {
        Some(Sent(&mut self.out))
    }

    fn capabilities(&self) -> DeviceCapabilities {
        let mut capabilities = DeviceCapabilities::default();
        capabilities.medium = Medium::Ethernet;
        capabilities.max_transmission_unit = 1514;
        capabilities
    }
}

/// Who closes its half once it sent all, and when.
#[derive(Clone, Copy, Debug)]
enum Closes {
    /// As soon as its last octet is given, whatever the other does.
    AtOnce,
    /// Once it read the other's end.
    Answering,
}

/// Who opens the connection.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Opens {
    We,
    They,
}

#[derive(Clone, Copy, Debug)]
struct Case {
    opens: Opens,
    air: Air,
    way: Way,
    /// Octets of ours and of theirs.
    ours: usize,
    theirs: usize,
    we: Closes,
    they: Closes,
    /// smoltcp's receive buffer: past 65 535 its windows are scaled.
    buffer: usize,
    /// How many octets each application takes at a time, at most.
    reads: usize,
    coalesce: Coalesce,
}

/// An application's octet `at`.
fn octet(at: usize, salt: u8) -> u8 {
    (at as u8).wrapping_mul(37) ^ (at >> 8) as u8 ^ salt
}

fn at(millis: u64) -> Instant {
    Instant::from_micros(millis * 1000)
}

/// The end of our connection, and how many milliseconds it all took.
fn run(case: Case, seed: u64) -> (End, u64) {
    with_local_network(|right| {
        let mut storage = BlockStorage::<SIZE, POOL>::uninit();
        let terms = TcpTerms::new(Duration::from_millis(40), Duration::from_millis(60_000));
        let table: &mut ConnectionStorage<'_, '_, _, SIZE, 1, 8, 8, 16, 1, 1> =
            Box::leak(Box::new(ConnectionStorage::uninit()));
        let secret = Secret::new([seed, 9]);
        let ((pool, brand), (table, _)) =
            claim_with_tcp(right, &mut storage, table, terms.unwrap(), secret);
        let interface: Interface<NoServer> = Interface::new(
            Eui48::new(OURS),
            Ipv4::new(
                Ipv4Address::new(OUR_IP),
                PrefixLength::constant::<24>(),
                None,
            )
            .unwrap(),
            Mtu::ETHERNET,
            AGE,
        );
        let went = Rc::new(RefCell::new(Vec::new()));
        let mut port = Port {
            went: Rc::clone(&went),
            raised: false,
        };
        let mut net: NetworkOwner<'_, _, SIZE, 1, 1, 1, 2, (), _, _> = NetworkOwner::with_tcp(
            Box::leak(Box::default()),
            brand,
            interface,
            pool.plain(),
            table,
        );

        let mut chance = Chance(seed);
        let mut wire = Wire::default();
        let mut config = Config::new(HardwareAddress::Ethernet(EthernetAddress(THEIRS)));
        config.random_seed = seed;
        let mut peer =
            smoltcp::iface::Interface::new(config, &mut wire, smoltcp::time::Instant::ZERO);
        peer.update_ip_addrs(|addresses| {
            addresses
                .push(IpCidr::new(std::net::Ipv4Addr::from(THEIR_IP).into(), 24))
                .unwrap();
        });
        let mut places = [SocketStorage::EMPTY];
        let (mut in_, mut out) = (vec![0; case.buffer], vec![0; 16_384]);
        let mut sockets = SocketSet::new(&mut places[..]);
        let mut socket = tcp::Socket::new(
            tcp::SocketBuffer::new(&mut in_[..]),
            tcp::SocketBuffer::new(&mut out[..]),
        );
        if case.opens == Opens::We {
            socket.listen(HTTP).unwrap();
        }
        let handle = sockets.add(socket);

        let options = ConnectionOptions {
            dscp: Dscp::default(),
            coalesce: case.coalesce,
            user_timeout: Duration::from_millis(3_000_000),
            closed_window: ClosedWindow::Forever,
            keep_alive: KeepAlive::Never,
        };
        let listener = net.listen(
            HTTP,
            ListenOptions {
                window: WINDOW,
                waiting: 1,
                connection: options,
            },
        );
        let listener = listener.unwrap();
        let mut id = None;
        match case.opens {
            Opens::We => {
                let remote = Remote {
                    address: Ipv4Address::new(THEIR_IP),
                    port: HTTP,
                };
                id = Some(net.connect(at(0), remote, options, WINDOW).unwrap());
            }
            Opens::They => {
                let socket = sockets.get_mut::<tcp::Socket<'_>>(handle);
                let ours = (std::net::Ipv4Addr::from(OUR_IP), HTTP);
                socket.connect(peer.context(), ours, 50_000).unwrap();
            }
        }
        // By when and in which order: to us, or to them.
        let mut air: BTreeMap<(u64, usize), (bool, Vec<u8>)> = BTreeMap::new();
        let mut flown = 0;
        let mut now = 0_u64;
        let (mut given, mut got) = (0, 0);
        let (mut they_gave, mut they_got) = (0, 0);
        let mut we_closed = false;
        for _ in 0..200_000 {
            let time = smoltcp::time::Instant::from_millis(now.cast_signed());
            // What the air brings now.
            while let Some(entry) = air.first_entry()
                && entry.key().0 <= now
            {
                let (to_us, frame) = entry.remove();
                if to_us {
                    net.input(at(now), &frame, &mut ());
                } else {
                    wire.in_ = Some(frame);
                    peer.poll(time, &mut wire, &mut sockets);
                }
            }
            // Our application.
            if id.is_none()
                && let Some(accepted) = net.accept(&listener, WINDOW)
            {
                id = Some(accepted.connection);
            }
            while let Some(id) = &id
                && let Ok(Read::Text(text)) = net.read(id)
            {
                for octet_read in text.octets() {
                    assert_eq!(*octet_read, octet(got, 1), "our reader, octet {got}");
                    got += 1;
                }
                net.pool().give(text.into_block());
            }
            while let Some(id) = &id
                && given < case.ours
                && matches!(net.progress(id), Progress::Open { .. })
                && let Ok(mut block) = net.pool().take()
            {
                let length = (1 + chance.below(SIZE)).min(case.ours - given);
                let text: Vec<_> = (given..given + length).map(|at| octet(at, 0)).collect();
                block.fill(&text).unwrap();
                match net.write(at(now), id, block) {
                    Ok(()) => given += length,
                    Err(refused) => {
                        net.pool().give(refused.block);
                        break;
                    }
                }
            }
            if let Some(id) = &id
                && !we_closed
                && given == case.ours
                && matches!(net.progress(id), Progress::Open { .. })
                && (matches!(case.we, Closes::AtOnce) || matches!(net.read(id), Ok(Read::Finished)))
            {
                net.finish(at(now), id);
                we_closed = true;
            }
            // Theirs.
            let socket = sockets.get_mut::<tcp::Socket<'_>>(handle);
            while socket.can_recv() && chance.below(4) != 0 {
                socket
                    .recv(|octets| {
                        let taken = octets.len().min(1 + chance.below(case.reads));
                        for octet_read in &octets[..taken] {
                            assert_eq!(*octet_read, octet(they_got, 0), "their reader");
                            they_got += 1;
                        }
                        (taken, ())
                    })
                    .unwrap();
            }
            while they_gave < case.theirs && socket.can_send() {
                let text: Vec<_> = (they_gave..case.theirs.min(they_gave + 3000))
                    .map(|at| octet(at, 1))
                    .collect();
                they_gave += socket.send_slice(&text).unwrap();
            }
            let read_all = socket.may_send() && !socket.may_recv() && !socket.can_recv();
            if they_gave == case.theirs
                && socket.may_send()
                && (read_all || matches!(case.they, Closes::AtOnce))
            {
                socket.close();
            }
            peer.poll(time, &mut wire, &mut sockets);
            net.tick(&port, at(now), &mut ());
            while let Some(demand) = net.poll_demand(at(now)) {
                net.transmit(
                    &mut port,
                    at(now),
                    &mut Some(demand.grant()),
                    |_, (), _| unreachable!(),
                    |_| true,
                    &(),
                )
                .unwrap();
            }
            // Into the air.
            let ours = went.take().into_iter().map(|frame| (false, frame));
            let theirs = wire.out.drain(..).map(|frame| (true, frame));
            for (mut to_us, mut frame) in ours.chain(theirs).collect::<Vec<_>>() {
                if let Way::Narrow(limit) | Way::Silent(limit) = case.way
                    && !to_us
                    && frame.len() > 14 + limit
                {
                    if matches!(case.way, Way::Silent(_)) {
                        continue;
                    }
                    frame = too_large(&frame, limit);
                    to_us = true;
                }
                // A neighbor's question is not what is asked here.
                let arp = frame[12..14] == [8, 6];
                let copies = if arp {
                    1
                } else if chance.below(100) < case.air.lost {
                    0
                } else {
                    1 + usize::from(chance.below(100) < case.air.twice)
                };
                for _ in 0..copies {
                    let delay = 1 + if arp { 0 } else { chance.below(case.air.late) };
                    flown += 1;
                    air.insert((now + delay as u64, flown), (to_us, frame.clone()));
                }
            }
            let state = sockets.get::<tcp::Socket<'_>>(handle).state();
            if let Some(ended) = &id
                && let Progress::Ended(end) = net.progress(ended)
                && matches!(state, tcp::State::Closed | tcp::State::TimeWait)
                && !sockets.get::<tcp::Socket<'_>>(handle).can_recv()
            {
                while let Ok(Read::Text(text)) = net.read(ended) {
                    net.pool().give(text.into_block());
                }
                assert_eq!((got, they_got), (case.theirs, case.ours), "{case:?} {seed}");
                assert_eq!(end.acknowledged.get(), case.ours as u64);
                let taken = net.take_end(id.take().unwrap()).unwrap();
                assert_eq!(taken, end);
                assert_eq!(net.pool().free(), POOL, "every block is home");
                return (end, now);
            }
            // To the next thing that happens.
            let next_ours = net
                .poll_deadline()
                .map(|next| next.as_micros().div_ceil(1000));
            let next_theirs = peer
                .poll_at(time, &sockets)
                .map(|next| next.total_millis().max(0).cast_unsigned());
            let next_air = air.first_key_value().map(|((time, _), _)| *time);
            let next = [next_ours, next_theirs, next_air]
                .into_iter()
                .flatten()
                .min();
            // An application comes back each 50 ms at least.
            now = next.map_or(now + 50, |next| next.clamp(now + 1, now + 50));
        }
        let state = sockets.get::<tcp::Socket<'_>>(handle).state();
        panic!(
            "{case:?} {seed}: no end by {now} ms: ours {:?}, given {given}, got {got}; theirs \
             {state:?}, gave {they_gave}, got {they_got}",
            id.map(|id| net.progress(&id))
        );
    })
}

const CLEAR: Air = Air {
    lost: 0,
    twice: 0,
    late: 3,
};

const CASE: Case = Case {
    opens: Opens::We,
    air: CLEAR,
    way: Way::Wide,
    ours: 60_000,
    theirs: 60_000,
    we: Closes::AtOnce,
    they: Closes::Answering,
    buffer: 16_384,
    reads: 4000,
    coalesce: Coalesce::WhileUnanswered,
};

const CLOSES: [(Closes, Closes); 3] = [
    (Closes::AtOnce, Closes::Answering),
    (Closes::Answering, Closes::AtOnce),
    (Closes::AtOnce, Closes::AtOnce),
];

/// Each way to close, of a connection each side opened.
const BOTH: [(Opens, (Closes, Closes)); 6] = {
    let [one, two, three] = CLOSES;
    [
        (Opens::We, one),
        (Opens::We, two),
        (Opens::We, three),
        (Opens::They, one),
        (Opens::They, two),
        (Opens::They, three),
    ]
};

/// Whoever closes first, with much, little or nothing to say either way.
#[test]
fn every_octet_arrives_whoever_closes_first() {
    for (opens, (we, they)) in BOTH {
        for (ours, theirs) in [
            (0, 0),
            (1, 0),
            (0, 1),
            (60_000, 0),
            (0, 60_000),
            (9000, 9000),
        ] {
            for coalesce in [Coalesce::WhileUnanswered, Coalesce::Never] {
                for seed in 0..3 {
                    let case = Case {
                        ours,
                        theirs,
                        opens,
                        we,
                        they,
                        coalesce,
                        ..CASE
                    };
                    let (end, _) = run(case, seed);
                    assert_eq!(end.ending, Ending::Finished);
                }
            }
        }
    }
}

/// One frame in ten is lost, one in twenty comes twice, and a frame takes up
/// to forty milliseconds, so that later ones come before it.
#[test]
fn every_octet_arrives_over_a_bad_air() {
    let air = Air {
        lost: 10,
        twice: 5,
        late: 40,
    };
    for (opens, (we, they)) in BOTH {
        for seed in 0..12 {
            let case = Case {
                air,
                ours: 30_000,
                theirs: 30_000,
                opens,
                we,
                they,
                ..CASE
            };
            let (end, _) = run(case, seed);
            assert_eq!(end.ending, Ending::Finished);
        }
    }
}

/// A reader slower than the stream closes its window again and again, and
/// the probes of it are lost as any frame is.
#[test]
fn a_slow_reader_gets_every_octet() {
    for lost in [0, 20] {
        for seed in 0..8 {
            let case = Case {
                air: Air { lost, ..CLEAR },
                buffer: 2000,
                reads: 100,
                ours: 20_000,
                theirs: 2000,
                ..CASE
            };
            let (end, _) = run(case, seed);
            assert_eq!(end.ending, Ending::Finished);
        }
    }
}

/// A window past 65 535 octets is scaled, as both agreed (RFC 7323).
#[test]
fn a_large_window_is_scaled() {
    for seed in 0..4 {
        let case = Case {
            buffer: 200_000,
            reads: 100_000,
            ours: 300_000,
            ..CASE
        };
        let (end, _) = run(case, seed);
        assert_eq!(end.ending, Ending::Finished);
    }
}

/// A router whose next hop takes less than the interface, over an air that
/// loses its words as any frame. One that says nothing costs the timer's first
/// seven seconds once.
#[test]
fn every_octet_arrives_over_a_narrow_way() {
    for (way, most) in [
        (Way::Narrow(1492), 3000),
        (Way::Narrow(1420), 3000),
        (Way::Narrow(600), 3000),
        (Way::Silent(1420), 12_000),
    ] {
        for lost in [0, 3] {
            for seed in 0..8 {
                let case = Case {
                    way,
                    air: Air { lost, ..CLEAR },
                    buffer: 60_000,
                    ..CASE
                };
                let (end, took) = run(case, seed);
                assert_eq!(end.ending, Ending::Finished);
                assert!(lost != 0 || took < most, "{way:?} {seed}: {took} ms");
            }
        }
    }
}

/// A loss costs round trips, of some milliseconds here, and not the timer's
/// second each: with the timer and nothing else the medians were 2.4 s and
/// 10.4 s, and are 0.5 s and 0.7 s.
#[test]
fn a_loss_costs_round_trips_and_not_the_timer() {
    for (lost, most) in [(1, 1000), (3, 2000)] {
        let mut took: Vec<_> = (0..24)
            .map(|seed| {
                let case = Case {
                    air: Air {
                        lost,
                        twice: 0,
                        late: 4,
                    },
                    ours: 300_000,
                    theirs: 0,
                    buffer: 60_000,
                    reads: 60_000,
                    ..CASE
                };
                run(case, seed).1
            })
            .collect();
        took.sort_unstable();
        assert!(took[12] < most, "{lost} of a hundred: {took:?}");
    }
}
