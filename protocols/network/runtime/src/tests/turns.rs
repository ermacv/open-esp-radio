//! What a service tells a counting sink of its turns, for one socket sending
//! as fast as it can.

use oer_portable_records_contracts_events::EventSink;
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_network_core::BlockStorage;
use oer_protocols_network_core::NetEvent;
use oer_protocols_network_core::{Ipv4, Mtu, PrefixLength};
use oer_protocols_network_wire::address::Ipv4Address;

use super::*;
use crate::service::TURN_FRAMES;
use crate::{PublishEnd, RequestKind, ServiceEvent, TurnEnd};

/// The geometry of a sender that holds blocks ahead: every block it may ask
/// ahead, and credits and lane room for all of them.
const FLOW_BLOCKS: usize = FLOW_CREDITS + RESERVE_AHEAD;
const FLOW_CREDITS: usize = LONGEST + 8;
const FLOW_DEPTH: usize = LONGEST + 16;

type FlowSocket<'n, B> = Socket<'n, 'n, B, SIZE, FLOW_DEPTH, RECEIVED, FLOW_CREDITS>;
type FlowService<'n, B> = Service<
    'n,
    'n,
    B,
    SIZE,
    1,
    FLOW_CREDITS,
    RECEIVED,
    2,
    FLOW_BLOCKS,
    FLOW_DEPTH,
    RECEIVED,
    WirePort,
>;

fn flow<'n, B: Brand + 'n>(
    right: NetworkClaim<B>,
) -> (
    FlowService<'n, B>,
    FlowSocket<'n, B>,
    WirePort,
    Sender<'n, (), 1>,
) {
    flow_at(right, 0)
}

/// Take `count` blocks, the service's turns between.
fn blocks_ahead<'n, B: Brand + 'n, R: Future>(
    socket: &mut FlowSocket<'n, B>,
    run: &mut core::pin::Pin<&mut R>,
    count: usize,
) -> Vec<Block<'n, B, SIZE>> {
    socket.reserve_ahead(RESERVE_AHEAD);
    let mut blocks = Vec::new();
    let mut awaited = Awaited::new("block");
    while blocks.len() < count {
        match socket.try_reserve().unwrap() {
            Some(block) => blocks.push(block),
            None => {
                awaited.turn();
                pass(run);
            }
        }
    }
    blocks
}

fn flow_at<'n, B: Brand + 'n>(
    right: NetworkClaim<B>,
    dscp: u8,
) -> (
    FlowService<'n, B>,
    FlowSocket<'n, B>,
    WirePort,
    Sender<'n, (), 1>,
) {
    let memory = Box::leak(Box::new(BlockStorage::<SIZE, FLOW_BLOCKS>::uninit()));
    let (pool, brand) = claim(right, memory);
    let pool = pool.plain();
    let wire = WirePort::default();
    wire.0.borrow_mut().switches.on(WireSwitch::Answers);
    let interface = Interface::new(
        Eui48::new(LOCAL),
        Ipv4::new(
            Ipv4Address::new(OUR_IP),
            PrefixLength::constant::<24>(),
            None,
        )
        .unwrap(),
        Mtu::ETHERNET,
        AGE,
    );
    let owner = NetworkOwner::new(brand, interface, pool, wire.clone());
    let (stop, stopping) = Box::leak(Box::new(StopLane::empty())).split();
    let mut service = Service::new(owner, MemoryPolicy::KEEP, stopping);
    let socket = service
        .bind(
            5000,
            Dscp::new(dscp).unwrap(),
            Group::shared(),
            SocketLanes::place(Box::leak(Box::new_uninit())),
        )
        .ok()
        .unwrap();
    (service, socket, wire, stop)
}

/// Every event, in order.
#[derive(Default)]
struct Seen(Vec<ServiceEvent>);

impl EventSink<ServiceEvent> for Seen {
    fn event(&mut self, event: ServiceEvent) {
        self.0.push(event);
    }
}

impl EventSink<NetEvent> for Seen {
    fn event(&mut self, _: NetEvent) {}
}

