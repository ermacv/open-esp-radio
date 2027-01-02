//! The arbiter over a radio that the test plays: each case one property. [`walk`] holds what holds in
//! every order.

use super::*;
use crate::coordinator::ApFollowPolicy;
use core::num::NonZeroU8;
use oer_protocols_ieee80211_contracts_lower_mac::ReceiveRule;
use oer_protocols_ieee80211_contracts_lower_mac::Width;
use oer_protocols_ieee80211_contracts_lower_mac::{
    ArbiterPool, Channel, ChannelWidth, LowerMacCapabilities, RateSupport,
};
use oer_protocols_ieee80211_wire::ampdu::PsduOctets;
use oer_protocols_ieee80211_wire::channel::Band;
use oer_protocols_ieee80211_wire::phy::{HE_SU_MAX_TXTIME, HeMcs, HtMcs, LegacyRate, PhyRate};
use oer_protocols_ieee80211_wire::tsf::TimeUnits;
use oer_protocols_radio_contracts_installation::{Mint, branded};
use std::boxed::Box;
use std::vec::Vec;

mod walk;

/// The access point's beacon interval: 100 time units, 102.4 ms.
const BEACONS: BeaconInterval = BeaconInterval::new(TimeUnits::new(100)).unwrap();

/// `after` milliseconds after the TBTT `n` of the access point [`running`]
/// starts, whose first is at 50 ms.
fn tbtt(n: u64, after: u64) -> Instant {
    Instant::from_micros(50_000 + n * 102_400 + after * 1_000)
}

fn installed<R>(body: impl for<'id> FnOnce(Mint<'id, ArbiterPool>) -> R) -> R {
    let future = core::pin::pin!(branded::<ArbiterPool, _>(async |mint, _grant| (
        (),
        body(mint)
    )));
    let mut cx = core::task::Context::from_waker(core::task::Waker::noop());
    match core::future::Future::poll(future, &mut cx) {
        core::task::Poll::Ready(value) => value,
        core::task::Poll::Pending => panic!("this fixture performs no async operation"),
    }
}

/// A 2.4 and 5 GHz backend.
#[derive(Debug, Eq, PartialEq)]
pub(super) struct Caps;

impl Ieee80211Capabilities for Caps {
    const CAPS: LowerMacCapabilities = LowerMacCapabilities {
        bands: Band::Ghz2_4.set().union(Band::Ghz5.set()),
        formats: oer_protocols_ieee80211_contracts_lower_mac::FormatWidths {
            non_ht: Width::Mhz20.set(),
            ht: Width::Mhz20.set().union(Width::Mhz40.set()),
            he: Width::Mhz20.set(),
        },
        rates: RateSupport {
            dsss_cck: oer_protocols_ieee80211_contracts_lower_mac::Support::Supported,
            ofdm: oer_protocols_ieee80211_contracts_lower_mac::Support::Supported,
            ht_max_mcs: HtMcs::new(7),
            ht_short_guard: Width::Mhz20.set().union(Width::Mhz40.set()),
            he_max_mcs: HeMcs::new(9),

            he_dcm: oer_protocols_ieee80211_contracts_lower_mac::Support::Unsupported,
            he_ldpc: oer_protocols_ieee80211_contracts_lower_mac::Support::Unsupported,
            spatial_streams: oer_protocols_ieee80211_wire::phy::SpatialStreams::ONE,
        },
        ampdu: oer_protocols_ieee80211_contracts_lower_mac::AmpduCapabilities::NONE,
        max_mpdu_length: oer_protocols_ieee80211_contracts_lower_mac::MpduOctets::constant::<2304>(
        ),
        station_receive_filters: ReceiveRule::BSS_MEMBER,
        access_point_receive_filters: ReceiveRule::BSS_MEMBER,
        rx_block_ack_max_tid: oer_protocols_ieee80211_wire::qos::Tid::constant::<7>(),
        rx_block_ack_max_window: Some(
            oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::constant::<64>(),
        ),
        rx_amsdu_in_ampdu: true,
        edca_max_aifsn: oer_portable_values_bounded::bits::U8::constant::<15>(),
        edca_max_cw_exponent: oer_portable_values_bounded::bits::U8::constant::<10>(),
        edca_max_txop_limit: oer_protocols_ieee80211_wire::extensions::wmm::TxopLimit::new(
            u16::MAX,
        ),
    };
}

/// The channels of an instance with both roles.
pub(super) type Ours = BssChannel<Caps>;

type TestArbiter<'id> = Arbiter<'id, Ours>;

fn channel(number: u8) -> Ours {
    wide(number, ChannelWidth::Mhz20)
}

fn wide(number: u8, width: ChannelWidth) -> Ours {
    on(Channel::ghz2_4(number, width).unwrap())
}

/// `channel` of an instance with both roles.
pub(super) fn on(channel: Channel) -> Ours {
    oer_protocols_ieee80211_testing_model::channels::bss_channel(
        &oer_protocols_radio_regulatory::TEST_DOMAIN,
        channel,
    )
    .unwrap()
}

fn at(millis: u32) -> Instant {
    Instant::from_micros(u64::from(millis) * 1000)
}

const fn ms(millis: u32) -> Duration {
    Duration::from_millis(millis)
}

/// Absences 2 ms behind the target time, of 20 ms at the most, each way of them 2 ms and 1 ms for the
/// air; ordered 1 ms ahead.
const POLICY: ArbiterPolicy = ArbiterPolicy {
    absence: ms(20),
    quiet: ms(1),
    retune: ms(2),
    lead: ms(1),
    ..ArbiterPolicy::DEFAULT
};

type Action<'id> = ArbiterAction<'id, Ours>;

/// An arbiter whose radio runs on channel 1, and the station's places.
fn alone<'id>(
    mint: Mint<'id, ArbiterPool>,
) -> (
    &'id mut TestArbiter<'id>,
    LeasePlace<'id>,
    AbsencePlace<'id>,
) {
    with(mint, POLICY)
}

fn with<'id>(
    mint: Mint<'id, ArbiterPool>,
    policy: ArbiterPolicy,
) -> (
    &'id mut TestArbiter<'id>,
    LeasePlace<'id>,
    AbsencePlace<'id>,
) {
    let room = Box::leak(Box::new(MaybeUninit::uninit()));
    let (arbiter, places) =
        Arbiter::place(room, policy.beside(BEACONS).unwrap(), mint.into_pools());
    arbiter.begins(channel(1));
    (arbiter, places.lease, places.absence)
}

fn runs(arbiter: &mut TestArbiter<'_>, on: u8) {
    assert_eq!(arbiter.channel(), Some(channel(on)));
    arbiter.access_point(AccessPointFact::Running { next_tbtt: at(50) });
}

/// Every action at `now`.
fn actions<'id>(arbiter: &mut TestArbiter<'id>, now: Instant) -> Vec<Action<'id>> {
    core::iter::from_fn(|| arbiter.poll_action(now)).collect()
}

/// The only one.
fn one<'id>(arbiter: &mut TestArbiter<'id>, now: Instant) -> Action<'id> {
    let mut all = actions(arbiter, now);
    assert_eq!(all.len(), 1, "{all:?}");
    all.pop().unwrap()
}

fn moves(arbiter: &mut TestArbiter<'_>, now: Instant) -> MoveOrder<Ours> {
    match one(arbiter, now) {
        ArbiterAction::Move(order) => order,
        other => panic!("a move: {other:?}"),
    }
}

fn visits<'id>(
    arbiter: &mut TestArbiter<'id>,
    now: Instant,
    (number, dwell): (u8, u32),
    place: LeasePlace<'id>,
) -> Visit<'id, Ours> {
    arbiter
        .visit(now, channel(number), ms(dwell), place)
        .expect("the radio runs")
}

