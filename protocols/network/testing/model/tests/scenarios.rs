//! The real sockets, service, core and policy on one shared medium.

use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_network_wire::address::Ipv4Address;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Wake, Waker};

use embassy_futures::select::select;
use oer_portable_memory_hand_over::one_context::Sender;
use oer_portable_memory_placement::Occupied;
use oer_portable_records_contracts_events::EventSink;
use oer_portable_time_contracts_clock::{Clock, Timer};
use oer_portable_time_model::VirtualClock;
use oer_portable_time_values::{Duration, Instant};
use oer_protocols_network_core::{
    Block, BlockStorage, Brand, CoreBrand, Group, Interface, Ipv4, Mtu, NetEvent, NetworkClaim,
    NoTcp, Outcome, Pool, PrefixLength, Remote, claim, with_local_network,
};
use oer_protocols_network_runtime::{
    LongestTurn, MemoryPolicy, Observer, Opening, RoomOf, Sent, Service, ServiceEvent, Socket,
    SocketLanes, StopLane,
};
use oer_protocols_network_testing_model::{Medium, PeerSpec};
use oer_protocols_network_wire::ip::Dscp;

#[path = "scenarios/work.rs"]
mod work;

/// Longer than any of these tests: what a work's age does has tests of its own.
const AGE: oer_protocols_network_core::Age =
    match oer_protocols_network_core::Age::new(Duration::from_secs(86400)) {
        Some(age) => age,
        None => panic!("it is some time"),
    };
const SIZE: usize = 1200;
const SOCKETS: usize = 4;
const CREDITS: usize = 4;
const RECEIVED: usize = 2;
const NEIGHBORS: usize = 4;
const BLOCKS: usize = 24;
/// Frames the port holds at once.
const AT_PORT: usize = 2;
const LOCAL: [u8; 6] = [2, 0, 0, 0, 0, 1];
const OUR_IP: [u8; 4] = [192, 0, 2, 1];
const OVERHEAD: Duration = Duration::from_micros(100);
/// An octet of the air to a near peer, and to a far one.
const FAST: Duration = Duration::from_micros(1);
const SLOW: Duration = Duration::from_micros(8);
/// What a client sends.
const PAYLOAD: usize = 1_000;
/// How long a scenario runs.
const SECOND: u64 = 1_000_000;
/// Passes before a scenario counts as spinning.
const PASSES: u64 = 50_000_000;

type Stopper = Sender<'static, (), 1>;
type Sock<'n, B> = Socket<'n, 'n, B, SIZE, RECEIVED, CREDITS>;
/// A brand's right to its core, and its pool.
type Owner<'n, B> = (CoreBrand<B>, Pool<'n, B, SIZE>);
type Served<'n, B> = Service<'n, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, Medium>;

fn peer(number: u8, octet: Duration) -> PeerSpec {
    PeerSpec {
        hardware: Eui48::new([2, 0, 0, 0, 1, number]),
        address: Ipv4Address::new([192, 0, 2, 10 + number]),
        overhead: OVERHEAD,
        octet,
    }
}

fn medium(peers: &[PeerSpec]) -> Medium {
    Medium::new(Eui48::new(LOCAL), Ipv4Address::new(OUR_IP), AT_PORT, peers)
}

/// The most groups that flows are in.
const NAMED: usize = 3;
/// What a scenario runs on: the flows' groups are the pool's, whichever core has it.
type Net<'n, B> = (Owner<'n, B>, [Group<B>; NAMED]);

/// A core over a pool of `N` blocks whose groups have no limit of their own.
fn owner<'n, B: Brand, const N: usize>(right: NetworkClaim<B>) -> Net<'n, B> {
    limited::<_, N>(right, usize::MAX)
}

/// [`owner`], with at most `limit` blocks for the first group.
fn limited<'n, B: Brand, const N: usize>(right: NetworkClaim<B>, limit: usize) -> Net<'n, B> {
    let memory = Box::leak(Box::new(BlockStorage::<SIZE, N>::uninit()));
    let (pool, brand) = claim(right, memory);
    let (pool, groups) = pool.groups([limit, usize::MAX, usize::MAX]);
    ((brand, pool.plain()), groups)
}

