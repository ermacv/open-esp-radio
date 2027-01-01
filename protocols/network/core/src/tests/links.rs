//! A port with several links and an order of its own, as an access point's: it chooses whom the
//! next buffer is for, and the core has the work for it.

use super::*;
use oer_protocols_network_contracts_ethernet::{Priorities, Reaches};

const OTHER: [u8; 6] = [2, 0, 0, 0, 0, 3];
const OTHER_IP: [u8; 4] = [192, 0, 2, 3];
/// Two codes that the port tells apart.
const LOW: u8 = 0;
const HIGH: u8 = 46;

/// Links, what was raised on each, and the buffers that the test lends.
#[derive(Default)]
struct Links {
    links: Vec<(Reaches, Priorities)>,
    /// The one link of the interface, if it has one, is down.
    down: bool,
    /// Whom the next buffers are for: a link of the list, and the priority.
    lends: std::collections::VecDeque<(Reaches, Priority)>,
    sent: Vec<Vec<u8>>,
    more: Vec<More>,
    unused: usize,
}

fn priority(number: u8) -> Priority {
    Priority::new(oer_portable_values_bounded::bits::U8::new(number).unwrap())
}

impl Links {
    fn of(reaches: &[Reaches]) -> Self {
        Self {
            links: reaches.iter().map(|to| (*to, Priorities::NONE)).collect(),
            ..Self::default()
        }
    }
}

impl FramePort for Links {
    const STATIONS: usize = 0;
    fn priority(dscp: Dscp) -> Priority {
        priority(dscp.class_selector())
    }

    fn sleeps(&self, _: Eui48) -> Duration {
        Duration::ZERO
    }

    fn raise(&mut self, destination: Eui48, priority: Priority) -> Way {
        if self.down {
            return Way::Later;
        }
        match self.links.iter_mut().find(|(to, _)| to.has(destination)) {
            Some((reaches, raised)) => {
                *raised = raised.with(priority);
                Way::Raised(Asked {
                    reaches: *reaches,
                    priorities: Priorities::NONE.with(priority),
                })
            }
            None => Way::Nowhere,
        }
    }