fn joins<'id>(
    arbiter: &mut TestArbiter<'id>,
    now: Instant,
    number: u8,
    place: LeasePlace<'id>,
) -> Stay<'id> {
    arbiter
        .join(now, channel(number), place)
        .expect("it may join there")
}

fn goes<'id>(
    arbiter: &mut TestArbiter<'id>,
    now: Instant,
    (number, dwell): (u8, u32),
    home: &Stay<'id>,
    place: AbsencePlace<'id>,
) -> Absence<'id> {
    arbiter
        .absence(now, channel(number), ms(dwell), home, place)
        .expect("the stay runs")
}

/// A station that connected on channel 1, where the port is: its lease and its absence's place.
fn connected<'id>(
    mint: Mint<'id, ArbiterPool>,
) -> (&'id mut TestArbiter<'id>, Stay<'id>, AbsencePlace<'id>) {
    let (arbiter, place, absence) = alone(mint);
    let home = joins(arbiter, at(0), 1, place);
    assert!(matches!(
        one(arbiter, at(0)),
        ArbiterAction::Station(StationNotice::LeaseStarted)
    ));
    arbiter.upstream(at(0), UpstreamFact::Connected(channel(1)));
    assert!(actions(arbiter, at(0)).is_empty());
    (arbiter, home, absence)
}

fn switches(target: u8, at: Instant) -> AccessPointCommand<Ours> {
    AccessPointCommand::Switch {
        target: channel(target),
        mode: ChannelSwitchMode::Continue,
        at,
    }
}

/// Alone the port goes to stay: ahead of the start by the lead, the lease starts as it is there, and
/// behind its end the port is where it was. On the channel of the port nothing moves.
#[test]
fn a_station_alone_has_the_port_where_it_scans() {
    installed(|mint| {
        let (arbiter, place, _) = alone(mint);
        let here = visits(arbiter, at(0), (1, 10), place);
        let started = one(arbiter, at(0));
        assert!(matches!(
            started,
            ArbiterAction::Station(StationNotice::LeaseStarted)
        ));
        assert_eq!(here.back(), None);
        assert_eq!(arbiter.poll_deadline(), Some(at(13)));
        let ArbiterAction::Station(StationNotice::LeaseEnded(place)) = one(arbiter, at(13)) else {
            panic!("it is over");
        };

        let there = visits(arbiter, at(13), (6, 10), place);
        let order = moves(arbiter, at(13));
        assert_eq!(
            order,
            MoveOrder::Home {
                to: channel(6),
                from: at(13)
            }
        );
        assert_eq!(arbiter.poll_deadline(), None, "its end is waited for");
        assert!(actions(arbiter, at(100)).is_empty());
        arbiter.moved(MoveDone::Moved);
        assert_eq!(arbiter.channel(), Some(channel(6)));
        assert!(matches!(
            one(arbiter, at(15)),
            ArbiterAction::Station(StationNotice::LeaseStarted)
        ));
        arbiter.visited(there);
        assert!(matches!(
            one(arbiter, at(16)),
            ArbiterAction::Station(StationNotice::LeaseEnded(_))
        ));
        assert_eq!(arbiter.channel(), Some(channel(6)));
    });
}

/// The radio sleeps at once, by the one place of the station's absence, and the place comes home with the instant at which
/// the gate was open again. Nothing else is asked of the radio meanwhile, and a stay that is given back in the middle ends
/// behind it.
#[test]
fn a_sleep_has_the_absence_s_place_and_ends_as_the_radio_woke() {
    installed(|mint| {
        let (arbiter, home, place) = connected(mint);
        let Err((InTheWay::TooShort, place)) = arbiter.sleep(at(1), at(2), &home, place) else {
            panic!("there is no time for its way");
        };
        arbiter.sleep(at(1), at(100), &home, place).unwrap();
        let MoveOrder::Sleep { from, latest, back } = moves(arbiter, at(1)) else {
            panic!("it goes at once");
        };
        assert_eq!((from, back), (at(1), at(100)));
        assert!(latest < back);
        assert_eq!(arbiter.poll_deadline(), None, "its end is waited for");
        arbiter.upstream(
            at(40),
            UpstreamFact::Widened(wide(1, ChannelWidth::Mhz40Above)),
        );
        assert!(actions(arbiter, at(40)).is_empty());
        arbiter.woke(at(41));
        let mut all = actions(arbiter, at(41));
        let Some(ArbiterAction::Move(MoveOrder::Widens { .. })) = all.pop() else {
            panic!("what waited for it goes: {all:?}");
        };
        let Some(ArbiterAction::Station(StationNotice::SleepEnded(end, place))) = all.pop() else {
            panic!("its end is told first");
        };
        assert_eq!(end, SleepEnd::Slept { open: at(41) });
        let Err((InTheWay::Move, place)) = arbiter.sleep(at(41), at(100), &home, place) else {
            panic!("the radio is on its way");
        };
        arbiter.moved(MoveDone::Moved);
        let _moved = actions(arbiter, at(42));

        arbiter.sleep(at(42), at(200), &home, place).unwrap();
        assert!(matches!(moves(arbiter, at(42)), MoveOrder::Sleep { .. }));
        arbiter.leave(home);
        assert!(actions(arbiter, at(50)).is_empty());
        arbiter.moved(MoveDone::NotBegun);
        let all = actions(arbiter, at(51));
        assert!(
            matches!(
                &all[..],
                [
                    ArbiterAction::Station(StationNotice::SleepEnded(SleepEnd::NotBegun, _)),
                    ArbiterAction::Station(StationNotice::LeaseEnded(_))
                ]
            ),
            "{all:?}"
        );
    });
}

/// No sleep beside an access point of ours, nor beside one that is on its way.
#[test]
fn no_sleep_beside_an_access_point() {
    installed(|mint| {
        let (arbiter, home, mut place) = connected(mint);
        arbiter.want_access_point(at(1), channel(1));
        for runs_yet in [false, true] {
            if runs_yet {
                let _start = actions(arbiter, at(2));
                runs(arbiter, 1);
            }
            let asked = arbiter.sleep(at(3), at(100), &home, place);
            let Err((InTheWay::AccessPoint, back)) = asked else {
                panic!("its clients send as they like: {asked:?}");
            };
            place = back;
        }
    });
}

/// A 20 MHz channel is on the 40 MHz one of the same primary, and not the other way.
#[test]
fn a_wider_channel_of_the_same_primary_needs_no_move() {
    installed(|mint| {
        let (arbiter, place, _) = alone(mint);
        let forty = wide(1, ChannelWidth::Mhz40Above);
        let home = arbiter.join(at(0), forty, place).unwrap();
        assert!(matches!(moves(arbiter, at(0)), MoveOrder::Home { .. }));
        arbiter.moved(MoveDone::Moved);
        let _told = actions(arbiter, at(1));
        arbiter.leave(home);
        let ArbiterAction::Station(StationNotice::LeaseEnded(place)) = one(arbiter, at(2)) else {
            panic!("it is over");
        };
        let _here = visits(arbiter, at(2), (1, 10), place);
        assert!(matches!(
            one(arbiter, at(2)),
            ArbiterAction::Station(StationNotice::LeaseStarted)
        ));
    });
}

/// Beside an access point a scan elsewhere is an absence behind a target time, with its times in one
/// order. It starts as it is ordered, and nothing but its time ends it.
#[test]
fn beside_an_access_point_a_scan_is_an_absence_behind_its_beacon() {
    installed(|mint| {
        let (arbiter, place, _) = alone(mint);
        runs(arbiter, 1);
        let there = visits(arbiter, at(0), (6, 10), place);
        assert_eq!(there.back(), Some(at(65)));
        assert_eq!(there.access_point(), Some(channel(1)));
        assert_eq!(arbiter.poll_deadline(), Some(at(51)));
        assert!(actions(arbiter, at(50)).is_empty());
        let mut all = actions(arbiter, at(51));
        assert!(matches!(
            all.pop(),
            Some(ArbiterAction::Station(StationNotice::LeaseStarted))
        ));
        let Some(ArbiterAction::Move(order)) = all.pop() else {
            panic!("it is ordered");
        };
        assert_eq!(
            order,
            MoveOrder::Absence {
                to: channel(6),
                from: at(52),
                latest: at(57),
                back: at(65)
            }
        );
        arbiter.visited(there);
        assert!(actions(arbiter, at(60)).is_empty(), "it ends by its time");
        arbiter.moved(MoveDone::Moved);
        assert!(matches!(
            one(arbiter, at(67)),
            ArbiterAction::Station(StationNotice::LeaseEnded(_))
        ));
        assert_eq!(arbiter.channel(), Some(channel(1)));
    });
}

