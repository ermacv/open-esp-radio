//! An access point's group: its frames wait while a client sleeps and go behind a DTIM beacon,
//! before the clients' (IEEE Std 802.11-2024, 11.2.3.6, f) and g)), each once, under one queue
//! and one row of packet numbers.

use super::clients_commanded::{self as commanded, End, group_key, tickets};
use super::sleep::{Beside, Two, ends, polls, says};
use super::*;
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_wire::beacon::GroupTraffic;
use oer_protocols_ieee80211_wire::ccmp::GroupKeyId;

const UP0: WmmUserPriority = WmmUserPriority::UP0;
const UP6: WmmUserPriority = WmmUserPriority::UP6;
const VOICE: WmmAccessCategory = WmmAccessCategory::Voice;
/// A group address and everybody's.
pub(super) const MANY: [u8; 6] = [1, 0, 0x5e, 0, 0, 0xfb];
pub(super) const ALL: [u8; 6] = [0xff; 6];

/// The place of the access point's group in `$engine`, acted on as it is.
macro_rules! group {
    ($engine:expr, $place:ident, |$group:pat_param| $act:expr) => {{
        let mut data = ap_flowing(&mut *$engine);
        let GroupPlaceNow::$place($group) = data.group::<MODEL_GROUPS>() else {
            panic!("the group is not {}", stringify!($place));
        };
        $act
    }};
}

/// Link the group of `engine`, its frames at 6 Mb/s.
pub(super) fn link<'id>(
    engine: &mut Two<'_, 'id>,
    around: &mut Beside<'id>,
    protection: InterfaceProtection,
) {
    rule_is!(ap_flowing(&mut *engine), access_point, protection, around);
    let link = NewGroupLink {
        access_point: access_point_address(),
        rate: LegacyRate::Ofdm6M,
    };
    group!(engine, Free, |free| {
        let _ = free.link(link, &mut around.turn());
    });
}

/// The access point with both clients and an open group linked, voice held on the air as best
/// effort is.
pub(super) fn on_group(act: impl for<'e, 'id> FnOnce(&'e mut Two<'e, 'id>, Beside<'id>)) {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = Ground::<RoomOf<Two<'_, '_>>>::new();
        let (engine, mut around) = access_point(run, &mut slot, 16);
        around.port.set_air(VOICE, Air::Hold);
        super::lists::transmissions(engine, 8);
        link(engine, &mut around, InterfaceProtection::Open);
        act(engine, around);
    });
}

pub(super) fn offer<'id>(
    engine: &mut Two<'_, 'id>,
    around: &mut Beside<'id>,
    (to, tid): ([u8; 6], WmmUserPriority),
    ids: core::ops::Range<u32>,
) {
    for id in ids {
        around.net.offer(id, tid, to);
    }
    let _ = engine.offered(&mut around.turn());
}

fn sleeps<'id>(engine: &mut Two<'_, 'id>, around: &mut Beside<'id>, client: [u8; 6]) {
    let _ = says(engine, around, client, StaPowerManagement::PowerSave);
}

/// A DTIM beacon that announced the group went.
pub(super) fn beacon<'id>(engine: &mut Two<'_, 'id>, around: &mut Beside<'id>) {
    beacon_before(engine, around, GROUP_WINDOW);
}

/// The same with a window of two.
pub(super) fn beacon_of_a_short_window<'id>(engine: &mut Two<'_, 'id>, around: &mut Beside<'id>) {
    beacon_before(engine, around, 2);
}

/// A DTIM beacon that announced the group went: `frames` go behind it at most.
fn beacon_before<'id>(engine: &mut Two<'_, 'id>, around: &mut Beside<'id>, frames: u8) {
    let now = Instant::from_micros(around.micros);
    let queue = QueueId::new(names::group(), GROUP_TID);
    engine
        .parts
        .1
        .open(queue, &around.port, window(frames), now);
    let _ = engine.intake(&mut around.turn());
}

/// A window of `frames`.
pub(super) fn window(frames: u8) -> GroupWindow {
    GroupWindow::new(core::num::NonZeroU8::new(frames).unwrap())
}

pub(super) fn traffic<'id>(engine: &mut Two<'_, 'id>, around: &Beside<'id>) -> GroupTraffic {
    let waits = more_than(&engine.queues, &around.port, names::group(), 0);
    engine
        .parts
        .1
        .traffic(engine.parts.0.rule.is(), engine.parts.0.sleeper(), waits)
}

