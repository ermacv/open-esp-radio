//! What is not the peer's: the address, the neighbor, the port, the pool.

extern crate std;

use oer_portable_time::Duration;
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_network_port::Class;
use oer_protocols_network_wire::address::Ipv4Address;
use oer_protocols_network_wire::dhcp::MessageType;
use oer_protocols_network_wire::tcp::{Control, Header, SequenceNumber, SynOptions, WindowField};
use oer_protocols_network_wire::transport::Ports;

use super::super::dhcp::{answered, asked};
use super::super::{LOCAL, OUR_IP, Port, PortFault, at, best_effort, interface, unproduced};
use super::bench::{
    Bench, IRS, Neighbor, OPTIONS, POOL, SIZE, Table, WHOLE, bench, bench_on, frame, remote, terms,
    text,
};
use super::listening::{LISTEN, PORT};
use crate::{
    BlockPlace, ConnectRefused, ConnectionOptions, Connections, EndRefused, Ending, Interface,
    NetworkOwner, Progress, ReadRefusal, Secret, SendRefusal, StaleConnection, StaleListener,
    WriteRefusal, claim, with_local_network,
};

/// Only what opens ends with its neighbor; an open connection asks again
/// until its own patience ends.
#[test]
fn a_neighbor_that_never_answers_ends_an_opening_alone() {
    with_local_network(|right| {
        let storage = std::boxed::Box::leak(std::boxed::Box::new(
            [const { BlockPlace::<SIZE>::new() }; POOL],
        ));
        let (pool, brand) = claim(right, storage);
        let mut table: Table<_> = Connections::new(terms(), Secret::new([3, 5]));
        let mut net: super::bench::Net<'_, _> = NetworkOwner::with_tcp(
            brand,
            interface(OUR_IP, 24, None),
            pool,
            Port::default(),
            &mut table,
        );
        let id = net.connect(at(0), remote(), OPTIONS, WHOLE).unwrap();
        for second in 0..4 {
            net.tick(at(second * 1000), &mut ());
            while let Some(demand) = net.poll_demand(at(second * 1000)) {
                assert_eq!(demand.ready().class, Class::Control);
                net.transmit(at(second * 1000), demand.grant(), unproduced, &())
                    .unwrap();
            }
        }
        assert!(matches!(
            net.progress(&id),
            Ok(Progress::Ended(end)) if end.ending == Ending::Unreachable
        ));
    });
    bench(|b| {
        let id = b.open_with(ConnectionOptions {
            user_timeout: Duration::from_millis(200_000),
            ..OPTIONS
        });
        // Past the neighbor's life, and nobody answers for it.
        b.neighbor = Neighbor::Silent;
        b.quiet(70_000);
        b.gives(&id, b"x");
        b.quiet(30_000);
        assert_eq!(b.ended(&id), None);
        b.meets();
        let sent = b.pass(1);
        assert_eq!(sent.len(), 0, "it went as soon as the neighbor was known");
        b.acknowledges(1);
        assert_eq!(b.acknowledged(&id), 1);
    });
}

/// A connection at rest asks for nobody, and its neighbor is asked for as
/// soon as something waits.
#[test]
fn a_connection_at_rest_asks_for_no_neighbor() {
    bench(|b| {
        let id = b.open();
        b.now += 120_000;
        b.net.tick(at(b.now), &mut b.events);
        assert!(b.net.poll_demand(at(b.now)).is_none());
        b.gives(&id, b"x");
        assert!(
            b.net
                .poll_deadline()
                .is_some_and(|deadline| deadline <= at(b.now))
        );
        b.net.tick(at(b.now), &mut b.events);
        let asked = b.net.poll_demand(at(b.now)).expect("a request");
        assert_eq!(asked.ready().class, Class::Control);
    });
}

/// It keeps its neighbor's entry: another remote cannot take it.
#[test]
fn a_connection_keeps_its_neighbors_entry() {
    bench(|b| {
        let to = |host| crate::Remote {
            address: Ipv4Address::new([192, 0, 2, host]),
            port: 9,
        };
        let _id = b.open();
        // Two entries: this one takes the second, and nobody the first.
        let _second = b.net.connect(at(b.now), to(10), OPTIONS, WHOLE).unwrap();
        let socket = b.net.open(5000, best_effort()).unwrap();
        let mut block = b.net.pool().take().unwrap();
        block.fill(b"hello").unwrap();
        let refused = b.net.send(at(b.now), &socket, to(11), block).unwrap_err();
        assert_eq!(refused.reason, SendRefusal::NeighborsFull);
        b.net.pool().give(refused.block);
    });
}