/// Each channel is heard at every phase of the interval but our own beacon's, whatever the number of
/// channels: an absence a channel a round, and in ten rounds the listening of each lies behind the last
/// one's without a gap. None is out as our next beacon is due.
#[test]
fn the_absences_step_over_the_interval_for_each_channel() {
    const ROUNDS: usize = 10;
    for channels in 1..=12_u8 {
        installed(|mint| {
            let (arbiter, mut place, _) = alone(mint);
            runs(arbiter, 1);
            let mut heard = std::vec![Vec::new(); usize::from(channels)];
            let mut now = at(0);
            for _ in 0..ROUNDS {
                for (number, heard) in (2..).zip(&mut heard) {
                    let there = visits(arbiter, now, (number, 10), place);
                    let phase = |at: Instant| (at.as_micros() - 50_000) % 102_400;
                    // It is ordered 1 ms ahead, and the way home takes 3 ms.
                    let from = phase(arbiter.poll_deadline().unwrap()) + 1_000;
                    let back = phase(there.back().unwrap());
                    let home = back + 3_000;
                    assert!(from < back && back < home, "home before our next beacon");
                    // Behind the way there, 3 ms.
                    heard.push((from + 3_000, back));
                    now = there.back().unwrap().saturating_add(ms(3));
                    arbiter.visited(there);
                    let ArbiterAction::Station(StationNotice::LeaseCancelled(_, back)) =
                        one(arbiter, now)
                    else {
                        panic!("it did not begin");
                    };
                    place = back;
                }
            }
            for mut heard in heard {
                heard.sort_unstable();
                let mut until = heard[0].1;
                for (from, back) in &heard {
                    assert!(*from <= until, "{channels} channels, a gap: {heard:?}");
                    until = until.max(*back);
                }
                // From the guard and the way there on, to the way home before our beacon.
                assert_eq!((heard[0].0, until), (5_000, 102_400 - 5_000));
            }
        });
    }
}

/// Every end of a move leaves the arbiter at work: a move that did not begin cancels its lease, and
/// the next one is ordered as the first.
#[test]
fn a_move_that_did_not_begin_cancels_its_lease_alone() {
    for beside in [false, true] {
        installed(|mint| {
            let (arbiter, mut place, _) = alone(mint);
            if beside {
                runs(arbiter, 1);
            }
            for round in 0..3 {
                let _there = visits(arbiter, at(round * 200), (6, 10), place);
                let due = arbiter.poll_deadline().unwrap();
                let all = actions(arbiter, due);
                assert!(
                    all.iter()
                        .any(|action| matches!(action, ArbiterAction::Move(_)))
                );
                arbiter.moved(MoveDone::NotBegun);
                let ArbiterAction::Station(StationNotice::LeaseCancelled(
                    CancelReason::NotMoved,
                    back,
                )) = one(arbiter, due)
                else {
                    panic!("it is off");
                };
                place = back;
                assert_eq!(arbiter.channel(), Some(channel(1)));
            }
        });
    }
}

/// The station's absence goes behind its word to its access point, comes home to the channel of its
/// lease, and leaves the lease as it is.
#[test]
fn a_connected_station_goes_away_once_it_is_ready() {
    installed(|mint| {
        let (arbiter, home, place) = connected(mint);
        let there = goes(arbiter, at(0), (6, 10), &home, place);
        assert_eq!(there.from(), at(10));
        assert_eq!(
            arbiter.poll_deadline(),
            Some(at(10)),
            "its word is waited for"
        );
        assert!(actions(arbiter, at(9)).is_empty());
        arbiter.ready(&there);
        assert_eq!(arbiter.poll_deadline(), Some(at(9)));
        assert!(matches!(
            &actions(arbiter, at(9))[..],
            [
                ArbiterAction::Move(MoveOrder::Absence { .. }),
                ArbiterAction::Station(StationNotice::AbsenceStarted)
            ]
        ));
        arbiter.moved(MoveDone::Moved);
        let ArbiterAction::Station(StationNotice::AbsenceEnded(place)) = one(arbiter, at(26))
        else {
            panic!("it is home");
        };
        // One whose access point did not hear it does not go.
        let _silent = goes(arbiter, at(30), (6, 10), &home, place);
        assert!(matches!(
            one(arbiter, at(40)),
            ArbiterAction::Station(StationNotice::AbsenceCancelled(CancelReason::NotReady, _))
        ));
        assert!(actions(arbiter, at(41)).is_empty());
    });
}

/// The home of an absence is where the port stands: behind a switch that was followed it is the new
/// channel. A stay goes along.
#[test]
fn an_absence_behind_a_switch_comes_home_to_the_new_channel() {
    installed(|mint| {
        let (arbiter, home, place) = connected(mint);
        let waits = goes(arbiter, at(0), (11, 10), &home, place);
        arbiter.ready(&waits);
        arbiter.upstream(
            at(1),
            UpstreamFact::SwitchAnnounced {
                target: channel(6),
                mode: ChannelSwitchMode::Continue,
                at: at(100),
            },
        );
        let ArbiterAction::Station(StationNotice::AbsenceCancelled(CancelReason::Switch, place)) =
            one(arbiter, at(1))
        else {
            panic!("it is off");
        };
        assert_eq!(
            arbiter.poll_deadline(),
            Some(at(99)),
            "ordered as it is due"
        );
        assert_eq!(
            moves(arbiter, at(99)),
            MoveOrder::Home {
                to: channel(6),
                from: at(100)
            }
        );
        arbiter.moved(MoveDone::Moved);
        assert!(matches!(
            one(arbiter, at(102)),
            ArbiterAction::Station(StationNotice::Moved(to)) if to == channel(6)
        ));
        let there = goes(arbiter, at(110), (11, 10), &home, place);
        arbiter.ready(&there);
        let _told = actions(arbiter, at(119));
        arbiter.moved(MoveDone::Moved);
        let _told = actions(arbiter, at(140));
        assert_eq!(arbiter.channel(), Some(channel(6)));
    });
}

/// The upstream widens: the port goes to the wider channel of its primary, at once where nothing was granted, else
/// behind the absence that was, which loses nothing; and the station's stay goes along. A network that widens again
/// where the port is moves nothing.
#[test]
fn an_upstream_that_widened_is_followed_behind_what_was_granted() {
    let above = wide(1, ChannelWidth::Mhz40Above);
    for granted in [false, true] {
        installed(|mint| {
            let (arbiter, home, place) = connected(mint);
            let there = granted.then(|| goes(arbiter, at(0), (11, 10), &home, place));
            if let Some(there) = &there {
                arbiter.ready(there);
            }
            arbiter.upstream(at(1), UpstreamFact::Widened(above));
            let mut now = at(1);
            if granted {
                assert!(actions(arbiter, at(1)).is_empty(), "the absence is ahead");
                now = arbiter.poll_deadline().expect("the absence is due");
                let all = actions(arbiter, now);
                assert!(
                    all.iter().any(|action| matches!(
                        action,
                        ArbiterAction::Move(MoveOrder::Absence { .. })
                    )),
                    "{all:?}"
                );
                now = at(26);
                arbiter.moved(MoveDone::Moved);
            }
            let all = actions(arbiter, now);
            let order = MoveOrder::Widens {
                to: above,
                from: now,
            };
            assert!(
                all.iter()
                    .any(|action| matches!(action, ArbiterAction::Move(is) if *is == order)),
                "{all:?}"
            );
            assert_eq!(all.len(), 1 + usize::from(granted), "{all:?}");
            // The upstream says it with each beacon: once more on the way changes nothing.
            arbiter.upstream(now, UpstreamFact::Widened(above));
            assert!(actions(arbiter, now).is_empty());
            arbiter.moved(MoveDone::Moved);
            assert!(matches!(
                one(arbiter, at(40)),
                ArbiterAction::Station(StationNotice::Moved(to)) if to == above
            ));
            assert_eq!(arbiter.channel(), Some(above));
            assert_eq!(arbiter.poll_deadline(), None);
        });
    }
}

