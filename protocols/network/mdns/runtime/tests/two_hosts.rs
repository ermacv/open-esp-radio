//! Hosts that are found by their names, each a whole network behind a socket, on one wire.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::future::Future;
use std::pin::{Pin, pin};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll, Wake, Waker};

use oer_portable_time_contracts_clock::{Clock as _, Timer as _};
use oer_portable_time_model::VirtualClock;
use oer_portable_time_values::{Duration, Instant};
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee802_wire::ethernet::EthernetHeader;
use oer_protocols_network_contracts_ethernet::{
    Answer, Asked, Bringer, CopyReason, EthernetFrameView, FramePort, FrameSource, Holding, Keep,
    Lent, LinkSnapshot, LinkState, More, NeverHeld, NoPlace, PortWakes, Priority, Slot, Taken, Way,
};
use oer_protocols_network_core::{
    Age, BlockStorage, Brand, Group, Interface, Ipv4, MembershipStorage, Memberships, Mtu,
    NetworkClaim, NoNames, NoServer, NoTcp, PrefixLength, TimeToLive, claim, with_local_network,
};
use oer_protocols_network_mdns_runtime::{
    Found, GROUP, Handle, HostName, Over, PORT, Program, RunEnd, Service as Shown, ServiceKind,
    Stands, Storage, Texts,
};
use oer_protocols_network_runtime::{
    ConfigurationWatch, LongestTurn, MemoryPolicy, Opening, Service, SocketLanes, StopLane,
};
use oer_protocols_network_wire::address::Ipv4Address;
use oer_protocols_network_wire::dns::multicast::{KeptLabel, Message, Purpose};
use oer_protocols_network_wire::ip::{Dscp, IpProtocol, Ipv4Header};
use oer_protocols_network_wire::transport::UdpHeader;

const SIZE: usize = 1500;

/// Each frame comes to all others at once.
#[derive(Default)]
struct Wire {
    came: Vec<VecDeque<Vec<u8>>>,
    wakers: Vec<Option<Waker>>,
    /// The messages of multicast DNS that went: when, by whom, to which address, with which time to live, and the octets.
    sent: Vec<(Instant, usize, Ipv4Address, u8, Vec<u8>)>,
}

#[derive(Clone)]
struct Port {
    wire: Rc<RefCell<Wire>>,
    clock: Rc<VirtualClock>,
    number: usize,
    raised: Rc<Cell<bool>>,
    up: Rc<Cell<bool>>,
}

impl FramePort for Port {
    const STATIONS: usize = 0;

    fn priority(_: Dscp) -> Priority {
        Priority::BEST_EFFORT
    }

    fn sleeps(&self, _: Eui48) -> Duration {
        Duration::ZERO
    }

    fn raise(&mut self, _: Eui48, _: Priority) -> Way {
        self.raised.set(true);
        Way::Raised(Asked::ANY)
    }

    fn lend(&mut self, write: impl FnOnce(Asked, &mut Slot<'_>) -> Answer) -> Lent {
        if !self.raised.replace(false) {
            return Lent::None;
        }
        let mut frame = vec![0; 1514];
        if let Answer::Written {
            frame: length,
            more,
        } = write(Asked::ANY, &mut Slot::new(&mut frame))
        {
            frame.truncate(length.octets());
            self.raised.set(more != More::NONE);
            let mut wire = self.wire.borrow_mut();
            if let Ok((_, packet)) = EthernetHeader::parse(&frame)
                && let Ok(ip) = Ipv4Header::parse(packet)
                && ip.protocol() == IpProtocol::UDP
                && let Ok((udp, data)) = UdpHeader::parse(ip.payload())
            {
                assert_eq!(udp.ports.source, PORT);
                wire.sent.push((
                    self.clock.now(),
                    self.number,
                    ip.destination(),
                    packet[8],
                    data.to_vec(),
                ));
            }
            for other in (0..wire.came.len()).filter(|other| *other != self.number) {
                wire.came[other].push_back(frame.clone());
                if let Some(waker) = wire.wakers[other].take() {
                    waker.wake();
                }
            }
        }
        Lent::One
    }
}

impl PortWakes for Port {
    fn register(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        let mut wire = self.wire.borrow_mut();
        wire.wakers[self.number] = Some(cx.waker().clone());
        if wire.came[self.number].is_empty() && !self.raised.get() {
            Poll::Pending
        } else {
            Poll::Ready(())
        }
    }
}

impl FrameSource for Port {
    const BRINGER: Bringer = Bringer::TakesTheHart;
    type Held = NeverHeld;
    type CopyPlace = NoPlace;

