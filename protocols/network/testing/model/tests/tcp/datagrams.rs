//! Our datagrams against smoltcp's: what it says of a port nobody has, and what a
//! router says of a datagram too large for its way.

use oer_portable_values_bounded::Index;
use oer_protocols_network_core::{
    Arrival, DatagramSize, Ipv4, Mtu, PrefixLength, Undelivered, WhyUndelivered,
};
use smoltcp::socket::udp;

use super::*;

/// Smoltcp has this port.
const TAKEN: u16 = 7;
/// And nobody has this one.
const FREE: u16 = 9;

/// Send each datagram to its port over `way`. What we heard of each, and what
/// smoltcp's socket received.
fn send(way: Way, datagrams: &[(u16, usize)]) -> (Vec<Option<Undelivered>>, Vec<Vec<u8>>) {
    with_local_network(|right| {
        let mut storage = BlockStorage::<SIZE, POOL>::uninit();
        let table: &mut ConnectionStorage<'_, '_, _, SIZE, 1, 8, 8, 16, 1, 1> =
            ConnectionStorage::place(Box::leak(Box::new_uninit()));
        let terms = TcpTerms::new(Duration::from_millis(40), Duration::from_millis(60_000));
        let ((pool, brand), (table, _)) = claim_with_tcp(
            right,
            &mut storage,
            table,
            terms.unwrap(),
            Secret::new([1, 9]),
        );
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
        let mut net: NetworkOwner<'_, _, SIZE, 1, 1, 2, 2, (), _, _> = NetworkOwner::with_tcp(
            Box::leak(Box::default()),
            brand,
            interface,
            pool.plain(),
            table,
        );
        let ours = net.open(5000, Dscp::default()).unwrap();

        let mut wire = Wire::default();
        let config = Config::new(HardwareAddress::Ethernet(EthernetAddress(THEIRS)));
        let mut peer =
            smoltcp::iface::Interface::new(config, &mut wire, smoltcp::time::Instant::ZERO);
        peer.update_ip_addrs(|addresses| {
            addresses
                .push(IpCidr::new(std::net::Ipv4Addr::from(THEIR_IP).into(), 24))
                .unwrap();
        });
        let mut places = [SocketStorage::EMPTY];
        let mut sockets = SocketSet::new(&mut places[..]);
        let mut notes = [udp::PacketMetadata::EMPTY; 4];
        let (mut octets, mut sends) = (vec![0; 4 * SIZE], [0; 0]);
        let mut socket = udp::Socket::new(
            udp::PacketBuffer::new(&mut notes[..], &mut octets[..]),
            udp::PacketBuffer::new(&mut [][..], &mut sends[..]),
        );
        socket.bind(TAKEN).unwrap();
        let theirs = sockets.add(socket);

        let (mut heard, mut received) = (Vec::new(), Vec::new());
        for (number, (to, length)) in datagrams.iter().enumerate() {
            let now = number as u64 * 10;
            let time = smoltcp::time::Instant::from_millis(now.cast_signed());
            let mut block = net.pool().take().unwrap();
            block.fill(&vec![number as u8; *length]).unwrap();
            let remote = Remote {
                address: Ipv4Address::new(THEIR_IP),
                port: *to,
            };
            let _work = net
                .send(at(now), &ours, remote, block, Index::FIRST)
                .unwrap();
            // A question to the neighbor and its answer come before the datagram.
            for _ in 0..4 {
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
                for frame in went.take() {
                    if let Way::Narrow(limit) = way
                        && frame.len() > 14 + limit
                    {
                        net.input(at(now), &too_large(&frame, limit), &mut ());
                        continue;
                    }
                    wire.in_ = Some(frame);
                    peer.poll(time, &mut wire, &mut sockets);
                }
                for frame in wire.out.drain(..) {
                    net.input(at(now), &frame, &mut ());
                }
            }
            while net.next_end(&ours.ends(), &()).is_some() {}
            heard.push(net.receive(&ours).unwrap().map(|arrival| match arrival {
                Arrival::Undelivered(word) => {
                    assert_eq!(word.remote, remote);
                    word
                }
                Arrival::Datagram(_) => panic!("smoltcp's application is silent"),
            }));
            let socket = sockets.get_mut::<udp::Socket<'_>>(theirs);
            while let Ok((octets, _)) = socket.recv() {
                received.push(octets.to_vec());
            }
        }
        assert_eq!(net.pool().free(), POOL, "every block is home");
        (heard, received)
    })
}

#[test]
fn smoltcp_says_that_nobody_has_the_port() {
    let (heard, received) = send(Way::Wide, &[(FREE, 30), (TAKEN, 30), (FREE, 1472)]);
    let why: Vec<_> = heard.iter().map(|word| word.map(|word| word.why)).collect();
    let nobody = Some(WhyUndelivered::PortUnreachable);
    assert_eq!(why, [nobody, None, nobody]);
    assert_eq!(received, [vec![1; 30]]);
}

/// What the router names is what arrives, and one octet more is not.
#[test]
fn a_datagram_of_the_size_a_router_names_arrives() {
    let (heard, _) = send(Way::Narrow(1420), &[(TAKEN, 1472)]);
    let Some(WhyUndelivered::TooLarge(size)) = heard[0].map(|word| word.why) else {
        panic!("the router names a size: {heard:?}");
    };
    assert!(size > DatagramSize::LEAST);
    let most = usize::from(size.octets());
    let (heard, received) = send(Way::Narrow(1420), &[(TAKEN, most), (TAKEN, most + 1)]);
    assert_eq!(heard[0], None);
    assert_eq!(heard[1].unwrap().why, WhyUndelivered::TooLarge(size));
    assert_eq!(received, [vec![0; most]]);
}