/// Our access point beside the station runs on, and is told nothing: the primary channel is the same. A link that is
/// lost before the port went takes the way with it, whoever runs there.
#[test]
fn a_wider_upstream_beside_an_access_point_moves_it_nowhere() {
    let above = wide(1, ChannelWidth::Mhz40Above);
    for lost in [false, true] {
        installed(|mint| {
            let (arbiter, _home, _place) = connected(mint);
            arbiter.want_access_point(at(0), channel(1));
            let _start = one(arbiter, at(0));
            // One that is on its way up is waited for.
            arbiter.upstream(at(1), UpstreamFact::Widened(above));
            assert!(actions(arbiter, at(1)).is_empty());
            if lost {
                arbiter.upstream(at(2), UpstreamFact::Lost);
            }
            runs(arbiter, 1);
            let all = actions(arbiter, at(3));
            if lost {
                assert!(all.is_empty(), "{all:?}");
                return;
            }
            let [ArbiterAction::Move(MoveOrder::Widens { to, .. })] = &all[..] else {
                panic!("{all:?}");
            };
            assert_eq!(*to, above);
            arbiter.moved(MoveDone::Moved);
            assert!(matches!(
                one(arbiter, at(20)),
                ArbiterAction::Station(StationNotice::Moved(to)) if to == above
            ));
        });
    }
}

/// An absence that would reach into the pair's move is off, and one that is out is waited for.
#[test]
fn the_pairs_move_and_an_absence_do_not_cross() {
    for out in [false, true] {
        installed(|mint| {
            let (arbiter, home, place) = connected(mint);
            let there = goes(arbiter, at(0), (11, 10), &home, place);
            arbiter.ready(&there);
            if out {
                assert_eq!(actions(arbiter, at(9)).len(), 2);
            }
            arbiter.upstream(
                at(9),
                UpstreamFact::SwitchAnnounced {
                    target: channel(6),
                    mode: ChannelSwitchMode::Continue,
                    at: at(15),
                },
            );
            if out {
                assert!(actions(arbiter, at(20)).is_empty());
                arbiter.moved(MoveDone::Moved);
            }
            let all = actions(arbiter, at(26));
            assert!(matches!(
                &all[..],
                [
                    ArbiterAction::Station(StationNotice::AbsenceCancelled(
                        CancelReason::Switch,
                        _
                    )),
                    ArbiterAction::Move(MoveOrder::Home { .. })
                ]
            ));
        });
    }
}

/// The primary lease that is given back in an absence ends behind it, and with it before it.
#[test]
fn a_primary_lease_given_back_ends_behind_its_absence() {
    for out in [false, true] {
        installed(|mint| {
            let (arbiter, home, place) = connected(mint);
            let there = goes(arbiter, at(0), (6, 10), &home, place);
            if out {
                arbiter.ready(&there);
                assert_eq!(actions(arbiter, at(9)).len(), 2);
            }
            arbiter.leave(home);
            let mut all = actions(arbiter, at(9));
            if out {
                assert!(all.is_empty());
                arbiter.moved(MoveDone::Moved);
                all = actions(arbiter, at(30));
            }
            assert!(matches!(
                &all[..],
                [
                    ArbiterAction::Station(
                        StationNotice::AbsenceEnded(_) | StationNotice::AbsenceCancelled(..)
                    ),
                    ArbiterAction::Station(StationNotice::LeaseEnded(_))
                ]
            ));
        });
    }
}

/// The upstream's switch goes into our beacons, and the port goes when the access point says that it
/// switches, with its BSS. Where the radio did not go, both are over there: the access point stops and
/// the station leaves.
#[test]
fn an_upstream_switch_moves_the_port_with_the_access_points_word() {
    for done in [MoveDone::Moved, MoveDone::NotBegun] {
        installed(|mint| {
            let (arbiter, _home, _) = connected(mint);
            runs(arbiter, 1);
            arbiter.upstream(
                at(10),
                UpstreamFact::SwitchAnnounced {
                    target: channel(6),
                    mode: ChannelSwitchMode::Continue,
                    at: at(260),
                },
            );
            let said = one(arbiter, at(10));
            assert!(
                matches!(said, ArbiterAction::AccessPoint(command) if command == switches(6, at(260)))
            );
            assert_eq!(arbiter.poll_deadline(), None, "its word is waited for");
            arbiter.access_point(AccessPointFact::Switches {
                target: channel(6),
                at: tbtt(3, 0),
            });
            let due = arbiter.poll_deadline().unwrap();
            assert_eq!(due.saturating_add(ms(1)), tbtt(3, 0));
            assert_eq!(
                moves(arbiter, due),
                MoveOrder::Bss {
                    to: channel(6),
                    at: tbtt(3, 0)
                }
            );
            arbiter.moved(done);
            let all = actions(arbiter, tbtt(3, 3));
            match done {
                MoveDone::Moved => {
                    assert!(matches!(
                        &all[..],
                        [ArbiterAction::Station(StationNotice::Moved(to))] if *to == channel(6)
                    ));
                }
                MoveDone::NotBegun => assert!(matches!(
                    &all[..],
                    [
                        ArbiterAction::AccessPoint(AccessPointCommand::Stop),
                        ArbiterAction::Station(StationNotice::Leave(LeaveReason::NotMoved))
                    ]
                )),
            }
        });
    }
}

/// A switch that comes while our access point starts is said once it runs.
#[test]
fn an_upstream_switch_waits_for_an_access_point_that_starts() {
    installed(|mint| {
        let (arbiter, _home, _) = connected(mint);
        arbiter.want_access_point(at(0), channel(1));
        assert!(matches!(
            one(arbiter, at(0)),
            ArbiterAction::AccessPoint(AccessPointCommand::Start(on)) if on == channel(1)
        ));
        arbiter.upstream(
            at(10),
            UpstreamFact::SwitchAnnounced {
                target: channel(6),
                mode: ChannelSwitchMode::Continue,
                at: at(260),
            },
        );
        assert!(actions(arbiter, at(10)).is_empty());
        assert_eq!(arbiter.poll_deadline(), None);
        runs(arbiter, 1);
        let said = one(arbiter, at(20));
        assert!(
            matches!(said, ArbiterAction::AccessPoint(command) if command == switches(6, at(260)))
        );
    });
}

fn starts_on(action: &Action<'_>, number: u8) -> bool {
    matches!(action, ArbiterAction::AccessPoint(AccessPointCommand::Start(on)) if *on == channel(number))
}

