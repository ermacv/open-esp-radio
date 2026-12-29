//! A port listened on: handshakes that strangers begin.

extern crate std;

use crate::tests::AGE;
use std::vec::Vec;

use oer_protocols_network_wire::tcp::{
    Control, Header, SegmentSize, SequenceNumber, SynOptions, Then, WindowScale,
};

use super::super::dhcp::{answered, asked};
use super::super::{LOCAL, OUR_IP, at, best_effort, interface, unproduced};
use super::bench::{
    Bench, DELAY, IRS, Neighbor, OPTIONS, PLACES, POOL, REST, SIZE, Seen, WHOLE, WINDOW, bench,
    bench_on, frame, frame_from, remote, text,
};
use crate::{
    Coalesce, ConnectRefused, ConnectionId, ConnectionOptions, Ending, Interface, ListenOptions,
    ListenRefused, ListenerId, Mtu, NetEvent, Read, WindowBlocks,
};
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_network_wire::address::Ipv4Address;
use oer_protocols_network_wire::dhcp::MessageType;

pub const PORT: u16 = 8080;
pub const LISTEN: ListenOptions = ListenOptions {
    waiting: 8,
    window: WHOLE,
    connection: OPTIONS,
};

impl<B: core::fmt::Debug> Bench<'_, B> {
    fn listens(&mut self) -> ListenerId<B> {
        self.port = PORT;
        self.net.listen(PORT, LISTEN).unwrap()
    }

    /// The peer's SYN, from its port `from`.
    fn knock(&self, from: u16) -> Header {
        let mut syn = Header {
            acknowledgement: None,
            ..self.peers(Control::Synchronize(self.syn_options()))
        };
        syn.ports.source = from;
        syn
    }

    /// The peer's SYN, and our answer: the peer learns our number.
    fn knocks(&mut self) -> Seen {
        self.hears(&self.knock(super::bench::PEER_PORT), &[]);
        let answer = self.one();
        self.iss = answer.sequence();
        self.got = self.iss.wrapping_add(1);
        self.next = self.next.wrapping_add(1);
        answer
    }

    fn takes(&mut self, listener: &ListenerId<B>) -> ConnectionId<B> {
        let accepted = self.net.accept(listener, WHOLE).expect("one waits");
        assert_eq!(accepted.remote.address, remote().address);
        accepted.connection
    }

    /// A connection of the peer's, taken.
    fn enters(&mut self, listener: &ListenerId<B>) -> ConnectionId<B> {
        self.knocks();
        self.acknowledges(0);
        self.takes(listener)
    }
}

/// LISTEN, SYN-RECEIVED, ESTABLISHED (RFC 9293, 3.10.7.2 and 3.10.7.4).
#[test]
fn a_stranger_is_answered_and_accepted() {
    bench(|b| {
        let listener = b.listens();
        assert_eq!(b.net.accept(&listener, WHOLE), None);
        let answer = b.knocks();
        assert_eq!(answer.acknowledges(), IRS.wrapping_add(1));
        assert_eq!(answer.header.ports.source, PORT);
        assert_eq!(usize::from(answer.header.window.get()), WINDOW);
        assert_eq!(
            answer.header.control,
            Control::Synchronize(SynOptions {
                segment: SegmentSize::new(1460),
                scale: Some(WindowScale::NONE),
                sack: false,
            })
        );
        assert_eq!(
            b.net.accept(&listener, WHOLE),
            None,
            "the handshake is open"
        );
        assert_eq!(b.free(), POOL);
        b.acknowledges(0);
        b.none();
        let id = b.takes(&listener);
        assert_eq!(b.net.accept(&listener, WHOLE), None, "it is given once");
        b.says(b"question");
        assert_eq!(b.reads(&id), b"question");
        b.gives(&id, b"answer");
        assert_eq!(b.one().text, b"answer");
        b.got = b.got.wrapping_add(6);
        b.closes();
        b.one();
        b.net.finish(at(b.now), &id);
        b.one();
        b.acknowledges(1);
        assert_eq!(b.ended(&id), Some(Ending::Finished));
        assert!(b.net.take_end(id).is_ok());
        assert_eq!(b.free(), POOL);
        // The next one in its place begins at none.
        b.next = IRS;
        let id = b.enters(&listener);
        assert_eq!(b.acknowledged(&id), 0);
    });
}