fn interface() -> Interface {
    Interface::new(
        Eui48::new(LOCAL),
        Ipv4::new(
            Ipv4Address::new(OUR_IP),
            PrefixLength::constant::<24>(),
            None,
        )
        .unwrap(),
        Mtu::ETHERNET,
        AGE,
    )
}

/// One flow: a socket on `port` that always has a datagram for `address`.
#[derive(Clone, Copy)]
struct Flow {
    port: u16,
    to: [u8; 4],
    /// Flows of one number share a group.
    group: usize,
    /// When it starts.
    after: u64,
}

/// Something that happens at a time.
enum At {
    /// A peer falls asleep or wakes.
    Sleep(Eui48),
    Refuse(u32),
    /// Keep what the medium has counted.
    Mark,
    Stop,
}

struct Woken(AtomicBool);

impl Wake for Woken {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::SeqCst);
    }
}

type Task<'t> = Pin<Box<dyn Future<Output = ()> + 't>>;

/// Run `tasks`, each polled only once woken, the script's times counted from now. With nothing woken, time moves to
/// the next landing, wait or scripted event. Fails if time has nowhere to go.
fn run_tasks(
    clock: &VirtualClock,
    medium: &Medium,
    mut tasks: Vec<Task<'_>>,
    mut script: Vec<(u64, Box<dyn FnOnce() + '_>)>,
) {
    let flags: Vec<_> = tasks
        .iter()
        .map(|_| Arc::new(Woken(AtomicBool::new(true))))
        .collect();
    let wakers: Vec<_> = flags.iter().cloned().map(Waker::from).collect();
    let mut done = vec![false; tasks.len()];
    let start = clock.now().as_micros();
    medium.advance(clock.now());
    script.sort_by_key(|(at, _)| *at);
    let mut script = script
        .into_iter()
        .map(|(at, event)| (start + at, event))
        .peekable();
    for _ in 0..PASSES {
        for (index, task) in tasks.iter_mut().enumerate() {
            if !done[index] && flags[index].0.swap(false, Ordering::SeqCst) {
                let mut cx = Context::from_waker(&wakers[index]);
                done[index] = task.as_mut().poll(&mut cx).is_ready();
            }
        }
        if done.iter().all(|done| *done) {
            return;
        }
        let woken = (0..tasks.len()).any(|i| !done[i] && flags[i].0.load(Ordering::SeqCst));
        if woken {
            continue;
        }
        let next = [
            clock.next_deadline().map(Instant::as_micros),
            medium.next_landing().map(Instant::as_micros),
            script.peek().map(|(at, _)| *at),
        ];
        let next = next
            .into_iter()
            .flatten()
            .min()
            .expect("no task is woken and nothing is due: a wake was lost");
        clock.advance_to(Instant::from_micros(next));
        medium.advance(Instant::from_micros(next));
        while script.peek().is_some_and(|(at, _)| *at <= next) {
            if let Some((_, event)) = script.next() {
                event();
            }
        }
    }
    panic!("{PASSES} passes without an end: a task spins");
}

/// Send to `flow` for as long as the socket lasts, count what was evicted, and
/// return all blocks left.
async fn flood<'n, B: 'n>(
    mut socket: Sock<'n, B>,
    flow: Flow,
    left: &RefCell<Vec<Block<'n, B, SIZE>>>,
    evicted: &RefCell<BTreeMap<u16, u64>>,
    clock: &VirtualClock,
) {
    let start = clock.now().as_micros() + flow.after;
    clock.wait_until(Instant::from_micros(start)).await;
    let remote = Remote {
        address: Ipv4Address::new(flow.to),
        port: 7,
    };
    let tally = |sent: Sent| {
        if matches!(sent, Sent::Ended(Outcome::Evicted(_))) {
            *evicted.borrow_mut().entry(flow.port).or_default() += 1;
        }
    };
    let mut pending: VecDeque<Observer<'n>> = VecDeque::new();
    while let Ok(mut block) = socket.reserve().await {
        block.fill(&[0; PAYLOAD]).unwrap();
        if pending.len() == CREDITS
            && let Some(mut oldest) = pending.pop_front()
        {
            oldest.finished().await;
            tally(oldest.take().unwrap());
        }
        if socket.credit().await.is_err() {
            left.borrow_mut().push(block);
            break;
        }
        match socket.send(remote, block) {
            Ok(observer) => pending.push_back(observer),
            Err(refused) => {
                left.borrow_mut().push(refused.block);
                break;
            }
        }
    }
    while let Some(mut observer) = pending.pop_front() {
        observer.finished().await;
        tally(observer.take().unwrap());
    }
    while !socket.closed() {
        embassy_futures::yield_now().await;
    }
}

/// A network that runs one scenario after another.
struct Placed<'n, B> {
    service: Occupied<'n, Served<'n, B>>,
    stop: Stopper,
    groups: [Group<B>; NAMED],
}

