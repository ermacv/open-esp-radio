//! A socket's groups of hosts, by the service.

extern crate std;

use oer_portable_memory_placement::Occupied;
use oer_protocols_network_core::{
    JoinRefused, MembershipStorage, Memberships, NoNames, NoServer, NoTcp, StaleSocket, TimeToLive,
};
use oer_protocols_network_wire::address::Ipv4Group;
use oer_protocols_network_wire::checksum::Checksum;

use super::*;
use crate::{LongestTurn, Opening};

const GROUP: [u8; 4] = [239, 1, 2, 3];

type Net<'n, B> = crate::Service<
    'n,
    B,
    SIZE,
    1,
    CREDITS,
    RECEIVED,
    2,
    WirePort,
    NoTcp,
    (),
    (),
    NoServer,
    NoNames,
    Memberships<'n>,
>;

fn group() -> Ipv4Group {
    Ipv4Group::new(Ipv4Address::new(GROUP)).unwrap()
}

/// A service whose one socket may be in one group, and what stops it.
fn hearing<'n, B: Brand + 'n>(
    right: NetworkClaim<B>,
) -> (
    Occupied<'n, Net<'n, B>>,
    TestSocket<'n, B>,
    Sender<'n, (), 1>,
) {
    let blocks = Box::leak(Box::new(BlockStorage::<SIZE, BLOCKS>::uninit()));
    let (pool, brand) = claim(right, blocks);
    let places = Box::leak(Box::new(MembershipStorage::<1>::new())).places();
    let (stop, stopping) = Box::leak(Box::new(StopLane::empty())).split();
    let prefix = PrefixLength::constant::<24>();
    let mut service = crate::Service::place(
        Box::leak(Box::default()),
        Opening {
            brand: brand.with_groups(places),
            pool: pool.plain(),
            interface: Interface::new(
                Eui48::new(LOCAL),
                Ipv4::new(Ipv4Address::new(OUR_IP), prefix, None).unwrap(),
                Mtu::ETHERNET,
                AGE,
            ),
            tcp: NoTcp,
            memory: MemoryPolicy::KEEP,
            turn: LongestTurn::CHAIN,
            stop: stopping,
            producer: (),
            diagnostics: (),
            seats: (),
            names: (),
        },
    );
    let socket = service.bind(5000, Dscp::default(), Group::shared(), storage::<B>());
    (service, socket.ok().unwrap(), stop)
}

/// A datagram to [`GROUP`] and `port`, whose sum nobody computed (RFC 768).
fn to_the_group(port: u16, data: &[u8]) -> Vec<u8> {
    let mut frame = udp_frame(port, data);
    frame[..6].copy_from_slice(&[0x01, 0, 0x5E, 1, 2, 3]);
    frame[30..34].copy_from_slice(&GROUP);
    frame[24..26].fill(0);
    frame[40..42].fill(0);
    let sum = Checksum::new().with(&frame[14..34]).finish();
    frame[24..26].copy_from_slice(&sum.to_be_bytes());
    frame
}

/// And the network's routers are told: a frame of the service's goes to those of version 3.
#[test]
fn a_socket_hears_the_group_that_it_joined_and_the_routers_hear_of_it() {
    with_local_network(|right| {
        let (mut service, mut socket, stop) = hearing(right);
        service.join_group(&socket, group()).unwrap();
        let wire = WirePort::default();
        wire.0
            .borrow_mut()
            .incoming
            .push_back(to_the_group(5000, b"to all"));
        let clock = VirtualClock::new();
        let drive = async {
            let arrived = datagram(socket.receive().await.unwrap());
            assert_eq!(arrived.block.octets(), b"to all");
            drop(arrived);
            settle().await;
            stop.try_send(()).ok().unwrap();
        };
        let mut port = wire.clone();
        run_tasks(&clock, service.run(&mut port, &clock, &mut ()), drive);
        let sent = &wire.0.borrow().sent;
        assert!(
            sent.iter()
                .any(|frame| frame[..6] == [0x01, 0, 0x5E, 0, 0, 22])
        );
    });
}

#[test]
fn a_socket_of_a_network_that_ended_joins_nothing() {
    with_local_network(|right| {
        let (mut service, socket, _stop) = hearing(right);
        service.join_group(&socket, group()).unwrap();
        service.leave_group(&socket, group()).unwrap();
        service.to_groups_within(&socket, TimeToLive::MOST).unwrap();
        service.end();
        assert_eq!(
            service.join_group(&socket, group()),
            Err(JoinRefused::Stale)
        );
        assert_eq!(service.leave_group(&socket, group()), Err(StaleSocket));
    });
}