/// A port without room leaves the segment ready; one that refuses it for
/// good has lost it, as the air would.
#[test]
fn a_port_that_refuses_changes_no_stream() {
    bench(|b| {
        let id = b.open();
        b.net.port_mut().faults.inject(PortFault::Full);
        b.gives(&id, b"x");
        b.none();
        b.net.port_mut().faults.clear(PortFault::Full);
        assert_eq!(b.one().text, b"x");
        b.acknowledges(1);
        b.net.port_mut().faults.inject(PortFault::Rejects);
        b.gives(&id, b"y");
        b.none();
        b.net.port_mut().faults.clear(PortFault::Rejects);
        b.none();
        let again = b.pass(1000);
        assert_eq!(again.len(), 1);
        assert_eq!(again[0].1.text, b"y");
    });
}

/// Connections and sockets take turns, a segment or a datagram each.
#[test]
fn a_connections_text_takes_its_turn() {
    bench(|b| {
        let one = b.open();
        b.next = IRS;
        let other = b.open();
        for id in [&one, &other] {
            b.gives(id, &text(0, 1460));
            b.gives(id, &text(1460, 1460));
        }
        let socket = b.net.open(5000, best_effort()).unwrap();
        let mut block = b.net.pool().take().unwrap();
        block.fill(b"datagram").unwrap();
        let _command = b.net.send(at(b.now), &socket, remote(), block).unwrap();
        assert!(!b.net.idle());
        let mut flows = std::vec::Vec::new();
        while let Some(demand) = b.net.poll_demand(at(b.now)) {
            flows.push(usize::from(demand.ready().flow.unwrap()));
            b.net
                .transmit(at(b.now), demand.grant(), unproduced, &())
                .unwrap();
        }
        assert!(b.net.idle());
        // The socket is flow 0, the connections 1 and 2: each has its turn
        // before any has a second.
        let first = flows[0];
        assert_eq!(flows[..3], [first, (first + 1) % 3, (first + 2) % 3]);
        assert_eq!(flows.len(), 5);
        assert_ne!(flows[3], flows[4], "{flows:?}");
        // An acknowledgement alone is work too.
        b.says(&text(0, 1460));
        b.says(&text(1460, 1460));
        assert!(!b.net.idle());
    });
}

/// The core's end is every connection's, and each end waits in the table for
/// its holder, at the next core too.
#[test]
fn a_retired_core_ends_its_connections() {
    with_local_network(|right| {
        let storage = std::boxed::Box::leak(std::boxed::Box::new(
            [const { BlockPlace::<SIZE>::new() }; POOL],
        ));
        let (pool, brand) = claim(right, storage);
        let mut table: Table<_> = Connections::new(terms(), Secret::new([3, 5]));
        let mut net: super::bench::Net<'_, _> = NetworkOwner::with_tcp(
            brand,
            interface(OUR_IP, 24, None),
            pool,
            Port::default(),
            &mut table,
        );
        let id = net.connect(at(0), remote(), OPTIONS, WHOLE).unwrap();
        let listener = net.listen(PORT, LISTEN).unwrap();
        // A handshake is under way too.
        let syn = Header {
            ports: Ports {
                source: 1234,
                destination: PORT,
            },
            sequence: SequenceNumber::new(1),
            acknowledgement: None,
            window: WindowField::new(1000),
            control: Control::Synchronize(SynOptions::default()),
        };
        net.input(at(0), &frame(&syn, &[]), &mut ());
        let retired = net.retire();
        assert_eq!(retired.pool.free(), POOL);
        let mut net: super::bench::Net<'_, _> = NetworkOwner::with_tcp(
            retired.brand,
            interface(OUR_IP, 24, None),
            retired.pool,
            Port::default(),
            retired.tcp,
        );
        assert!(net.idle() && net.poll_deadline().is_none());
        let next = net.connect(at(0), remote(), OPTIONS, WHOLE).unwrap();
        assert_ne!(id, next);
        let end = net.take_end(id).unwrap();
        assert_eq!(end.ending, Ending::Retired);
        assert_eq!(net.progress(&next), Ok(Progress::Opening));
        // Nobody listens there any more.
        assert_eq!(net.accept(&listener, WHOLE), Err(StaleListener));
        net.listen(PORT, LISTEN).unwrap();
        assert_eq!(net.accept(&listener, WHOLE), Err(StaleListener));
        assert_eq!(net.unlisten(at(0), listener, &mut ()), Err(StaleListener));
    });
}

