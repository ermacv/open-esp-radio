//! An address new to its client is asked for on the link before it is
//! offered, RFC 2131, 2.2 and 3.1 (2); one the client had is not.

use super::*;

/// How long a probe hears.
const WAIT: u32 = 500;
/// A station that has an address nobody leased it.
const SQUATTER: [u8; 6] = [2, 0, 0, 0, 0, 0x77];

fn probing() -> Serving {
    Serving {
        probe: Probe::Wait(Duration::from_millis(WAIT)),
        ..terms()
    }
}

/// `message` read at `now`, and what went out: the addresses asked for, and
/// the replies.
fn asked<B>(access: &mut Access<'_, B>, now: Instant, message: &Ask) -> (Vec<[u8; 4]>, Vec<Told>) {
    let mut events = Dropped::default();
    access.input(now, &message.frame(), &mut events);
    assert_eq!(events.0, []);
    out(access, now)
}

/// What the server owes at `now`, out through the port.
fn out<B>(access: &mut Access<'_, B>, now: Instant) -> (Vec<[u8; 4]>, Vec<Told>) {
    let frames = sent(access, now);
    let requests = frames.iter().filter_map(|frame| {
        let (ethernet, payload) = EthernetHeader::parse(frame).unwrap();
        (ethernet.ether_type == EtherType::ARP).then(|| {
            let request = Arp::parse(payload).unwrap().unwrap();
            assert_eq!(ethernet.destination, Eui48::BROADCAST);
            assert_eq!(request.operation, Operation::Request);
            assert_eq!(request.sender_protocol, Ipv4Address::new(OUR_IP));
            request.target_protocol.octets()
        })
    });
    let requests = requests.collect();
    let told = frames.iter().filter_map(|frame| Told::parse(frame));
    (requests, told.collect())
}

/// Time comes to `now`: the events it brings.
fn passes<B>(access: &mut Access<'_, B>, now: Instant) -> Vec<NetEvent> {
    let mut events = Dropped::default();
    access.tick(now, &mut events);
    events.0
}

/// `station` answers for `address`: the events that brings.
fn answers<B>(
    access: &mut Access<'_, B>,
    now: Instant,
    station: [u8; 6],
    address: [u8; 4],
) -> Vec<NetEvent> {
    let mut events = Dropped::default();
    let answer = arp_frame(Operation::Reply, (station, address), OUR_IP);
    access.input(now, &answer, &mut events);
    events.0
}

/// The one reply out at `now`, with nothing asked for.
fn offered<B>(access: &mut Access<'_, B>, now: Instant) -> Told {
    assert_eq!(passes(access, now), []);
    let (requests, mut told) = out(access, now);
    assert!(requests.is_empty(), "{requests:?}");
    assert_eq!(told.len(), 1, "{told:?}");
    told.remove(0)
}

#[test]
fn a_new_address_is_offered_once_nobody_answered_for_it() {
    serve::<2>(probing(), |access| {
        let (requests, told) = asked(access, at(0), &Ask::discover(CLIENT));
        assert_eq!(requests, [leased(0)]);
        assert!(told.is_empty(), "{told:?}");
        assert!(access.idle(), "it hears");
        assert_eq!(access.poll_deadline(), Some(at(WAIT)));
        let before = Instant::from_micros(at(WAIT).as_micros() - 1);
        assert_eq!(passes(access, before), []);
        assert!(access.idle());
        let offer = offered(access, at(WAIT));
        assert_eq!(offer.says(), (MessageType::Offer, leased(0), Some(LEASE)));
        assert_eq!((offer.to, offer.peer), (leased(0), CLIENT));
        assert_eq!(access.poll_deadline(), None);
        // The offer holds for its whole time from here.
        let end = at(WAIT + OFFER * 1000 - 1);
        let nak = reply(access, end, &Ask::select(OTHER, leased(0)));
        assert_eq!(nak.says(), NAK);
        let ack = reply(access, end, &Ask::select(CLIENT, leased(0)));
        assert_eq!(ack.kind(), MessageType::Ack);
    });
}

/// The wait is for an answer, so it begins when the request went.
#[test]
fn the_wait_begins_when_the_port_takes_the_request() {
    serve::<1>(probing(), |access| {
        access.port_mut().faults.inject(PortFault::Full);
        access.input(at(0), &Ask::discover(CLIENT).frame(), &mut ());
        let grant = access.poll_demand(at(0)).unwrap().grant();
        assert_eq!(
            access
                .transmit(at(0), grant, unproduced, |_| true, &())
                .unwrap_err(),
            Unsent::NoBuffer
        );
        assert_eq!(passes(access, at(WAIT)), []);
        access.port_mut().faults.clear(PortFault::Full);
        let (requests, told) = out(access, at(2000));
        assert_eq!((requests, told.len()), (vec![leased(0)], 0));
        assert_eq!(access.poll_deadline(), Some(at(2000 + WAIT)));
        assert_eq!(offered(access, at(2000 + WAIT)).address(), leased(0));
    });
}