struct Report {
    marks: Vec<Vec<u64>>,
    /// Datagrams evicted, by the flow's port.
    evicted: BTreeMap<u16, u64>,
    /// Every datagram a client still held is back in the pool.
    outstanding: usize,
}

struct Scenario<'s> {
    medium: &'s Medium,
    clock: &'static VirtualClock,
    flows: &'s [Flow],
    script: Vec<(u64, At)>,
    /// Cancel `run` at this time, and retire.
    cancel_at: Option<u64>,
    memory: MemoryPolicy,
}

fn clock() -> &'static VirtualClock {
    Box::leak(Box::new(VirtualClock::new()))
}

fn scenario<'s>(medium: &'s Medium, flows: &'s [Flow], script: Vec<(u64, At)>) -> Scenario<'s> {
    Scenario {
        medium,
        clock: clock(),
        flows,
        script,
        cancel_at: None,
        memory: MemoryPolicy::KEEP,
    }
}

impl Scenario<'_> {
    /// The only run of a network.
    fn run<'n, B: 'n>(self, net: Net<'n, B>) -> Report {
        let mut placed = self.places(net);
        self.runs(&mut placed)
    }

    /// The network of these runs.
    fn places<'n, B: 'n>(&self, ((brand, pool), groups): Net<'n, B>) -> Placed<'n, B> {
        let room: &'n mut RoomOf<Served<'n, B>> = Box::leak(Box::default());
        let (stop, stopping): (Stopper, _) = Box::leak(Box::new(StopLane::empty())).split();
        Placed {
            service: Service::place(
                room,
                Opening {
                    brand,
                    pool,
                    interface: interface(),
                    groups: &mut [],
                    tcp: NoTcp,
                    memory: self.memory,
                    turn: LongestTurn::CHAIN,
                    stop: stopping,
                    producer: (),
                    diagnostics: (),
                    seats: (),
                    names: (),
                },
            ),
            stop,
            groups,
        }
    }

    /// A run, and the network's end behind it.
    fn runs<'n, B: 'n>(self, placed: &mut Placed<'n, B>) -> Report {
        let Self {
            medium,
            clock,
            flows,
            script,
            cancel_at,
            memory: _,
        } = self;
        let Placed {
            service,
            stop,
            groups,
        } = placed;
        let left = RefCell::new(Vec::new());
        let evicted = RefCell::new(BTreeMap::new());
        let marks = RefCell::new(Vec::new());
        let mut tasks: Vec<Task<'_>> = Vec::new();
        for flow in flows {
            let storage = service
                .take_lanes()
                .unwrap_or_else(|| SocketLanes::place(Box::leak(Box::new_uninit())));
            let socket = service
                .bind(flow.port, Dscp::default(), groups[flow.group], storage)
                .ok()
                .unwrap();
            tasks.push(Box::pin(flood(socket, *flow, &left, &evicted, clock)));
        }
        let served = &mut *service;
        let mut port = medium.clone();
        tasks.push(Box::pin(async move {
            match cancel_at {
                Some(at) => {
                    let at = clock.now().as_micros() + at;
                    let wait = clock.wait_until(Instant::from_micros(at));
                    let _first = select(served.run(&mut port, clock, &mut ()), wait).await;
                }
                None => {
                    served.run(&mut port, clock, &mut ()).await;
                }
            }
            served.end();
        }));
        let stop = Cell::new(Some(stop));
        let marks_ref = &marks;
        let stop_ref = &stop;
        let events: Vec<(u64, Box<dyn FnOnce() + '_>)> = script
            .into_iter()
            .map(|(at, event)| {
                let action: Box<dyn FnOnce() + '_> = match event {
                    At::Sleep(peer) => Box::new(move || medium.peer_changed(peer)),
                    At::Refuse(count) => Box::new(move || medium.refuse(count)),
                    At::Mark => Box::new(move || marks_ref.borrow_mut().push(medium.carried())),
                    At::Stop => Box::new(move || {
                        if let Some(stop) = stop_ref.take() {
                            stop.try_send(()).ok().unwrap();
                        }
                    }),
                };
                (at, action)
            })
            .collect();
        run_tasks(clock, medium, tasks, events);
        drop(left);
        service.pool().take_home();
        let outstanding = service.pool().outstanding();
        Report {
            marks: marks.take(),
            evicted: evicted.take(),
            outstanding,
        }
    }
}

