//! An application asks for a name by its handle, beside the service that runs.

use core::cell::Cell;

use embassy_futures::select::{Either, select};
use oer_portable_time_contracts_clock::{Clock as _, Timer as _};
use oer_portable_time_values::Duration;
use oer_protocols_network_core::{Looked, NoAddresses, NoServer, NoTcp, Secret, Servers};
use oer_protocols_network_wire::dns::Name;

use super::*;
use crate::{LongestTurn, Opening, Resolver, ResolverStorage, WithNames};

const WWW: Name<'_> = match Name::new("www.example.com") {
    Ok(name) => name,
    Err(_) => panic!("a name"),
};
const MAIL: Name<'_> = match Name::new("mail.example.com") {
    Ok(name) => name,
    Err(_) => panic!("a name"),
};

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
    WithNames,
>;

struct Names<'n, B> {
    service: oer_portable_memory_placement::Occupied<'n, Net<'n, B>>,
    askers: [Resolver<'n>; 2],
    wire: WirePort,
    stop: Sender<'n, (), 1>,
    clock: &'static VirtualClock,
}

fn names<'n, B: Brand + 'n>(right: NetworkClaim<B>) -> Names<'n, B> {
    let (pool, brand) = claim(
        right,
        Box::leak(Box::new(BlockStorage::<SIZE, BLOCKS>::uninit())),
    );
    let storage = Box::leak(Box::new(ResolverStorage::uninit()));
    let servers = Servers::of([Ipv4Address::new(PEER_IP)]);
    let (brand, half, askers) = storage.open(brand, Secret::new([3, 5]), servers);
    let wire = WirePort::default();
    wire.0.borrow_mut().switches.on(WireSwitch::Answers);
    let (stop, stopping) = Box::leak(Box::new(StopLane::empty())).split();
    let prefix = PrefixLength::constant::<24>();
    let service = crate::Service::place(
        Box::leak(Box::default()),
        Opening {
            brand,
            pool: pool.plain(),
            interface: Interface::new(
                Eui48::new(LOCAL),
                Ipv4::new(Ipv4Address::new(OUR_IP), prefix, None).unwrap(),
                Mtu::ETHERNET,
                AGE,
            ),
            groups: &mut [],
            tcp: NoTcp,
            memory: MemoryPolicy::KEEP,
            turn: LongestTurn::CHAIN,
            stop: stopping,
            producer: (),
            diagnostics: (),
            seats: (),
            names: half,
        },
    );
    Names {
        service,
        askers,
        wire,
        stop,
        clock: Box::leak(Box::new(VirtualClock::new())),
    }
}

/// The questions that went until now, each once: its port and its message.
fn questions(wire: &WirePort) -> Vec<(u16, Vec<u8>)> {
    let sent = core::mem::take(&mut wire.0.borrow_mut().sent);
    sent.iter()
        .filter_map(|frame| {
            let (header, packet) = EthernetHeader::parse(frame).ok()?;
            (header.ether_type == EtherType::IPV4).then_some(())?;
            let ip = Ipv4Header::parse(packet).ok()?;
            let (udp, data) = UdpHeader::parse(ip.payload()).ok()?;
            (udp.ports.destination == 53).then(|| (udp.ports.source, data.to_vec()))
        })
        .collect()
}

/// The server's answer that the name asked for is at 203.0.113.`last`.
fn answers(wire: &WirePort, (port, question): &(u16, Vec<u8>), last: u8) {
    let mut message = question[..2].to_vec();
    message.extend([0x81, 0x80, 0, 1, 0, 1, 0, 0, 0, 0]);
    message.extend(&question[12..question.len() - 11]);
    message.extend([0xC0, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 203, 0, 113, last]);
    let mut frame = udp_frame(*port, &message);
    // From the port of a server of names, and no sum was computed (RFC 768).
    frame[34..36].copy_from_slice(&53_u16.to_be_bytes());
    frame[40..42].fill(0);
    let mut wire = wire.0.borrow_mut();
    wire.incoming.push_back(frame);
    wire.wake();
}

/// The next question, once it went.
async fn question(wire: &WirePort) -> (u16, Vec<u8>) {
    let [asked] = next_questions(wire).await;
    asked
}

/// The next `N`, once they went.
async fn next_questions<const N: usize>(wire: &WirePort) -> [(u16, Vec<u8>); N] {
    let mut passes = Awaited::new("question");
    let mut went = Vec::new();
    while went.len() < N {
        passes.turn();
        went.extend(questions(wire));
        yield_now().await;
    }
    went.try_into().unwrap()
}

fn found(looked: Looked) -> u8 {
    looked.expect("there is one").as_slice()[0].octets()[3]
}