/// Every way of a client with a record is answered at once.
#[test]
fn a_client_with_a_record_never_waits() {
    serve::<2>(probing(), |access| {
        let _asked = asked(access, at(0), &Ask::discover(CLIENT));
        let _offer = offered(access, at(WAIT));
        // Its offer, repeated; its lease; the lease's extensions; its lease
        // offered again while it lasts and after its end.
        let ended = secs(LEASE + KEPT + 100);
        for (now, message, kind) in [
            (at(600), Ask::discover(CLIENT), MessageType::Offer),
            (at(700), Ask::select(CLIENT, leased(0)), MessageType::Ack),
            (at(800), Ask::renew(CLIENT, leased(0)), MessageType::Ack),
            (at(900), Ask::rebind(CLIENT, leased(0)), MessageType::Ack),
            (at(1000), Ask::verify(CLIENT, leased(0)), MessageType::Ack),
            (at(1100), Ask::discover(CLIENT), MessageType::Offer),
            (ended, Ask::discover(CLIENT), MessageType::Offer),
        ] {
            let (requests, told) = asked(access, now, &message);
            assert!(requests.is_empty(), "{:?} at {now:?}", message.kind);
            assert_eq!(told[0].says().0, kind);
            assert_eq!(told[0].address(), leased(0));
        }
        // 3.1 (4): nor is an address checked at a REQUEST that names us.
        let ack = reply(access, ended, &Ask::select(OTHER, leased(1)));
        assert_eq!(ack.kind(), MessageType::Ack);
    });
}

/// 3.2 (2): a record restored is not probed either.
#[test]
fn a_restored_record_is_not_probed() {
    let serving = Serving {
        link: Link::WeAloneServe,
        ..probing()
    };
    serve::<2>(serving, |access| {
        let ack = reply(access, at(0), &Ask::verify(CLIENT, leased(1)));
        assert_eq!(ack.says(), (MessageType::Ack, leased(1), Some(LEASE)));
    });
}

/// An address somebody answers for rests, and the client is offered the next
/// one, probed too.
#[test]
fn an_address_in_use_rests_and_another_is_probed() {
    serve::<2>(probing(), |access| {
        let (requests, _) = asked(access, at(0), &Ask::discover(CLIENT));
        assert_eq!(requests, [leased(0)]);
        // Who has another address says nothing of this one.
        assert_eq!(answers(access, at(50), SQUATTER, [192, 0, 2, 9]), []);
        assert_eq!(
            answers(access, at(100), SQUATTER, leased(0)),
            [NetEvent::Leasing(ServerEvent::InUse(Ipv4Address::new(
                leased(0)
            )))]
        );
        let (requests, told) = out(access, at(100));
        assert_eq!((requests, told.len()), (vec![leased(1)], 0));
        assert_eq!(access.poll_deadline(), Some(at(100 + WAIT)));
        let offer = offered(access, at(100 + WAIT));
        assert_eq!(offer.says(), (MessageType::Offer, leased(1), Some(LEASE)));
        assert_eq!(offer.message().fixed.xid, 0x1234_5678);
        // It rests, whatever a client says of it, for the time given.
        let rests = at(100 + DECLINED * 1000 - 1);
        let nak = reply(access, rests, &Ask::select(OTHER, leased(0)));
        assert_eq!(nak.says(), NAK);
        let (requests, _) = asked(access, at(100 + DECLINED * 1000), &Ask::discover(OTHER));
        assert_eq!(requests, [leased(0)]);
    });
}

/// An answer that is read behind the offer's whole time says the same: the address is no place for its client again.
#[test]
fn an_answer_read_late_still_rests_the_address() {
    serve::<2>(probing(), |access| {
        let (requests, _) = asked(access, at(0), &Ask::discover(CLIENT));
        assert_eq!(requests, [leased(0)]);
        let late = at(WAIT + OFFER * 1000);
        assert_eq!(answers(access, late, SQUATTER, leased(0)).len(), 1);
        let (requests, told) = out(access, late);
        assert_eq!((requests, told.len()), (vec![leased(1)], 0));
    });
}

/// With no other address left the client hears nothing, and its next
/// DISCOVER tells why.
#[test]
fn an_address_in_use_with_none_left_is_told() {
    serve::<1>(probing(), |access| {
        let _asked = asked(access, at(0), &Ask::discover(CLIENT));
        assert_eq!(answers(access, at(1), SQUATTER, leased(0)).len(), 1);
        assert_eq!(passes(access, at(WAIT)), []);
        assert!(access.idle());
        silent(
            access,
            at(WAIT),
            &Ask::discover(CLIENT),
            ServerEvent::Exhausted,
        );
    });
}

