//! A lending socket through the service: credits, refusals, and loans that
//! outlive a stop.

extern crate std;

use crate::tests::AGE;
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_network_wire::address::Ipv4Address;
use std::boxed::Box;
use std::vec::Vec;

use oer_portable_records_contracts_events::EventSink;
use oer_portable_time_model::VirtualClock;
use oer_protocols_network_contracts_ethernet::{CopyReason, Holding};
use oer_protocols_network_core::{
    BlockStorage, Brand, Group, Interface, Ipv4, LoansRefused, Mtu, NetEvent, NetworkClaim,
    NetworkOwner, NotLent, OpenRefused, PrefixLength, claim, with_local_network,
};
use oer_protocols_network_wire::ip::Dscp;

use super::{
    BLOCKS, CREDITS, DEPTH, LOCAL, OUR_IP, RECEIVED, SIZE, TestPair, TestSocket, WireHeld,
    WirePort, run_tasks, settle, storage, udp_frame,
};
use crate::{
    LendingLanes, LendingSocket, MemoryPolicy, Received, RestingLendingLanes, Service,
    ServiceEvent, StopLane,
};

const LENDING: u16 = 6000;
const COPYING: u16 = 5000;

type Lending<'n, B> = LendingSocket<'n, 'n, B, SIZE, DEPTH, RECEIVED, CREDITS, WireHeld>;

/// What the core dropped, and why.
#[derive(Default)]
struct Drops(Vec<NetEvent>);

impl EventSink<NetEvent> for Drops {
    fn event(&mut self, event: NetEvent) {
        self.0.push(event);
    }
}

impl EventSink<ServiceEvent> for Drops {
    fn event(&mut self, _: ServiceEvent) {}
}

fn lending_storage<'n, B: 'n>()
-> RestingLendingLanes<'n, 'n, B, SIZE, DEPTH, RECEIVED, CREDITS, WireHeld> {
    LendingLanes::place(Box::leak(Box::new_uninit()))
}

/// A service whose account lends `buffers` of which `reserve` stay the
/// radio's, with a copying socket and a lending one of credit 1.
fn lending<'n, B: Brand + 'n>(
    right: NetworkClaim<B>,
    buffers: usize,
    reserve: usize,
) -> (
    TestPair<'n, B, BLOCKS>,
    TestSocket<'n, B>,
    Lending<'n, B>,
    WirePort,
    crate::boundary::Sender<'n, (), 1>,
) {
    lending_diagnosed(right, buffers, reserve, ())
}

/// As [`lending`], the service counting into `diagnostics`.
#[expect(
    clippy::type_complexity,
    reason = "test code: what the in-tests options of clippy.toml do not cover"
)]
fn lending_diagnosed<'n, B: Brand + 'n, D: crate::Diagnostics>(
    right: NetworkClaim<B>,
    buffers: usize,
    reserve: usize,
    diagnostics: D,
) -> (
    crate::Service<
        'n,
        'n,
        B,
        SIZE,
        2,
        CREDITS,
        RECEIVED,
        2,
        BLOCKS,
        DEPTH,
        RECEIVED,
        WirePort,
        (),
        D,
    >,
    TestSocket<'n, B>,
    Lending<'n, B>,
    WirePort,
    crate::boundary::Sender<'n, (), 1>,
) {
    let memory = Box::leak(Box::new(BlockStorage::<SIZE, BLOCKS>::uninit()));
    let (pool, brand) = claim(right, memory);
    let (pool, [group]) = pool.groups([2]);
    let mut pool = pool.plain();
    pool.loans().pool(buffers, reserve).unwrap();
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
    let wire = WirePort::default();
    {
        let mut state = wire.0.borrow_mut();
        state.switches.on(super::WireSwitch::Answers);
        state.holding = Some(Holding::Lendable);
    }
    let owner = NetworkOwner::new(brand, interface, pool, wire.clone());
    let (stop, stopping) = Box::leak(Box::new(StopLane::empty())).split();
    let mut service =
        Service::new(owner, MemoryPolicy::KEEP, stopping).with_diagnostics(diagnostics);
    let copying = service
        .bind(COPYING, Dscp::default(), Group::shared(), storage::<B>())
        .ok()
        .unwrap();
    let lending = service
        .bind_lending::<1>(LENDING, Dscp::default(), group, lending_storage::<B>())
        .ok()
        .unwrap();
    (service, copying, lending, wire, stop)
}