/// Each MSDU that went and whether it said that more follows.
pub(super) fn went(around: &Beside<'_>) -> Vec<(u32, bool)> {
    let frames = around.port.published().iter().flat_map(|went| &went.frames);
    frames
        .map(|frame| (named(frame).unwrap(), frame[1] & 0x20 != 0))
        .collect()
}

fn ids(around: &Beside<'_>) -> Vec<u32> {
    went(around).into_iter().map(|(id, _)| id).collect()
}

/// A frame to the group goes at its link's rate to the group address its MSDU names, without
/// QoS and once: nobody acknowledges it, so a category that says it missed does not bring it
/// back. The rate policy is not asked and learns nothing.
#[test]
fn a_frame_to_the_group_goes_once_at_its_own_rate() {
    for air in [Air::Ack, Air::NoAck] {
        on_group(|engine, mut around| {
            offer(engine, &mut around, (MANY, UP6), 1..2);
            ends(engine, &mut around, BEST_EFFORT, air);
            assert_eq!(went(&around), [(1, false)]);
            let publication = &around.port.published()[0];
            assert_eq!(publication.rate, PhyRate::Legacy(LegacyRate::Ofdm6M));
            assert_eq!(publication.protection, Protection::None);
            let frame = &publication.frames[0];
            assert_eq!(frame[..2], [0x08, 0x02], "data from the DS, without QoS");
            assert_eq!(frame[4..10], MANY);
            assert_eq!(frame[10..16], ACCESS_POINT_ADDRESS);
            assert_eq!(frame[16..22], STATION);
            assert!(laid(&around).is_empty());
            assert_eq!(lessons(engine), 0);
        });
    }
}

/// What the port ended before the air nobody heard: it goes again, under a number of its own and
/// not as a retry, in the window that it was to be the last of.
#[test]
fn a_frame_that_never_reached_the_air_goes_again() {
    on_protected(|engine, mut around| {
        install(engine, &mut around, 1);
        sleeps(engine, &mut around, CLIENT_A);
        offer(engine, &mut around, (ALL, UP0), 21..22);
        beacon(engine, &mut around);
        ends(engine, &mut around, BEST_EFFORT, Air::Deny);
        assert_eq!(went(&around), [(21, false), (21, false)]);
        assert_eq!(numbers(&around), [(1, 1), (2, 1)]);
        let again = &around.port.published()[1].frames[0];
        assert_eq!(again[1] & 0x08, 0, "it is no retry");
        assert_eq!(traffic(engine, &around), GroupTraffic::Going);
        ends(engine, &mut around, BEST_EFFORT, Air::Ack);
        assert_eq!(went(&around).len(), 2);
        assert_eq!(traffic(engine, &around), GroupTraffic::Nothing);
        assert!(around.seen.0.is_empty(), "nothing is lost");
    });
}

/// With nobody asleep the group is a peer as any other: its frames and a client's take turns.
#[test]
fn the_group_takes_its_turns_while_everybody_listens() {
    on_group(|engine, mut around| {
        offer(engine, &mut around, (CLIENT_A, UP0), 1..4);
        offer(engine, &mut around, (ALL, UP0), 21..24);
        assert_eq!(traffic(engine, &around), GroupTraffic::Nothing);
        for _ in 0..6 {
            ends(engine, &mut around, BEST_EFFORT, Air::Ack);
        }
        let went = ids(&around);
        assert_eq!(went.len(), 6);
        let first = |of: u32| went.iter().position(|id| *id == of).unwrap();
        assert!(first(21) < first(3), "{went:?}");
    });
}