/// One turn, as its events tell it.
#[derive(Debug, Default)]
struct Turn {
    /// The turn said it began, before anything else.
    began: bool,
    took: Vec<RequestKind>,
    spent: usize,
    /// Received frames it took in.
    frames: usize,
    accepted: usize,
    published: Vec<PublishEnd>,
    end: Option<TurnEnd>,
}

impl Turn {
    fn took(&self, kind: RequestKind) -> usize {
        self.took.iter().filter(|took| **took == kind).count()
    }

    /// The reservations the turn took.
    fn reserves(&self) -> usize {
        self.took
            .iter()
            .filter(|took| matches!(took, RequestKind::Reserve { .. }))
            .count()
    }

    /// The blocks each asked for.
    fn sizes(&self) -> impl Iterator<Item = usize> + '_ {
        self.took.iter().filter_map(|took| match took {
            RequestKind::Reserve { blocks } => Some(usize::from(*blocks)),
            _ => None,
        })
    }

    /// The blocks they asked for.
    fn asked(&self) -> usize {
        self.took
            .iter()
            .map(|took| match took {
                RequestKind::Reserve { blocks } => usize::from(*blocks),
                _ => 0,
            })
            .sum()
    }
}

/// The turns `events` tell, each ended by its `TurnEnded`.
fn turns(events: &[ServiceEvent]) -> Vec<Turn> {
    let mut turns = Vec::new();
    let mut turn = Turn::default();
    for event in events {
        match *event {
            ServiceEvent::TurnBegan => {
                assert!(
                    !turn.began && turn.took.is_empty() && turn.frames == 0,
                    "a turn begins before anything of it"
                );
                turn.began = true;
            }
            ServiceEvent::Took(kind) => turn.took.push(kind),
            ServiceEvent::BudgetSpent => turn.spent += 1,
            ServiceEvent::FrameTaken => turn.frames += 1,
            ServiceEvent::Accepted => turn.accepted += 1,
            ServiceEvent::Published(end) => turn.published.push(end),
            ServiceEvent::TurnEnded(end) => {
                assert!(turn.began, "every turn that ends began");
                turn.end = Some(end);
                turns.push(core::mem::take(&mut turn));
            }
            ServiceEvent::IntakeFull
            | ServiceEvent::PacketTurn
            | ServiceEvent::Yielded
            | ServiceEvent::Waited { .. }
            | ServiceEvent::Returned { .. }
            | ServiceEvent::Local(_) => {}
        }
    }
    assert!(
        turn.took.is_empty() && turn.accepted == 0,
        "every turn ends"
    );
    turns
}

/// Poll `run` once, which runs one turn when it has work.
fn pass<R: Future>(run: &mut core::pin::Pin<&mut R>) {
    let cx = &mut Context::from_waker(Waker::noop());
    assert!(run.as_mut().poll(cx).is_pending());
}

