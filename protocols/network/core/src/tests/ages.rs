//! What waits ends: a datagram and an echo reply have an age, and one for a neighbor that sleeps
//! waits as long as that besides. The port of these tests lends nothing until it is told.

use super::*;
use crate::{Age, IcmpDrop, PrefixLength};
use oer_protocols_network_contracts_ethernet::Priorities;

/// The interface's.
const SHORT: Duration = Duration::from_secs(10);
/// How long the peer sleeps, in the tests in which it does.
const NAP: Duration = Duration::from_secs(25);

const OTHER: [u8; 6] = [2, 0, 0, 0, 0, 3];
const OTHER_IP: [u8; 4] = [192, 0, 2, 3];

/// A radio: it lends for the priorities that its admission control opens, and knows who sleeps.
#[derive(Default)]
struct Radio {
    open: Priorities,
    raised: Priorities,
    /// Whether the peer sleeps.
    naps: bool,
    sent: Vec<Vec<u8>>,
    /// How often it was asked who sleeps.
    asked: std::cell::Cell<usize>,
}

fn priority(of: Dscp) -> Priority {
    Priority::new(oer_portable_values_bounded::bits::U8::new(of.class_selector()).unwrap())
}

impl FramePort for Radio {
    const STATIONS: usize = 0;
    fn priority(dscp: Dscp) -> Priority {
        priority(dscp)
    }

    fn sleeps(&self, station: Eui48) -> Duration {
        self.asked.set(self.asked.get() + 1);
        if self.naps && station == Eui48::new(PEER) {
            NAP
        } else {
            Duration::ZERO
        }
    }

    fn raise(&mut self, _: Eui48, priority: Priority) -> Way {
        self.raised = self.raised.with(priority);
        Way::Raised(Asked {
            reaches: oer_protocols_network_contracts_ethernet::Reaches::Everyone,
            priorities: Priorities::NONE.with(priority),
        })
    }