/// Without a station's link a wanted access point has its own channel: the port goes there and it starts,
/// at once where the station asks for nothing, and else as that one says that it has no link.
#[test]
fn a_wanted_access_point_without_a_link_has_its_own_channel() {
    installed(|mint| {
        let (arbiter, place, _) = alone(mint);
        let join = joins(arbiter, at(0), 6, place);
        let _order = moves(arbiter, at(0));
        arbiter.moved(MoveDone::Moved);
        let _started = one(arbiter, at(0));
        arbiter.want_access_point(at(1), channel(11));
        assert!(actions(arbiter, at(5)).is_empty(), "the station joins");
        arbiter.leave(join);
        let _place = gone(arbiter, at(10));
        arbiter.upstream(at(10), UpstreamFact::NoLink);
        assert!(matches!(moves(arbiter, at(10)), MoveOrder::Home { to, .. } if to == channel(11)));
        arbiter.moved(MoveDone::Moved);
        assert!(starts_on(&one(arbiter, at(10)), 11));

        arbiter.access_point(AccessPointFact::Stopped);
        arbiter.want_access_point(at(20), channel(6));
        let _order = moves(arbiter, at(20));
        arbiter.moved(MoveDone::Moved);
        assert!(starts_on(&one(arbiter, at(20)), 6));
    });
}

/// An access point that stopped by itself, or never came up, is its owner's to want again: no station
/// that connects starts it.
#[test]
fn an_access_point_that_stopped_by_itself_starts_by_its_owners_word_alone() {
    for ran in [false, true] {
        installed(|mint| {
            let (arbiter, link, _) = connected(mint);
            arbiter.want_access_point(at(0), channel(11));
            assert!(starts_on(&one(arbiter, at(0)), 1));
            if ran {
                runs(arbiter, 1);
            }
            arbiter.access_point(AccessPointFact::Stopped);
            arbiter.leave(link);
            let place = gone(arbiter, at(10));
            arbiter.upstream(at(10), UpstreamFact::NoLink);
            let _again = joins(arbiter, at(10), 1, place);
            let _started = one(arbiter, at(10));
            arbiter.upstream(at(20), UpstreamFact::Connected(channel(1)));
            assert!(actions(arbiter, at(20)).is_empty());
            arbiter.want_access_point(at(30), channel(11));
            assert!(starts_on(&one(arbiter, at(30)), 1));
        });
    }
}

/// One that is wanted no more is told to stop once it was told to start, and only then; nothing starts it
/// again, and the port does not go for it.
#[test]
fn an_access_point_that_is_wanted_no_more_stays_down() {
    installed(|mint| {
        let (arbiter, _place, _) = alone(mint);
        // Its way there is taken back.
        arbiter.want_access_point(at(0), channel(6));
        arbiter.unwant_access_point();
        assert!(actions(arbiter, at(0)).is_empty());
        // One that comes up, and one that runs.
        for ran in [false, true] {
            arbiter.want_access_point(at(2), channel(1));
            assert!(starts_on(&one(arbiter, at(2)), 1));
            if ran {
                runs(arbiter, 1);
            }
            arbiter.unwant_access_point();
            assert!(matches!(
                one(arbiter, at(2)),
                ArbiterAction::AccessPoint(AccessPointCommand::Stop)
            ));
            arbiter.access_point(AccessPointFact::Stopped);
            arbiter.upstream(at(3), UpstreamFact::NoLink);
            assert!(actions(arbiter, at(3)).is_empty());
        }
    });
    // A start that it was not told of is taken back, and no stop is told.
    installed(|mint| {
        let (arbiter, _link, _) = connected(mint);
        arbiter.want_access_point(at(0), channel(1));
        arbiter.unwant_access_point();
        assert!(actions(arbiter, at(0)).is_empty());
        arbiter.upstream(at(1), UpstreamFact::Connected(channel(1)));
        assert!(actions(arbiter, at(1)).is_empty());
    });
}

/// A join elsewhere: the access point announces it, and the lease starts with its move. A failed one
/// doubles the time to the next, and a station that connected makes it whole.
#[test]
fn a_join_elsewhere_starts_with_the_access_points_move() {
    installed(|mint| {
        let (arbiter, mut place, _) = alone(mint);
        runs(arbiter, 1);
        let mut now = at(0);
        let mut on = 1;
        for holdoff in [30, 60, 120] {
            let to = if on == 1 { 6 } else { 1 };
            let join = joins(arbiter, now, to, place);
            let said = one(arbiter, now);
            assert!(
                matches!(said, ArbiterAction::AccessPoint(command) if command == switches(to, join.from()))
            );
            arbiter.access_point(AccessPointFact::Switches {
                target: channel(to),
                at: join.from(),
            });
            let due = arbiter.poll_deadline().unwrap();
            assert!(matches!(moves(arbiter, due), MoveOrder::Bss { .. }));
            arbiter.moved(MoveDone::Moved);
            assert!(matches!(
                one(arbiter, join.from()),
                ArbiterAction::Station(StationNotice::LeaseStarted)
            ));
            arbiter.leave(join);
            let ArbiterAction::Station(StationNotice::LeaseEnded(back)) = one(arbiter, due) else {
                panic!("it is over");
            };
            assert_eq!(
                arbiter.channel(),
                Some(channel(to)),
                "the access point stays there"
            );
            // What failed doubled it; the first bound is the policy's own.
            let Err((Refusal::TooSoon { retry_at }, back)) = arbiter.join(due, channel(on), back)
            else {
                panic!("it is too soon");
            };
            assert_eq!(
                retry_at,
                now.saturating_add(Duration::from_secs(2 * holdoff))
            );
            (now, on, place) = (retry_at, to, back);
        }
    });
}

/// The access point's word does not come: the join is off one beacon behind the promised time.
#[test]
fn a_join_whose_switch_is_never_told_is_cancelled_once() {
    installed(|mint| {
        let (arbiter, place, _) = alone(mint);
        runs(arbiter, 1);
        let join = joins(arbiter, at(0), 6, place);
        let _told = actions(arbiter, at(0));
        let due = arbiter.poll_deadline().unwrap();
        assert_eq!(due, join.from().saturating_add(BEACONS.span()));
        assert!(matches!(
            one(arbiter, due),
            ArbiterAction::Station(StationNotice::LeaseCancelled(
                CancelReason::SwitchTimeout,
                _
            ))
        ));
        assert_eq!(arbiter.poll_deadline(), None);
    });
}

/// The access point stops as a join waits for its move: the port goes for the join alone, at the
/// promised time.
#[test]
fn a_join_whose_access_point_stopped_goes_alone() {
    installed(|mint| {
        let (arbiter, place, _) = alone(mint);
        runs(arbiter, 1);
        let join = joins(arbiter, at(0), 6, place);
        let _told = actions(arbiter, at(0));
        arbiter.access_point(AccessPointFact::Switches {
            target: channel(6),
            at: join.from(),
        });
        arbiter.access_point(AccessPointFact::Stopped);
        let due = arbiter.poll_deadline().unwrap();
        assert_eq!(
            moves(arbiter, due),
            MoveOrder::Home {
                to: channel(6),
                from: join.from()
            }
        );
        arbiter.moved(MoveDone::Moved);
        assert!(matches!(
            one(arbiter, join.from()),
            ArbiterAction::Station(StationNotice::LeaseStarted)
        ));
    });
}

/// The access point that a search stops is told so, and the port goes only once it did: a BSS that runs
/// lets the radio go nowhere.
#[test]
fn the_port_waits_for_an_access_point_that_stops() {
    installed(|mint| {
        let policy = ArbiterPolicy {
            loss: UpstreamLossPolicy {
                after: Duration::ZERO,
                ..UpstreamLossPolicy::DEFAULT
            },
            ..POLICY
        };
        let (arbiter, place, _) = with(mint, policy);
        runs(arbiter, 1);
        arbiter.upstream(at(0), UpstreamFact::Lost);
        let _there = visits(arbiter, at(0), (6, 10), place);
        assert!(matches!(
            one(arbiter, at(0)),
            ArbiterAction::AccessPoint(AccessPointCommand::Stop)
        ));
        assert_eq!(arbiter.poll_deadline(), None);
        assert!(actions(arbiter, at(500)).is_empty());
        arbiter.access_point(AccessPointFact::Stopped);
        assert!(matches!(moves(arbiter, at(500)), MoveOrder::Home { .. }));
    });
}