/// Run `client` beside the service, which ends behind it: what both gave.
fn beside<'n, B: Brand + 'n, R>(
    names: Names<'n, B>,
    client: impl AsyncFnOnce([Resolver<'n>; 2], &WirePort, &VirtualClock) -> R,
) -> R {
    let Names {
        mut service,
        askers,
        wire,
        stop,
        clock,
    } = names;
    let serve = async {
        service.run(&mut wire.clone(), clock, &mut ()).await;
        service.end();
    };
    let drive = async {
        let result = client(askers, &wire, clock).await;
        let _stops = stop.try_send(());
        result
    };
    run_tasks(clock, serve, drive).1
}

#[test]
fn a_name_is_asked_for_and_answered() {
    with_local_network(|right| {
        beside(names(right), async |[mut one, mut other], wire, _| {
            for last in [7, 8] {
                let asks = one.addresses(WWW);
                let serves = async {
                    let asked = question(wire).await;
                    answers(wire, &asked, last);
                };
                let (looked, ()) = embassy_futures::join::join(asks, serves).await;
                assert_eq!(found(looked), last, "each call asks anew");
            }
            // Two at once are each its own.
            let both = embassy_futures::join::join(one.addresses(WWW), other.addresses(MAIL));
            let serves = async {
                let went: [_; 2] = next_questions(wire).await;
                for asked in &went {
                    let last = if asked.1[13..].starts_with(b"www") {
                        1
                    } else {
                        2
                    };
                    answers(wire, asked, last);
                }
            };
            let ((www, mail), ()) = embassy_futures::join::join(both, serves).await;
            assert_eq!((found(www), found(mail)), (1, 2));
        });
    });
}

/// A wait that is dropped gives up its question: nothing of it goes any more, and its answer is not the next one's.
#[test]
fn a_dropped_wait_gives_its_question_up() {
    with_local_network(|right| {
        beside(names(right), async |[mut one, _other], wire, clock| {
            let dropped = {
                let serves = question(wire);
                match select(one.addresses(WWW), serves).await {
                    Either::Second(asked) => asked,
                    Either::First(looked) => panic!("nobody answered: {looked:?}"),
                }
            };
            clock
                .wait_until(clock.now().saturating_add(Duration::from_secs(60)))
                .await;
            assert_eq!(questions(wire), [], "no server has another turn");
            answers(wire, &dropped, 1);
            let asks = one.addresses(MAIL);
            let serves = async {
                let asked = question(wire).await;
                answers(wire, &dropped, 1);
                answers(wire, &asked, 2);
            };
            let (looked, ()) = embassy_futures::join::join(asks, serves).await;
            assert_eq!(found(looked), 2);
        });
    });
}

/// One that is asked and dropped before any turn of the service, and the next one at once.
#[test]
fn the_last_word_before_a_turn_is_what_is_asked() {
    with_local_network(|right| {
        beside(names(right), async |[mut one, _other], wire, _| {
            {
                let mut asks = pin!(one.addresses(WWW));
                let mut cx = Context::from_waker(Waker::noop());
                assert!(asks.as_mut().poll(&mut cx).is_pending());
            }
            let asks = one.addresses(MAIL);
            let serves = async {
                let asked = question(wire).await;
                assert!(asked.1[13..].starts_with(b"mail"));
                answers(wire, &asked, 3);
            };
            let (looked, ()) = embassy_futures::join::join(asks, serves).await;
            assert_eq!(found(looked), 3);
        });
    });
}

/// The network ends under a question: it is told so, whether a turn took it or not. The next run answers again, and the
/// service's end is for good.
#[test]
fn an_end_is_heard_and_the_next_run_answers() {
    with_local_network(|right| {
        let Names {
            mut service,
            askers: [mut one, mut other],
            wire,
            stop,
            clock,
        } = names(right);
        let second_run = Cell::new(false);
        let serve = async {
            service.run(&mut wire.clone(), clock, &mut ()).await;
            service.end();
            second_run.set(true);
            service.run(&mut wire.clone(), clock, &mut ()).await;
            drop(service);
        };
        let drive = async {
            let ends = async {
                question(&wire).await;
                stop.try_send(()).ok().unwrap();
            };
            let (looked, ()) = embassy_futures::join::join(one.addresses(WWW), ends).await;
            assert_eq!(looked, Err(NoAddresses::Retired));
            assert!(second_run.get());
            let serves = async {
                let asked = question(&wire).await;
                answers(&wire, &asked, 9);
            };
            let (looked, ()) = embassy_futures::join::join(one.addresses(WWW), serves).await;
            assert_eq!(found(looked), 9);
            let stops = async { stop.try_send(()).ok().unwrap() };
            let (looked, ()) = embassy_futures::join::join(other.addresses(MAIL), stops).await;
            assert_eq!(looked, Err(NoAddresses::Retired), "the service is gone");
            assert_eq!(one.addresses(WWW).await, Err(NoAddresses::Retired));
        };
        run_tasks(clock, serve, drive);
    });
}

/// A question that no turn has taken as the network ends is told so as well, and is not the next run's.
#[test]
fn an_end_is_heard_by_who_asked_since_the_last_turn() {
    with_local_network(|right| {
        let Names {
            mut service,
            askers: [mut one, _other],
            ..
        } = names(right);
        let mut asks = pin!(one.addresses(WWW));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(asks.as_mut().poll(&mut cx).is_pending());
        service.end();
        assert_eq!(
            asks.as_mut().poll(&mut cx),
            Poll::Ready(Err(NoAddresses::Retired))
        );
    });
}