#[test]
fn an_unpaced_sender_s_turns_take_its_reserves_and_sends_within_the_budget() {
    with_local_network(|right| {
        const DATAGRAMS: usize = 64;
        let (mut service, mut socket, wire, stop) = flow(right);
        let clock: &VirtualClock = Box::leak(Box::new(VirtualClock::new()));
        let mut seen = Seen::default();
        let drive = async {
            socket.reserve_ahead(RESERVE_AHEAD);
            for count in 0..DATAGRAMS {
                let mut block = socket.reserve().await.unwrap();
                block.fill(&[u8::try_from(count).unwrap(); 32]).unwrap();
                socket.credit().await.unwrap();
                // The result is given up, as the load image's sender does.
                drop(socket.send(peer(), block).ok().unwrap());
            }
            while datagrams(&wire.0.borrow()).len() < DATAGRAMS {
                yield_now().await;
            }
            stop.try_send(()).ok().unwrap();
        };
        let ((), ()) = run_tasks(clock, service.run(clock, &mut seen), drive);
        let turns = turns(&seen.0);

        let took = |kind| turns.iter().map(|turn| turn.took(kind)).sum::<usize>();
        assert_eq!(took(RequestKind::Send), DATAGRAMS);
        // One reservation asks for what the look-ahead lacks: every block sent
        // was asked for, and at most the look-ahead more.
        let reserves: usize = turns.iter().map(Turn::reserves).sum();
        let asked: usize = turns.iter().map(Turn::asked).sum();
        assert!(
            (DATAGRAMS..=DATAGRAMS + RESERVE_AHEAD).contains(&asked),
            "every block sent was asked for, at most the look-ahead not sent: {asked}"
        );
        // The first asks for the whole look-ahead; after it, each take that
        // leaves half of it out asks for that half: messages per datagram are
        // 1 + 1/8, not 2.
        let sizes: Vec<usize> = turns.iter().flat_map(Turn::sizes).collect();
        assert_eq!(sizes[0], RESERVE_AHEAD);
        assert!(
            sizes[1..].iter().all(|blocks| *blocks == RESERVE_AHEAD / 2),
            "{sizes:?}"
        );
        assert!(
            reserves <= DATAGRAMS.div_ceil(RESERVE_AHEAD / 2) + 1,
            "{reserves} reservations for {DATAGRAMS} datagrams"
        );
        assert_eq!(took(RequestKind::Close), 0);

        for turn in &turns {
            assert!(turn.took.len() <= LONGEST, "{turn:?}");
            assert!(turn.spent <= 1, "one socket: {turn:?}");
            if turn.spent == 1 {
                assert_eq!(turn.took.len(), LONGEST, "{turn:?}");
            }
            assert_eq!(turn.published.len(), 1, "{turn:?}");
        }
        let accepted: usize = turns.iter().map(|turn| turn.accepted).sum();
        assert_eq!(
            accepted,
            wire.0.borrow().sent.len(),
            "every frame the port took, ARP's among them"
        );

        // A turn takes all that lies there, which a look-ahead bounds, and so spends no budget; and a
        // reservation a look-ahead leaves more than
        // three datagrams a turn, where one a block left two.
        let busy: Vec<&Turn> = turns.iter().filter(|turn| !turn.took.is_empty()).collect();
        assert!(turns.iter().all(|turn| turn.spent == 0));
        let sent: usize = busy.iter().map(|turn| turn.took(RequestKind::Send)).sum();
        assert!(
            3 * busy.len() < sent,
            "{sent} datagrams over {} busy turns",
            busy.len()
        );
        assert!(
            turns.iter().all(|turn| turn
                .end
                .is_some_and(|end| end.blocks == crate::Blocks::Free)),
            "blocks never run out"
        );
        // Datagrams wait for the peer's address under their credits; from the
        // first one the port took, credits never run out either.
        let resolved = turns.iter().position(|turn| turn.accepted > 1).unwrap();
        assert!(
            turns[resolved..].iter().all(|turn| turn
                .end
                .is_some_and(|end| end.credits == crate::Credits::Free)),
            "credits never run out once datagrams go"
        );
        assert!(
            !turns
                .iter()
                .any(|turn| turn.published.contains(&PublishEnd::NoBuffer)),
            "the port always has room"
        );
    });
}