    fn take_places(&mut self, _: impl FnMut() -> Option<Self::CopyPlace>) {}

    fn poll_home(&mut self, _: &mut Context<'_>, _: impl FnMut(Self::CopyPlace)) -> Poll<()> {
        Poll::Ready(())
    }

    fn take_frame(
        &mut self,
        read: impl FnOnce(EthernetFrameView<'_>, Holding) -> Keep,
    ) -> Taken<Self::Held> {
        let Some(frame) = self.wire.borrow_mut().came[self.number].pop_front() else {
            return Taken::Empty;
        };
        if let Ok((header, payload)) = EthernetHeader::parse(&frame) {
            let view = EthernetFrameView {
                destination: header.destination,
                source: header.source,
                ether_type: header.ether_type,
                payload,
            };
            let _copied = read(view, Holding::Copied(CopyReason::Format));
        }
        Taken::Read
    }

    fn link(&self) -> LinkSnapshot {
        LinkSnapshot {
            state: if self.up.get() {
                LinkState::Up
            } else {
                LinkState::Down
            },
            epoch: 1,
            changes: 0,
        }
    }
}

struct Woken(AtomicBool);

impl Wake for Woken {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// Poll `all` as an executor does until `last` is over, and have time go on where nobody is woken.
fn runs<T>(
    clock: &VirtualClock,
    all: &mut [Pin<Box<dyn Future<Output = ()> + '_>>],
    last: impl Future<Output = T>,
) -> T {
    let flags: Vec<_> = (0..=all.len())
        .map(|_| Arc::new(Woken(AtomicBool::new(true))))
        .collect();
    let wakers: Vec<Waker> = flags.iter().cloned().map(Waker::from).collect();
    let mut last = pin!(last);
    let mut over = vec![false; all.len()];
    for _ in 0..1_000_000 {
        let mut polled = false;
        for (nth, flag) in flags.iter().enumerate() {
            if !flag.0.swap(false, Ordering::SeqCst) {
                continue;
            }
            polled = true;
            let mut cx = Context::from_waker(&wakers[nth]);
            if nth == all.len() {
                if let Poll::Ready(value) = last.as_mut().poll(&mut cx) {
                    return value;
                }
            } else {
                over[nth] = over[nth] || all[nth].as_mut().poll(&mut cx).is_ready();
            }
        }
        if !polled {
            clock
                .advance_to_next_deadline()
                .expect("nobody is woken and nothing is due: a wake was lost");
        }
    }
    panic!("it never ends");
}

type Net<'n, B> =
    Service<'n, B, SIZE, 1, 4, 4, 4, Port, NoTcp, (), (), NoServer, NoNames, Memberships<'n>>;
type Udp<'n, B> = oer_protocols_network_runtime::Socket<'n, 'n, B, SIZE, 4, 4>;

/// One host: its network, its program and its handle.
struct Host<'n, B> {
    service: oer_portable_memory_placement::Occupied<'n, Net<'n, B>>,
    port: Port,
    program: Program<'n, 1>,
    handle: Handle<'n, 1>,
    stop: oer_portable_memory_hand_over::one_context::Sender<'n, (), 1>,
}

fn host<'n, B: Brand + 'n>(right: NetworkClaim<B>, port: Port) -> Host<'n, B> {
    let last = u8::try_from(port.number).unwrap() + 1;
    let blocks = Box::leak(Box::new(BlockStorage::<SIZE, 16>::uninit()));
    let (pool, brand) = claim(right, blocks);
    let places = Box::leak(Box::new(MembershipStorage::<1>::new())).places();
    let (stop, stopping) = Box::leak(Box::new(StopLane::empty())).split();
    let ipv4 = Ipv4::new(
        Ipv4Address::new([192, 0, 2, last]),
        PrefixLength::constant::<24>(),
        None,
    )
    .unwrap();
    let interface = Interface::new(
        Eui48::new([2, 0, 0, 0, 0, last]),
        ipv4,
        Mtu::ETHERNET,
        Age::new(Duration::from_secs(5)).unwrap(),
    );
    let service = Service::place(
        Box::leak(Box::default()),
        Opening {
            brand: brand.with_groups(places),
            pool: pool.plain(),
            interface,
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
    let pages = ServiceKind::new("_http", Over::Tcp).unwrap();
    let shown = Shown::new("Lamp", pages, 80, Texts::NONE).unwrap();
    let found = Found::new(HostName::new("lamp").unwrap(), [shown]).unwrap();
    let (program, handle) = Box::leak(Box::new(Storage::uninit())).open(found, last.into());
    Host {
        service,
        port,
        program,
        handle,
        stop,
    }
}

impl<'n, B: 'n> Host<'n, B> {
    /// The socket as the README has it.
    fn binds(&mut self) -> Udp<'n, B> {
        let lanes = self
            .service
            .take_lanes()
            .unwrap_or_else(|| SocketLanes::place(Box::leak(Box::new_uninit())));
        let socket = self
            .service
            .bind(PORT, Dscp::default(), Group::shared(), lanes)
            .ok()
            .unwrap();
        self.service.join_group(&socket, GROUP).unwrap();
        self.service
            .to_groups_within(&socket, TimeToLive::MOST)
            .unwrap();
        self.service
            .to_hosts_within(&socket, TimeToLive::MOST)
            .unwrap();
        socket
    }
}

fn wire(hosts: usize) -> (Rc<VirtualClock>, Rc<RefCell<Wire>>, Vec<Port>) {
    let clock = Rc::new(VirtualClock::new());
    let wire = Rc::new(RefCell::new(Wire::default()));
    let ports = (0..hosts)
        .map(|number| {
            wire.borrow_mut().came.push(VecDeque::new());
            wire.borrow_mut().wakers.push(None);
            Port {
                wire: wire.clone(),
                clock: clock.clone(),
                number,
                raised: Rc::default(),
                up: Rc::new(Cell::new(true)),
            }
        })
        .collect();
    (clock, wire, ports)
}

fn text(label: &KeptLabel) -> String {
    String::from_utf8(label.label().octets().to_vec()).unwrap()
}

/// Wait until the host and its service have names of their own: these.
async fn stands(handle: &mut Handle<'_, 1>) -> (String, String) {
    loop {
        let names = handle.names();
        if names.host.stands == Stands::Ours && names.services[0].stands == Stands::Ours {
            return (text(&names.host.name), text(&names.services[0].name));
        }
        handle.changed().await;
    }
}

/// Two whole networks on one wire, both programs of one name: each has one of its own in the end, and each message goes with
/// the longest time to live (RFC 6762, 11). One goes by its application's word, which comes back as the farewell went.
#[test]
fn two_hosts_part_a_name_and_one_says_farewell() {
    with_local_network(|right| {
        with_local_network(|other| {
            let (clock, wire, mut ports) = wire(2);
            let mut second = host(other, ports.pop().unwrap());
            let mut first = host(right, ports.pop().unwrap());
            let (mut one, mut two) = (first.binds(), second.binds());
            let mut one_s = first
                .service
                .watch(Box::leak(Box::new(ConfigurationWatch::new())));
            let mut two_s = second
                .service
                .watch(Box::leak(Box::new(ConfigurationWatch::new())));
            let Host {
                service,
                port,
                program,
                handle,
                ..
            } = &mut first;
            let Host {
                service: service_2,
                port: port_2,
                program: program_2,
                handle: handle_2,
                ..
            } = &mut second;
            let ended = Cell::new(None);
            let mut all: Vec<Pin<Box<dyn Future<Output = ()> + '_>>> = vec![
                Box::pin(async { service.run(port, &*clock, &mut ()).await }),
                Box::pin(async { service_2.run(port_2, &*clock, &mut ()).await }),
                Box::pin(async {
                    ended.set(Some(program.run(&mut one, &mut one_s, &*clock).await))
                }),
                Box::pin(async {
                    program_2.run(&mut two, &mut two_s, &*clock).await;
                }),
            ];
            runs(&clock, &mut all, async {
                let (a, b) = (stands(handle).await, stands(handle_2).await);
                assert_eq!(
                    [a.0.as_str(), b.0.as_str()]
                        .iter()
                        .collect::<std::collections::BTreeSet<_>>()
                        .len(),
                    2
                );
                assert_eq!(
                    [a.1.as_str(), b.1.as_str()]
                        .iter()
                        .collect::<std::collections::BTreeSet<_>>()
                        .len(),
                    2
                );
                assert_eq!(
                    handle.names().address,
                    Some(Ipv4Address::new([192, 0, 2, 1]))
                );
                clock.wait_for(Duration::from_secs(5)).await.unwrap();
                wire.borrow_mut().sent.clear();
                handle.end().await;
            });
            assert_eq!(ended.get(), Some(RunEnd::Ended));
            let sent = &wire.borrow().sent;
            assert_eq!(sent.len(), 1, "the farewell");
            let (_, by, to, lives, message) = &sent[0];
            assert_eq!((*by, *to, *lives), (0, GROUP.address(), 255));
            let read = Message::parse(message).unwrap();
            assert_eq!(read.purpose(), Purpose::Tells);
            assert!(read.records().all(|told| told.life == oer_protocols_network_wire::dns::multicast::Life::GONE));
        });
    });
}

/// The network's end ends the run, and not the names: the next one, over the next socket, asks for them anew. Meanwhile an
/// application that ends it does not wait.
#[test]
fn a_network_that_ends_leaves_the_program_its_names() {
    with_local_network(|right| {
        let (clock, wire, mut ports) = wire(1);
        let mut host = host(right, ports.pop().unwrap());
        for round in 0..2 {
            let mut socket = host.binds();
            let mut watch = host
                .service
                .watch(Box::leak(Box::new(ConfigurationWatch::new())));
            let Host {
                service,
                port,
                program,
                handle,
                stop,
            } = &mut host;
            let ended = Cell::new(None);
            {
                let mut all: Vec<Pin<Box<dyn Future<Output = ()> + '_>>> = vec![
                    Box::pin(async {
                        service.run(port, &*clock, &mut ()).await;
                        service.end();
                    }),
                    Box::pin(async {
                        ended.set(Some(program.run(&mut socket, &mut watch, &*clock).await))
                    }),
                ];
                runs(&clock, &mut all, async {
                    assert_eq!(stands(handle).await.0, "lamp", "{round}");
                    stop.try_send(()).ok().unwrap();
                    while ended.get().is_none() {
                        handle.changed().await;
                        embassy_futures::yield_now().await;
                    }
                });
            }
            assert_eq!(ended.get(), Some(RunEnd::NetworkGone));
            assert_eq!(handle.names().address, None);
            assert_eq!(handle.names().host.stands, Stands::Asked);
            drop(socket);
        }
        let asked = wire
            .borrow()
            .sent
            .iter()
            .filter(|(.., message)| Message::parse(message).unwrap().purpose() == Purpose::Asks)
            .count();
        assert_eq!(asked, 2 * 6);
        runs(&clock, &mut [], host.handle.end());
    });
}

/// Without a link nothing goes and nothing is anybody's, and an end then has nothing to say.
#[test]
fn a_host_without_a_link_is_nowhere() {
    with_local_network(|right| {
        let (clock, wire, mut ports) = wire(1);
        let port = ports.pop().unwrap();
        port.up.set(false);
        let mut host = host(right, port);
        let mut socket = host.binds();
        let mut watch = host
            .service
            .watch(Box::leak(Box::new(ConfigurationWatch::new())));
        let Host {
            service,
            port,
            program,
            handle,
            ..
        } = &mut host;
        let mut all: Vec<Pin<Box<dyn Future<Output = ()> + '_>>> = vec![
            Box::pin(async { service.run(port, &*clock, &mut ()).await }),
            Box::pin(async {
                assert_eq!(
                    program.run(&mut socket, &mut watch, &*clock).await,
                    RunEnd::Ended
                )
            }),
        ];
        runs(&clock, &mut all, async {
            clock.wait_for(Duration::from_secs(60)).await.unwrap();
            assert_eq!(handle.names().host.stands, Stands::Asked);
            handle.end().await;
        });
        assert!(wire.borrow().sent.is_empty());
    });
}
