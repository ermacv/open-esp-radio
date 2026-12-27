//! The switchable diagnostics over lending: a refusal for want of credit
//! counts the loans out, and return servicing counts its batches and the
//! credits it restored, in a turn or in a pass of the wait.

use super::super::probe::Probe;
use super::*;
use crate::{Stage, Ticks};
use oer_protocols_network_core::PrefixLength;
use oer_protocols_network_core::{Ipv4, Mtu};

/// A lent datagram held, a second refused for credit, the first dropped in
/// a wait, a third lent on the returned credit and dropped: the counts, and
/// the core's drops.
fn credit_script<'n, Net: Brand + 'n>(
    right: NetworkClaim<Net>,
    probe: Probe,
) -> (crate::Diagnosis, Vec<NetEvent>, Vec<ServiceEvent>) {
    let (mut service, _copying, mut lending, wire, stop) =
        lending_diagnosed::<_, _>(right, 4, 1, probe.clone());
    let clock = Box::leak(Box::new(VirtualClock::new()));
    let tape = Tape::default();
    let mut events = Both(Drops::default(), tape.clone());
    let drive = async {
        arrive(&wire, LENDING, b"first");
        let first = lending.receive().await.unwrap();
        arrive(&wire, LENDING, b"no credit");
        settle().await;
        drop(first);
        settle().await;
        arrive(&wire, LENDING, b"second");
        let Received::Lent(second) = lending.receive().await.unwrap() else {
            panic!("lent once the first came back");
        };
        drop(second);
        settle().await;
        stop.try_send(()).ok().unwrap();
    };
    run_tasks(clock, service.run(clock, &mut events), drive);
    let mut ended = service.retire();
    ended.collect();
    assert_eq!(lent_out(&wire), 0);
    let tape = tape.0.borrow().clone();
    (probe.total(), events.0.0, tape)
}

/// The core's drops and the service's events, apart.
struct Both(Drops, Tape);

impl EventSink<NetEvent> for Both {
    fn event(&mut self, event: NetEvent) {
        self.0.event(event);
    }
}

impl EventSink<ServiceEvent> for Both {
    fn event(&mut self, event: ServiceEvent) {
        self.1.event(event);
    }
}

#[test]
fn a_refusal_for_credit_counts_the_loans_then_out() {
    with_local_network(|right| {
        let (total, drops, _) = credit_script(right, Probe::on());
        assert_eq!(drops, [NetEvent::NotLent(NotLent::NoCredit)]);
        assert_eq!(total.no_credit, 1);
        assert_eq!(total.no_credit_loans, 1, "the socket's one credit was out");
    });
}

#[test]
fn return_servicing_counts_its_batches_and_the_credits_it_restored() {
    with_local_network(|right| {
        let probe = Probe::on();
        let (total, _, tape) = credit_script(right, probe.clone());
        let waiting = tape
            .iter()
            .filter(|event| matches!(event, ServiceEvent::Returned { .. }))
            .count();
        assert_eq!(waiting, 2, "each drop was taken back by a pass of the wait");
        assert_eq!(total.return_batches, 2);
        assert_eq!(total.credits_restored, 2, "both lent buffers' loans");
        assert_eq!(total.blocks_returned, 0, "no block came by a return");
        // A pass reads the clock around its return servicing.
        assert_eq!(total.ticks(Stage::Waiting), Ticks::new(2));
        assert_eq!(
            probe.0.borrow().clock,
            6 * u64::from(total.turns) + 2 * 2,
            "six reads a turn, two a pass with returns"
        );
    });
}

#[test]
fn off_lending_diagnostics_count_nothing_and_change_nothing() {
    let probe = Probe::default();
    let off = with_local_network(|right| credit_script(right, probe.clone()));
    let probed = probe.0.borrow();
    assert!(probed.asked > 0);
    assert_eq!((probed.clock, probed.adds), (0, 0));
    let on = with_local_network(|right| credit_script(right, Probe::on()));
    assert_eq!(on.1, off.1, "the same drops");
    assert_eq!(on.2, off.2, "the same turns, passes and returns");
}

/// The loan of an earlier service's socket counts when it comes back, while that
/// socket itself is still held.
#[test]
fn a_late_loan_counts_though_its_socket_is_held() {
    with_local_network(|right| {
        let (mut service, _copying, mut lending, wire, stop) = lending(right, 2, 0);
        let clock = Box::leak(Box::new(VirtualClock::new()));
        let drive = async {
            arrive(&wire, LENDING, b"held");
            let held = lending.receive().await.unwrap();
            stop.try_send(()).ok().unwrap();
            held
        };
        let (_, held) = run_tasks(clock, service.run(clock, &mut Drops::default()), drive);
        let mut ended = service.retire();
        let late = ended.sockets.each_mut().map(Option::take);
        let retired = ended.retired;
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
        let (stop, stopping) = Box::leak(Box::new(StopLane::empty())).split();
        let probe = Probe::on();
        let next: TestPair<'_, _, BLOCKS> = Service::new(owner, MemoryPolicy::KEEP, stopping);
        let mut next = next.with_diagnostics(probe.clone());
        for late in late.into_iter().flatten() {
            next.adopt(late).ok().unwrap();
        }
        let drive = async {
            settle().await;
            drop(held);
            settle().await;
            stop.try_send(()).ok().unwrap();
        };
        run_tasks(clock, next.run(clock, &mut Drops::default()), drive);
        let total = probe.total();
        assert_eq!((total.return_batches, total.credits_restored), (1, 1));
        drop(lending);
    });
}