/// While a client sleeps the group's frames wait, one of them laid. Behind the beacon that
/// announced them all go in their order, each but the last saying that more follows, before a
/// client's frame of any category.
#[test]
fn what_waited_goes_behind_the_dtim_beacon_before_the_clients() {
    on_group(|engine, mut around| {
        sleeps(engine, &mut around, CLIENT_A);
        assert_eq!(traffic(engine, &around), GroupTraffic::Nothing);
        offer(engine, &mut around, (ALL, UP0), 21..22);
        offer(engine, &mut around, (MANY, UP6), 22..24);
        assert!(went(&around).is_empty());
        assert_eq!(laid(&around), [21], "one is ahead");
        assert_eq!(traffic(engine, &around), GroupTraffic::Waits);
        beacon(engine, &mut around);
        assert_eq!(traffic(engine, &around), GroupTraffic::Going);
        offer(engine, &mut around, (CLIENT_B, UP6), 11..12);
        offer(engine, &mut around, (CLIENT_B, UP0), 12..13);
        for _ in 0..2 {
            ends(engine, &mut around, BEST_EFFORT, Air::Ack);
        }
        assert_eq!(went(&around), [(21, true), (22, true), (23, false)]);
        ends(engine, &mut around, BEST_EFFORT, Air::Ack);
        let mut behind = ids(&around).split_off(3);
        behind.sort_unstable();
        assert_eq!(behind, [11, 12], "the window is over");
        assert_eq!(traffic(engine, &around), GroupTraffic::Nothing);
        assert!(around.seen.0.is_empty(), "nothing is lost");
    });
}

/// A frame that says no more follows lets the sleepers go (IEEE Std 802.11-2024, 11.2.3.7, e)), so
/// the window ends with it: what comes while it is on the air waits for the next DTIM beacon.
#[test]
fn what_comes_behind_the_last_frame_waits_for_the_next_beacon() {
    on_group(|engine, mut around| {
        sleeps(engine, &mut around, CLIENT_A);
        offer(engine, &mut around, (ALL, UP0), 21..22);
        beacon(engine, &mut around);
        assert_eq!(went(&around), [(21, false)]);
        offer(engine, &mut around, (ALL, UP0), 22..23);
        assert_eq!(traffic(engine, &around), GroupTraffic::Going);
        ends(engine, &mut around, BEST_EFFORT, Air::Ack);
        assert_eq!(went(&around), [(21, false)], "nobody who sleeps listens");
        assert_eq!(traffic(engine, &around), GroupTraffic::Waits);
        beacon(engine, &mut around);
        assert_eq!(went(&around), [(21, false), (22, false)]);
    });
}

/// A frame was on its way as the DTIM beacon went, and had said that no more follows it. It may go
/// behind the beacon, and whoever sleeps listens no longer: what waits goes behind the next.
#[test]
fn a_last_frame_on_its_way_at_the_beacon_ends_the_window() {
    on_group(|engine, mut around| {
        offer(engine, &mut around, (ALL, UP0), 21..22);
        assert_eq!(went(&around), [(21, false)], "nobody slept");
        sleeps(engine, &mut around, CLIENT_A);
        offer(engine, &mut around, (ALL, UP0), 22..23);
        beacon(engine, &mut around);
        ends(engine, &mut around, BEST_EFFORT, Air::Ack);
        assert_eq!(ids(&around), [21]);
        assert_eq!(traffic(engine, &around), GroupTraffic::Waits);
        beacon(engine, &mut around);
        assert_eq!(ids(&around), [21, 22]);
    });
}

/// The window is as long as what may wait at the beacon: the network's store and the frame
/// ahead. What comes meanwhile stays for the next one, and the last frame says that no more
/// follows it.
#[test]
fn a_stream_to_the_group_does_not_keep_the_clients_waiting() {
    on_group(|engine, mut around| {
        const WAITED: u32 = GROUP_WINDOW as u32;
        sleeps(engine, &mut around, CLIENT_A);
        offer(engine, &mut around, (ALL, UP0), 21..21 + WAITED);
        beacon(engine, &mut around);
        offer(engine, &mut around, (CLIENT_B, UP0), 11..12);
        for id in 41..41 + 2 * WAITED {
            offer(engine, &mut around, (ALL, UP0), id..id + 1);
            ends(engine, &mut around, BEST_EFFORT, Air::Ack);
        }
        let expected = [(21, true), (22, true), (23, true), (24, false), (11, false)];
        assert_eq!(went(&around), expected);
        assert_eq!(traffic(engine, &around), GroupTraffic::Waits);
        // The next beacon brings the next as many.
        beacon(engine, &mut around);
        ends(engine, &mut around, BEST_EFFORT, Air::Ack);
        assert_eq!(went(&around)[5..], [(41, true), (42, true)]);
    });
}