    fn lend(&mut self, write: impl FnOnce(Asked, &mut Slot<'_>) -> Answer) -> Lent {
        let of = [0, 5]
            .map(|code| Priority::new(oer_portable_values_bounded::bits::U8::new(code).unwrap()));
        let Some(next) = of
            .into_iter()
            .find(|one| self.open.has(*one) && self.raised.has(*one))
        else {
            return Lent::None;
        };
        self.raised = Priorities::NONE;
        let asked = Asked {
            reaches: oer_protocols_network_contracts_ethernet::Reaches::Everyone,
            priorities: Priorities::NONE.with(next),
        };
        let mut buffer = vec![0; BUFFER];
        if let Answer::Written { frame, .. } = write(asked, &mut Slot::new(&mut buffer)) {
            buffer.truncate(frame.octets());
            self.sent.push(buffer);
        }
        Lent::One
    }
}

type Net<'n, B> = NetworkOwner<'n, B, SIZE, 2, 4, 2, 4, Radio, u32>;

/// What the core said beside its answers.
#[derive(Default)]
struct Heard(Vec<NetEvent>);

impl EventSink<NetEvent> for Heard {
    fn event(&mut self, event: NetEvent) {
        self.0.push(event);
    }
}

/// A core over a radio that opens the lowest priority and knows both peers at the start.
fn world(test: impl for<'n> FnOnce(&mut Net<'n, LocalNetwork<'n>>)) {
    with_local_network(|right| {
        let (pool, brand) = claimed(right);
        let ipv4 = Ipv4::new(
            Ipv4Address::new(OUR_IP),
            PrefixLength::constant::<24>(),
            None,
        )
        .unwrap();
        let age = Age::new(SHORT).unwrap();
        let interface = Interface::new(Eui48::new(LOCAL), ipv4, Mtu::ETHERNET, age);
        let mut net: Net<'_, _> = NetworkOwner::new(brand, interface, pool, Radio::default());
        net.port_mut().open = Priorities::NONE.with(Priority::BEST_EFFORT);
        for peer in [(PEER, PEER_IP), (OTHER, OTHER_IP)] {
            net.input(at(0), &arp_frame(Operation::Request, peer, OUR_IP), &mut ());
            goes(&mut net, at(0));
        }
        net.port_mut().sent.clear();
        test(&mut net);
    });
}

/// Let all that may go at `now` go.
fn goes<B: core::fmt::Debug>(net: &mut Net<'_, B>, now: Instant) {
    loop {
        let next = net.raise(now, |_| true, &());
        match net.publish(now, next, unproduced, |_| true, &()) {
            Err(Unsent::NoBuffer) => break,
            Ok(_) | Err(Unsent::NothingWaits) => {}
            Err(other) => panic!("{other:?}"),
        }
    }
}

/// The peers' addresses stay known: they are asked for again, and answer, as time goes.
fn keeps<B: core::fmt::Debug>(net: &mut Net<'_, B>, now: Instant) {
    for peer in [(PEER, PEER_IP), (OTHER, OTHER_IP)] {
        net.input(now, &arp_frame(Operation::Request, peer, OUR_IP), &mut ());
    }
    goes(net, now);
}

fn dscp(code: u8) -> Dscp {
    Dscp::from_field(oer_portable_values_bounded::bits::U8::new(code).unwrap())
}

fn send<B: core::fmt::Debug>(
    net: &mut Net<'_, B>,
    now: Instant,
    socket: &crate::SocketId<B>,
    to: [u8; 4],
) -> crate::WorkId {
    let block = filled(net.pool(), b"waits");
    let remote = Remote {
        address: Ipv4Address::new(to),
        port: 7,
    };
    net.send(now, socket, remote, block).unwrap()
}

const fn seconds(seconds: u64) -> Instant {
    Instant::from_micros(seconds * 1_000_000)
}

/// Admission control never opens a priority: what waits for it ends at its age, no sooner, its
/// block is free again, and what goes by the open one went meanwhile.
#[test]
fn a_datagram_of_a_priority_that_never_opens_ends_by_its_age() {
    world(|net| {
        let voice = net.open(5000, dscp(46)).unwrap();
        let plain = net.open(5001, best_effort()).unwrap();
        let free = net.pool().free();
        let waits = send(net, seconds(1), &voice, PEER_IP);
        let went = send(net, seconds(1), &plain, PEER_IP);
        goes(net, seconds(1));
        assert_eq!(finished(net.take_result(went)), Outcome::Accepted);
        assert_eq!(net.poll_deadline(), Some(seconds(11)));
        net.tick(Instant::from_micros(10_999_999), &mut ());
        let waits = running(net.take_result(waits));
        net.tick(seconds(11), &mut ());
        assert_eq!(finished(net.take_result(waits)), Outcome::Expired);
        assert_eq!(net.pool().free(), free);
        goes(net, seconds(11));
        assert_eq!(
            net.port().sent.len(),
            1,
            "it does not go out behind its end"
        );
        assert!(net.idle());
    });
}

/// A client that sleeps gets as long as it sleeps and the age behind it, so that what came right
/// behind its beacon can go once it woke; the next to somebody else gets no longer than
/// the interface's age, though it was accepted behind.
#[test]
fn a_datagram_for_a_sleeping_client_waits_until_it_woke_and_its_age() {
    world(|net| {
        let voice = net.open(5000, dscp(46)).unwrap();
        net.port_mut().naps = true;
        let sleeper = send(net, seconds(1), &voice, PEER_IP);
        let other = send(net, seconds(2), &voice, OTHER_IP);
        assert_eq!(net.poll_deadline(), Some(seconds(11)));
        net.tick(seconds(11), &mut ());
        let sleeper = running(net.take_result(sleeper));
        assert_eq!(net.poll_deadline(), Some(seconds(12)), "the other's");
        net.tick(seconds(12), &mut ());
        assert_eq!(finished(net.take_result(other)), Outcome::Expired);
        let asked = net.port().asked.get();
        // It wakes at 26, and has its age to be sent the frame.
        net.tick(seconds(26), &mut ());
        let sleeper = running(net.take_result(sleeper));
        assert_eq!(
            net.port().asked.get(),
            asked,
            "it is asked when a time is over"
        );
        assert_eq!(net.poll_deadline(), Some(seconds(36)));
        net.tick(seconds(36), &mut ());
        assert_eq!(finished(net.take_result(sleeper)), Outcome::Expired);
    });
}

/// It wakes in time, and has what waited for it.
#[test]
fn what_waited_for_a_client_that_wakes_goes() {
    world(|net| {
        let voice = net.open(5000, dscp(46)).unwrap();
        net.port_mut().naps = true;
        let sleeper = send(net, seconds(1), &voice, PEER_IP);
        net.tick(seconds(11), &mut ());
        keeps(net, seconds(20));
        net.port_mut().sent.clear();
        net.port_mut().open = Priorities::EVERY;
        goes(net, seconds(20));
        assert_eq!(finished(net.take_result(sleeper)), Outcome::Accepted);
        assert_eq!(net.port().sent.len(), 1);
    });
}

/// A producer's work holds a place alone, and gives it back with its tag.
#[test]
fn a_declared_work_ends_by_its_age_with_its_tag() {
    world(|net| {
        let voice = net.open(5000, dscp(46)).unwrap();
        let remote = Remote {
            address: Ipv4Address::new(PEER_IP),
            port: 7,
        };
        let work = net
            .declare(seconds(1), &voice, remote, octets(5), 77)
            .unwrap();
        net.tick(seconds(11), &mut ());
        assert_eq!(
            net.next_end(&voice.ends(), &()),
            Some(crate::SocketEnd::Work {
                work,
                whose: crate::Whose::Produced(77),
                outcome: Outcome::Expired,
            })
        );
    });
}

/// An echo reply holds a block of the pool, and nobody else ends it.
#[test]
fn an_echo_reply_that_no_buffer_comes_for_ends() {
    world(|net| {
        net.port_mut().open = Priorities::NONE;
        let free = net.pool().free();
        let request = super::echo::icmp_frame(OUR_IP, &super::echo::echo(1, b"anybody?"));
        net.input(seconds(1), &request, &mut ());
        assert_eq!(net.pool().free(), free - 1);
        assert_eq!(net.poll_deadline(), Some(seconds(11)));
        let mut heard = Heard::default();
        net.tick(seconds(11), &mut heard);
        assert_eq!(net.pool().free(), free);
        assert_eq!(heard.0, [NetEvent::Icmp(IcmpDrop::Expired)]);
    });
}