/// Nothing is owed for the acknowledgement that ended the handshake, and the
/// stream begins as any: three copies past a gap (RFC 5681, 3.2).
#[test]
fn a_strangers_stream_counts_from_its_first_number() {
    bench(|b| {
        let listener = b.listens();
        let _id = b.enters(&listener);
        let first = b.next;
        b.next = first.wrapping_add(10);
        for at in 1..=3 {
            b.says(&text(at * 10, 10));
        }
        let told: Vec<_> = b.all().iter().map(Seen::acknowledges).collect();
        assert_eq!(told, [first; 3]);
    });
}

/// RFC 7323, 2.2: a scale is told only to who told one.
#[test]
fn an_answer_scales_only_with_the_strangers_word() {
    bench(|b| {
        b.listens();
        let mut syn = b.knock(1234);
        syn.control = Control::Synchronize(SynOptions::default());
        b.hears(&syn, &[]);
        let Control::Synchronize(options) = b.one().header.control else {
            panic!("a SYN,ACK");
        };
        assert_eq!(options.scale, None);
    });
}

/// What ends the handshake may bring the first text and the end with it.
#[test]
fn the_last_segment_of_a_handshake_is_the_first_of_the_stream() {
    bench(|b| {
        let listener = b.listens();
        b.knocks();
        b.hears(&b.stream(Then::End), b"GET /");
        assert_eq!(b.one().acknowledges(), b.next.wrapping_add(6));
        let id = b.takes(&listener);
        assert_eq!(b.reads(&id), b"GET /");
        assert!(matches!(b.net.read(&id), Ok(Read::Finished)));
    });
}

/// The same SYN again: our answer was lost. Another number from the same
/// pair: the peer began anew.
#[test]
fn a_repeated_syn_is_answered_again_and_another_begins_anew() {
    bench(|b| {
        let listener = b.listens();
        let first = b.knocks();
        b.next = IRS;
        let again = b.knocks();
        assert_eq!(again, first);
        b.now += 100;
        b.next = 5000;
        let anew = b.knocks();
        assert_eq!(anew.acknowledges(), 5001);
        assert_ne!(anew.sequence(), first.sequence());
        b.acknowledges(0);
        b.takes(&listener);
        assert_eq!(b.net.accept(&listener, WHOLE), None);
    });
}

/// The fifth departure of the README: five repeats, then nothing is left of
/// it.
#[test]
fn an_answer_repeats_for_a_minute_and_is_forgotten() {
    bench(|b| {
        let listener = b.listens();
        let first = b.knocks();
        let again = b.pass(62_999);
        let times: Vec<_> = again.iter().map(|(at, _)| *at).collect();
        assert_eq!(times, [1000, 3000, 7000, 15_000, 31_000]);
        assert!(again.iter().all(|(_, seen)| *seen == first));
        b.quiet(10_000);
        assert_eq!(b.net.poll_deadline(), None);
        b.acknowledges(0);
        assert!(b.one().is_reset());
        assert_eq!(b.net.accept(&listener, WHOLE), None);
    });
}

/// A flood of one port takes that port's records alone, though another's is
/// older: the peer of the other ends its handshake and is accepted.
#[test]
fn a_flood_of_one_port_leaves_the_handshakes_of_another() {
    const FLOODED: u16 = PORT + 1;
    bench(|b| {
        let quiet = b.listens();
        b.net.listen(FLOODED, LISTEN).unwrap();
        b.knocks();
        for from in 0..5 * PLACES as u16 {
            let mut syn = b.knock(2000 + from);
            syn.ports.destination = FLOODED;
            b.hears(&syn, &[]);
            assert_eq!(b.one().header.ports.source, FLOODED);
        }
        b.acknowledges(0);
        b.takes(&quiet);
    });
}