/// The last client that slept wakes, leaves or is held: what waited goes at once, and lives from
/// then on however long it waited.
#[test]
fn what_waited_goes_as_the_last_sleeper_wakes_leaves_or_is_held() {
    #[derive(Clone, Copy)]
    enum Last {
        Wakes,
        Leaves,
        IsHeld,
    }
    for last in [Last::Wakes, Last::Leaves, Last::IsHeld] {
        on_group(|engine, mut around| {
            sleeps(engine, &mut around, CLIENT_A);
            sleeps(engine, &mut around, CLIENT_B);
            offer(engine, &mut around, (ALL, UP0), 21..22);
            around.pass(10 * AP_LIFETIME.as_micros());
            let _ = says(engine, &mut around, CLIENT_A, StaPowerManagement::Active);
            let _ = engine.round(&mut around.turn());
            assert!(went(&around).is_empty(), "client B sleeps yet");
            if let Last::Wakes = last {
                let _ = says(engine, &mut around, CLIENT_B, StaPowerManagement::Active);
                let _ = engine.round(&mut around.turn());
            } else {
                let mut data = ap_flowing(&mut *engine);
                let PeerPlace::Linked(mut client) = data.client(Client::new(1).unwrap()) else {
                    panic!("client B is linked");
                };
                let _ = match last {
                    Last::IsHeld => client.hold(&mut around.turn()),
                    Last::Wakes | Last::Leaves => client.unlink(&mut around.turn()),
                };
            }
            assert_eq!(went(&around), [(21, false)]);
            // 200 ms are 196 TU.
            let lifetime = around.port.published()[0].lifetime;
            assert_eq!(lifetime.time_units().get(), 196);
        });
    }
}

/// A client whose link is held has no keys yet, and hears nothing: it holds nobody's group.
#[test]
fn a_held_client_that_sleeps_does_not_hold_the_group() {
    on_group(|engine, mut around| {
        let mut data = ap_flowing(&mut *engine);
        let PeerPlace::Linked(mut client) = data.client(Client::new(0).unwrap()) else {
            panic!("client A is linked");
        };
        let _ = client.hold(&mut around.turn());
        sleeps(engine, &mut around, CLIENT_A);
        offer(engine, &mut around, (ALL, UP0), 21..22);
        assert_eq!(ids(&around), [21]);
    });
}

/// A chain that a client had before the beacon goes as it goes, and the group's first frame
/// behind it. A poll waits for the window's end.
#[test]
fn a_poll_waits_for_the_groups_window() {
    on_group(|engine, mut around| {
        offer(engine, &mut around, (CLIENT_B, UP0), 11..12);
        sleeps(engine, &mut around, CLIENT_A);
        offer(engine, &mut around, (CLIENT_A, UP6), 1..2);
        offer(engine, &mut around, (ALL, UP0), 21..23);
        beacon(engine, &mut around);
        polls(engine, &mut around);
        for _ in 0..3 {
            assert_ne!(ids(&around).last(), Some(&1));
            ends(engine, &mut around, BEST_EFFORT, Air::Ack);
        }
        assert_eq!(ids(&around), [11, 21, 22, 1]);
    });
}

/// What the engine writes to a client waits for the group's window as the client's data does.
#[test]
fn a_reply_waits_for_the_groups_window() {
    on_group(|engine, mut around| {
        sleeps(engine, &mut around, CLIENT_A);
        offer(engine, &mut around, (ALL, UP0), 21..23);
        beacon(engine, &mut around);
        around
            .port
            .land(&super::receive::asks(CLIENT_B, 0), super::receive::meta());
        let _ = engine.received(&mut around.turn());
        let _ = engine.round(&mut around.turn());
        assert!(take_own(&mut around).is_empty());
        around.port.set_air(BEST_EFFORT, Air::Ack);
        for _ in 0..3 {
            let _ = engine.transmitted(&mut around.turn());
        }
        assert_eq!(
            named_own(&take_own(&mut around)),
            [(CLIENT_B, Own::Response(0))]
        );
    });
}

