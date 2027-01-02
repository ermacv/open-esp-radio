//! The addresses of a name, through the owner's public calls: what goes, to whom and when, and what is believed.

use super::dhcp::{answered, asked, udp_from};
use super::*;
use crate::{Asker, Looked, NameStorage, Names, NoAddresses, NoServer, NoTcp, Secret, Servers};
use oer_portable_time_values::Duration;
use oer_protocols_network_wire::dhcp::MessageType;
use oer_protocols_network_wire::dns::{Name, NoAnswer};
use oer_protocols_network_wire::ip::IpProtocol;

const FIRST: [u8; 4] = [192, 0, 2, 53];
const SECOND: [u8; 4] = [198, 51, 100, 53];
const FOUND: [u8; 4] = [203, 0, 113, 7];
const ROUTER: [u8; 6] = [2, 0, 0, 0, 0, 0x99];
const WWW: Name<'_> = match Name::new("www.example.com") {
    Ok(name) => name,
    Err(_) => panic!("a name"),
};
const MAIL: Name<'_> = match Name::new("mail.example.com") {
    Ok(name) => name,
    Err(_) => panic!("a name"),
};

type Net<'n, B> =
    NetworkOwner<'n, B, SIZE, 2, 2, 2, 4, Port, u32, NoServer, NoTcp, &'n mut Names<'n, B>>;

/// A question as it went.
#[derive(Clone, Debug)]
struct Went {
    hardware: [u8; 6],
    to: [u8; 4],
    port: u16,
    message: Vec<u8>,
}

impl Went {
    fn id(&self) -> [u8; 2] {
        [self.message[0], self.message[1]]
    }

    /// The answer to it with these flags and records, as its server sends it.
    fn answer(&self, flags: u16, records: &[Vec<u8>]) -> Vec<u8> {
        let mut message = self.id().to_vec();
        message.extend(flags.to_be_bytes());
        message.extend([0, 1, 0, u8::try_from(records.len()).unwrap(), 0, 0, 0, 0]);
        // The question, without the OPT record of 11 octets behind it.
        message.extend(&self.message[12..self.message.len() - 11]);
        message.extend(records.iter().flatten());
        udp_from(ROUTER, self.to, OUR_IP, (53, self.port), &message)
    }
}

const OK: u16 = 0x8180;
/// Where the name asked lies in an answer.
const ASKED: [u8; 2] = [0xC0, 12];

fn record(owner: &[u8], kind: u8, life: u32, data: &[u8]) -> Vec<u8> {
    let mut record = owner.to_vec();
    record.extend([0, kind, 0, 1]);
    record.extend(life.to_be_bytes());
    record.extend(u16::try_from(data.len()).unwrap().to_be_bytes());
    record.extend(data);
    record
}

fn address(life: u32, address: [u8; 4]) -> Vec<u8> {
    record(&ASKED, 1, life, &address)
}

struct Bench<'n, B> {
    net: Net<'n, B>,
    askers: [Asker<B>; 2],
    events: Dropped,
    /// Nobody answers for it.
    gone: Option<[u8; 4]>,
}

impl<B: core::fmt::Debug> Bench<'_, B> {
    /// One pass of the owner: the questions that went. Whoever is asked for by ARP answers, the router for all that is
    /// behind it.
    fn turn(&mut self, now: Instant) -> Vec<Went> {
        self.net.observe_link(now);
        self.net.tick(now, &mut self.events);
        let mut went = Vec::new();
        let mut passes = Passes::default();
        while let Some(demand) = self.net.poll_demand(now) {
            passes.one();
            self.net
                .transmit(now, demand.grant(), unproduced, |_| true, &())
                .unwrap();
            let frame = self.net.port_mut().sent.pop().unwrap();
            let (ethernet, packet) = EthernetHeader::parse(&frame).unwrap();
            if ethernet.ether_type == EtherType::ARP {
                let arp = Arp::parse(packet).unwrap().unwrap();
                let whom = arp.target_protocol.octets();
                if arp.operation == Operation::Request && self.gone != Some(whom) {
                    let answer = arp_frame(Operation::Reply, (ROUTER, whom), OUR_IP);
                    self.net.input(now, &answer, &mut self.events);
                }
                continue;
            }
            let ip = Ipv4Header::parse(packet).unwrap();
            let (udp, data) = UdpHeader::parse(ip.payload()).unwrap();
            let sum =
                ipv4_pseudo_header(ip.source(), ip.destination(), IpProtocol::UDP, udp.length);
            assert!(sum.with(ip.payload()).verifies());
            if udp.ports.destination != 53 {
                self.net.port_mut().sent.push(frame);
                return went;
            }
            went.push(Went {
                hardware: ethernet.destination.octets(),
                to: ip.destination().octets(),
                port: udp.ports.source,
                message: data.to_vec(),
            });
        }
        went
    }

    fn one(&mut self, now: Instant) -> Went {
        let mut went = self.turn(now);
        assert_eq!(went.len(), 1, "{went:?}");
        went.remove(0)
    }

    fn hears(&mut self, now: Instant, frame: &[u8]) {
        self.net.input(now, frame, &mut self.events);
    }

    fn looked(&mut self) -> Option<Looked> {
        self.net.looked(&self.askers[0])
    }
}