fn arrive(wire: &WirePort, port: u16, data: &[u8]) {
    let mut state = wire.0.borrow_mut();
    state.incoming.push_back(udp_frame(port, data));
    state.wake();
}

fn holding(wire: &WirePort, holding: Holding) {
    wire.0.borrow_mut().holding = Some(holding);
}

fn lent_out(wire: &WirePort) -> usize {
    wire.0.borrow().lent_out.get()
}

#[test]
fn a_slow_lending_socket_leaves_the_copying_socket_and_control_their_own() {
    with_local_network(|right| {
        let (mut service, mut copying, mut lending, wire, stop) = lending(right, 4, 1);
        let clock = Box::leak(Box::new(VirtualClock::new()));
        let mut drops = Drops::default();
        let drive = async {
            arrive(&wire, LENDING, b"held");
            let Received::Lent(mut held) = lending.receive().await.unwrap() else {
                panic!("a lendable datagram is lent");
            };
            assert_eq!(held.data().unwrap(), b"held");
            // The lending socket reads no more: what comes for it finds no
            // credit, and the copying socket's datagram still comes.
            arrive(&wire, LENDING, b"no credit");
            arrive(&wire, COPYING, b"copied");
            let copied = super::datagram(copying.receive().await.unwrap());
            assert_eq!(copied.block.octets(), b"copied");
            drop(copied.block);
            // Control traffic needs no credit either: the service resolves the
            // peer and sends.
            let mut block = copying.reserve().await.unwrap();
            block.fill(b"out").unwrap();
            let mut observer = copying.send(super::peer(), block).ok().unwrap();
            observer.finished().await;
            assert_eq!(
                observer.take().ok(),
                Some(crate::Sent::Ended(
                    oer_protocols_network_core::Outcome::Accepted
                ))
            );
            assert!(lending.try_receive().is_none(), "nothing more was lent");
            assert_eq!(lent_out(&wire), 1, "the dropped one went back at once");
            drop(held);
            stop.try_send(()).ok().unwrap();
        };
        run_tasks(clock, service.run(clock, &mut drops), drive);
        assert_eq!(drops.0, [NetEvent::NotLent(NotLent::NoCredit)]);
        let mut ended = service.retire();
        ended.retired.pool.take_home();
        assert!(ended.retired.pool.loans().released());
        assert_eq!(lent_out(&wire), 0);
    });
}

/// The table of `docs/network.md`: a lent datagram is read where the port has it, and one that
/// the port copied for its form lies in a block.
#[test]
fn a_lent_datagram_is_not_copied_and_one_the_port_copied_once_more() {
    use super::copies::{blocks, mark};
    for (holds, copies) in [
        (Holding::Lendable, 0),
        (Holding::Copied(CopyReason::Format), 1),
    ] {
        with_local_network(|right| {
            let (mut service, copying, mut lending, wire, stop) = lending(right, 4, 1);
            let clock = Box::leak(Box::new(VirtualClock::new()));
            let drive = async {
                holding(&wire, holds);
                arrive(&wire, LENDING, &mark());
                match lending.receive().await.unwrap() {
                    Received::Lent(mut lent) => assert_eq!(lent.data().unwrap(), mark()),
                    Received::Copied(copied) => {
                        assert_eq!(copied.block.octets(), mark());
                        drop(copied.block);
                    }
                    Received::Undelivered(word) => panic!("a word came: {word:?}"),
                }
                settle().await;
                stop.try_send(()).ok().unwrap();
            };
            run_tasks(clock, service.run(clock, &mut ()), drive);
            let mut ended = service.retire();
            // The port's buffer, and the blocks.
            assert_eq!(1 + blocks(&mut ended.retired.pool, &mark()), 1 + copies);
            drop(copying);
        });
    }
}