/// RFC 9293, 3.10.7.4 in SYN-RECEIVED, with RFC 5961, 3.2.
#[test]
fn a_handshake_ends_only_by_its_own_numbers() {
    bench(|b| {
        let listener = b.listens();
        b.knocks();
        // An acknowledgement of something else is reset, and nothing ends.
        let wrong = Header {
            acknowledgement: Some(SequenceNumber::new(b.got.wrapping_add(1))),
            ..b.stream(Then::More)
        };
        b.hears(&wrong, &[]);
        let reset = b.one();
        assert!(reset.is_reset());
        assert_eq!(reset.sequence(), b.got.wrapping_add(1));
        // One without an acknowledgement is dropped (the fifth check).
        let silent = Header {
            acknowledgement: None,
            ..b.stream(Then::More)
        };
        b.hears(&silent, &[]);
        b.none();
        // A RST inside the window is a guess, one outside is nothing.
        let guess = |b: &Bench<'_, _>, past: u32| Header {
            sequence: SequenceNumber::new(b.next.wrapping_add(past)),
            ..b.peers(Control::Reset)
        };
        b.hears(&guess(b, 7), &[]);
        let told = b.one();
        assert_eq!((told.sequence(), told.acknowledges()), (b.got, b.next));
        b.hears(&guess(b, 0x8000_0000), &[]);
        b.none();
        // A wrong checksum is no segment.
        let mut octets = frame(&b.stream(Then::More), &[]);
        octets[14 + 20 + 17] ^= 1;
        b.events.0.clear();
        b.net.input(at(b.now), &octets, &mut b.events);
        assert_eq!(b.events.0, [NetEvent::Checksum]);
        assert_eq!(b.net.accept(&listener, WHOLE), None);
        // The exact number ends it: the peer gave up.
        b.hears(&guess(b, 0), &[]);
        b.none();
        b.acknowledges(0);
        assert!(b.one().is_reset());
        assert_eq!(b.net.accept(&listener, WHOLE), None);
    });
}

/// More handshakes than free places: the oldest gives way, and each that
/// ends has its place (RFC 4987, 3.4). Nothing that stands is touched, no
/// block is taken and no neighbor asked.
#[test]
fn a_flood_takes_nothing_but_the_records() {
    bench(|b| {
        let listener = b.listens();
        let id = b.enters(&listener);
        let standing = (b.next, b.got);
        b.events.0.clear();
        for from in 2000..2050 {
            b.next = IRS;
            b.hears(&b.knock(from), &[]);
            let answer = b.one();
            assert_eq!(answer.header.ports.destination, from);
        }
        // One place is free, so one record stands: forty-nine gave way.
        assert_eq!(b.events.0, [NetEvent::OpeningDropped; 49]);
        assert_eq!(b.free(), POOL);
        assert_eq!(b.net.accept(&listener, WHOLE), None);
        (b.next, b.got) = standing;
        b.says(b"still here");
        assert_eq!(b.reads(&id), b"still here");
    });
}

/// It is the oldest that goes, and the others end as they would.
#[test]
fn the_oldest_handshake_gives_way() {
    bench(|b| {
        let listener = b.listens();
        let mut numbers = Vec::new();
        for from in 2000..2003 {
            b.next = IRS;
            b.hears(&b.knock(from), &[]);
            numbers.push((from, b.one().sequence()));
        }
        b.next = IRS.wrapping_add(1);
        for ((from, number), ends) in numbers.into_iter().zip([false, true, true]) {
            b.got = number.wrapping_add(1);
            let mut last = b.stream(Then::More);
            last.ports.source = from;
            b.hears(&last, &[]);
            assert_eq!(b.all().iter().any(Seen::is_reset), !ends);
            let accepted = b.net.accept(&listener, WHOLE);
            assert_eq!(
                accepted.map(|accepted| accepted.remote.port),
                ends.then_some(from)
            );
        }
    });
}

