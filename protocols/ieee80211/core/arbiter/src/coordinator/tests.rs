use oer_protocols_ieee80211_wire::channel::{Channel, ChannelWidth};
use oer_protocols_ieee80211_wire::tsf::TimeUnits;
use std::vec::Vec;

use super::*;
use crate::tests::{Ours, on};

const BEACONS: BeaconInterval = BeaconInterval::new(TimeUnits::new(100)).unwrap();
/// [`BEACONS`] as a span.
const INTERVAL: Duration = Duration::from_micros(102_400);
const FIRST_TBTT: u64 = 1_000_000;

fn ghz2_4(number: u8) -> Ours {
    on(Channel::ghz2_4(number, ChannelWidth::Mhz20).unwrap())
}

fn ghz5(number: u8) -> Ours {
    on(Channel::ghz5(number, ChannelWidth::Mhz20).unwrap())
}

const fn at(micros: u64) -> Instant {
    Instant::from_micros(micros)
}

fn schedule(channel: Ours) -> ApSchedule<Ours> {
    ApSchedule {
        channel,
        next_tbtt: at(FIRST_TBTT),
        beacon_interval: BEACONS,
    }
}

fn actions(actions: Option<CoordinatorAction<Ours>>) -> Vec<CoordinatorAction<Ours>> {
    actions.into_iter().collect()
}

/// A coordinator whose access point runs beside a station on `channel`.
fn running(policy: ApFollowPolicy, channel: Ours) -> ChannelCoordinator<Ours> {
    let mut coordinator = ChannelCoordinator::new(policy);
    // Wanted before the station connects, the access point waits for the
    // upstream's channel.
    assert!(
        coordinator
            .want_access_point(channel)
            .into_iter()
            .next()
            .is_none()
    );
    assert_eq!(
        actions(coordinator.station_connected(channel)),
        [CoordinatorAction::StartAccessPoint { channel }]
    );
    coordinator.access_point_running(schedule(channel));
    coordinator
}

#[test]
fn the_access_point_announces_the_upstream_s_move_in_the_beacons_that_fit_before_it() {
    let mut coordinator = running(ApFollowPolicy::DEFAULT, ghz2_4(6));
    // The upstream moves two and a half of our intervals after our next
    // TBTT: three of our beacons go out before it.
    let switch_at = at(FIRST_TBTT + 2 * INTERVAL.as_micros() + INTERVAL.as_micros() / 2);
    assert_eq!(
        actions(coordinator.upstream_switch_announced(
            at(0),
            ghz2_4(11),
            ChannelSwitchMode::Continue,
            switch_at
        )),
        [CoordinatorAction::Switch {
            target: ghz2_4(11),
            mode: ChannelSwitchMode::Continue,
            at: switch_at,
        }]
    );
    assert!(
        coordinator
            .port_moved(ghz2_4(11))
            .into_iter()
            .next()
            .is_none()
    );
}

#[test]
fn a_move_before_the_access_point_s_next_beacon_stops_its_peers_for_one_beacon() {
    let mut coordinator = running(ApFollowPolicy::DEFAULT, ghz2_4(6));
    assert_eq!(
        actions(coordinator.upstream_switch_announced(
            at(0),
            ghz2_4(1),
            ChannelSwitchMode::Continue,
            at(FIRST_TBTT - 1)
        )),
        [CoordinatorAction::Switch {
            target: ghz2_4(1),
            mode: ChannelSwitchMode::StopTransmitting,
            at: at(FIRST_TBTT + INTERVAL.as_micros()),
        }]
    );
}

#[test]
fn a_station_alone_on_the_port_moves_with_the_upstream() {
    let mut coordinator = ChannelCoordinator::new(ApFollowPolicy::DEFAULT);
    assert!(
        coordinator
            .station_connected(ghz2_4(6))
            .into_iter()
            .next()
            .is_none()
    );
    let switch_at = at(5_000_000);
    assert_eq!(
        actions(coordinator.upstream_switch_announced(
            at(0),
            ghz2_4(11),
            ChannelSwitchMode::Continue,
            switch_at
        )),
        [CoordinatorAction::Retune {
            channel: ghz2_4(11),
            at: switch_at,
        }]
    );
}