#[test]
fn a_returned_buffer_frees_its_credit_for_the_next_datagram() {
    with_local_network(|right| {
        let (mut service, _copying, mut lending, wire, stop) = lending(right, 4, 1);
        let clock = Box::leak(Box::new(VirtualClock::new()));
        let mut drops = Drops::default();
        let drive = async {
            arrive(&wire, LENDING, b"first");
            let first = lending.receive().await.unwrap();
            arrive(&wire, LENDING, b"dropped");
            settle().await;
            drop(first);
            settle().await;
            arrive(&wire, LENDING, b"second");
            let Received::Lent(mut second) = lending.receive().await.unwrap() else {
                panic!("lent once the first came back");
            };
            assert_eq!(second.data().unwrap(), b"second");
            drop(second);
            stop.try_send(()).ok().unwrap();
        };
        run_tasks(clock, service.run(clock, &mut drops), drive);
        assert_eq!(drops.0, [NetEvent::NotLent(NotLent::NoCredit)]);
    });
}

#[test]
fn a_pressure_copy_is_dropped_and_a_format_copy_comes_in_a_block() {
    with_local_network(|right| {
        let (mut service, _copying, mut lending, wire, stop) = lending(right, 4, 1);
        let clock = Box::leak(Box::new(VirtualClock::new()));
        let mut drops = Drops::default();
        let drive = async {
            holding(&wire, Holding::Copied(CopyReason::Pressure));
            arrive(&wire, LENDING, b"pressed");
            settle().await;
            holding(&wire, Holding::Copied(CopyReason::Format));
            arrive(&wire, LENDING, b"formed");
            let Received::Copied(copied) = lending.receive().await.unwrap() else {
                panic!("a format copy comes in a block");
            };
            assert_eq!(copied.block.octets(), b"formed");
            drop(copied.block);
            settle().await;
            stop.try_send(()).ok().unwrap();
        };
        run_tasks(clock, service.run(clock, &mut drops), drive);
        assert_eq!(drops.0, [NetEvent::PressureCopy]);
        let mut ended = service.retire();
        assert!(ended.retired.pool.loans().released());
        assert_eq!(ended.retired.pool.outstanding(), 0);
    });
}

#[test]
fn a_stop_ends_with_a_buffer_held_and_its_late_return_frees_the_loan() {
    with_local_network(|right| {
        let (mut service, _copying, mut lending, wire, stop) = lending(right, 4, 1);
        let clock = Box::leak(Box::new(VirtualClock::new()));
        let mut drops = Drops::default();
        let drive = async {
            arrive(&wire, LENDING, b"held");
            let held = lending.receive().await.unwrap();
            stop.try_send(()).ok().unwrap();
            held
        };
        // The service ends with the buffer in the application's hands.
        let (_, held) = run_tasks(clock, service.run(clock, &mut drops), drive);
        let mut ended = service.retire();
        assert_eq!(ended.retired.pool.loans().outstanding(), 1);
        assert_eq!(lent_out(&wire), 1);
        ended.retired.pool.take_home();
        assert_eq!(
            ended.retired.pool.loans().outstanding(),
            1,
            "nothing expires"
        );
        // The pool's live holder takes the late return.
        drop(held);
        assert_eq!(lent_out(&wire), 0, "the buffer is the port's again");
        ended.retired.pool.take_home();
        assert!(ended.retired.pool.loans().released());
        // The socket ends after its service.
        assert!(matches!(
            pollster_receive(&mut lending),
            Err(crate::SocketClosed)
        ));
    });
}