/// The client itself may still have the address, as after our reboot: its
/// answer keeps nothing from it.
#[test]
fn the_clients_own_answer_is_no_other_holder() {
    serve::<2>(probing(), |access| {
        let _asked = asked(access, at(0), &Ask::discover(CLIENT));
        assert_eq!(answers(access, at(1), CLIENT, leased(0)), []);
        assert_eq!(offered(access, at(WAIT)).address(), leased(0));
        // After the OFFER an answer comes too late to say anything.
        assert_eq!(answers(access, at(WAIT + 1), SQUATTER, leased(0)), []);
    });
}

/// A client that asks again meanwhile is answered once, for what it sent
/// last, and no later for it.
#[test]
fn a_repeated_discover_neither_restarts_the_wait_nor_adds_an_offer() {
    serve::<2>(probing(), |access| {
        let _asked = asked(access, at(0), &Ask::discover(CLIENT));
        let again = Ask {
            xid: 7,
            broadcast: true,
            ..Ask::discover(CLIENT)
        };
        let (requests, told) = asked(access, at(250), &again);
        assert!(requests.is_empty() && told.is_empty());
        let offer = offered(access, at(WAIT));
        assert_eq!(offer.message().fixed.xid, 7);
        assert_eq!(offer.to, ALL, "as the last one asks");
    });
}

/// A client that turned to another server meanwhile is offered nothing.
#[test]
fn a_probe_ends_with_what_it_was_for() {
    serve::<1>(probing(), |access| {
        let _asked = asked(access, at(0), &Ask::discover(CLIENT));
        let elsewhere = Ask::new(MessageType::Request, CLIENT)
            .with(OptionCode::SERVER_IDENTIFIER, &[192, 0, 2, 9])
            .with(OptionCode::REQUESTED_ADDRESS, &leased(0));
        let _nothing = asked(access, at(1), &elsewhere);
        assert_eq!(access.poll_deadline(), None);
        let (requests, _) = asked(access, at(2), &Ask::discover(OTHER));
        assert_eq!(requests, [leased(0)], "the address is free");
        assert_eq!(offered(access, at(2 + WAIT)).peer, OTHER);
    });
}

/// A request the port refuses for good asked nobody: the address is not
/// offered on it, and the client's next DISCOVER begins anew.
#[test]
fn a_request_refused_for_good_offers_nothing() {
    serve::<1>(probing(), |access| {
        access.port_mut().room = Some(0);
        access.input(at(0), &Ask::discover(CLIENT).frame(), &mut ());
        let grant = access.poll_demand(at(0)).unwrap().grant();
        assert_eq!(
            access
                .transmit(at(0), grant, unproduced, |_| true, &())
                .unwrap_err(),
            Unsent::SlotTooShort
        );
        assert!(access.idle());
        assert_eq!(access.poll_deadline(), None);
        access.port_mut().room = None;
        let (requests, told) = asked(access, at(1), &Ask::discover(CLIENT));
        assert_eq!((requests, told.len()), (vec![leased(0)], 0));
    });
}

/// Eight at once: a DISCOVER past them takes no address.
#[test]
fn probes_have_a_bound_and_past_it_nothing_is_taken() {
    let client = |number| [2, 0, 0, 0, 1, number];
    serve::<10>(probing(), |access| {
        for number in 0..8 {
            let (requests, _) = asked(access, at(0), &Ask::discover(client(number)));
            assert_eq!(requests, [leased(number)]);
        }
        silent(access, at(1), &Ask::discover(client(8)), ServerEvent::Busy);
        assert_eq!(answers(access, at(2), SQUATTER, leased(3)).len(), 1);
        let (requests, _) = out(access, at(2));
        assert_eq!(requests, [leased(8)], "the ninth place was free");
        // Each is offered at its end, all at one time.
        assert_eq!(passes(access, at(2 + WAIT)), []);
        let offers = out(access, at(2 + WAIT)).1;
        assert_eq!(offers.len(), 8);
        assert_eq!(offers[7].address(), leased(8));
        assert_eq!(offers[7].peer, client(3));
    });
}

/// A core that ends with a probe leaves its address to be probed again.
#[test]
fn the_next_core_offers_nothing_unprobed() {
    let table = table::<1>(probing());
    with_local_network(|right| {
        let mut access = access(right, table.server());
        let _asked = asked(&mut access, at(0), &Ask::discover(CLIENT));
        access.again();
        let mut next = access;
        assert_eq!(next.poll_deadline(), None);
        let (requests, told) = asked(&mut next, at(1), &Ask::discover(CLIENT));
        assert_eq!((requests, told.len()), (vec![leased(0)], 0));
    });
}