fn bench_on(
    interface: Interface,
    servers: Servers,
    test: impl for<'n> FnOnce(&mut Bench<'n, LocalNetwork<'n>>),
) {
    crate::with_local_network(|right| {
        let (pool, brand) = claimed(right);
        let storage = std::boxed::Box::leak(std::boxed::Box::new(NameStorage::uninit()));
        let (brand, askers) = brand.with_names(storage, Secret::new([3, 5]), servers);
        let net = NetworkOwner::new(brand, interface, pool, Port::default());
        test(&mut Bench {
            net,
            askers,
            events: Dropped::default(),
            gone: None,
        });
    });
}

fn by(servers: Servers, test: impl for<'n> FnOnce(&mut Bench<'n, LocalNetwork<'n>>)) {
    bench_on(interface(OUR_IP, 24, Some(GATEWAY)), servers, test);
}

fn both() -> Servers {
    Servers::of([Ipv4Address::new(FIRST), Ipv4Address::new(SECOND)])
}

fn named(name: &str) -> Vec<u8> {
    let mut octets = Vec::new();
    for label in name.split('.') {
        octets.push(u8::try_from(label.len()).unwrap());
        octets.extend(label.as_bytes());
    }
    octets.push(0);
    octets
}

fn found(looked: Option<Looked>) -> (Vec<[u8; 4]>, Duration) {
    let found = looked.expect("it ended").expect("there are some");
    let addresses = found.as_slice().iter().map(|one| one.octets()).collect();
    (addresses, found.holds())
}

/// The question goes to the first server by its neighbor, and its answer is the program's, once.
#[test]
fn a_name_has_its_addresses() {
    by(both(), |b| {
        b.net.look_up(at(0), &b.askers[0], WWW);
        assert_eq!(b.looked(), None);
        let went = b.one(at(0));
        assert_eq!((went.to, went.hardware), (FIRST, ROUTER));
        assert_eq!(went.message[12..29], *b"\x03www\x07example\x03com\x00");
        b.hears(at(20), &went.answer(OK, &[address(60, FOUND)]));
        assert_eq!(found(b.looked()), (vec![FOUND], Duration::from_secs(60)));
        assert_eq!(b.looked(), None, "once");
        assert_eq!(b.net.poll_deadline(), None);
        assert_eq!(b.events.0, []);
    });
}

/// RFC 1034, 3.6.2: by its aliases, in whatever order they lie. What holds for the shortest time holds for all of it; what is
/// of another name, or no host's address, is left out; and four are kept.
#[test]
fn aliases_lead_to_the_addresses() {
    by(both(), |b| {
        b.net.look_up(at(0), &b.askers[0], WWW);
        let went = b.one(at(0));
        let last = named("Edge.example.net");
        let mut records = vec![
            record(&named("evil.example"), 1, 1, &[198, 51, 100, 66]),
            record(&last, 1, 90, &[127, 0, 0, 1]),
            record(&last, 1, 90, &[224, 0, 0, 1]),
        ];
        records
            .extend((1..=5).map(|one| record(&last, 1, 90 - u32::from(one), &[203, 0, 113, one])));
        records.push(record(
            &named("cdn.example.net"),
            5,
            80,
            &named("edge.EXAMPLE.net"),
        ));
        records.push(record(&ASKED, 5, 300, &named("cdn.example.net")));
        b.hears(at(20), &went.answer(OK, &records));
        let four = (1..=4).map(|one| [203, 0, 113, one]).collect();
        assert_eq!(found(b.looked()), (four, Duration::from_secs(80)));
    });
}