/// Every place is taken: a SYN is dropped in silence, and its repeat finds
/// what became free.
#[test]
fn without_a_free_place_a_syn_waits_for_its_repeat() {
    bench(|b| {
        let listener = b.listens();
        let mut ids = Vec::new();
        for _ in 0..PLACES {
            b.next = IRS;
            ids.push(b.connects());
            b.all();
        }
        b.events.0.clear();
        b.hears(&b.knock(1234), &[]);
        b.none();
        assert_eq!(b.events.0, [NetEvent::OpeningDropped]);
        b.net.abort(at(b.now), ids.remove(0), &mut ());
        b.enters(&listener);
    });
}

/// The listener's own bound counts handshakes and connections nobody took.
#[test]
fn a_listener_has_so_many_waiting_and_no_more() {
    bench(|b| {
        b.port = PORT;
        let options = ListenOptions {
            waiting: 1,
            window: WHOLE,
            ..LISTEN
        };
        let listener = b.net.listen(PORT, options).unwrap();
        b.knocks();
        b.acknowledges(0);
        let first = (b.next, b.got);
        b.events.0.clear();
        // A place is free, yet one waits already.
        b.next = IRS;
        b.hears(&b.knock(1234), &[]);
        b.none();
        assert_eq!(b.events.0, [NetEvent::OpeningDropped]);
        let id = b.takes(&listener);
        b.hears(&b.knock(1234), &[]);
        assert_eq!(b.one().header.ports.destination, 1234);
        (b.next, b.got) = first;
        b.says(b"hello");
        assert_eq!(b.reads(&id), b"hello");
    });
}

/// An open of ours takes the place a handshake was to have: the oldest
/// record goes, so that none ends without a place.
#[test]
fn our_own_open_goes_before_a_strangers() {
    bench(|b| {
        let listener = b.listens();
        b.hears(&b.knock(1234), &[]);
        let first = b.one();
        b.knocks();
        // Two records, two places: the older one is given up.
        b.connects();
        b.all();
        b.port = PORT;
        let older = Header {
            acknowledgement: Some(SequenceNumber::new(first.sequence().wrapping_add(1))),
            ..b.stream(Then::More)
        };
        let mut older = older;
        older.ports.source = 1234;
        b.hears(&older, &[]);
        assert!(b.one().is_reset());
        b.acknowledges(0);
        b.takes(&listener);
        assert_eq!(
            b.net.connect(at(b.now), remote(), OPTIONS, WHOLE),
            Err(ConnectRefused::NoPlace)
        );
    });
}

/// 3.10.4 for LISTEN: what was given goes on, what was not is reset.
#[test]
fn an_end_of_listening_resets_who_was_not_taken() {
    bench(|b| {
        let listener = b.listens();
        let taken = b.enters(&listener);
        let first = (b.next, b.got);
        b.next = IRS;
        let mut syn = b.knock(1234);
        b.hears(&syn, &[]);
        let answer = b.one();
        syn.control = b.stream(Then::More).control;
        syn.sequence = SequenceNumber::new(IRS.wrapping_add(1));
        syn.acknowledgement = Some(SequenceNumber::new(answer.sequence().wrapping_add(1)));
        b.hears(&syn, &[]);
        b.net.unlisten(at(b.now), listener, &mut ());
        let reset = b.one();
        assert!(reset.is_reset());
        assert_eq!(reset.header.ports.destination, 1234);
        (b.next, b.got) = first;
        b.says(b"on");
        assert_eq!(b.reads(&taken), b"on");
        // Its port is free, and nobody's.
        b.next = IRS;
        b.hears(&b.knock(4321), &[]);
        assert!(b.all().iter().any(Seen::is_reset));
        b.listens();
    });
}

/// A handshake of a port no longer listened on is forgotten.
#[test]
fn an_end_of_listening_forgets_the_handshakes() {
    bench(|b| {
        let listener = b.listens();
        b.knocks();
        b.net.unlisten(at(b.now), listener, &mut ());
        b.quiet(5000);
        b.acknowledges(0);
        assert!(b.one().is_reset());
    });
}