/// The frame that lies ahead for the group is everybody's: a client's data takes no buffer of
/// it. With every buffer another's, the group's frame waits for one, and holds up nobody.
#[test]
fn the_groups_frame_is_not_given_up_and_a_group_without_a_buffer_shuts_nobody_out() {
    on_group(|engine, mut around| {
        sleeps(engine, &mut around, CLIENT_A);
        offer(engine, &mut around, (ALL, UP0), 21..22);
        // Client B lays one frame a priority behind its chains, until no buffer is left.
        let buffers = DATA_BUFFERS_OF_AP as u32;
        for id in 100..100 + 4 * buffers {
            let tid = WmmUserPriority::ALL[id as usize % 8];
            offer(engine, &mut around, (CLIENT_B, tid), id..id + 1);
        }
        assert!(laid(&around).contains(&21));
        assert!(around.seen.0.is_empty());
    });
    on_group(|engine, mut around| {
        // The group has nothing here as the beacon ends, and every buffer is out.
        sleeps(engine, &mut around, CLIENT_A);
        around.net.pace = Pace::Later;
        offer(engine, &mut around, (CLIENT_B, UP6), 11..12);
        around.net.answer_oldest();
        let _ = engine.offered(&mut around.turn());
        assert_eq!(ids(&around), [11]);
        beacon(engine, &mut around);
        offer(engine, &mut around, (CLIENT_B, UP0), 12..13);
        around.net.answer_oldest();
        let _ = engine.offered(&mut around.turn());
        assert_eq!(ids(&around), [11, 12], "an empty window is no window");
    });
}

const KEY: Ccmp128Key = Ccmp128Key::new(&[7; 16]);

fn key_id(id: u8) -> GroupKeyId {
    GroupKeyId::new(id).unwrap()
}

/// Install a key of `id` for the group.
pub(super) fn install<'id>(engine: &mut Two<'_, 'id>, around: &mut Beside<'id>, id: u8) {
    group!(engine, Linked, |mut group| {
        let GroupTxKeyPlace::Empty(empty) = group.key() else {
            panic!("no key is installed");
        };
        let rest = empty.install((key_id(id), &KEY), &mut around.turn());
        assert_eq!(rest, Rest::Round);
    });
    let _ = engine.round(&mut around.turn());
}

/// The packet number and the key ID of each frame that went.
fn numbers(around: &Beside<'_>) -> Vec<(u8, u8)> {
    let frames = around.port.published().iter().flat_map(|went| &went.frames);
    frames.map(|frame| (frame[24], frame[27] >> 6)).collect()
}

/// Both clients have their keys: their links are protected as the group's is.
pub(super) fn clients_keyed<'id>(engine: &mut Two<'_, 'id>, around: &mut Beside<'id>) {
    for (peer, client) in [(0, CLIENT_A), (1, CLIENT_B)] {
        let mut data = ap_flowing(&mut *engine);
        let PeerPlace::Linked(mut linked) = data.client(Client::new(peer).unwrap()) else {
            panic!("the client is linked");
        };
        let KeyPlace::Empty(empty) = linked.key() else {
            panic!("it has no key");
        };
        let _ = empty.install(super::client_keys::key_for(client, 9), &mut around.turn());
    }
}

fn on_protected(act: impl for<'e, 'id> FnOnce(&'e mut Two<'e, 'id>, Beside<'id>)) {
    on_group(|engine, mut around| {
        group!(engine, Linked, |group| {
            let _ = group.unlink(&mut around.turn());
        });
        link(engine, &mut around, CCMP);
        act(engine, around);
    });
}

/// A protected group sends nothing without its key. Its frames of every priority draw rising
/// numbers, as one queue brings them: a receiver has one replay counter for them.
#[test]
fn a_protected_groups_frames_draw_rising_numbers_as_they_go() {
    on_protected(|engine, mut around| {
        offer(engine, &mut around, (ALL, UP0), 21..22);
        assert!(went(&around).is_empty(), "it has no key");
        install(engine, &mut around, 1);
        assert_eq!(key_ends(&around), [KeyWritten::Installed]);
        offer(engine, &mut around, (ALL, UP0), 22..23);
        offer(engine, &mut around, (MANY, UP6), 23..24);
        for _ in 0..3 {
            ends(engine, &mut around, BEST_EFFORT, Air::Ack);
        }
        assert_eq!(ids(&around), [21, 22, 23]);
        assert_eq!(numbers(&around), [(1, 1), (2, 1), (3, 1)]);
        assert_ne!(around.port.published()[0].frames[0][1] & 0x40, 0);
    });
}