/// Another address ends what stood on the one before (MUST-45); an outage of
/// the same one does not, and nothing goes meanwhile.
#[test]
fn a_connection_ends_with_its_address_and_not_with_an_outage() {
    for (address, ending) in [(OUR_IP, None), ([192, 0, 2, 77], Some(Ending::AddressLost))] {
        let leased = Interface::dhcp(Eui48::new(LOCAL), 1500, 7).unwrap();
        bench_on(leased, |b| {
            assert_eq!(
                b.net.connect(at(0), remote(), OPTIONS, WHOLE),
                Err(ConnectRefused::NoAddress)
            );
            b.leases(1, MessageType::Ack, OUR_IP);
            b.meets();
            let id = b.open();
            // The server knows us no more: the address goes, the text waits.
            b.net.port_mut().up = Some(2);
            b.net.observe_link(at(b.now));
            b.net.tick(at(b.now), &mut b.events);
            let demand = b.net.poll_demand(at(b.now)).unwrap();
            b.net
                .transmit(at(b.now), demand.grant(), unproduced, &())
                .unwrap();
            let (_, xid) = asked(&b.net.port_mut().sent.remove(0)).unwrap();
            let refusal = answered(MessageType::Nak, xid, OUR_IP);
            b.net.input(at(b.now), &refusal, &mut b.events);
            assert_eq!(b.net.configuration().ipv4(), None);
            b.gives(&id, b"waits");
            b.none();
            assert_eq!(b.ended(&id), None);
            b.leases(2, MessageType::Ack, address);
            assert_eq!(b.ended(&id), ending);
            if ending.is_none() {
                assert_eq!(b.next_sent().1.text, b"waits");
                b.acknowledges(5);
                assert_eq!(b.acknowledged(&id), 5);
            }
        });
    }
}

/// A handle of another table names nothing here, and every call says so.
#[test]
fn a_handle_of_another_table_is_stale_everywhere() {
    with_local_network(|right| {
        let storage = std::boxed::Box::leak(std::boxed::Box::new(
            [const { BlockPlace::<SIZE>::new() }; POOL],
        ));
        let (pool, brand) = claim(right, storage);
        let mut table: Table<_> = Connections::new(terms(), Secret::new([3, 5]));
        let mut net: super::bench::Net<'_, _> = NetworkOwner::with_tcp(
            brand,
            interface(OUR_IP, 24, None),
            pool,
            Port::default(),
            &mut table,
        );
        let first = net.connect(at(0), remote(), OPTIONS, WHOLE).unwrap();
        let second = net.connect(at(0), remote(), OPTIONS, WHOLE).unwrap();
        let retired = net.retire();
        let mut other: Table<_> = Connections::new(terms(), Secret::new([3, 5]));
        let mut net: super::bench::Net<'_, _> = NetworkOwner::with_tcp(
            retired.brand,
            interface(OUR_IP, 24, None),
            retired.pool,
            Port::default(),
            &mut other,
        );
        net.connect(at(0), remote(), OPTIONS, WHOLE).unwrap();
        assert_eq!(net.progress(&first), Err(StaleConnection));
        assert!(matches!(net.read(&first), Err(ReadRefusal::Stale)));
        let mut block = net.pool().take().unwrap();
        block.fill(b"text").unwrap();
        let refused = net.write(at(0), &first, block).unwrap_err();
        assert_eq!(refused.reason, WriteRefusal::Stale);
        assert_eq!(net.finish(at(0), &first), Err(StaleConnection));
        assert_eq!(net.take_end(first), Err(EndRefused::Stale));
        assert_eq!(net.abort(at(0), second, &mut ()), Err(StaleConnection));
    });
}

/// A peer's close is said by a retired core only if all before it was read:
/// what was not read went home, and nobody hears that it has everything.
#[test]
fn a_retired_core_says_no_close_of_what_was_not_read() {
    for (reads, ending) in [(true, Ending::Finished), (false, Ending::Retired)] {
        with_local_network(|right| {
            let storage = std::boxed::Box::leak(std::boxed::Box::new(
                [const { BlockPlace::<SIZE>::new() }; POOL],
            ));
            let (pool, brand) = claim(right, storage);
            let mut table: Table<_> = Connections::new(terms(), Secret::new([3, 5]));
            let interface = interface(OUR_IP, 24, None);
            let net = NetworkOwner::with_tcp(brand, interface, pool, Port::default(), &mut table);
            let mut b = Bench::over(net);
            b.meets();
            let id = b.open();
            b.gives(&id, b"counted");
            b.one();
            b.acknowledges(7);
            b.net.finish(at(b.now), &id).unwrap();
            b.one();
            b.got = b.got.wrapping_add(1);
            b.says(b"the last");
            b.closes();
            b.one();
            assert_eq!(b.net.stored(&id).unwrap().unread.octets(), 8);
            assert_eq!(b.ended(&id), Some(Ending::Finished));
            if reads {
                assert_eq!(b.reads(&id), b"the last");
                assert_eq!(b.net.stored(&id).unwrap().unread.octets(), 0);
            }
            let mut retired = b.net.retire();
            assert_eq!(retired.pool.free(), POOL);
            let end = retired.take_end(id).unwrap();
            assert_eq!((end.ending, end.acknowledged), (ending, 7));
        });
    }
}