/// A connection that ended before anybody took it was never told of: its
/// place is free, with what it received.
#[test]
fn a_connection_nobody_took_ends_unseen() {
    bench(|b| {
        let listener = b.listens();
        b.knocks();
        b.hears(&b.stream(Then::Push), b"unread");
        assert!(b.free() < POOL);
        b.next = b.next.wrapping_add(6);
        b.hears(&b.peers(Control::Reset), &[]);
        assert_eq!(b.net.accept(&listener, WHOLE), None);
        assert_eq!(b.free(), POOL);
        for _ in 0..PLACES {
            b.net.connect(at(b.now), remote(), OPTIONS, WHOLE).unwrap();
        }
    });
}

/// The oldest first.
#[test]
fn connections_are_given_in_their_order() {
    bench(|b| {
        let listener = b.listens();
        let mut numbers = Vec::new();
        for from in [3000, 2000] {
            b.next = IRS;
            let mut segment = b.knock(from);
            b.hears(&segment, &[]);
            let answer = b.one();
            segment.control = b.stream(Then::More).control;
            segment.sequence = SequenceNumber::new(IRS.wrapping_add(1));
            segment.acknowledgement = Some(SequenceNumber::new(answer.sequence().wrapping_add(1)));
            b.hears(&segment, &[]);
            numbers.push(from);
        }
        for from in numbers {
            let accepted = b.net.accept(&listener, WHOLE).unwrap();
            assert_eq!(accepted.remote.port, from);
        }
    });
}

#[test]
fn a_port_is_listened_on_once() {
    bench(|b| {
        assert_eq!(b.net.listen(0, LISTEN), Err(ListenRefused::NotAPort));
        let first = b.listens();
        assert_eq!(b.net.listen(PORT, LISTEN), Err(ListenRefused::PortInUse));
        let beside = b.net.listen(PORT + 1, LISTEN).unwrap();
        b.knocks();
        b.acknowledges(0);
        assert_eq!(
            b.net.accept(&beside, WHOLE),
            None,
            "it came to the other port"
        );
        assert_eq!(
            b.net.listen(PORT + 2, LISTEN),
            Err(ListenRefused::NoListener)
        );
        b.net.unlisten(at(0), first, &mut ());
        assert!(b.one().is_reset(), "nobody took it");
        b.net.listen(PORT, LISTEN).unwrap();
        // Only a SYN alone knocks: an acknowledgement is nobody's.
        b.port = PORT;
        b.hears(&b.peers(Control::Synchronize(b.syn_options())), &[]);
        assert!(b.one().is_reset());
        // And a port beside is not listened on.
        b.port = PORT + 2;
        b.hears(&b.knock(1234), &[]);
        assert!(b.one().is_reset());
    });
}

/// MAY-2: a pair in TIME-WAIT opens anew by a SYN past every number the peer
/// used, and ours begins past ours. An older SYN is answered as before.
#[test]
fn a_pair_at_rest_opens_anew_by_a_later_syn() {
    bench(|b| {
        let listener = b.listens();
        let id = b.enters(&listener);
        b.net.finish(at(b.now), &id);
        b.one();
        b.got = b.got.wrapping_add(1);
        b.closes();
        b.one();
        b.net.take_end(id).unwrap();
        let (used, expects) = (b.got, b.next);
        b.next = expects.wrapping_sub(1);
        b.hears(&b.knock(super::bench::PEER_PORT), &[]);
        let answer = b.one();
        assert_eq!((answer.sequence(), answer.acknowledges()), (used, expects));
        // A later one, and then nobody goes on: the pair still rests.
        b.next = expects;
        let anew = b.knocks();
        assert!(matches!(anew.header.control, Control::Synchronize(_)));
        assert!(anew.sequence().wrapping_sub(used) < 1 << 31);
        assert_ne!(anew.sequence(), used.wrapping_sub(1));
        b.hears(&b.peers(Control::Reset), &[]);
        b.none();
        b.next = expects.wrapping_sub(1);
        b.hears(&b.stream(Then::End), &[]);
        assert_eq!(b.one().acknowledges(), expects);
        // It goes on: the pair is a connection's, and rests no more.
        b.next = expects;
        let id = b.enters(&listener);
        b.says(b"again");
        assert_eq!(b.reads(&id), b"again");
        b.pass(DELAY);
        b.net.abort(at(b.now), id, &mut ());
        b.one();
        b.hears(&b.stream(Then::More), &[]);
        assert!(b.one().is_reset());
        b.quiet(REST);
    });
}