/// A client joins while a frame to the group is laid, and is told the last number sent: the
/// frame draws its own as it goes, above that, and the client takes it.
#[test]
fn a_client_that_joins_takes_the_frame_that_was_laid() {
    on_protected(|engine, mut around| {
        install(engine, &mut around, 1);
        offer(engine, &mut around, (ALL, UP0), 21..22);
        ends(engine, &mut around, BEST_EFFORT, Air::Ack);
        sleeps(engine, &mut around, CLIENT_A);
        offer(engine, &mut around, (ALL, UP0), 22..23);
        assert_eq!(laid(&around), [22]);
        let told = engine.parts.1.last_number();
        assert_eq!(told.value(), 1);
        beacon(engine, &mut around);
        assert_eq!(numbers(&around), [(1, 1), (2, 1)]);
        let told = engine.parts.1.last_number();
        assert_eq!(told.value(), 2);
    });
}

/// The key leaves once the group's last frame is off the air. What was laid goes under the next
/// key, whose numbers begin anew.
#[test]
fn the_groups_key_leaves_when_its_air_is_quiet() {
    on_protected(|engine, mut around| {
        install(engine, &mut around, 1);
        offer(engine, &mut around, (ALL, UP0), 21..23);
        group!(engine, Linked, |mut group| {
            let GroupTxKeyPlace::Installed(key) = group.key() else {
                panic!("the key is installed");
            };
            assert_eq!(key.remove(), Rest::Round);
            assert!(matches!(group.key(), GroupTxKeyPlace::Leaving));
        });
        assert_eq!(key_ends(&around), [KeyWritten::Installed]);
        ends(engine, &mut around, BEST_EFFORT, Air::Ack);
        assert_eq!(key_ends(&around)[1..], [KeyWritten::Removed]);
        assert_eq!(ids(&around), [21]);
        install(engine, &mut around, 2);
        assert_eq!(numbers(&around), [(1, 1), (1, 2)]);
    });
}

/// The group's key opens a frame to everybody: one to a single device is refused.
#[test]
fn a_frame_to_one_device_does_not_go_to_the_group() {
    on_group(|engine, mut around| {
        // The network raises it for the group all the same.
        around.net.offer(21, UP0, ALL);
        let last = around.net.frames.last_mut().unwrap();
        last.2[..6].copy_from_slice(&CLIENT_A);
        let _ = engine.offered(&mut around.turn());
        assert!(went(&around).is_empty());
        let refused = Event::Refused(IntakeRefusal::NotToAGroup);
        assert_eq!(around.seen.0, [refused]);
    });
}

/// The data stops with a frame of the group on the air and one laid: the group's link ends as a
/// client's does, and the next run begins as the first.
#[test]
fn the_groups_link_ends_with_the_data() {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = Ground::<RoomOf<Two<'_, '_>>>::new();
        let (engine, mut around, mut right) = access_point_with_radio(run, &mut slot, 16);
        link(engine, &mut around, CCMP);
        install(engine, &mut around, 1);
        sleeps(engine, &mut around, CLIENT_A);
        offer(engine, &mut around, (ALL, UP0), 21..24);
        beacon(engine, &mut around);
        assert_eq!(laid(&around), [21, 22]);
        let _ = stop_data!(engine, &mut around.turn());
        assert_eq!(laid(&around), [21], "it is on the air");
        assert_eq!(around.net.offered(), Vec::<u32>::new());
        let mut seen = Seen::default();
        let live = crate::model::cycle(
            &mut around.port,
            around.live.take().unwrap(),
            &mut right,
            |port, stopped| {
                let EngineData::Stopped(data) = engine.data() else {
                    panic!("the data is stopped");
                };
                data.rest(stopped, port, &mut seen);
            },
        );
        around.live = Some(live);
        assert!(laid(&around).is_empty());
        let EngineData::Rested(data) = engine.data() else {
            panic!("its places rest");
        };
        let mut all = data.flows(around.live());
        let mut flowing = all.interface();
        let _ = open_gate!(flowing, around);
        link(engine, &mut around, CCMP);
        install(engine, &mut around, 1);
        offer(engine, &mut around, (ALL, UP0), 31..32);
        let last = numbers(&around).pop();
        assert_eq!(last, Some((1, 1)), "nobody sleeps, and its numbers begin");
    });
}