/// Receive once, with nothing to wait for.
fn pollster_receive<'n, B: 'n>(
    lending: &mut Lending<'n, B>,
) -> Result<Received<'n, B, SIZE, WireHeld>, crate::SocketClosed> {
    let mut receive = core::pin::pin!(lending.receive());
    let cx = &mut core::task::Context::from_waker(core::task::Waker::noop());
    match receive.as_mut().poll(cx) {
        core::task::Poll::Ready(received) => received,
        core::task::Poll::Pending => panic!("a stopped socket answers at once"),
    }
}

#[test]
fn a_late_return_reaches_the_next_service() {
    with_local_network(|right| {
        let (mut service, _copying, mut lending, wire, stop) = lending(right, 2, 0);
        let clock = Box::leak(Box::new(VirtualClock::new()));
        let mut drops = Drops::default();
        let drive = async {
            arrive(&wire, LENDING, b"held");
            let held = lending.receive().await.unwrap();
            stop.try_send(()).ok().unwrap();
            held
        };
        let (_, held) = run_tasks(clock, service.run(clock, &mut drops), drive);
        let retired = service.retire().retired;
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
        let owner = NetworkOwner::new(retired.brand, interface, retired.pool, retired.port);
        let (next_stop, stopping) = Box::leak(Box::new(StopLane::empty())).split();
        let mut next: TestPair<'_, _, BLOCKS> = Service::new(owner, MemoryPolicy::KEEP, stopping);
        // The old loan counts against the next installation's credit.
        let refused = next
            .bind_lending::<2>(LENDING, Dscp::default(), Group::shared(), lending_storage())
            .err()
            .unwrap();
        assert_eq!(
            refused.reason,
            OpenRefused::Loans(LoansRefused::Pool { room: 1 })
        );
        let drive = async {
            drop(held);
            settle().await;
            next_stop.try_send(()).ok().unwrap();
        };
        run_tasks(clock, next.run(clock, &mut drops), drive);
        let mut ended = next.retire();
        assert!(
            ended.retired.pool.loans().released(),
            "the late return came home"
        );
    });
}

#[test]
fn a_credit_the_account_cannot_hold_refuses_the_bind_and_returns_the_storage() {
    with_local_network(|right| {
        let memory = Box::leak(Box::new(BlockStorage::<SIZE, BLOCKS>::uninit()));
        let (pool, brand) = claim(right, memory);
        let mut pool = pool.plain();
        pool.loans().pool(2, 1).unwrap();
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
        let owner = NetworkOwner::new(brand, interface, pool, WirePort::default());
        let (_stop, stopping) = Box::leak(Box::new(StopLane::empty())).split();
        let mut service: TestPair<'_, _, BLOCKS> =
            Service::new(owner, MemoryPolicy::KEEP, stopping);
        let refused = service
            .bind_lending::<2>(LENDING, Dscp::default(), Group::shared(), lending_storage())
            .err()
            .unwrap();
        assert_eq!(
            refused.reason,
            OpenRefused::Loans(LoansRefused::Pool { room: 1 })
        );
        // Nothing changed: the same storage binds a credit that fits.
        assert!(
            service
                .bind_lending::<1>(LENDING, Dscp::default(), Group::shared(), refused.lanes)
                .is_ok()
        );
    });
}