/// The SYN that began a resting pair anew was a stranger's: the true peer's
/// FIN, which goes again as our last word was lost, is answered as before,
/// and never by a RST. The handshake stands beside it.
#[test]
fn a_forged_syn_costs_a_resting_pair_nothing() {
    bench(|b| {
        let listener = b.listens();
        let id = b.enters(&listener);
        b.net.finish(at(b.now), &id);
        b.one();
        b.got = b.got.wrapping_add(1);
        b.closes();
        b.one();
        b.net.take_end(id).unwrap();
        let (used, expects) = (b.got, b.next);
        b.next = expects.wrapping_add(7000);
        let forged = b.knocks();
        let (ours, theirs) = (b.got, b.next);
        // The peer knows nothing of it.
        (b.got, b.next) = (used, expects.wrapping_sub(1));
        for _ in 0..2 {
            b.hears(&b.stream(Then::End), &[]);
            let last = b.one();
            assert!(!last.is_reset());
            assert_eq!((last.sequence(), last.acknowledges()), (used, expects));
        }
        b.hears(&b.stream(Then::More), &[]);
        b.hears(&b.peers(Control::Reset), &[]);
        b.none();
        assert_eq!(b.net.accept(&listener, WHOLE), None);
        // The SYN again, later: the same handshake answers, not a second one
        // with a number of its own; and its own end.
        b.now += 100;
        b.next = theirs.wrapping_sub(1);
        assert_eq!(b.knocks(), forged);
        b.got = ours;
        b.acknowledges(0);
        b.takes(&listener);
    });
}

/// Whose answers would find no route is not answered, and no record is kept.
#[test]
fn a_stranger_without_a_way_back_is_not_answered() {
    bench(|b| {
        b.listens();
        b.events.0.clear();
        let far = frame_from([198, 51, 100, 7], &b.knock(1234), &[]);
        b.net.input(at(b.now), &far, &mut b.events);
        b.none();
        assert_eq!(b.events.0, [NetEvent::OpeningDropped]);
        assert_eq!(b.net.poll_deadline(), None);
    });
}

/// Nor is one whose neighbor could have no entry: every one is kept for
/// something that lasts.
#[test]
fn a_stranger_without_room_for_its_neighbor_is_not_answered() {
    bench(|b| {
        let to = |host| crate::Remote {
            address: Ipv4Address::new([192, 0, 2, host]),
            port: 9,
        };
        b.listens();
        b.neighbor = Neighbor::Silent;
        let id = b.net.connect(at(0), to(10), OPTIONS, WHOLE).unwrap();
        let socket = b.net.open(5000, best_effort()).unwrap();
        let mut block = b.net.pool().take().unwrap();
        block.fill(b"waits").unwrap();
        let _command = b.net.send(at(0), &socket, to(11), block).unwrap();
        b.all();
        b.events.0.clear();
        b.hears(&b.knock(1234), &[]);
        b.none();
        assert_eq!(b.events.0, [NetEvent::OpeningDropped]);
        b.net.abort(at(0), id, &mut ());
        b.hears(&b.knock(1234), &[]);
        b.one();
    });
}

/// A handshake asks for no neighbor; its end does, so that the first text
/// of ours finds it.
#[test]
fn a_connection_asks_for_its_neighbor_as_it_begins() {
    bench_on(interface(OUR_IP, 24, None), |b| {
        b.neighbor = Neighbor::Silent;
        let _listener = b.listens();
        b.knocks();
        assert!(b.net.idle());
        b.acknowledges(0);
        let asked = b.net.poll_demand(at(b.now)).expect("a request");
        assert_eq!(asked.ready().peer, Eui48::new([0xFF; 6]));
    });
}