/// An access point that stops before the move that it announced leaves the port to go with the upstream,
/// and starts there as its owner wants it again.
#[test]
fn an_access_point_that_stops_before_its_move_leaves_the_port_to_the_upstream() {
    let mut coordinator = running(ApFollowPolicy::DEFAULT, ghz2_4(6));
    let switch_at = at(3_000_000);
    let mode = ChannelSwitchMode::Continue;
    let told = coordinator.upstream_switch_announced(at(0), ghz2_4(11), mode, switch_at);
    assert!(matches!(told, Some(CoordinatorAction::Switch { .. })));
    assert_eq!(
        actions(coordinator.access_point_stopped()),
        [CoordinatorAction::Retune {
            channel: ghz2_4(11),
            at: switch_at,
        }]
    );
    assert_eq!(actions(coordinator.port_moved(ghz2_4(11))), []);
    assert_eq!(
        actions(coordinator.want_access_point(ghz2_4(1))),
        [CoordinatorAction::StartAccessPoint {
            channel: ghz2_4(11)
        }]
    );
}

/// A link does not outlive its band: the station leaves, and the port and the access point stay where
/// they are.
#[test]
fn an_upstream_that_moves_to_another_band_is_left() {
    let left = [CoordinatorAction::LeaveUpstream(LeaveReason::AnotherBand)];
    for (from, to) in [(ghz2_4(6), ghz5(36)), (ghz5(36), ghz2_4(6))] {
        let mut alone = ChannelCoordinator::new(ApFollowPolicy::DEFAULT);
        let _ = alone.station_connected(from);
        for mut coordinator in [alone, running(ApFollowPolicy::DEFAULT, from)] {
            let runs = coordinator.schedule();
            let mode = ChannelSwitchMode::Continue;
            let told = coordinator.upstream_switch_announced(at(0), to, mode, at(3_000_000));
            assert_eq!(actions(told), left);
            assert_eq!(coordinator.schedule(), runs);
        }
    }
}

#[test]
fn the_loss_policy_is_due_its_after_past_the_loss_only_while_the_access_point_runs() {
    let policy = UpstreamLossPolicy::DEFAULT;
    let mut coordinator = running(ApFollowPolicy::DEFAULT, ghz2_4(6));
    // Connected: nothing is due.
    assert_eq!(coordinator.upstream_loss_due(policy), None);
    let lost = at(FIRST_TBTT + 7);
    coordinator.upstream_lost(lost);
    assert_eq!(
        coordinator.upstream_loss_due(policy),
        lost.checked_add(Duration::from_secs(30))
    );
    // Joined again: the policy no longer runs.
    let joined = actions(coordinator.station_connected(ghz2_4(6)));
    assert!(joined.is_empty());
    assert_eq!(coordinator.upstream_loss_due(policy), None);
}

#[test]
fn a_rescan_that_finds_no_upstream_restarts_the_access_point_on_its_channel_and_counts_again() {
    let policy = UpstreamLossPolicy::DEFAULT;
    let mut coordinator = running(ApFollowPolicy::DEFAULT, ghz2_4(6));
    coordinator.upstream_lost(at(FIRST_TBTT));
    assert_eq!(
        actions(
            coordinator.upstream_rescan(at(FIRST_TBTT + 30_000_000), UpstreamLossPolicy::DEFAULT)
        ),
        [CoordinatorAction::StopAccessPoint]
    );
    // The station scans alone: nothing is due meanwhile.
    assert_eq!(coordinator.upstream_loss_due(policy), None);
    assert!(
        coordinator
            .upstream_rescan(at(FIRST_TBTT + 30_000_000), UpstreamLossPolicy::DEFAULT)
            .into_iter()
            .next()
            .is_none()
    );
    let failed = at(FIRST_TBTT + 31_000_000);
    assert_eq!(
        actions(coordinator.station_without_link(failed)),
        [CoordinatorAction::Retune {
            channel: ghz2_4(6),
            at: failed,
        }]
    );
    // The way back waits for the access point to be gone.
    assert!(actions(coordinator.port_moved(ghz2_4(6))).is_empty());
    assert_eq!(
        actions(coordinator.access_point_stopped()),
        [CoordinatorAction::Retune {
            channel: ghz2_4(6),
            at: failed,
        }]
    );
    assert!(actions(coordinator.port_moved(ghz2_4(11))).is_empty());
    assert_eq!(
        actions(coordinator.port_moved(ghz2_4(6))),
        [CoordinatorAction::StartAccessPoint { channel: ghz2_4(6) }]
    );
    assert!(actions(coordinator.port_moved(ghz2_4(6))).is_empty());
    // Not due before the access point runs again, then `after` past the
    // failed scan.
    assert_eq!(coordinator.upstream_loss_due(policy), None);
    coordinator.access_point_running(schedule(ghz2_4(6)));
    assert_eq!(
        coordinator.upstream_loss_due(policy),
        failed.checked_add(policy.after)
    );
}