/// Aliases that lead round, or too far, lead nowhere.
#[test]
fn aliases_come_to_an_end() {
    let chain = |length: u8| {
        let name = |nth: u8| named(&std::format!("a{nth}.example"));
        let mut records = vec![record(&ASKED, 5, 60, &name(0))];
        records.extend((1..length).map(|nth| record(&name(nth - 1), 5, 60, &name(nth))));
        records.push(record(&name(length - 1), 1, 60, &FOUND));
        records
    };
    let round = vec![
        record(&ASKED, 5, 60, &named("other.example")),
        record(&named("other.example"), 5, 60, &named("www.example.com")),
    ];
    for (records, leads) in [(chain(8), true), (chain(9), false), (round, false)] {
        by(both(), |b| {
            b.net.look_up(at(0), &b.askers[0], WWW);
            let went = b.one(at(0));
            b.hears(at(20), &went.answer(OK, &records));
            let looked = b.looked().expect("it ended");
            if leads {
                looked.unwrap();
            } else {
                assert_eq!(looked, Err(NoAddresses::NoAddress));
            }
        });
    }
}

/// RFC 1035, 4.2.1: each server in its turn, for two, four and eight seconds; and RFC 5452, 9.2: each time by another port
/// and identifier.
#[test]
fn a_server_that_says_nothing_has_two_four_and_eight_seconds() {
    by(both(), |b| {
        b.net.look_up(at(0), &b.askers[0], WWW);
        let mut all: Vec<Went> = Vec::new();
        for (now, to) in [
            (0, FIRST),
            (2, SECOND),
            (4, FIRST),
            (8, SECOND),
            (12, FIRST),
            (20, SECOND),
        ] {
            if now != 0 {
                assert_eq!(b.net.poll_deadline(), Some(at(now * 1000)));
                assert!(b.turn(at(now * 1000 - 1)).is_empty());
            }
            let went = b.one(at(now * 1000));
            assert_eq!(went.to, to, "{now}");
            assert!(went.port >= 1024);
            for before in &all {
                assert_ne!(before.id(), went.id());
                assert_ne!(before.port, went.port);
            }
            // What the one before says now is too late.
            if let Some(before) = all.last() {
                b.hears(at(now * 1000), &before.answer(OK, &[address(60, FOUND)]));
                assert_eq!(b.looked(), None);
                assert_eq!(b.events.0.pop(), Some(NetEvent::NoSocket));
            }
            all.push(went);
        }
        assert!(b.turn(at(27_999)).is_empty());
        assert_eq!(b.looked(), None);
        assert!(b.turn(at(28_000)).is_empty());
        assert_eq!(b.looked(), Some(Err(NoAddresses::Silent)));
    });
}

/// What a server says of itself is another server's turn at once, and it is asked no more; what it says of the name is an
/// answer.
#[test]
fn a_failure_is_the_next_servers_turn_and_no_name_is_an_answer() {
    const FAILS: u16 = OK | 2;
    const REFUSES: u16 = OK | 5;
    const CUT: u16 = OK | 0x0200;
    for (first, second, why) in [
        (FAILS, REFUSES, NoAddresses::Failed),
        (CUT, FAILS, NoAddresses::TooLong),
        (FAILS, CUT, NoAddresses::TooLong),
        (FAILS, OK | 3, NoAddresses::NoSuchName),
        (FAILS, OK, NoAddresses::NoAddress),
    ] {
        by(both(), |b| {
            b.net.look_up(at(0), &b.askers[0], WWW);
            for (to, flags) in [(FIRST, first), (SECOND, second)] {
                let went = b.one(at(20));
                assert_eq!(went.to, to);
                // An answer that was cut may have a part of them.
                let records = if flags == CUT {
                    vec![address(60, FOUND)]
                } else {
                    Vec::new()
                };
                b.hears(at(20), &went.answer(flags, &records));
            }
            assert_eq!(b.looked(), Some(Err(why)), "{first:x} {second:x}");
            assert!(b.turn(at(60_000)).is_empty());
        });
    }
}