#[test]
fn serving_late_loans_after_a_stop_waits_for_the_held_buffer_and_closes_the_account() {
    with_local_network(|right| {
        let (mut service, _copying, mut lending, wire, stop) = lending(right, 4, 1);
        let clock = Box::leak(Box::new(VirtualClock::new()));
        let mut drops = Drops::default();
        let drive = async {
            arrive(&wire, LENDING, b"held");
            let held = lending.receive().await.unwrap();
            stop.try_send(()).ok().unwrap();
            held
        };
        let (_, held) = run_tasks(clock, service.run(clock, &mut drops), drive);
        let mut ended = service.retire();
        assert_eq!(ended.retired.pool.loans().outstanding(), 1);
        let woken = std::sync::Arc::new(super::Woken(std::sync::atomic::AtomicBool::new(false)));
        let waker = core::task::Waker::from(woken.clone());
        let cx = &mut core::task::Context::from_waker(&waker);
        {
            let mut serving = core::pin::pin!(ended.serve_loans());
            assert!(serving.as_mut().poll(cx).is_pending(), "a loan is out");
            drop(held);
            assert!(
                woken.0.load(std::sync::atomic::Ordering::SeqCst),
                "the return wakes the server"
            );
            assert!(serving.as_mut().poll(cx).is_ready(), "the account closes");
        }
        assert!(ended.retired.pool.loans().released());
        assert_eq!(lent_out(&wire), 0);
    });
}

/// Every service event, where the test reads it while the service runs.
#[derive(Clone, Default)]
struct Tape(std::rc::Rc<core::cell::RefCell<Vec<ServiceEvent>>>);

impl EventSink<ServiceEvent> for Tape {
    fn event(&mut self, event: ServiceEvent) {
        self.0.borrow_mut().push(event);
    }
}

impl EventSink<NetEvent> for Tape {
    fn event(&mut self, _: NetEvent) {}
}

impl Tape {
    fn len(&self) -> usize {
        self.0.borrow().len()
    }

    fn since(&self, mark: usize) -> Vec<ServiceEvent> {
        self.0.borrow()[mark..].to_vec()
    }
}

#[test]
fn a_returned_buffer_is_taken_back_with_no_turn() {
    with_local_network(|right| {
        let (mut service, _copying, mut lending, wire, stop) = lending(right, 4, 1);
        let clock = Box::leak(Box::new(VirtualClock::new()));
        let tape = Tape::default();
        let mut events = tape.clone();
        let drive = async {
            arrive(&wire, LENDING, b"first");
            let first = lending.receive().await.unwrap();
            settle().await;
            let mark = tape.len();
            drop(first);
            settle().await;
            let after = tape.since(mark);
            assert!(
                after.contains(&ServiceEvent::Returned { work: false }),
                "{after:?}"
            );
            assert!(
                !after.contains(&ServiceEvent::TurnBegan),
                "a return runs no turn: {after:?}"
            );
            // Its credit is back before the next frame needs it.
            arrive(&wire, LENDING, b"second");
            let Received::Lent(second) = lending.receive().await.unwrap() else {
                panic!("lent on the returned credit");
            };
            drop(second);
            stop.try_send(()).ok().unwrap();
        };
        run_tasks(clock, service.run(clock, &mut events), drive);
        assert_eq!(lent_out(&wire), 0);
    });
}

/// A return and a frame wake the service together: the pass that takes the
/// return loses no wake of the frame's, and the frame finds the credit.
#[test]
fn a_frame_that_comes_with_a_return_is_not_lost_to_it() {
    with_local_network(|right| {
        let (mut service, _copying, mut lending, wire, stop) = lending(right, 4, 1);
        let clock = Box::leak(Box::new(VirtualClock::new()));
        let mut drops = Drops::default();
        let drive = async {
            arrive(&wire, LENDING, b"first");
            let first = lending.receive().await.unwrap();
            settle().await;
            drop(first);
            arrive(&wire, LENDING, b"second");
            let Received::Lent(second) = lending.receive().await.unwrap() else {
                panic!("lent on the returned credit");
            };
            drop(second);
            stop.try_send(()).ok().unwrap();
        };
        run_tasks(clock, service.run(clock, &mut drops), drive);
        assert!(drops.0.is_empty(), "no credit was missing: {:?}", drops.0);
    });
}