/// Another address ends the handshakes of the one before; the listener has
/// a port, and stays.
#[test]
fn a_listener_outlives_its_address() {
    let leased = Interface::dhcp(Eui48::new(LOCAL), Mtu::ETHERNET, AGE, 7);
    bench_on(leased, |b| {
        let listener = b.listens();
        b.leases(1, MessageType::Ack, OUR_IP);
        b.meets();
        b.knocks();
        b.net.port_mut().up = Some(2);
        b.net.observe_link(at(b.now));
        b.net.tick(at(b.now), &mut b.events);
        let demand = b.net.poll_demand(at(b.now)).unwrap();
        b.net
            .transmit(at(b.now), demand.grant(), unproduced, |_| true, &())
            .unwrap();
        let (_, xid) = asked(&b.net.port_mut().sent.remove(0)).unwrap();
        let refusal = answered(MessageType::Nak, xid, OUR_IP);
        b.net.input(at(b.now), &refusal, &mut b.events);
        b.leases(2, MessageType::Ack, [192, 0, 2, 77]);
        b.quiet(5000);
        assert_eq!(b.net.accept(&listener, WHOLE), None);
    });
}

/// A stranger's window is the listener's number until it is accepted, and its
/// holder's from there: the peer hears of the difference at once. What was
/// announced never shrinks.
#[test]
fn a_window_grows_when_a_connection_is_accepted() {
    bench(|b| {
        let one = WindowBlocks::new(1).unwrap();
        let options = ListenOptions {
            window: one,
            ..LISTEN
        };
        b.port = PORT;
        let listener = b.net.listen(PORT, options).unwrap();
        let answer = b.knocks();
        assert_eq!(usize::from(answer.header.window.get()), SIZE);
        b.acknowledges(0);
        // It holds one block, however much a peer sends.
        b.says(&text(0, 1460));
        b.hears(&b.stream(Then::Push), &text(1460, 1460));
        b.all();
        assert_eq!(b.free(), POOL - 1);
        let accepted = b.net.accept(&listener, WHOLE).unwrap();
        // At once, not when the core's time comes next.
        assert!(b.net.poll_demand(at(b.now)).is_some());
        let told = b.one();
        let end = b.next.wrapping_sub(1460).wrapping_add(WINDOW as u32);
        assert_eq!(
            told.acknowledges()
                .wrapping_add(u32::from(told.header.window.get())),
            end
        );
        // The rest of the first cell came before.
        b.next = told.acknowledges();
        b.says(&text(SIZE, 1460));
        assert_eq!(b.reads(&accepted.connection), text(0, SIZE + 1460));
        // A number that is less changes nothing.
        b.got = b.iss.wrapping_add(1);
        b.net.abort(at(b.now), accepted.connection, &mut ());
        b.all();
        b.next = b.next.wrapping_add(10_000);
        let listener = {
            b.net.unlisten(at(b.now), listener, &mut ());
            b.listens()
        };
        b.knocks();
        b.acknowledges(0);
        b.net.accept(&listener, one).unwrap();
        b.none();
        b.says(&text(0, 1460));
        b.says(&text(1460, 1460));
        assert_eq!(b.one().acknowledges(), b.next);
    });
}

/// The answer to a stranger's SYN goes before the rest of a connection's text.
#[test]
fn the_answer_to_a_syn_goes_before_the_rest_of_a_batch() {
    bench(|b| {
        let id = b.open_with(ConnectionOptions {
            coalesce: Coalesce::Never,
            ..OPTIONS
        });
        let text: std::vec::Vec<u8> = b"batch".iter().copied().cycle().take(1460).collect();
        for _ in 0..super::bench::GIVEN {
            b.gives(&id, &text);
        }
        let _listener = b.listens();
        let syn = super::bench::frame(&b.knock(1234), &[]);
        let now = at(b.now);
        let sent = urgent_goes_first!(b.net, now, b.net.input(now, &syn, &mut ()), now);
        let sent = super::bench::seen(&sent).unwrap();
        assert!(matches!(sent.header.control, Control::Synchronize(_)));
        assert_eq!(sent.header.ports.destination, 1234);
    });
}