/// One that failed is not asked again, and one that is silent has all its rounds.
#[test]
fn a_failure_takes_a_server_out_of_the_rounds() {
    by(both(), |b| {
        b.net.look_up(at(0), &b.askers[0], WWW);
        let went = b.one(at(0));
        b.hears(at(0), &went.answer(OK | 2, &[]));
        for now in [0, 2, 6] {
            assert_eq!(b.one(at(now * 1000)).to, SECOND, "{now}");
        }
        assert!(b.turn(at(14_000)).is_empty());
        assert_eq!(b.looked(), Some(Err(NoAddresses::Failed)));
    });
}

/// RFC 5452, 9.1: an answer has every attribute of its question, or it is none, and the question goes on.
#[test]
fn what_is_not_of_the_question_is_not_believed() {
    by(both(), |b| {
        b.net.look_up(at(0), &b.askers[0], WWW);
        let went = b.one(at(0));
        let right = went.answer(OK, &[address(60, FOUND)]);
        let message = &right[42..];
        let sent = |from, to, ports, message: &[u8]| udp_from(ROUTER, from, to, ports, message);
        let ports = (53, went.port);
        let mut wrong_id = message.to_vec();
        wrong_id[1] ^= 1;
        let mut wrong_name = message.to_vec();
        wrong_name[13] = b'v';
        let another = NetEvent::Name(NoAnswer::Another);
        for (frame, event) in [
            (sent(SECOND, OUR_IP, ports, message), NetEvent::NoSocket),
            (
                sent(FIRST, OUR_IP, (54, went.port), message),
                NetEvent::NoSocket,
            ),
            (
                sent(FIRST, OUR_IP, (53, went.port ^ 1), message),
                NetEvent::NoSocket,
            ),
            (
                sent(FIRST, [192, 0, 2, 255], ports, message),
                NetEvent::NoSocket,
            ),
            (sent(FIRST, OUR_IP, ports, &wrong_id), another),
            (sent(FIRST, OUR_IP, ports, &wrong_name), another),
            (
                sent(FIRST, OUR_IP, ports, &message[..message.len() - 1]),
                NetEvent::Name(NoAnswer::Broken),
            ),
        ] {
            b.hears(at(1), &frame);
            assert_eq!(b.events.0.pop(), Some(event));
            assert_eq!(b.looked(), None);
        }
        let mut torn = right.clone();
        *torn.last_mut().unwrap() ^= 1;
        b.hears(at(1), &torn);
        assert_eq!(b.events.0.pop(), Some(NetEvent::Checksum));
        b.hears(at(1), &right);
        assert_eq!(found(b.looked()).0, [FOUND]);
    });
}

/// Two questions at once are each its asker's; a new one takes the place of the one before, and one that is given up is heard
/// no more.
#[test]
fn each_asker_has_one_question() {
    by(both(), |b| {
        b.net.look_up(at(0), &b.askers[0], WWW);
        b.net.look_up(at(0), &b.askers[1], MAIL);
        let went = b.turn(at(0));
        let [www, mail] = &went[..] else {
            panic!("two: {went:?}");
        };
        assert_ne!(www.port, mail.port);
        b.hears(at(1), &mail.answer(OK, &[address(60, FOUND)]));
        assert_eq!(b.looked(), None);
        let other = b.net.looked(&b.askers[1]);
        assert_eq!(found(other).0, [FOUND]);
        b.net.look_up(at(2), &b.askers[0], MAIL);
        b.hears(at(2), &www.answer(OK, &[address(60, FOUND)]));
        assert_eq!(b.looked(), None);
        let again = b.one(at(2));
        b.net.look_no_more(&b.askers[0]);
        b.hears(at(3), &again.answer(OK, &[address(60, FOUND)]));
        assert_eq!(b.looked(), None);
        assert!(b.turn(at(60_000)).is_empty());
    });
}

/// RFC 6762, 3, and RFC 6761, 6.3.
#[test]
fn a_name_of_the_link_is_asked_of_no_server() {
    by(both(), |b| {
        for name in ["printer.local", "localhost", "a.LocalHost."] {
            b.net.look_up(at(0), &b.askers[0], Name::new(name).unwrap());
            assert!(b.turn(at(0)).is_empty());
            assert_eq!(b.looked(), Some(Err(NoAddresses::Local)), "{name}");
        }
    });
}