#[test]
fn a_spent_budget_counts_only_while_the_lane_holds_more() {
    let clock: &VirtualClock = Box::leak(Box::new(VirtualClock::new()));
    with_local_network(|right| {
        let (mut service, mut socket, _wire, _stop) = flow(right);
        let mut seen = Seen::default();
        {
            let mut run = pin!(service.run(clock, &mut seen));
            pass(&mut run);
            for ahead in 1..=LONGEST {
                socket.reserve_ahead(ahead);
                assert!(socket.try_reserve().unwrap().is_none());
            }
            pass(&mut run);
        }
        let one = ServiceEvent::Took(RequestKind::Reserve { blocks: 1 });
        assert_eq!(
            seen.0[seen.0.len() - 3 - LONGEST..][..LONGEST],
            [one; LONGEST]
        );
        assert_eq!(
            seen.0[seen.0.len() - 3..],
            [
                ServiceEvent::Published(PublishEnd::Chose),
                ServiceEvent::TurnEnded(TurnEnd {
                    blocks: crate::Blocks::Free,
                    credits: crate::Credits::Free,
                    loans: 0,
                }),
                ServiceEvent::Waited { ready: false },
            ],
            "a budget that empties the lane is not spent, and no turn follows unwoken"
        );
    });
    with_local_network(|right| {
        let (mut service, mut socket, _wire, _stop) = flow(right);
        let mut seen = Seen::default();
        {
            let mut run = pin!(service.run(clock, &mut seen));
            pass(&mut run);
            for ahead in 1..=LONGEST + 1 {
                socket.reserve_ahead(ahead);
                assert!(socket.try_reserve().unwrap().is_none());
            }
            pass(&mut run);
            pass(&mut run);
        }
        const ONE: RequestKind = RequestKind::Reserve { blocks: 1 };
        let turns = turns(&seen.0);
        // The two turns the requests took.
        let last = &turns[turns.len() - 2..];
        assert_eq!((last[0].took(ONE), last[0].spent), (LONGEST, 1));
        assert_eq!((last[1].took(ONE), last[1].spent), (1, 0));
    });
}

#[test]
fn a_turn_says_which_resource_was_out_when_it_ended() {
    with_local_network(|right| {
        let (mut service, mut socket, wire, _stop) = flow(right);
        let clock: &VirtualClock = Box::leak(Box::new(VirtualClock::new()));
        let mut seen = Seen::default();
        let mut observers = Vec::new();
        {
            let mut run = pin!(service.run(clock, &mut seen));
            // The application takes every block of the pool.
            socket.reserve_ahead(RESERVE_AHEAD);
            let mut blocks = Vec::new();
            let mut awaited = Awaited::new("block");
            while blocks.len() < FLOW_BLOCKS {
                match socket.try_reserve().unwrap() {
                    Some(block) => blocks.push(block),
                    None => {
                        awaited.turn();
                        pass(&mut run);
                    }
                }
            }
            // A full port, and a datagram under every credit: each stays queued.
            wire.0.borrow_mut().switches.on(WireSwitch::Full);
            for mut block in blocks.drain(..FLOW_CREDITS) {
                block.fill(b"held").unwrap();
                observers.push(socket.send(peer(), block).ok().unwrap());
            }
            for _ in 0..FLOW_CREDITS.div_ceil(LONGEST) {
                pass(&mut run);
            }
        }
        let turns = turns(&seen.0);
        let last = turns.last().unwrap();
        let sends: usize = turns.iter().map(|turn| turn.took(RequestKind::Send)).sum();
        assert_eq!(
            sends, FLOW_CREDITS,
            "the last took what the budget had left"
        );
        assert_eq!(last.published, [PublishEnd::NoBuffer]);
        assert_eq!(
            last.end,
            Some(TurnEnd {
                blocks: crate::Blocks::Exhausted,
                credits: crate::Credits::Exhausted,
                loans: 0,
            })
        );
        assert_eq!(
            turns.iter().map(|turn| turn.accepted).sum::<usize>(),
            0,
            "the port took nothing"
        );
        assert!(wire.0.borrow().sent.is_empty());
    });
}

#[test]
fn a_useful_turn_is_followed_by_a_wait_not_another_turn() {
    with_local_network(|right| {
        let (mut service, mut socket, _wire, _stop) = flow(right);
        let clock: &VirtualClock = Box::leak(Box::new(VirtualClock::new()));
        let mut seen = Seen::default();
        {
            let mut run = pin!(service.run(clock, &mut seen));
            pass(&mut run);
            socket.reserve_ahead(1);
            assert!(socket.try_reserve().unwrap().is_none());
            pass(&mut run);
        }
        let passes: Vec<_> = seen
            .0
            .iter()
            .filter(|event| matches!(event, ServiceEvent::Yielded | ServiceEvent::Waited { .. }))
            .collect();
        assert_eq!(
            passes,
            [
                // Nothing to do: the first poll ends waiting.
                &ServiceEvent::Waited { ready: false },
                // The reserve wakes it, and its turn gives a block.
                &ServiceEvent::Waited { ready: true },
                // That turn left nothing a wake does not name: the poll ends
                // waiting, with no turn between.
                &ServiceEvent::Waited { ready: false },
            ]
        );
        assert_eq!(
            seen.0
                .iter()
                .filter(|event| matches!(event, ServiceEvent::TurnEnded(_)))
                .count(),
            2,
            "the first turn and the reserve's"
        );
    });
}

