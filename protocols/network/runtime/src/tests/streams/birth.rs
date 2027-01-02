//! A network that is born with a listener and a socket, and its next run, which opens them again.

use super::image::Placed;
use super::*;
use crate::{Birth, Born, Datagrams, Opening, RoomOf, Service, born};

impl Birth<SEATS> for Shares {
    const LISTEN: Listen = LISTEN;
    const SOCKET: Datagrams = Datagrams {
        port: 5000,
        dscp: Dscp::new(0).unwrap(),
    };
}

#[test]
fn a_network_serves_from_its_birth_and_its_next_run_opens_the_same_again() {
    with_local_network(|right| {
        let memory = Box::leak(Box::new(BlockStorage::<SIZE, POOL>::uninit()));
        let storage: &mut ConnectionStorage<'_, '_, _, SIZE, PLACES, GIVEN, CELLS, 8, 4, 2> =
            Box::leak(Box::new(ConnectionStorage::uninit()));
        let terms = TcpTerms::new(Duration::from_millis(40), REST).unwrap();
        let Born {
            brand,
            pool,
            tcp,
            seats: kept,
        }: Born<'_, '_, _, Shares, SIZE, SEATS> =
            born(right, memory, storage, terms, Secret::new([3, 5]));
        let ipv4 = Ipv4::new(
            Ipv4Address::new(OUR_IP),
            PrefixLength::constant::<24>(),
            None,
        );
        let (seats, mut servers) = kept.open(seats());
        let (stop, stopping) = Box::leak(Box::new(StopLane::empty())).split();
        let opening = Opening {
            brand,
            pool,
            interface: Interface::new(Eui48::new(LOCAL), ipv4.unwrap(), Mtu::ETHERNET, AGE),
            groups: &mut [],
            tcp,
            memory: MemoryPolicy::KEEP,
            turn: crate::LongestTurn::CHAIN,
            stop: stopping,
            producer: (),
            diagnostics: (),
            seats,
            names: (),
        };
        let lanes = SocketLanes::place(Box::leak(Box::new_uninit()));
        let room: &mut RoomOf<Placed<'_, _>> = Box::leak(Box::default());
        let (mut service, mut udp) =
            Service::place_with::<Shares, SEATS>(room, opening, Group::shared(), lanes);
        let clock: &'static VirtualClock = Box::leak(Box::new(VirtualClock::new()));
        for _ in 0..2 {
            let mut wire = WirePort::default();
            wire.0.borrow_mut().switches.on(WireSwitch::Answers);
            let mut peer = Peer::on(wire.clone());
            let ours = wire.clone();
            let users = async {
                arrive(&ours, 1);
                let came = datagram(udp.receive().await.unwrap());
                let sent = udp.send(came.remote, came.block).ok().unwrap();
                assert_eq!(result_of(sent).await, Sent::Ended(Outcome::Accepted));
                let _datagram = peer.looks();
                for (from, server) in (4000..).zip(&mut servers) {
                    let (mut connection, _) = join(server.accept(), peer.connects(from)).await;
                    peer.says(b"stream");
                    let (_, mut reader) = connection.as_mut().ok().unwrap().halves();
                    assert!(
                        matches!(reader.received().await, Said::Text(text) if text.octets() == b"stream")
                    );
                    settle().await;
                    let _acknowledged = peer.looks();
                    drop(connection);
                    let _reset = peer.hears().await;
                }
                stop.try_send(()).ok().unwrap();
            };
            run_tasks(clock, service.run(&mut wire, clock, &mut ()), users);
            service.end();
            // What a birth opens is open for its run; the next opens it as any other.
            drop((udp, servers));
            let seats: [_; SEATS] = core::array::from_fn(|_| service.take_seat().unwrap());
            servers = service.listen(LISTEN, seats).ok().unwrap();
            let lanes = service.take_lanes().unwrap();
            udp = service
                .bind(5000, Dscp::default(), Group::shared(), lanes)
                .ok()
                .unwrap();
        }
    });
}
