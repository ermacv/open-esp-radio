extern crate std;

use oer_portable_time_values::{Duration, Instant};
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_network_wire::address::Ipv4Address;
use oer_protocols_network_wire::ip::Dscp;
use oer_protocols_network_wire::tcp::{Control, Header, SequenceNumber, SynOptions, WindowField};

use super::sealed::Connects;
use super::{
    ConnectionStorage, Half, Last, ListenOptions, Listening, Opening, PeerSyn, Resting, Wanted,
};
use crate::machine::Remote;
use crate::serial::Serials;
use crate::tcp::tests::pool;
use crate::tcp::{
    ClosedWindow, Coalesce, ConnectionOptions, KeepAlive, Pair, Secret, TcpTerms, WindowBlocks,
};
use crate::with_local_network;

fn third_syn(pair: Pair) -> Header {
    Header {
        ports: pair.ports(),
        sequence: SequenceNumber::new(0),
        acknowledgement: None,
        window: WindowField::new(0),
        control: Control::Synchronize(SynOptions::default()),
    }
}

/// The search for a port meets what is taken: a pair at rest, then a
/// connection's. The counter is set back, as it would come round after every
/// port was drawn once.
#[test]
fn a_search_for_a_port_passes_over_every_pair_that_is_taken() {
    with_local_network(|right| {
        let mut pool = pool::<_, 64, 2>(right);
        let terms = TcpTerms::new(Duration::from_millis(1), Duration::from_secs(1)).unwrap();
        let storage: &mut ConnectionStorage<'_, '_, _, 64, 1, 1, 1, 1, 1, 1> =
            std::boxed::Box::leak(std::boxed::Box::new(ConnectionStorage::uninit()));
        let (mut table, _) = storage.open(terms, Secret::new([1, 2]), heapless::Vec::new());
        let now = Instant::from_micros(0);
        let local = Ipv4Address::new([192, 0, 2, 1]);
        let remote = Remote {
            address: Ipv4Address::new([192, 0, 2, 2]),
            port: 80,
        };
        let first = table.pair(local, remote);
        table.ports = 0;
        let resting = Resting {
            next: SequenceNumber::new(0),
            expects: SequenceNumber::new(0),
            last: Last::Told,
        };
        table.rest(now, first, resting).unwrap();
        let options = ConnectionOptions {
            dscp: Dscp::default(),
            coalesce: Coalesce::Never,
            user_timeout: Duration::from_secs(1),
            closed_window: ClosedWindow::Forever,
            keep_alive: KeepAlive::Never,
        };
        let wanted = Wanted {
            local,
            remote,
            hop: remote.address,
            options,
            window: WindowBlocks::new(1).unwrap(),
        };
        let place = Connects::vacant(&table).unwrap();
        Connects::open(
            &mut table,
            now,
            place,
            wanted,
            Serials::new().next(),
            &mut pool,
        );
        let super::Standing::Running(running) = &table.places.entry(place).standing else {
            panic!("it runs");
        };
        let second = running.pair;
        assert_ne!(second, first);
        table.ports = 0;
        let third = table.pair(local, remote);
        assert!(third != first && third != second);
        // A handshake's pair, and a port that is listened on.
        let half = Half {
            serial: Serials::new().next(),
            listener: Serials::new().next(),
            pair: third,
            station: IndividualAddress::new(Eui48::ZERO).unwrap(),
            opening: Opening::answering(
                now,
                SequenceNumber::new(0),
                table.room(WindowBlocks::new(1).unwrap()),
                PeerSyn::of(&third_syn(third), SynOptions::default()),
            ),
        };
        table.halves.push(half).unwrap();
        table.ports = 0;
        let fourth = table.pair(local, remote);
        assert!(fourth != first && fourth != second && fourth != third);
        table
            .listeners
            .push(Listening {
                serial: Serials::new().next(),
                port: fourth.port,
                options: ListenOptions {
                    waiting: 1,
                    window: WindowBlocks::new(1).unwrap(),
                    connection: options,
                },
            })
            .unwrap();
        table.ports = 0;
        assert_ne!(table.pair(local, remote), fourth);
        // Another remote has its own ports.
        table.ports = 0;
        let elsewhere = Remote { port: 81, ..remote };
        assert_ne!(table.pair(local, elsewhere).port, first.port);
    });
}

/// A SYN settles the scale for a connection's life, and `accept` may make its
/// window as large as the table has: the scale is that one's, however small
/// the window begins.
#[test]
fn a_scale_is_of_the_largest_window_there_may_be() {
    let terms = TcpTerms::new(Duration::from_millis(1), Duration::from_secs(1)).unwrap();
    let storage: &mut ConnectionStorage<'_, '_, (), 1536, 1, 1, 128, 1, 1, 1> =
        std::boxed::Box::leak(std::boxed::Box::new(ConnectionStorage::uninit()));
    let (table, _) = storage.open(terms, Secret::new([1, 2]), heapless::Vec::new());
    for (blocks, octets) in [(1, 1536), (128, 128 * 1536), (500, 128 * 1536)] {
        let room = table.room(WindowBlocks::new(blocks).unwrap());
        // 196 608 octets need two bits more than the field has.
        assert_eq!((room.most.octets(), room.scale.shift()), (octets, 2));
    }
}

#[test]
fn what_is_taken_out_leaves_the_rest_in_order() {
    for at in 0..5 {
        let mut list: heapless::Vec<usize, 6> = (0..4).collect();
        let taken = super::take_out(list.as_mut_view(), at);
        assert_eq!(taken, (at < 4).then_some(at));
        let rest: std::vec::Vec<_> = (0..4).filter(|entry| *entry != at).collect();
        assert_eq!(list.as_slice(), rest);
    }
}