#[test]
fn a_full_intake_says_so() {
    with_local_network(|right| {
        let (mut service, _socket, wire, _stop) = flow(right);
        let clock: &VirtualClock = Box::leak(Box::new(VirtualClock::new()));
        let mut seen = Seen::default();
        {
            let mut run = pin!(service.run(clock, &mut seen));
            // The turn's whole budget of received frames, and one more.
            arrive(&wire, 9);
            pass(&mut run);
            pass(&mut run);
        }
        let full = |events: &[ServiceEvent]| {
            events
                .iter()
                .filter(|event| **event == ServiceEvent::IntakeFull)
                .count()
        };
        assert_eq!(
            full(&seen.0),
            1,
            "only the first turn met more than it takes"
        );
    });
}

#[test]
fn each_turn_tells_the_frames_it_took_in() {
    with_local_network(|right| {
        let (mut service, _socket, wire, _stop) = flow(right);
        let clock: &VirtualClock = Box::leak(Box::new(VirtualClock::new()));
        let mut seen = Seen::default();
        {
            let mut run = pin!(service.run(clock, &mut seen));
            // One more frame than a turn takes in.
            arrive(&wire, 9);
            pass(&mut run);
            pass(&mut run);
        }
        let turns = turns(&seen.0);
        let frames: Vec<_> = turns.iter().map(|turn| turn.frames).collect();
        assert_eq!(
            frames.first().copied(),
            Some(8),
            "the first turn takes in its budget"
        );
        assert_eq!(frames.iter().sum::<usize>(), 9, "every frame, once");
    });
}

/// Work is ready and the port has no room for it: the service turns once
/// and waits for the port's wake, with no wake of its own and no turn more,
/// however often it is polled.
#[test]
fn ready_work_the_port_has_no_room_for_leaves_the_service_waiting() {
    with_local_network(|right| {
        let memory = Box::leak(Box::new(BlockStorage::<SIZE, FLOW_BLOCKS>::uninit()));
        let (pool, brand) = claim(right, memory);
        let pool = pool.plain();
        let wire = WirePort::default();
        wire.0.borrow_mut().switches.on(WireSwitch::Answers);
        let interface = Interface::new(
            Eui48::new(LOCAL),
            Ipv4::new(
                Ipv4Address::new(OUR_IP),
                PrefixLength::constant::<24>(),
                None,
            )
            .unwrap(),
            Mtu::ETHERNET,
            AGE,
        );
        let owner = NetworkOwner::new(brand, interface, pool, wire.clone());
        let (_stop, stopping) = Box::leak(Box::new(StopLane::empty())).split();
        let mut service: Service<
            '_,
            '_,
            _,
            SIZE,
            1,
            FLOW_CREDITS,
            RECEIVED,
            2,
            FLOW_BLOCKS,
            FLOW_DEPTH,
            RECEIVED,
            WirePort,
        > = Service::new(owner, MemoryPolicy::KEEP, stopping);
        wire.0.borrow_mut().switches.on(WireSwitch::Full);
        let mut socket = service
            .bind(
                5000,
                Dscp::default(),
                Group::shared(),
                SocketLanes::place(Box::leak(Box::new_uninit())),
            )
            .ok()
            .unwrap();
        let clock: &VirtualClock = Box::leak(Box::new(VirtualClock::new()));
        let mut seen = Seen::default();
        let woken = Arc::new(Woken(AtomicBool::new(false)));
        let waker = Waker::from(woken.clone());
        let cx = &mut Context::from_waker(&waker);
        {
            let mut run = core::pin::pin!(service.run(clock, &mut seen));
            // The block comes in the turns a reservation takes.
            let mut awaited = Awaited::new("block");
            let block = loop {
                if let Some(block) = socket.try_reserve().unwrap() {
                    break block;
                }
                awaited.turn();
                assert!(run.as_mut().poll(cx).is_pending());
            };
            let _observer = socket.send(peer(), block).ok().unwrap();
            // The send's wake, and the turns it brings.
            let mut quiet = false;
            for _ in 0..8 {
                woken.0.store(false, Ordering::SeqCst);
                assert!(run.as_mut().poll(cx).is_pending());
                if !woken.0.load(Ordering::SeqCst) {
                    quiet = true;
                    break;
                }
            }
            assert!(quiet, "the service waits");
            // However often it is polled from here, it neither wakes itself.
            for _ in 0..16 {
                woken.0.store(false, Ordering::SeqCst);
                assert!(run.as_mut().poll(cx).is_pending());
                assert!(!woken.0.load(Ordering::SeqCst), "no wake of its own");
            }
        }
        let turns = turns(&seen.0);
        assert!(
            turns.len() <= 8 + 16 + 8,
            "one turn a poll at most: {}",
            turns.len()
        );
        assert!(
            seen.0
                .iter()
                .rev()
                .take(3)
                .any(|event| matches!(event, ServiceEvent::Waited { ready: false })),
            "it waits, nothing ready"
        );
    });
}