#[test]
fn without_a_server_there_is_nobody_to_ask() {
    by(Servers::default(), |b| {
        b.net.look_up(at(0), &b.askers[0], WWW);
        assert_eq!(b.looked(), Some(Err(NoAddresses::NoServers)));
    });
    // The second is behind a router, and there is none.
    bench_on(
        interface(OUR_IP, 24, None),
        Servers::of([Ipv4Address::new(SECOND)]),
        |b| {
            b.net.look_up(at(0), &b.askers[0], WWW);
            assert_eq!(b.looked(), Some(Err(NoAddresses::Silent)));
        },
    );
}

/// A server on the link whose station is not there has its time as one that is silent, and its question goes once it is.
#[test]
fn a_server_that_is_not_there_holds_up_nobody() {
    by(both(), |b| {
        b.gone = Some(FIRST);
        b.net.look_up(at(0), &b.askers[0], WWW);
        assert!(b.turn(at(0)).is_empty());
        assert!(b.turn(at(1999)).is_empty());
        assert_eq!(b.one(at(2000)).to, SECOND);
        b.gone = None;
        assert_eq!(b.one(at(4000)).to, FIRST);
    });
}

/// Before the lease a question waits. It goes to the lease's servers, and not to those that were given by hand; and another
/// address begins it anew.
#[test]
fn a_question_waits_for_the_address_and_follows_it() {
    const OFFERED: [u8; 4] = [192, 0, 2, 50];
    const OTHER: [u8; 4] = [192, 0, 2, 51];
    fn leases<B: core::fmt::Debug>(
        b: &mut Bench<'_, B>,
        from: u32,
        epoch: u64,
        address: [u8; 4],
    ) -> Vec<Went> {
        b.net.port_mut().up = Some(epoch);
        let mut offers = false;
        let mut went = Vec::new();
        for step in 0..12 {
            let now = at(from + step * 50);
            went.extend(b.turn(now));
            for frame in core::mem::take(&mut b.net.port_mut().sent) {
                let Some((kind, xid)) = asked(&frame) else {
                    continue;
                };
                let kind = match kind {
                    MessageType::Discover => {
                        offers = true;
                        MessageType::Offer
                    }
                    MessageType::Request if offers => MessageType::Ack,
                    _ => MessageType::Nak,
                };
                b.hears(now, &answered(kind, xid, address));
            }
        }
        went
    }
    let dhcp = Interface::dhcp(Eui48::new(LOCAL), Mtu::ETHERNET, AGE, 1);
    bench_on(dhcp, both(), |b| {
        b.net.look_up(at(0), &b.askers[0], WWW);
        assert_eq!(b.net.poll_deadline(), None);
        let went = leases(b, 0, 1, OFFERED);
        assert_eq!(went.len(), 1, "{went:?}");
        assert_eq!(went[0].to, [1, 1, 1, 1], "the lease's");
        b.net.port_mut().up = None;
        b.turn(at(700));
        let again = leases(b, 800, 2, OTHER);
        let last = again.last().expect("it is asked anew");
        assert_ne!(last.port, went[0].port);
        let answer = |went: &Went, ours| {
            let message = went.answer(OK, &[address(60, FOUND)])[42..].to_vec();
            udp_from(ROUTER, went.to, ours, (53, went.port), &message)
        };
        b.hears(at(1500), &answer(&went[0], OFFERED));
        assert_eq!(b.looked(), None);
        b.hears(at(1500), &answer(last, OTHER));
        assert_eq!(found(b.looked()).0, [FOUND]);
    });
}

/// The run ends, and every question with it; what ended before is still there to take.
#[test]
fn an_end_is_told_to_who_asks() {
    by(both(), |b| {
        b.net.look_up(at(0), &b.askers[0], WWW);
        b.net.look_up(at(0), &b.askers[1], MAIL);
        let went = b.turn(at(0));
        b.hears(at(1), &went[1].answer(OK, &[address(60, FOUND)]));
        b.net.again();
        assert_eq!(b.looked(), Some(Err(NoAddresses::Retired)));
        let other = b.net.looked(&b.askers[1]);
        assert_eq!(found(other).0, [FOUND]);
        b.net.look_up(at(2), &b.askers[0], WWW);
        assert_eq!(b.one(at(2)).to, FIRST);
    });
}