/// The access point that stops takes along what was placed around its beacons: at once what waits, and
/// what is out as the port is home.
#[test]
fn an_access_point_that_stops_cancels_the_absences_beside_it() {
    for out in [false, true] {
        installed(|mint| {
            let (arbiter, place, _) = alone(mint);
            runs(arbiter, 1);
            let _there = visits(arbiter, at(0), (6, 10), place);
            if out {
                assert_eq!(actions(arbiter, at(51)).len(), 2);
            }
            arbiter.access_point(AccessPointFact::Stopped);
            if out {
                assert!(actions(arbiter, at(52)).is_empty());
                arbiter.moved(MoveDone::Moved);
            }
            assert!(matches!(
                one(arbiter, at(70)),
                ArbiterAction::Station(StationNotice::LeaseCancelled(
                    CancelReason::AccessPointStopped,
                    _
                ))
            ));
        });
    }
}

/// The search for a lost upstream: an absence a beacon while it is dense, then sparser. Behind the
/// policy's time the next channel that the station asks for stops our access point. The station scans
/// alone then, and where it finds nothing the port comes back and the access point starts again.
#[test]
fn a_lost_upstream_is_searched_for_then_the_access_point_stops() {
    installed(|mint| {
        let policy = ArbiterPolicy {
            search: ApSearchPolicy {
                dense_period: ms(300),
                sparse_interval: Duration::from_secs(1),
            },
            ..POLICY
        };
        let (arbiter, mut place, _) = with(mint, policy);
        arbiter.upstream(at(0), UpstreamFact::Connected(channel(1)));
        arbiter.want_access_point(at(0), channel(1));
        let _told = actions(arbiter, at(0));
        runs(arbiter, 1);
        arbiter.upstream(at(10), UpstreamFact::Lost);
        let mut now = at(10);
        let mut spans = Vec::new();
        for _ in 0..5 {
            let there = arbiter.visit(now, channel(6), ms(10), place).unwrap();
            // Which of our intervals it lies in.
            spans.push((there.back().unwrap().as_micros() - 50_000) / 102_400);
            now = arbiter.poll_deadline().unwrap();
            assert_eq!(actions(arbiter, now).len(), 2);
            arbiter.moved(MoveDone::Moved);
            let ArbiterAction::Station(StationNotice::LeaseEnded(back)) = one(arbiter, now) else {
                panic!("it is home");
            };
            place = back;
        }
        assert_eq!(spans, [0, 1, 2, 3, 13]);
        // Nobody asks for a channel, and it runs on.
        assert_eq!(arbiter.poll_deadline(), None);
        let due = at(30_010);
        assert!(actions(arbiter, due).is_empty());
        let there = visits(arbiter, due, (6, 10), place);
        assert_eq!((there.back(), there.access_point()), (None, None));
        assert!(matches!(
            one(arbiter, due),
            ArbiterAction::AccessPoint(AccessPointCommand::Stop)
        ));
        arbiter.access_point(AccessPointFact::Stopped);
        let _order = moves(arbiter, due);
        arbiter.moved(MoveDone::Moved);
        let _told = actions(arbiter, due);
        arbiter.visited(there);
        arbiter.upstream(at(30_100), UpstreamFact::NoLink);
        let all = actions(arbiter, at(30_100));
        assert!(all.iter().any(
            |action| matches!(action, ArbiterAction::Move(MoveOrder::Home { to, .. }) if *to == channel(1))
        ));
        assert!(
            !all.iter()
                .any(|action| matches!(action, ArbiterAction::AccessPoint(_)))
        );
        arbiter.moved(MoveDone::Moved);
        assert!(actions(arbiter, at(30_110)).iter().any(|action| matches!(
            action,
            ArbiterAction::AccessPoint(AccessPointCommand::Start(on)) if *on == channel(1)
        )));
    });
}

/// Our access point gives way to a move that did not begin. As the station has no link in the end, the
/// access point starts where it was.
#[test]
fn an_access_point_that_gave_way_goes_back_as_the_station_has_no_link() {
    installed(|mint| {
        let (arbiter, link, _) = connected(mint);
        runs(arbiter, 1);
        arbiter.upstream(
            at(10),
            UpstreamFact::SwitchAnnounced {
                target: channel(6),
                mode: ChannelSwitchMode::Continue,
                at: at(260),
            },
        );
        let _told = one(arbiter, at(10));
        arbiter.access_point(AccessPointFact::Switches {
            target: channel(6),
            at: tbtt(3, 0),
        });
        let _order = moves(arbiter, tbtt(3, 0));
        arbiter.moved(MoveDone::NotBegun);
        assert_eq!(
            actions(arbiter, tbtt(3, 3)).len(),
            2,
            "it stops, and the station leaves"
        );
        arbiter.access_point(AccessPointFact::Stopped);
        assert!(actions(arbiter, at(400)).is_empty());
        arbiter.leave(link);
        let _place = gone(arbiter, at(410));
        arbiter.upstream(at(410), UpstreamFact::NoLink);
        // The port never left.
        assert!(matches!(
            one(arbiter, at(410)),
            ArbiterAction::AccessPoint(AccessPointCommand::Start(on)) if on == channel(1)
        ));
    });
}

/// A visit that waits for our access point is listened to in full, however long that takes to go.
#[test]
fn a_visit_that_waits_loses_none_of_its_listening() {
    // Stopped for it, or on its way up as it is asked for, and stopped then.
    for starts in [false, true] {
        installed(|mint| {
            let (arbiter, home, _) = connected(mint);
            arbiter.want_access_point(at(0), channel(1));
            let _start = one(arbiter, at(0));
            if !starts {
                runs(arbiter, 1);
            }
            arbiter.upstream(at(10), UpstreamFact::Lost);
            arbiter.leave(home);
            let place = gone(arbiter, at(10));
            let there = visits(arbiter, at(31_000), (6, 10), place);
            assert_eq!(there.back(), None);
            let told = actions(arbiter, at(31_000));
            assert_eq!(told.len(), usize::from(!starts), "{told:?}");
            // Fifty times as long as it listens.
            assert_eq!(arbiter.poll_deadline(), None);
            assert!(actions(arbiter, at(31_500)).is_empty());
            arbiter.access_point(AccessPointFact::Stopped);
            assert!(matches!(moves(arbiter, at(31_500)), MoveOrder::Home { .. }));
            arbiter.moved(MoveDone::Moved);
            assert!(matches!(
                one(arbiter, at(31_503)),
                ArbiterAction::Station(StationNotice::LeaseStarted)
            ));
            // The dwell, and 3 ms to set the receive rule.
            assert_eq!(arbiter.poll_deadline(), Some(at(31_516)));
            assert!(actions(arbiter, at(31_515)).is_empty());
            let _place = gone(arbiter, at(31_516));
        });
    }
}

/// Our access point comes up while a visit waits for it: the visit is off, and is none that was
/// listened to. Asked for again it is an absence with all of its listening.
#[test]
fn a_visit_beside_an_access_point_that_came_up_is_asked_for_again() {
    installed(|mint| {
        let (arbiter, home, _) = connected(mint);
        arbiter.want_access_point(at(0), channel(1));
        let _start = one(arbiter, at(0));
        arbiter.leave(home);
        let place = gone(arbiter, at(1));
        let _there = visits(arbiter, at(1), (6, 10), place);
        assert!(actions(arbiter, at(40)).is_empty());
        runs(arbiter, 1);
        let ArbiterAction::Station(StationNotice::LeaseCancelled(
            CancelReason::AccessPointRuns,
            place,
        )) = one(arbiter, at(40))
        else {
            panic!("it is off");
        };
        let there = visits(arbiter, at(40), (6, 10), place);
        let MoveOrder::Absence { from, back, .. } = actions(arbiter, at(51))
            .into_iter()
            .find_map(|action| match action {
                ArbiterAction::Move(order) => Some(order),
                _ => None,
            })
            .expect("it is ordered")
        else {
            panic!("an absence");
        };
        assert_eq!(there.back(), Some(back));
        assert_eq!(back, from.saturating_add(ms(3 + 10)));
    });
}