/// More datagrams ready than one turn publishes: the turn that spent its
/// budget turns again, though no lane and no port wakes it.
#[test]
fn a_spent_publishing_budget_turns_again_unwoken() {
    with_local_network(|right| {
        const QUEUED: usize = LONGEST + 4;
        let (mut service, mut socket, wire, stop) = flow(right);
        let clock: &VirtualClock = Box::leak(Box::new(VirtualClock::new()));
        let mut seen = Seen::default();
        let drive = async {
            socket.reserve_ahead(RESERVE_AHEAD);
            // The peer's address first, so nothing below waits for ARP.
            let mut block = socket.reserve().await.unwrap();
            block.fill(b"resolve").unwrap();
            socket.credit().await.unwrap();
            let first = socket.send(peer(), block).ok().unwrap();
            assert_eq!(result_of(first).await, Sent::Ended(Outcome::Accepted));
            wire.0.borrow_mut().switches.on(WireSwitch::Full);
            for count in 0..QUEUED {
                let mut block = socket.reserve().await.unwrap();
                block.fill(&[u8::try_from(count).unwrap()]).unwrap();
                socket.credit().await.unwrap();
                drop(socket.send(peer(), block).ok().unwrap());
            }
            settle().await;
            {
                let mut wire = wire.0.borrow_mut();
                wire.switches.off(WireSwitch::Full);
                wire.wake();
            }
            // Only the service's own next turn sends what the budget left.
            while datagrams(&wire.0.borrow()).len() < QUEUED + 1 {
                yield_now().await;
            }
            stop.try_send(()).ok().unwrap();
        };
        let ((), ()) = run_tasks(clock, service.run(clock, &mut seen), drive);
        let turns = turns(&seen.0);
        assert!(
            turns
                .iter()
                .any(|turn| turn.published == [PublishEnd::Budget]),
            "one turn spent its budget"
        );
    });
}

/// However many frames come, and with nothing to send, the service looks for a buffer behind so
/// many of them.
#[test]
fn a_service_looks_for_a_buffer_behind_a_bounded_intake() {
    with_local_network(|right| {
        let (mut service, _socket, wire, _stop) = flow(right);
        let frames = 5 * TURN_FRAMES + 1;
        for _ in 0..frames {
            let frame = udp_frame(5000, &[7; 64]);
            wire.0.borrow_mut().incoming.push_back(frame);
        }
        let clock: &'static VirtualClock = Box::leak(Box::new(VirtualClock::new()));
        let mut events = ();
        let mut run = std::pin::pin!(service.run(clock, &mut events));
        let mut cx = Context::from_waker(Waker::noop());
        for _ in 0..frames {
            assert!(run.as_mut().poll(&mut cx).is_pending());
        }
        let wire = wire.0.borrow();
        assert!(wire.incoming.is_empty());
        assert_eq!(wire.most_since_look, TURN_FRAMES);
    });
}