#[test]
fn a_rescan_that_joins_the_upstream_starts_the_access_point_on_its_new_channel() {
    let mut coordinator = running(ApFollowPolicy::DEFAULT, ghz2_4(6));
    coordinator.upstream_lost(at(FIRST_TBTT));
    assert_eq!(
        actions(
            coordinator.upstream_rescan(at(FIRST_TBTT + 30_000_000), UpstreamLossPolicy::DEFAULT)
        ),
        [CoordinatorAction::StopAccessPoint]
    );
    // It starts once it stopped.
    assert!(actions(coordinator.station_connected(ghz2_4(11))).is_empty());
    assert_eq!(
        actions(coordinator.access_point_stopped()),
        [CoordinatorAction::StartAccessPoint {
            channel: ghz2_4(11)
        }]
    );
    assert_eq!(
        coordinator.upstream_loss_due(UpstreamLossPolicy::DEFAULT),
        None
    );
    // No rescan-failure path is left to take.
    assert!(
        coordinator
            .station_without_link(at(FIRST_TBTT))
            .into_iter()
            .next()
            .is_none()
    );
}

#[test]
fn every_nonzero_follow_count_reaches_a_join_elsewhere_unchanged() {
    for beacons in 1..=u8::MAX {
        let count = NonZeroU8::new(beacons).unwrap();
        let policy = ApFollowPolicy {
            announce_count: count,
            ..ApFollowPolicy::DEFAULT
        };
        let coordinator = running(policy, ghz2_4(6));
        assert_eq!(
            coordinator.station_joining_away(at(FIRST_TBTT)),
            JoinAway::Follow { count }
        );
    }
}

#[test]
fn a_switch_that_was_told_too_late_is_told_anew_behind_one_beacon() {
    let mut coordinator = running(ApFollowPolicy::DEFAULT, ghz2_4(6));
    let told = |coordinator: &mut ChannelCoordinator<Ours>, now| {
        actions(coordinator.upstream_leaves(at(now)))
    };
    let first = coordinator.upstream_switch_announced(
        at(0),
        ghz2_4(11),
        ChannelSwitchMode::Continue,
        at(FIRST_TBTT + 1),
    );
    assert_eq!(actions(first).len(), 1);
    assert!(told(&mut coordinator, FIRST_TBTT).is_empty());
    coordinator.switch_was_late();
    assert_eq!(
        told(&mut coordinator, FIRST_TBTT + 1),
        [CoordinatorAction::Switch {
            target: ghz2_4(11),
            mode: ChannelSwitchMode::StopTransmitting,
            at: at(FIRST_TBTT + 2 * INTERVAL.as_micros()),
        }]
    );
}

/// The port is on its way back to the access point's own channel as the upstream says that it goes elsewhere: nothing
/// starts where the port only passes, for the clients there would not be told that it goes. It starts where the port stays.
#[test]
fn an_access_point_does_not_start_where_the_port_only_passes() {
    let mut coordinator = running(ApFollowPolicy::DEFAULT, ghz2_4(6));
    assert!(coordinator.stop_access_point());
    let now = Instant::from_micros(0);
    let _way = coordinator.station_without_link(now);
    assert!(coordinator.station_connected(ghz2_4(1)).is_none());
    let home = coordinator.access_point_stopped();
    assert!(
        matches!(home, Some(CoordinatorAction::Retune { channel, .. }) if channel == ghz2_4(6))
    );
    let at = Instant::from_micros(1_000);
    let goes =
        coordinator.upstream_switch_announced(now, ghz2_4(11), ChannelSwitchMode::Continue, at);
    assert!(
        matches!(goes, Some(CoordinatorAction::Retune { channel, .. }) if channel == ghz2_4(11))
    );
    assert!(coordinator.port_moved(ghz2_4(6)).is_none());
    assert!(matches!(
        coordinator.port_moved(ghz2_4(11)),
        Some(CoordinatorAction::StartAccessPoint { channel }) if channel == ghz2_4(11)
    ));
}