/// A join that failed resumes the search from the loss: the first channel that is asked for behind its
/// time stops our access point, and not one before it.
#[test]
fn a_failed_upstream_join_resumes_the_original_loss_deadline() {
    for (asks, stops) in [(30_009, false), (30_010, true)] {
        installed(|mint| {
            let (arbiter, home, _) = connected(mint);
            runs(arbiter, 1);
            arbiter.upstream(at(10), UpstreamFact::Lost);
            arbiter.leave(home);
            let place = gone(arbiter, at(10));
            let join = joins(arbiter, at(20), 1, place);
            assert!(matches!(
                one(arbiter, at(20)),
                ArbiterAction::Station(StationNotice::LeaseStarted)
            ));
            assert_eq!(arbiter.poll_deadline(), None);
            arbiter.leave(join);
            let place = gone(arbiter, at(20_000));
            let _there = visits(arbiter, at(asks), (6, 10), place);
            let stop = |action: &Action<'_>| {
                matches!(action, ArbiterAction::AccessPoint(AccessPointCommand::Stop))
            };
            let told = actions(arbiter, at(asks));
            assert_eq!(told.iter().any(stop), stops, "{told:?}");
        });
    }
}

/// The station's place comes back at `now`, and nothing else is owed.
fn gone<'id>(arbiter: &mut TestArbiter<'id>, now: Instant) -> LeasePlace<'id> {
    match one(arbiter, now) {
        ArbiterAction::Station(StationNotice::LeaseEnded(place)) => place,
        other => panic!("{other:?}"),
    }
}

/// The upstream is found on another channel, and joined there: our access point says once that it goes
/// there, until the station is connected behind the move.
#[test]
fn a_join_of_an_upstream_found_elsewhere_is_announced_once() {
    installed(|mint| {
        let (arbiter, home, _) = connected(mint);
        runs(arbiter, 1);
        arbiter.upstream(at(10), UpstreamFact::Lost);
        arbiter.leave(home);
        let place = gone(arbiter, at(10));
        let join = joins(arbiter, at(20), 6, place);
        let mut told = actions(arbiter, at(20));
        let on = join.from();
        arbiter.access_point(AccessPointFact::Switches {
            target: channel(6),
            at: on,
        });
        told.extend(actions(arbiter, on));
        arbiter.moved(MoveDone::Moved);
        told.extend(actions(arbiter, on));
        runs(arbiter, 6);
        arbiter.upstream(on, UpstreamFact::Connected(channel(6)));
        told.extend(actions(arbiter, on.saturating_add(ms(5_000))));
        let said: Vec<_> = told
            .iter()
            .filter(|action| matches!(action, ArbiterAction::AccessPoint(_)))
            .collect();
        assert!(
            matches!(&said[..], [ArbiterAction::AccessPoint(command)] if *command == switches(6, on)),
            "{said:?}"
        );
        assert!(
            told.iter().any(|action| matches!(
                action,
                ArbiterAction::Station(StationNotice::LeaseStarted)
            ))
        );
        assert_eq!(arbiter.poll_deadline(), None);
    });
}

/// A run's end, by itself or asked: the places come back once each, the access point stops only where
/// it was to run, and the station is told last. The next run begins as the first, with new names and
/// what nobody took yet.
#[test]
fn the_arbiter_stays_through_the_ends_of_its_runs() {
    installed(|mint| {
        let (arbiter, home, place) = connected(mint);
        let there = goes(arbiter, at(0), (6, 10), &home, place);
        arbiter.ready(&there);
        assert_eq!(actions(arbiter, at(9)).len(), 2);
        arbiter.ends(ArbiterEnd::PortFailed);
        assert_eq!(arbiter.poll_deadline(), None);
        assert_eq!(arbiter.channel(), None);
        // A late word of the last run's says nothing to this one.
        arbiter.moved(MoveDone::Moved);
        let mut back = None;
        arbiter.begins(channel(6));
        let mut told = Vec::new();
        for action in actions(arbiter, at(10)) {
            let ArbiterAction::Station(notice) = action else {
                panic!("no access point was there: {action:?}");
            };
            told.push(match notice {
                StationNotice::AbsenceCancelled(CancelReason::PortFailed, _) => "absence",
                StationNotice::LeaseCancelled(CancelReason::PortFailed, place) => {
                    back = Some(place);
                    "lease"
                }
                StationNotice::Leave(LeaveReason::PortFailed) => "leave",
                other => panic!("{other:?}"),
            });
        }
        assert_eq!(told, ["absence", "lease", "leave"]);
        let place = back.expect("it is home");
        let _again = joins(arbiter, at(11), 6, place);
        // The last run's lease gives nothing of this one's back.
        arbiter.leave(home);
        assert!(matches!(
            one(arbiter, at(11)),
            ArbiterAction::Station(StationNotice::LeaseStarted)
        ));
        runs(arbiter, 6);
        arbiter.ends(ArbiterEnd::Stopped);
        let all = actions(arbiter, at(12));
        assert!(matches!(
            &all[..],
            [
                ArbiterAction::AccessPoint(AccessPointCommand::Stop),
                ArbiterAction::Station(StationNotice::LeaseCancelled(CancelReason::Stopped, _)),
                ArbiterAction::Station(StationNotice::Leave(LeaveReason::Stopped))
            ]
        ));
        let StationNotice::LeaseCancelled(_, place) = (match all.into_iter().nth(1) {
            Some(ArbiterAction::Station(notice)) => notice,
            _ => panic!("the lease ended"),
        }) else {
            panic!("the lease ended");
        };
        // Without a run there is no lease, and the place is not lost.
        assert!(matches!(
            arbiter.join(at(13), channel(6), place),
            Err((Refusal::NoRun, _))
        ));
    });
}

/// A start that the access point did not hear of yet is taken back by the run's end.
#[test]
fn a_run_that_ends_takes_a_start_back_that_nobody_heard() {
    installed(|mint| {
        let (arbiter, _home, _) = connected(mint);
        arbiter.want_access_point(at(0), channel(1));
        arbiter.ends(ArbiterEnd::PortFailed);
        assert!(
            actions(arbiter, at(1))
                .iter()
                .all(|action| matches!(action, ArbiterAction::Station(_)))
        );
    });
}

/// The station is told to leave once its absence is home.
#[test]
fn a_leave_waits_for_the_absence() {
    installed(|mint| {
        let (arbiter, home, place) = connected(mint);
        let there = goes(arbiter, at(0), (6, 10), &home, place);
        arbiter.ready(&there);
        assert_eq!(actions(arbiter, at(9)).len(), 2);
        arbiter.upstream(
            at(12),
            UpstreamFact::SwitchAnnounced {
                target: on(Channel::ghz5(36, ChannelWidth::Mhz20).unwrap()),
                mode: ChannelSwitchMode::Continue,
                at: at(200),
            },
        );
        assert!(actions(arbiter, at(12)).is_empty());
        arbiter.moved(MoveDone::Moved);
        assert!(matches!(
            &actions(arbiter, at(26))[..],
            [
                ArbiterAction::Station(StationNotice::AbsenceCancelled(..)),
                ArbiterAction::Station(StationNotice::Leave(LeaveReason::AnotherBand))
            ]
        ));
    });
}

/// The names of leases count on past their end.
#[test]
fn the_names_begin_again() {
    installed(|mint| {
        let (arbiter, place, _) = alone(mint);
        arbiter.next_id = u64::MAX;
        let mut place = place;
        for now in [at(0), at(1)] {
            let stay = joins(arbiter, now, 1, place);
            assert_eq!(actions(arbiter, now).len(), 1);
            arbiter.leave(stay);
            let ArbiterAction::Station(StationNotice::LeaseEnded(back)) = one(arbiter, now) else {
                panic!("it is over");
            };
            place = back;
        }
    });
}