fn flows(to: &[(u16, PeerSpec)]) -> Vec<Flow> {
    to.iter()
        .enumerate()
        .map(|(group, (port, peer))| Flow {
            port: *port,
            to: peer.address.octets(),
            group,
            after: 0,
        })
        .collect()
}

#[test]
fn a_sleeping_peer_holds_only_its_own_credits_of_a_shared_pool() {
    with_local_network(|right| {
        let peers = [peer(1, FAST), peer(2, FAST)];
        let medium = medium(&peers);
        let flows = flows(&[(5000, peers[0]), (5001, peers[1])]);
        let script = vec![
            (1_000, At::Sleep(peers[1].hardware)),
            (SECOND, At::Mark),
            (SECOND, At::Sleep(peers[1].hardware)),
            (2 * SECOND, At::Mark),
            (2 * SECOND, At::Stop),
        ];
        // Room for one socket's credits and a little: the pool runs out at once
        // but for what the asleep peer cannot hold.
        let report = scenario(&medium, &flows, script).run(owner::<_, { CREDITS + 2 }>(right));
        let [slept, woke] = &report.marks[..] else {
            panic!();
        };
        assert!(slept[0] > 100, "the awake peer went on: {slept:?}");
        assert!(woke[1] > 100, "the sleeper's blocks moved: {woke:?}");
        assert_eq!(report.outstanding, 0);
    });
}

#[test]
fn an_exhausted_pool_starves_no_flow() {
    with_local_network(|right| {
        let peers = [peer(1, FAST), peer(2, FAST)];
        let medium = medium(&peers);
        let flows = flows(&[(5000, peers[0]), (5001, peers[1])]);
        let script = vec![(SECOND, At::Stop)];
        let report = scenario(&medium, &flows, script).run(owner::<_, 2>(right));
        assert_eq!(report.outstanding, 0);
    });
}

/// Two flows to the first peer in one group, and to the other peer a flow that
/// starts only after those filled the pool, while that peer sleeps.
fn to_a_sleeper(peers: &[PeerSpec; 2]) -> [Flow; 3] {
    let flow = |port, peer: PeerSpec, group, after| Flow {
        port,
        to: peer.address.octets(),
        group,
        after,
    };
    [
        flow(5000, peers[0], 0, 0),
        flow(5001, peers[0], 0, 0),
        flow(5002, peers[1], 1, 50_000),
    ]
}

/// The peer asleep for a second, and two marks around it, and a second after.
fn a_second_asleep(peers: &[PeerSpec; 2]) -> Vec<(u64, At)> {
    vec![
        (1_000, At::Sleep(peers[0].hardware)),
        (100_000, At::Mark),
        (SECOND, At::Mark),
        (SECOND, At::Sleep(peers[0].hardware)),
        (2 * SECOND, At::Mark),
        (2 * SECOND, At::Stop),
    ]
}

#[test]
fn a_limit_keeps_a_sleepers_flows_to_their_share_of_the_pool() {
    with_local_network(|right| {
        let peers = [peer(1, FAST), peer(2, FAST)];
        let medium = medium(&peers);
        let flows = to_a_sleeper(&peers);
        let report =
            scenario(&medium, &flows, a_second_asleep(&peers))
                .run(limited::<_, { 2 * CREDITS }>(right, CREDITS));
        let [start, end, after] = &report.marks[..] else {
            panic!();
        };
        assert!(end[1] - start[1] > 100, "the awake peer went on");
        assert!(after[0] - end[0] > 100, "and so did the sleeper");
        assert!(report.evicted.is_empty(), "{:?}", report.evicted);
        assert_eq!(report.outstanding, 0);
    });
}