/// A run cancelled in its wait, after a pass took a return, keeps what the
/// return brought: retirement finds the account settled and every block home.
#[test]
fn a_run_cancelled_after_a_return_keeps_what_it_took() {
    with_local_network(|right| {
        let (mut service, _copying, mut lending, wire, _stop) = lending(right, 4, 1);
        let clock: VirtualClock = VirtualClock::new();
        let tape = Tape::default();
        let mut events = tape.clone();
        let cx = &mut core::task::Context::from_waker(core::task::Waker::noop());
        {
            let mut run = core::pin::pin!(service.run(&clock, &mut events));
            assert!(run.as_mut().poll(cx).is_pending());
            arrive(&wire, LENDING, b"held");
            assert!(run.as_mut().poll(cx).is_pending());
            let Some(Received::Lent(held)) = lending.try_receive() else {
                panic!("lent");
            };
            let mark = tape.len();
            drop(held);
            assert!(run.as_mut().poll(cx).is_pending());
            assert!(
                tape.since(mark)
                    .contains(&ServiceEvent::Returned { work: false })
            );
        }
        let mut ended = service.retire();
        assert_eq!(ended.retired.pool.loans().outstanding(), 0);
        assert!(ended.retired.pool.loans().released());
        assert_eq!(lent_out(&wire), 0);
        drop(lending);
        ended.retired.pool.take_home();
    });
}

mod diagnostics;

/// Its third arrival, beside the lent and the copied.
#[test]
fn a_lending_socket_hears_that_nobody_has_the_port() {
    with_local_network(|right| {
        let (mut service, _copying, mut lending, wire, stop) = lending(right, 4, 1);
        let clock = Box::leak(Box::new(VirtualClock::new()));
        let mut drops = Drops::default();
        let drive = async {
            {
                let mut state = wire.0.borrow_mut();
                let word = super::undelivered::nobody(LENDING, super::peer());
                state.incoming.push_back(word);
                state.wake();
            }
            let Received::Undelivered(word) = lending.receive().await.unwrap() else {
                panic!("nothing was received");
            };
            assert_eq!(word, super::undelivered::unreachable(super::peer()));
            stop.try_send(()).ok().unwrap();
        };
        run_tasks(clock, service.run(clock, &mut drops), drive);
        assert!(drops.0.is_empty());
    });
}

/// A dropped lending socket's lanes are the next one's while a datagram is still lent: its loan
/// counts, and nothing of it is in the lanes.
#[test]
fn a_dropped_lending_socket_s_lanes_are_the_next_one_s() {
    with_local_network(|right| {
        let (mut service, copying, mut lending, wire, _stop) = lending(right, 4, 1);
        let clock: &VirtualClock = Box::leak(Box::new(VirtualClock::new()));
        let mut drops = Drops::default();
        let turns = |run: core::pin::Pin<&mut dyn Future<Output = ()>>| {
            let cx = &mut core::task::Context::from_waker(core::task::Waker::noop());
            let mut run = run;
            for _ in 0..16 {
                assert!(run.as_mut().poll(cx).is_pending());
            }
        };
        let mut held = None;
        for round in 0..2_u8 {
            arrive(&wire, LENDING, &[round]);
            turns(core::pin::pin!(service.run(clock, &mut drops)));
            // The first is in hands as its socket goes; the second lies in the lane.
            if round == 0 {
                held = lending.try_receive();
                assert!(held.is_some());
            }
            drop(lending);
            turns(core::pin::pin!(service.run(clock, &mut drops)));
            assert!(service.take_lanes().is_none(), "they are a lending one's");
            let lanes = service.take_lending_lanes().unwrap();
            if round == 0 {
                assert_eq!(lent_out(&wire), 1, "it is still lent");
                drop(held.take());
            }
            assert_eq!(lent_out(&wire), 0);
            lending = service
                .bind_lending::<1>(LENDING, Dscp::default(), Group::shared(), lanes)
                .ok()
                .unwrap();
            assert!(lending.try_receive().is_none(), "nothing of the last one");
        }
        assert_eq!(drops.0, []);
        drop((copying, lending));
    });
}