/// What a socket asks is served in the order it asked, a reservation and a close behind the sends
/// before them: the datagrams were the core's when the close came, and what a reservation asked for
/// ahead of the close is granted.
#[test]
fn a_reservation_and_a_close_are_served_behind_the_sends_before_them() {
    const ONE: RequestKind = RequestKind::Reserve { blocks: 1 };
    const SEND: RequestKind = RequestKind::Send;
    for asks in [[SEND, ONE, SEND], [ONE, SEND, SEND]] {
        with_local_network(|right| {
            let clock: &VirtualClock = Box::leak(Box::new(VirtualClock::new()));
            let (mut service, mut socket, wire, _stop) = flow(right);
            let mut seen = Seen::default();
            {
                let mut run = pin!(service.run(clock, &mut seen));
                pass(&mut run);
                let blocks = [(); 2].map(|()| {
                    assert!(socket.try_reserve().unwrap().is_none());
                    pass(&mut run);
                    socket.try_reserve().unwrap()
                });
                let mut blocks = Vec::from(blocks);
                let mut sent = Vec::new();
                for ask in asks {
                    if ask == SEND {
                        let block = blocks.pop().unwrap().unwrap();
                        sent.push(socket.send(peer(), block).ok().unwrap());
                    } else {
                        assert!(socket.try_reserve().unwrap().is_none());
                    }
                }
                {
                    let mut close = pin!(socket.close());
                    let cx = &mut Context::from_waker(Waker::noop());
                    assert!(close.as_mut().poll(cx).is_pending());
                    pass(&mut run);
                    pass(&mut run);
                    assert!(close.as_mut().poll(cx).is_ready());
                }
                for observer in sent {
                    assert_eq!(
                        observer.take().ok(),
                        Some(Sent::Ended(Outcome::Closed)),
                        "the core had it, and closed"
                    );
                }
                assert!(datagrams(&wire.0.borrow()).is_empty());
            }
            let took = seen.0.iter().filter_map(|event| match event {
                ServiceEvent::Took(kind) => Some(*kind),
                _ => None,
            });
            let took = took.collect::<Vec<_>>();
            let [first, second, third] = asks;
            assert_eq!(
                took[took.len() - 4..],
                [first, second, third, RequestKind::Close]
            );
        });
    }
}

/// What lies in the lane goes in one turn, and the port hears of it in that turn, before the service
/// yields; each answer counts what lies there yet.
#[test]
fn a_turn_publishes_what_lies_and_tells_before_it_yields() {
    for (dscp, frames) in [(0, LONGEST), (46, 8)] {
        with_local_network(|right| {
            let (mut service, mut socket, wire, _stop) = flow_at(right, dscp);
            let clock: &VirtualClock = Box::leak(Box::new(VirtualClock::new()));
            let mut seen = Seen::default();
            let mut run = pin!(service.run(clock, &mut seen));
            // The peer's address first, so nothing below waits for ARP.
            let mut blocks = blocks_ahead(&mut socket, &mut run, FLOW_CREDITS);
            let mut send = |blocks: &mut Vec<_>| {
                let mut block: Block<'_, _, SIZE> = blocks.pop().unwrap();
                block.fill(b"one").unwrap();
                drop(socket.send(peer(), block).ok().unwrap());
            };
            send(&mut blocks);
            for _ in 0..4 {
                pass(&mut run);
            }
            assert_eq!(datagrams(&wire.0.borrow()).len(), 1);
            let told = |wire: &WirePort| wire.0.borrow().told;
            assert_eq!(told(&wire), wire.0.borrow().sent.len());
            wire.0.borrow_mut().mores.clear();
            for _ in 0..FLOW_CREDITS - 2 {
                send(&mut blocks);
            }
            pass(&mut run);
            assert_eq!(datagrams(&wire.0.borrow()).len(), 1 + frames);
            assert_eq!(told(&wire), wire.0.borrow().sent.len(), "none is untold");
            // The first says of all the others, the lane's among them.
            assert_eq!(wire.0.borrow().mores[0], FLOW_CREDITS - 3);
        });
    }
}