#[test]
fn an_exhausted_pool_evicts_nothing_while_all_can_move() {
    with_local_network(|right| {
        let peers = [peer(1, FAST), peer(2, FAST)];
        let medium = medium(&peers);
        let flows = flows(&[(5000, peers[0]), (5001, peers[1])]);
        let mut run = scenario(&medium, &flows, vec![(SECOND, At::Stop)]);
        run.memory = MemoryPolicy {
            evict_after: Some(Duration::from_millis(50)),
        };
        // Three blocks in two groups leave one group holding more, and a waiter.
        let report = run.run(owner::<_, 3>(right));
        assert!(report.evicted.is_empty(), "{:?}", report.evicted);
    });
}

#[test]
fn a_group_holding_little_goes_first_when_blocks_are_scarce() {
    with_local_network(|right| {
        let peers = [peer(1, FAST), peer(2, FAST)];
        let medium = medium(&peers);
        let list = flows(&[(5000, peers[0]), (5001, peers[0]), (5002, peers[1])]);
        let script = a_second_asleep(&peers);
        let report = scenario(&medium, &list, script).run(owner::<_, { 2 * CREDITS }>(right));
        let [start, end, _] = &report.marks[..] else {
            panic!();
        };
        assert!(end[1] - start[1] > 100, "{end:?}");
        assert_eq!(report.outstanding, 0);
    });
}

#[test]
fn control_work_keeps_its_turn_under_full_data() {
    with_local_network(|right| {
        let peers = [peer(1, SLOW), peer(2, FAST)];
        let medium = medium(&peers);
        let flows = flows(&[(5000, peers[0]), (5001, peers[1])]);
        // A neighbor lasts a minute, so both are asked for again in the middle.
        let script = vec![
            (59 * SECOND, At::Mark),
            (61 * SECOND, At::Mark),
            (63 * SECOND, At::Mark),
            (63 * SECOND, At::Stop),
        ];
        let report = scenario(&medium, &flows, script).run(owner::<_, BLOCKS>(right));
        assert_eq!(report.marks.len(), 3);
        assert!(medium.carried_to_everyone() >= 4, "two peers, twice");
    });
}

#[test]
fn refusals_return_their_reservations() {
    with_local_network(|right| {
        let peers = [peer(1, SLOW), peer(2, FAST)];
        let medium = medium(&peers);
        let flows = flows(&[(5000, peers[0]), (5001, peers[1])]);
        let script = (1..20)
            .map(|step| (step * SECOND / 20, At::Refuse(3)))
            .chain([(SECOND, At::Stop)])
            .collect();
        let report = scenario(&medium, &flows, script).run(owner::<_, BLOCKS>(right));
        assert!(medium.refused() > 0);
        land_all(&medium);
        assert_eq!(medium.unsettled(), 0);
        assert_eq!(report.outstanding, 0);
    });
}

/// Everything on the air ends.
fn land_all(medium: &Medium) {
    while let Some(at) = medium.next_landing() {
        medium.advance(at);
    }
}

#[test]
fn a_cancelled_run_leaves_the_place_for_the_next() {
    with_local_network(|right| {
        let peers = [peer(1, SLOW), peer(2, FAST)];
        let medium = medium(&peers);
        let flow_list = flows(&[(5000, peers[0]), (5001, peers[1])]);
        let clock = clock();
        let first = Scenario {
            medium: &medium,
            clock,
            flows: &flow_list,
            script: Vec::new(),
            cancel_at: Some(SECOND),
            memory: MemoryPolicy::KEEP,
        };
        let mut placed = first.places(owner::<_, BLOCKS>(right));
        let report = first.runs(&mut placed);
        assert_eq!(report.outstanding, 0, "blocks of unseen commands came back");
        let on_air = medium.unsettled();
        assert!(on_air > 0, "frames outlive the service that sent them");
        let before = medium.carried();

        let flow_list = flows(&[(5100, peers[0]), (5101, peers[1])]);
        let second = Scenario {
            medium: &medium,
            clock,
            flows: &flow_list,
            script: vec![(SECOND, At::Stop)],
            cancel_at: None,
            memory: MemoryPolicy::KEEP,
        };
        let report = second.runs(&mut placed);
        assert_eq!(report.outstanding, 0);
        let after = medium.carried();
        assert!(after[0] - before[0] > 0);
        land_all(&medium);
        assert_eq!(medium.unsettled(), 0);
    });
}