/// An interface whose receive rule is not set sends none of its data, neither to a client nor to
/// the group: nobody said how it is protected. With the rule it goes.
#[test]
fn data_before_the_rule_does_not_go() {
    on_group(|engine, mut around| {
        let mut data = ap_flowing(&mut *engine);
        let ReceiveRule::Set(set) = data.rule() else {
            panic!("the rule is set");
        };
        set.end(&mut around.port);
        offer(engine, &mut around, (CLIENT_A, UP0), 11..12);
        offer(engine, &mut around, (ALL, UP0), 21..22);
        assert!(went(&around).is_empty());
        assert!(laid(&around).is_empty());
        assert_eq!(around.net.offered(), [11, 21], "they wait");
        rule_is!(
            ap_flowing(&mut *engine),
            access_point,
            InterfaceProtection::Open,
            around
        );
        let _ = engine.offered(&mut around.turn());
        ends(engine, &mut around, BEST_EFFORT, Air::Ack);
        ends(engine, &mut around, BEST_EFFORT, Air::Ack);
        let mut both = ids(&around);
        both.sort_unstable();
        assert_eq!(both, [11, 21]);
    });
}

/// The key leaves inside the window with a frame laid, which goes under no key now: the clients
/// do not wait for it. Under the next key it goes, and the window ends.
#[test]
fn a_group_whose_key_left_keeps_nobody_back() {
    on_protected(|engine, mut around| {
        clients_keyed(engine, &mut around);
        install(engine, &mut around, 1);
        sleeps(engine, &mut around, CLIENT_A);
        offer(engine, &mut around, (ALL, UP0), 21..23);
        beacon(engine, &mut around);
        group!(engine, Linked, |mut group| {
            let GroupTxKeyPlace::Installed(key) = group.key() else {
                panic!("the key is installed");
            };
            assert_eq!(key.remove(), Rest::Round);
        });
        offer(engine, &mut around, (CLIENT_B, UP0), 11..12);
        assert_eq!(ids(&around), [21], "its last frame is on the air");
        ends(engine, &mut around, BEST_EFFORT, Air::Ack);
        assert_eq!(ids(&around), [21, 11]);
        install(engine, &mut around, 2);
        ends(engine, &mut around, BEST_EFFORT, Air::Ack);
        assert_eq!(ids(&around), [21, 11, 22]);
        ends(engine, &mut around, BEST_EFFORT, Air::Ack);
        assert_eq!(traffic(engine, &around), GroupTraffic::Nothing);
    });
}

/// A frame laid under the last key waits for the next one, however long that takes: its age
/// counts from the installation.
#[test]
fn what_waited_for_a_key_lives_from_its_installation() {
    on_protected(|engine, mut around| {
        install(engine, &mut around, 1);
        sleeps(engine, &mut around, CLIENT_A);
        offer(engine, &mut around, (ALL, UP0), 21..22);
        assert_eq!(laid(&around), [21]);
        group!(engine, Linked, |mut group| {
            let GroupTxKeyPlace::Installed(key) = group.key() else {
                panic!("the key is installed");
            };
            assert_eq!(key.remove(), Rest::Round);
        });
        let _ = engine.round(&mut around.turn());
        let _ = says(engine, &mut around, CLIENT_A, StaPowerManagement::Active);
        around.pass(10 * AP_LIFETIME.as_micros());
        let _ = engine.round(&mut around.turn());
        assert!(went(&around).is_empty(), "it has no key");
        install(engine, &mut around, 2);
        assert_eq!(ids(&around), [21]);
        assert!(around.seen.0.is_empty());
    });
}

/// Give the next key of the group, as its controller does once every client has it.
fn changes<'id>(engine: &mut Two<'_, 'id>, around: &mut Beside<'id>, id: u8) {
    // The round that is owed writes the key's removal, once the group's air is quiet.
    if engine.bss(group_key(id), &mut around.turn()) == Rest::Round {
        let _ = engine.round(&mut around.turn());
    }
}