/// Where the datagrams of a stream lie before a turn.
#[derive(Clone, Copy, Debug)]
enum Lie {
    InTheLane,
    InTheCore,
}

/// One pass of a service whose turn is as long as `longest`, with as many datagrams to send as the longest has and
/// with the frames `waiting` at its port: what it wrote, and how many it took in. The datagrams lie in the socket's lane,
/// or in the core, for the port had no buffer when they were sent.
fn one_pass(longest: crate::LongestTurn, lie: Lie, waiting: Vec<Vec<u8>>) -> (Vec<Vec<u8>>, usize) {
    with_local_network(|right| {
        let (mut service, mut socket, wire, _stop) = flow(right);
        service.turns_for(longest);
        let clock: &VirtualClock = Box::leak(Box::new(VirtualClock::new()));
        let mut events = ();
        let mut run = pin!(service.run(clock, &mut events));
        // The peer's address first, so nothing below waits for ARP.
        let mut blocks = blocks_ahead(&mut socket, &mut run, FLOW_CREDITS);
        let mut send = || {
            let mut block: Block<'_, _, SIZE> = blocks.pop().unwrap();
            block.fill(b"one").unwrap();
            drop(socket.send(peer(), block).ok().unwrap());
        };
        send();
        for _ in 0..4 {
            pass(&mut run);
        }
        assert_eq!(datagrams(&wire.0.borrow()).len(), 1);
        for _ in 0..LONGEST {
            send();
        }
        if let Lie::InTheCore = lie {
            wire.0.borrow_mut().switches.on(WireSwitch::Full);
            for _ in 0..LONGEST {
                pass(&mut run);
            }
            wire.0.borrow_mut().switches.off(WireSwitch::Full);
        }
        let (sent, all) = (wire.0.borrow().sent.len(), waiting.len());
        wire.0.borrow_mut().incoming.extend(waiting);
        pass(&mut run);
        let wire = wire.0.borrow();
        assert!(wire.most_since_look <= crate::FRAMES_BETWEEN_LOOKS);
        (wire.sent[sent..].to_vec(), all - wire.incoming.len())
    })
}

/// The image says how long a turn is, and a long one takes in as much for what it sends as short ones do. One of a
/// network on its own hart takes eight as it begins, and behind each eight that it sends sixteen, where so many wait.
#[test]
fn a_turn_is_as_long_and_takes_in_as_much_as_the_image_says() {
    for (longest, frames, taken) in [
        (crate::LongestTurn::SHORT, 8, 8),
        (crate::LongestTurn::CHAIN, 32, 32),
        (crate::LongestTurn::CHAIN_ON_ITS_OWN_HART, 32, 8 + 3 * 16),
    ] {
        for lie in [Lie::InTheLane, Lie::InTheCore] {
            let waiting = std::vec![udp_frame(5000, &[7; 64]); 2 * LONGEST];
            let (sent, took) = one_pass(longest, lie, waiting);
            assert_eq!((sent.len(), took), (frames, taken), "{longest:?}, {lie:?}");
        }
    }
}

/// What a frame asks that came in the middle of a turn goes before the rest of the stream.
#[test]
fn an_answer_to_what_a_long_turn_took_in_goes_before_its_next_datagram() {
    let mut waiting = std::vec![udp_frame(5000, &[7; 64]); 8];
    waiting.push(peer_asks());
    let (sent, took) = one_pass(crate::LongestTurn::CHAIN, Lie::InTheLane, waiting);
    assert_eq!(took, 9);
    let answers = sent
        .iter()
        .enumerate()
        .filter(|(_, frame)| frame[12..14] == [0x08, 0x06])
        .map(|(at, _)| at);
    assert_eq!(answers.collect::<Vec<_>>(), [8]);
}
