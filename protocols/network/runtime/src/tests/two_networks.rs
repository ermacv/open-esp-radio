//! Two networks of one board in one task: an access point's, whose interface
//! serves DHCP, and a station's, whose interface leases, over one type.

use super::*;
use crate::{ConfigurationWatch, Service, StopLane};
use embassy_futures::join::join;
use oer_portable_time_contracts_clock::{Clock, Timer};
use oer_portable_time_values::Duration;
use oer_protocols_network_core::PrefixLength;
use oer_protocols_network_core::{
    Ipv4, LeaseTable, LeaseTime, Link, Mtu, Probe, Server, Servers, Serving, ServingMtu, Terms,
};

const STATION: [u8; 6] = [2, 0, 0, 0, 0, 0x51];
const FIRST: [u8; 4] = [192, 0, 2, 100];

/// Either network: the server is a variant of its interface, not a type of
/// its own, so an image with both holds this code once.
type Board<'n, B> = Service<
    'n,
    'n,
    B,
    SIZE,
    1,
    CREDITS,
    RECEIVED,
    2,
    BLOCKS,
    DEPTH,
    RECEIVED,
    WirePort,
    (),
    (),
    Server<'n>,
>;

fn network<'n, B: Brand + 'n>(
    right: NetworkClaim<B>,
    interface: Interface<Server<'n>>,
) -> (Board<'n, B>, WirePort, Sender<'n, (), 1>) {
    let memory = Box::leak(Box::new(BlockStorage::<SIZE, BLOCKS>::uninit()));
    let (pool, brand) = claim(right, memory);
    let pool = pool.plain();
    let wire = WirePort::default();
    let (stop, stopping) = Box::leak(Box::new(StopLane::empty())).split();
    let owner = NetworkOwner::new(brand, interface, pool, wire.clone());
    (
        Service::new(owner, MemoryPolicy::KEEP, stopping),
        wire,
        stop,
    )
}

/// What `from` sent since `taken`, into `to`.
fn carry(from: &WirePort, taken: &mut usize, to: &WirePort) {
    let frames = from.0.borrow().sent[*taken..].to_vec();
    if frames.is_empty() {
        return;
    }
    *taken += frames.len();
    let mut line = to.0.borrow_mut();
    line.incoming.extend(frames);
    line.wake();
}

#[test]
fn a_station_leases_from_an_access_point_in_the_same_task() {
    let terms = Terms::<2>::new(Serving {
        address: Ipv4::new(
            Ipv4Address::new(OUR_IP),
            PrefixLength::constant::<24>(),
            None,
        )
        .unwrap(),
        first: Ipv4Address::new(FIRST),
        router: Some(Ipv4Address::new(OUR_IP)),
        servers: Servers::default(),
        lease: LeaseTime::from_secs(600).unwrap(),
        offer: Duration::from_secs(30),
        kept: Duration::from_secs(20),
        declined: Duration::from_secs(60),
        probe: Probe::Wait(Duration::from_millis(500)),
        link: Link::OthersMayServe,
    })
    .unwrap();
    let table: &'static mut LeaseTable<2> = Box::leak(Box::new(LeaseTable::new(terms)));
    with_local_network(|first| {
        with_local_network(|second| {
            let access =
                Interface::serving(Eui48::new(LOCAL), ServingMtu::ETHERNET, AGE, table.server());
            let (mut access, access_wire, stop_access) = network(first, access);
            let station = Interface::dhcp(Eui48::new(STATION), Mtu::ETHERNET, AGE, 5);
            let (mut station, station_wire, stop_station) = network(second, station);
            let watch = station.watch(Box::leak(Box::new(ConfigurationWatch::new())));
            let clock = VirtualClock::new();
            let networks =
                async { join(access.run(&clock, &mut ()), station.run(&clock, &mut ())).await };
            let air = async {
                let (mut from_access, mut from_station) = (0, 0);
                loop {
                    carry(&access_wire, &mut from_access, &station_wire);
                    carry(&station_wire, &mut from_station, &access_wire);
                    let lease = watch.read().and_then(|seen| seen.lease());
                    if let Some(lease) = lease {
                        stop_access.try_send(()).ok().unwrap();
                        stop_station.try_send(()).ok().unwrap();
                        break lease.ipv4.address();
                    }
                    // Time goes on: a probe is awaited before the offer.
                    let next = Clock::now(&clock).saturating_add(Duration::from_millis(1));
                    clock.wait_until(next).await;
                }
            };
            let (_ends, address) = run_tasks(&clock, networks, air);
            assert_eq!(address, Ipv4Address::new(FIRST));
            assert!(access.retire().retired.server.is_some());
            assert!(station.retire().retired.server.is_none());
        });
    });
}