/// An absence of a stay that does not run is not taken, and the stay's next notice follows: its start,
/// or its end with the run, also where the next run began.
#[test]
fn an_absence_is_of_a_stay_that_runs() {
    for (ended, began) in [(false, false), (true, false), (true, true)] {
        installed(|mint| {
            let (arbiter, place, away) = alone(mint);
            let home = joins(arbiter, at(0), 1, place);
            if ended {
                assert_eq!(actions(arbiter, at(0)).len(), 1);
                arbiter.ends(ArbiterEnd::PortFailed);
            }
            if began {
                arbiter.begins(channel(1));
            }
            let asked = arbiter.absence(at(0), channel(6), ms(10), &home, away);
            assert!(matches!(asked, Err((NotThere, _))));
            let next = actions(arbiter, at(0)).into_iter().next();
            assert!(matches!(
                (ended, next),
                (
                    false,
                    Some(ArbiterAction::Station(StationNotice::LeaseStarted))
                ) | (
                    true,
                    Some(ArbiterAction::Station(StationNotice::LeaseCancelled(..)))
                )
            ));
        });
    }
}

/// The port goes to another channel and back before the station does anything: its stay stands, and
/// the last notice has the channel where the port stands.
#[test]
fn a_stay_stands_as_the_port_goes_there_and_back() {
    installed(|mint| {
        let (arbiter, home, place) = connected(mint);
        let mut told = Vec::new();
        for (now, to) in [(10, 6), (20, 1)] {
            arbiter.upstream(
                at(now),
                UpstreamFact::SwitchAnnounced {
                    target: channel(to),
                    mode: ChannelSwitchMode::Continue,
                    at: at(now),
                },
            );
            for action in actions(arbiter, at(now)) {
                if let ArbiterAction::Station(notice) = action {
                    told.push(notice);
                }
            }
            arbiter.moved(MoveDone::Moved);
        }
        told.extend(
            actions(arbiter, at(25))
                .into_iter()
                .map(|action| match action {
                    ArbiterAction::Station(notice) => notice,
                    other => panic!("{other:?}"),
                }),
        );
        assert!(matches!(
            told[..],
            [StationNotice::Moved(there), StationNotice::Moved(back)]
                if (there, back) == (channel(6), channel(1))
        ));
        let _there = goes(arbiter, at(30), (6, 10), &home, place);
    });
}

/// What is set aside for the air as the gate closes holds a whole exchange of an HT or HE PPDU, its
/// control frames at the slowest rate (IEEE Std 802.11-2024, 9.3.1.2, 9.3.1.3, 9.3.1.8.2 for their
/// 20, 14 and 32 octets).
#[test]
fn a_closing_gate_has_time_for_the_longest_exchange() {
    let slowest = PhyRate::Legacy(LegacyRate::Dsss1M);
    let control = [20, 14, 32]
        .into_iter()
        .filter_map(|octets| slowest.max_ppdu_duration(PsduOctets::new(octets)));
    let sifs = Duration::from_micros(10).as_micros() * 3;
    let exchange = control
        .map(Duration::as_micros)
        .sum::<u64>()
        .saturating_add(HE_SU_MAX_TXTIME.as_micros() + sifs);
    assert_eq!(exchange, 6_618);
    assert!(ArbiterPolicy::DEFAULT.quiet.as_micros() >= exchange);
}

#[test]
fn a_policy_whose_absence_has_no_room_is_refused() {
    assert!(ArbiterPolicy::DEFAULT.alone::<Caps>().is_ok());
    // Twice 3 ms, 5 ms of listening and the lead.
    let least = ArbiterPolicy {
        absence: ms(12),
        ..POLICY
    };
    assert!(least.alone::<Caps>().is_ok());
    let short = ArbiterPolicy {
        absence: Duration::from_micros(11_999),
        ..POLICY
    };
    assert_eq!(
        short.alone::<Caps>().err(),
        Some(ArbiterPolicyError::AbsenceTooShort { needed: ms(12) })
    );
    let endless = ArbiterPolicy {
        quiet: Duration::from_micros(u64::MAX),
        ..POLICY
    };
    assert_eq!(
        endless.alone::<Caps>().err(),
        Some(ArbiterPolicyError::AbsenceTooShort {
            needed: Duration::from_micros(u64::MAX)
        })
    );
    let inverted = ArbiterPolicy {
        follow: ApFollowPolicy {
            min_follow_interval: Duration::from_secs(2),
            max_follow_interval: Duration::from_secs(1),
            ..ApFollowPolicy::DEFAULT
        },
        ..POLICY
    };
    assert_eq!(
        inverted.alone::<Caps>().err(),
        Some(ArbiterPolicyError::FollowIntervalOrder)
    );
}

/// The longest absence fits between two beacons of ours, a guard from each, or no arbiter is made.
#[test]
fn an_absence_over_our_own_beacon_is_refused() {
    let beside = |units, policy: ArbiterPolicy| {
        let beacons = BeaconInterval::new(TimeUnits::new(units)).unwrap();
        policy.beside::<Caps>(beacons).err()
    };
    // 35 ms and twice 2 ms, in units of 1 024 us.
    let needed = ms(39);
    let over = Some(ArbiterPolicyError::AbsenceOverBeacons { needed });
    assert_eq!(beside(38, ArbiterPolicy::DEFAULT), over);
    assert_eq!(beside(39, ArbiterPolicy::DEFAULT), None);
    let exact = ArbiterPolicy {
        absence: Duration::from_micros(39 * 1_024 - 4_000),
        ..ArbiterPolicy::DEFAULT
    };
    assert_eq!(beside(39, exact), None);
}

#[test]
fn beacon_slots_match_the_tbtt_grid_and_guard_without_iteration() {
    let schedule = ApSchedule {
        channel: channel(1),
        next_tbtt: at(50),
        beacon_interval: BEACONS,
    };
    // Around the first slot, 2 ms after the first TBTT, the second one, and
    // the hundredth.
    for earliest in [
        at(0),
        at(49),
        at(50),
        at(51),
        at(52),
        at(53),
        tbtt(1, 1),
        tbtt(1, 2),
        tbtt(1, 3),
        tbtt(100, 3),
    ] {
        let expected = (0..200)
            .map(|n| tbtt(n, 2))
            .find(|&at| at >= earliest)
            .unwrap();
        assert_eq!(
            slot(&schedule, earliest, Duration::from_millis(2)),
            expected
        );
        assert_eq!(
            crate::slot(&schedule, earliest, Duration::ZERO),
            slot(&schedule, earliest, Duration::ZERO)
        );
    }
    // The shortest interval of the air, 1 024 us, to the end of time: its
    // last slot there, and that end behind it.
    let schedule = ApSchedule {
        channel: channel(1),
        next_tbtt: Instant::from_micros(0),
        beacon_interval: BeaconInterval::new(TimeUnits::new(1)).unwrap(),
    };
    let last = Instant::from_micros(u64::MAX - 1_023);
    let end = Instant::from_micros(u64::MAX);
    for (earliest, expected) in [
        (u64::MAX - 2_047, Instant::from_micros(u64::MAX - 2_047)),
        (u64::MAX - 2_046, last),
        (u64::MAX - 1_023, last),
        (u64::MAX - 1_022, end),
        (u64::MAX, end),
    ] {
        assert_eq!(
            slot(&schedule, Instant::from_micros(earliest), Duration::ZERO),
            expected
        );
    }
    let schedule = ApSchedule {
        next_tbtt: Instant::from_micros(u64::MAX),
        ..schedule
    };
    assert_eq!(slot(&schedule, at(0), Duration::from_micros(1)), end);
    assert_eq!(schedule.switch_at(at(0), NonZeroU8::MIN), end);
}