    fn lend(&mut self, write: impl FnOnce(Asked, &mut Slot<'_>) -> Answer) -> Lent {
        let Some((reaches, priority)) = self.lends.pop_front() else {
            return Lent::None;
        };
        let raised = self.links.iter().find(|(to, _)| *to == reaches).unwrap().1;
        assert!(raised.has(priority), "a buffer for what was raised");
        let asked = Asked {
            reaches,
            priorities: Priorities::NONE.with(priority),
        };
        let mut buffer = vec![0; BUFFER];
        match write(asked, &mut Slot::new(&mut buffer)) {
            Answer::Unused => self.unused += 1,
            Answer::Written { frame, more } => {
                buffer.truncate(frame.octets());
                let (ethernet, payload) = EthernetHeader::parse(&buffer).unwrap();
                if ethernet.ether_type == EtherType::IPV4 {
                    let written = Ipv4Header::parse(payload).unwrap().dscp();
                    assert_eq!(Self::priority(written), priority, "it is of that priority");
                }
                self.sent.push(buffer);
                self.more.push(more);
            }
        }
        Lent::One
    }
}

type Net<'n, B, const SOCKETS: usize = 2, const CREDITS: usize = 2> =
    NetworkOwner<'n, B, SIZE, SOCKETS, CREDITS, 2, 4, Links, u32>;

/// A core over `links` that knows both peers, whose answers have gone.
fn world(links: Links, test: impl for<'n> FnOnce(&mut Net<'n, LocalNetwork<'n>>)) {
    sized_world::<2, 2>(links, test);
}

fn sized_world<const SOCKETS: usize, const CREDITS: usize>(
    links: Links,
    test: impl for<'n> FnOnce(&mut Net<'n, LocalNetwork<'n>, SOCKETS, CREDITS>),
) {
    with_local_network(|right| {
        let (pool, brand) = claimed(right);
        let mut net: Net<'_, _, SOCKETS, CREDITS> =
            NetworkOwner::new(brand, interface(OUR_IP, 24, None), pool, Links::default());
        net.port_mut().links = vec![(Reaches::Everyone, Priorities::NONE)];
        for peer in [(PEER, PEER_IP), (OTHER, OTHER_IP)] {
            net.input(at(0), &arp_frame(Operation::Request, peer, OUR_IP), &mut ());
            lends(&mut net, &[(Reaches::Everyone, LOW)]);
        }
        *net.port_mut() = links;
        test(&mut net);
    });
}

/// Let `net` fill a buffer for each of `asked`, and the destinations and payloads that went.
fn lends<B: core::fmt::Debug, const SOCKETS: usize, const CREDITS: usize>(
    net: &mut Net<'_, B, SOCKETS, CREDITS>,
    asked: &[(Reaches, u8)],
) -> Vec<([u8; 6], u8)> {
    let mut next = net.raise(at(1), |_| true, &());
    let asked = asked
        .iter()
        .map(|(to, code)| (*to, Links::priority(dscp(*code))));
    net.port_mut().lends.extend(asked);
    loop {
        match net.publish(at(1), next, unproduced, |_| true, &()) {
            Ok(sent) => next = sent.goes_next,
            Err(Unsent::NothingWaits) => next = None,
            Err(Unsent::NoBuffer) => break,
            Err(other) => panic!("{other:?}"),
        }
    }
    let sent = core::mem::take(&mut net.port_mut().sent);
    sent.iter()
        .map(|frame| {
            let (ethernet, _) = EthernetHeader::parse(frame).unwrap();
            (ethernet.destination.octets(), *frame.last().unwrap())
        })
        .collect()
}

fn dscp(code: u8) -> Dscp {
    Dscp::from_field(oer_portable_values_bounded::bits::U8::new(code).unwrap())
}

fn to(address: [u8; 4]) -> Remote {
    Remote {
        address: Ipv4Address::new(address),
        port: 7,
    }
}

const STATION: Reaches = Reaches::Station(Eui48::new(PEER));
const ANOTHER: Reaches = Reaches::Station(Eui48::new(OTHER));

/// The port's choice, not the core's order: the oldest of the link and the priority goes, and
/// `more` speaks of those alone.
#[test]
fn a_buffer_gets_the_oldest_work_that_it_is_for() {
    world(Links::of(&[STATION, ANOTHER]), |net| {
        let low = net.open(5000, dscp(LOW)).unwrap();
        let high = net.open(5001, dscp(HIGH)).unwrap();
        for (socket, address, data) in [
            (&low, PEER_IP, b"1"),
            (&high, PEER_IP, b"2"),
            (&high, OTHER_IP, b"3"),
            (&low, PEER_IP, b"4"),
        ] {
            let block = filled(net.pool(), data);
            let _command = net.send(at(1), socket, to(address), block).unwrap();
        }
        assert_eq!(
            lends(net, &[(ANOTHER, HIGH), (STATION, LOW), (STATION, HIGH)]),
            [(OTHER, b'3'), (PEER, b'1'), (PEER, b'2')]
        );
        assert_eq!(net.port().more, [More::NONE, More::of(1), More::NONE]);
        assert_eq!(lends(net, &[(STATION, LOW)]), [(PEER, b'4')]);
        assert_eq!(net.port().unused, 0);
    });
}

/// A buffer may come for what went meanwhile: another priority's work stays where it is.
#[test]
fn a_buffer_that_nothing_waits_for_takes_no_other_work() {
    world(Links::of(&[STATION]), |net| {
        let low = net.open(5000, dscp(LOW)).unwrap();
        let high = net.open(5001, dscp(HIGH)).unwrap();
        for socket in [&low, &high] {
            let block = filled(net.pool(), b"x");
            let _command = net.send(at(1), socket, to(PEER_IP), block).unwrap();
        }
        assert_eq!(lends(net, &[(STATION, LOW), (STATION, LOW)]).len(), 1);
        assert_eq!(net.port().unused, 1);
        assert_eq!(lends(net, &[(STATION, HIGH)]).len(), 1);
    });
}

/// A station that no link reaches is told to its sender at once, and holds up nobody.
#[test]
fn a_work_for_a_station_without_a_link_ends() {
    world(Links::of(&[ANOTHER]), |net| {
        let socket = net.open(5000, dscp(LOW)).unwrap();
        let block = filled(net.pool(), b"a");
        let lost = net.send(at(1), &socket, to(PEER_IP), block).unwrap();
        let block = filled(net.pool(), b"b");
        let sent = net.send(at(1), &socket, to(OTHER_IP), block).unwrap();
        assert_eq!(lends(net, &[(ANOTHER, LOW)]), [(OTHER, b'b')]);
        assert_eq!(finished(net.take_result(lost)), Outcome::Unreachable);
        assert_eq!(finished(net.take_result(sent)), Outcome::Accepted);
        assert_eq!(net.pool().free(), BLOCKS);
    });
}

/// While the interface's one link is down its work waits, and goes once the link is there.
#[test]
fn a_work_waits_for_the_one_link() {
    let mut links = Links::of(&[Reaches::Everyone]);
    links.down = true;
    world(links, |net| {
        let socket = net.open(5000, dscp(LOW)).unwrap();
        let block = filled(net.pool(), b"w");
        let command = net.send(at(1), &socket, to(PEER_IP), block).unwrap();
        assert_eq!(lends(net, &[]), []);
        let command = running(net.take_result(command));
        net.port_mut().down = false;
        assert_eq!(lends(net, &[(Reaches::Everyone, LOW)]), [(PEER, b'w')]);
        assert_eq!(finished(net.take_result(command)), Outcome::Accepted);
    });
}

/// What goes to everybody goes to the group's link: a neighbor's request, and a broadcast.
#[test]
fn a_frame_to_a_group_goes_to_the_groups_link() {
    world(Links::of(&[STATION, Reaches::Groups]), |net| {
        let socket = net.open(5000, dscp(LOW)).unwrap();
        for address in [[192, 0, 2, 9], [192, 0, 2, 255]] {
            let block = filled(net.pool(), b"g");
            let _command = net.send(at(1), &socket, to(address), block).unwrap();
        }
        let groups = (Reaches::Groups, LOW);
        let went: Vec<_> = lends(net, &[groups, groups]);
        assert_eq!(
            went.iter().map(|(to, _)| *to).collect::<Vec<_>>(),
            [[0xFF; 6]; 2]
        );
    });
}

/// A second address of the station [`PEER`], and who else the datagrams below are for.
const SECOND_IP: [u8; 4] = [192, 0, 2, 6];
const HOSTS: [([u8; 4], [u8; 6]); 4] = [
    (PEER_IP, PEER),
    (OTHER_IP, OTHER),
    (SECOND_IP, PEER),
    ([192, 0, 2, 255], [0xff; 6]),
];

/// **Each buffer has the oldest datagram of a neighbor of its station's, and none is left behind**, whatever came and went
/// before: against a plain list. Each neighbor's datagrams go in their order, a buffer comes back unused only where nothing
/// waits for its station, and the port hears of no more than wait for it.
#[test]
fn whatever_waits_for_a_station_goes_to_it_in_its_order() {
    let all = [STATION, ANOTHER, Reaches::Groups];
    for seed in 1..=60_u32 {
        sized_world::<1, 8>(Links::of(&all), |net| {
            let knows = arp_frame(Operation::Request, (PEER, SECOND_IP), OUR_IP);
            net.input(at(0), &knows, &mut ());
            let _reply = lends(net, &[(STATION, LOW)]);
            let socket = net.open(5000, dscp(LOW)).unwrap();
            let mut random = seed;
            let mut draw = |below: u32| {
                random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (random >> 16) % below
            };
            let mut waits: Vec<(usize, u8)> = Vec::new();
            for number in 0..120_u8 {
                let host = draw(4) as usize;
                if draw(3) != 0 && waits.len() < 8 {
                    let block = filled(net.pool(), &[number]);
                    let _command = net.send(at(1), &socket, to(HOSTS[host].0), block).unwrap();
                    waits.push((host, number));
                }
                let asked = draw(3) as usize;
                let station = [PEER, OTHER, [0xff; 6]][asked];
                let is_its = |(host, _): &(usize, u8)| HOSTS[*host].1 == station;
                if !waits.iter().any(is_its) && !raised(net, all[asked]) {
                    continue;
                }
                let (unused, told) = (net.port().unused, net.port().more.len());
                let went = lends(net, &[(all[asked], LOW)]);
                let Some((to, number)) = went.first().copied() else {
                    assert!(!waits.iter().any(is_its), "seed {seed}: {waits:?}");
                    assert_eq!(net.port().unused, unused + 1);
                    continue;
                };
                assert_eq!(to, station, "seed {seed}");
                let at = waits.iter().position(|(_, this)| *this == number).unwrap();
                let (host, _) = waits.remove(at);
                let before = waits.get(..at).unwrap();
                assert!(
                    before.iter().all(|(other, _)| *other != host),
                    "seed {seed}: {number} went before one of {waits:?}"
                );
                let left = waits.iter().filter(|it| is_its(it)).count();
                let more = net.port().more.get(told).unwrap();
                assert!(
                    usize::from(more.frames()) <= left,
                    "seed {seed}: {more:?} of {left}"
                );
                assert_eq!(*more == More::NONE, left == 0, "seed {seed}: {waits:?}");
            }
        });
    }
}

/// Whether the port was told of something for the link `to`.
fn raised<B: core::fmt::Debug>(net: &Net<'_, B, 1, 8>, to: Reaches) -> bool {
    let raised = net.port().links.iter().find(|(link, _)| *link == to);
    raised.is_some_and(|(_, priorities)| priorities.has(Links::priority(dscp(LOW))))
}

/// What a socket prepared for a remote is another's place too, where the last bits of the two addresses are the same: each
/// frame has its own headers for all that.
#[test]
fn two_remotes_of_one_place_have_each_its_own_headers() {
    sized_world::<1, 8>(Links::of(&[STATION]), |net| {
        let knows = arp_frame(Operation::Request, (PEER, SECOND_IP), OUR_IP);
        net.input(at(0), &knows, &mut ());
        let _reply = lends(net, &[(STATION, LOW)]);
        let socket = net.open(5000, dscp(LOW)).unwrap();
        for address in [PEER_IP, SECOND_IP, PEER_IP, SECOND_IP] {
            let block = filled(net.pool(), b"x");
            let _command = net.send(at(1), &socket, to(address), block).unwrap();
            net.port_mut()
                .lends
                .push_back((STATION, Links::priority(dscp(LOW))));
            let next = net.raise(at(1), |_| true, &());
            net.publish(at(1), next, unproduced, |_| true, &()).unwrap();
            let frame = net.port_mut().sent.pop().unwrap();
            let (_, packet) = EthernetHeader::parse(&frame).unwrap();
            let header = Ipv4Header::parse(packet).unwrap();
            assert_eq!(header.destination().octets(), address);
        }
    });
}

/// A neighbor that moved to another station is sent to there, by the next datagram and by one that waits.
#[test]
fn a_neighbor_that_moved_is_sent_to_where_it_is() {
    sized_world::<1, 8>(Links::of(&[STATION, ANOTHER]), |net| {
        let socket = net.open(5000, dscp(LOW)).unwrap();
        for (data, station, reaches) in [(b"1", PEER, STATION), (b"2", OTHER, ANOTHER)] {
            let block = filled(net.pool(), data);
            let _command = net.send(at(1), &socket, to(PEER_IP), block).unwrap();
            let moved = arp_frame(Operation::Request, (station, PEER_IP), OUR_IP);
            net.input(at(1), &moved, &mut ());
            let went = lends(net, &[(reaches, LOW), (reaches, LOW)]);
            assert_eq!(went.last(), Some(&(station, data[0])), "{went:?}");
        }
    });
}