/// The group's key changes while a frame of it is on the air and another is laid: the first ends under the key it went
/// under, the other goes under the next one, whose numbers begin anew, and no frame is lost. Only then it is told.
#[test]
fn the_groups_key_changes_between_two_frames() {
    on_protected(|engine, mut around| {
        install(engine, &mut around, 1);
        offer(engine, &mut around, (ALL, UP0), 21..24);
        changes(engine, &mut around, 2);
        assert_eq!(
            commanded::ends(engine, &mut around),
            [],
            "one is on the air"
        );
        let mut told = Vec::new();
        for _ in 0..3 {
            ends(engine, &mut around, BEST_EFFORT, Air::Ack);
            told.extend(commanded::ends(engine, &mut around));
        }
        assert_eq!(told, [End::GroupKeyed(Done::Done)]);
        assert_eq!(ids(&around), [21, 22, 23]);
        assert_eq!(numbers(&around), [(1, 1), (1, 2), (2, 2)]);
        let keys = [
            KeyWritten::Installed,
            KeyWritten::Removed,
            KeyWritten::Installed,
        ];
        assert_eq!(key_ends(&around), keys);
        assert!(around.seen.0.is_empty(), "no frame was lost");
    });
}

/// With nothing of the group on the air the next key is there at once, and the one after it too: two identifiers take
/// turns.
#[test]
fn a_quiet_groups_key_changes_at_once_and_again() {
    on_protected(|engine, mut around| {
        install(engine, &mut around, 1);
        for id in [2, 1, 2] {
            changes(engine, &mut around, id);
            assert_eq!(
                commanded::ends(engine, &mut around),
                [End::GroupKeyed(Done::Done)]
            );
            offer(engine, &mut around, (ALL, UP0), 21..22);
            ends(engine, &mut around, BEST_EFFORT, Air::Ack);
            assert_eq!(numbers(&around).pop(), Some((1, id)));
            assert_eq!(engine.parts.1.last_number().value(), 1);
        }
    });
}

/// The key changes inside the window behind a DTIM beacon: what was announced goes in it yet, under the next key.
#[test]
fn a_window_goes_on_over_a_change_of_the_key() {
    on_protected(|engine, mut around| {
        clients_keyed(engine, &mut around);
        install(engine, &mut around, 1);
        sleeps(engine, &mut around, CLIENT_A);
        offer(engine, &mut around, (ALL, UP0), 21..23);
        beacon(engine, &mut around);
        assert_eq!(numbers(&around), [(1, 1)]);
        changes(engine, &mut around, 2);
        let mut told = Vec::new();
        for _ in 0..2 {
            ends(engine, &mut around, BEST_EFFORT, Air::Ack);
            told.extend(commanded::ends(engine, &mut around));
        }
        assert_eq!(told, [End::GroupKeyed(Done::Done)]);
        assert_eq!(numbers(&around), [(1, 1), (1, 2)]);
        assert_eq!(traffic(engine, &around), GroupTraffic::Nothing);
    });
}

/// A key that finds no place to go is given back erased, and its command ends: of a network without protection, of one
/// that stops behind it, and of data that stopped with the key before on its way out.
#[test]
fn a_key_that_does_not_go_comes_back() {
    on_group(|engine, mut around| {
        changes(engine, &mut around, 2);
        assert_eq!(
            commanded::ends(engine, &mut around),
            [End::GroupKeyed(Done::Stopped)]
        );
        assert!(key_ends(&around).is_empty());
    });
    on_protected(|engine, mut around| {
        install(engine, &mut around, 1);
        offer(engine, &mut around, (ALL, UP0), 21..22);
        changes(engine, &mut around, 2);
        let _ = engine.bss(BssCommand::Stop(tickets().stop), &mut around.turn());
        assert_eq!(
            commanded::ends(engine, &mut around),
            [End::GroupKeyed(Done::Stopped)],
            "the stop waits for what is on the air"
        );
        ends(engine, &mut around, BEST_EFFORT, Air::Ack);
        assert_eq!(commanded::ends(engine, &mut around), [End::Stopped]);
        let keys = [KeyWritten::Installed, KeyWritten::Removed];
        assert_eq!(key_ends(&around), keys);
    });
    on_protected(|engine, mut around| {
        install(engine, &mut around, 1);
        offer(engine, &mut around, (ALL, UP0), 21..22);
        changes(engine, &mut around, 2);
        let _ = stop_data!(engine, &mut around.turn());
        assert_eq!(
            commanded::ends(engine, &mut around),
            [End::GroupKeyed(Done::Stopped)]
        );
    });
}
