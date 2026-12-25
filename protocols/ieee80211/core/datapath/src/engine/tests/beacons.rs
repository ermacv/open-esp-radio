//! A BSS's beacons and its answers to those who look for it: when they go, what they say and what
//! waits for them.

use super::clients_commanded::tickets;
use super::sleep::{Beside, Two, says as powers};
use super::*;
use oer_portable_values_bounded::bits::U8;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AccessPointReceive, ReceiveRule as Receives, SupportedFilter,
};
use oer_protocols_ieee80211_core_upper_mac::protection::{BasicRates, BssProtection};
use oer_protocols_ieee80211_testing_model::BeaconQueue;
use oer_protocols_ieee80211_wire::ap::profile::{
    Advertisement, ApChannel, LegacyRates, WmmParameters,
};
use oer_protocols_ieee80211_wire::beacon::DtimPeriod;
use oer_protocols_ieee80211_wire::channel::{Channel, ChannelWidth};
use oer_protocols_ieee80211_wire::extensions::wmm::{TxopLimit, Uapsd, WmmAcParameters};
use oer_protocols_ieee80211_wire::ht::{HtCapabilityInfo, HtLocalCapabilities};
use oer_protocols_ieee80211_wire::management::CapabilityInformation;
use oer_protocols_ieee80211_wire::protection::ApBssProtection;
use oer_protocols_ieee80211_wire::security::BssSecurityElements;
use oer_protocols_ieee80211_wire::ssid::Ssid;
use oer_protocols_ieee80211_wire::tsf::{BeaconInterval, TimeUnits};
use std::vec;

const UP0: WmmUserPriority = WmmUserPriority::UP0;
const ALL: [u8; 6] = [0xff; 6];
const SSID: &[u8] = b"ap";
/// A hundred time units.
pub(super) const INTERVAL: u64 = 102_400;
/// How long a Probe Response waits for the air.
const ANSWERS: u64 = 20_000;

const ADVERTISEMENT: Advertisement = {
    let access = WmmAcParameters {
        admission_control_mandatory: false,
        aifsn: U8::constant::<3>(),
        ecw_min: U8::constant::<4>(),
        ecw_max: U8::constant::<10>(),
        txop_limit: TxopLimit::new(0),
    };
    let Some(wmm) = WmmParameters::new(4, Uapsd::NotSupported, [access; 4]) else {
        panic!("the parameters fit their fields");
    };
    let ht = HtLocalCapabilities::new(HtCapabilityInfo::from_bytes([0x0c, 0x10]), 3, 0xff, 1);
    let rates = LegacyRates::new(
        [0x8b, 0x96, 0x82, 0x84, 0x0c, 0x18, 0x30, 0x60],
        [0x6c, 0x12, 0x24, 0x48],
    );
    let said = CapabilityInformation::from_bytes([0x21, 0x04]);
    match Advertisement::new(rates, ht, wmm, said) {
        Some(advertisement) => advertisement,
        None => panic!("privacy is not the hardware's"),
    }
};

/// What a BSS says of itself, every `dtim`th beacon a DTIM one.
pub(super) fn says(dtim: u8) -> BssSays {
    let channel = Channel::ghz2_4(6, ChannelWidth::Mhz20).unwrap();
    BssSays {
        advertisement: ADVERTISEMENT,
        ssid: Ssid::new(SSID).unwrap(),
        channel: ApChannel::new(channel, &ADVERTISEMENT).unwrap(),
        interval: BeaconInterval::new(TimeUnits::new(100)).unwrap(),
        dtim: DtimPeriod::new(dtim).unwrap(),
        security: BssSecurityElements::OPEN,
        answers: Duration::from_micros(ANSWERS),
    }
}

/// Start the open BSS of `dtim`: the first beacon is written at once.
pub(super) fn start<'id>(engine: &mut Two<'_, 'id>, around: &mut Beside<'id>, dtim: u8) {
    let facts = BssFacts {
        bss: BssData {
            edca: lives(AP_LIFETIME),
            ..BssData::unknown()
        },
        rule: AccessPointReceive {
            filter: SupportedFilter::new(Receives::BSS_MEMBER.union(Receives::ProbeRequests.set()))
                .unwrap(),
        },
        group_rate: PhyRate::Legacy(LegacyRate::Ofdm6M),
        says: says(dtim),
    };
    let place = std::boxed::Box::leak(std::boxed::Box::new(MaybeUninit::uninit()));
    let facts = Occupied::fill(place, facts);
    let start = BssCommand::Start(tickets().start, facts, BssKeys::Open);
    let _ = engine.bss(start, &mut around.turn());
    let end = engine.bss_ended(&mut around.port).expect("the start ended");
    assert!(matches!(
        end.part().1,
        BssEndWord::Started(Starts::Started, None)
    ));
}

/// Over an access point with two clients linked and carrying, its beacon's chains on `queue`.
pub(super) fn on(
    queue: BeaconQueue,
    act: impl for<'e, 'id> FnOnce(&'e mut Two<'e, 'id>, Beside<'id>),
) {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = MaybeUninit::<RoomOf<Two<'_, '_>>>::uninit();
        let (engine, mut around) = access_point(run, &mut slot, 8);
        around.port.set_beacons(queue);
        for category in WmmAccessCategory::ALL {
            around.port.set_air(category, Air::Ack);
        }
        act(engine, around);
    });
}

const QUEUES: [BeaconQueue; 2] = [BeaconQueue::Apart, BeaconQueue::WithVoice];

/// It is `micros` now, and the engine has its turn at each deadline until then.
fn pass_to<'id>(engine: &mut Two<'_, 'id>, around: &mut Beside<'id>, micros: u64) {
    while let Some(due) = engine.deadline().filter(|due| due.as_micros() <= micros) {
        around.micros = around.micros.max(due.as_micros());
        let _ = engine.due(&mut around.turn());
        settle(engine, around);
    }
    around.micros = around.micros.max(micros);
}

/// Every chain that the air answered is settled, and what goes behind it goes.
fn settle<'id>(engine: &mut Two<'_, 'id>, around: &mut Beside<'id>) {
    for _ in 0..6 {
        let _ = engine.transmitted(&mut around.turn());
    }
}

/// The frames that went from the `from`th publication on, by their first octet.
fn went(around: &Beside<'_>, from: usize) -> Vec<u8> {
    let went = around.port.published()[from..].iter();
    went.flat_map(|went| &went.frames)
        .map(|frame| frame[0] & 0xfc)
        .collect()
}

/// The beacons that went, each its TIM's count, period, group bit and first octet of the map.
fn beacons(around: &Beside<'_>) -> Vec<[u8; 4]> {
    let frames = around.port.published().iter().flat_map(|went| &went.frames);
    frames
        .filter(|frame| frame[0] == 0x80)
        .map(|frame| {
            let mut rest = &frame[36..];
            while rest[0] != 5 {
                rest = &rest[2 + usize::from(rest[1])..];
            }
            [rest[2], rest[3], rest[4], rest[5]]
        })
        .collect()
}

/// A Probe Request of `from` for `ssid`, to everybody.
pub(super) fn looks(from: [u8; 6], ssid: &[u8]) -> Vec<u8> {
    let mut frame = vec![0x40, 0, 0, 0];
    frame.extend_from_slice(&ALL);
    frame.extend_from_slice(&from);
    frame.extend_from_slice(&ALL);
    frame.extend_from_slice(&[0, 0, 0, ssid.len() as u8]);
    frame.extend_from_slice(ssid);
    frame.extend_from_slice(&[1, 4, 0x82, 0x84, 0x8b, 0x96]);
    frame
}

/// The station whose address ends with `from` looks for `ssid`.
pub(super) fn asks<'id>(
    engine: &mut Two<'_, 'id>,
    around: &mut Beside<'id>,
    from: u8,
    ssid: &[u8],
) {
    around
        .port
        .land(&looks([2, 0, 0, 0, 0, from], ssid), receive::meta());
    let mut rest = engine.received(&mut around.turn());
    while rest == Rest::Round {
        rest = engine.round(&mut around.turn());
    }
}

/// The first beacon goes at the TSF's zero and is a DTIM one, and each later one at its time: what
/// was missed is not made up for, and the count goes on as if it had gone.
#[test]
fn beacons_go_at_their_times_and_count_by_them() {
    for queue in QUEUES {
        on(queue, |engine, mut around| {
            around.micros = 5_000;
            start(engine, &mut around, 3);
            settle(engine, &mut around);
            assert_eq!(beacons(&around), [[0, 3, 0, 0]]);
            let zero = around.port.state().access_point.tsf.unwrap().as_micros();
            assert_eq!(
                engine.deadline(),
                Some(Instant::from_micros(zero + INTERVAL))
            );
            pass_to(engine, &mut around, zero + INTERVAL);
            assert_eq!(beacons(&around)[1..], [[2, 3, 0, 0]]);
            // Nobody had a turn for three intervals and a half: one goes, that of the last time.
            around.micros = zero + 4 * INTERVAL + INTERVAL / 2;
            let _ = engine.due(&mut around.turn());
            settle(engine, &mut around);
            assert_eq!(beacons(&around)[2..], [[2, 3, 0, 0]]);
            assert_eq!(
                engine.deadline(),
                Some(Instant::from_micros(zero + 5 * INTERVAL))
            );
        });
    }
}

/// A beacon says for whom frames wait as it is written: for each client that sleeps, and for the
/// group in a DTIM beacon alone, behind which alone the group's go, before a client's.
#[test]
fn a_beacon_says_for_whom_frames_wait() {
    for queue in QUEUES {
        on(queue, |engine, mut around| {
            start(engine, &mut around, 2);
            settle(engine, &mut around);
            let _ = powers(engine, &mut around, CLIENT_B, StaPowerManagement::PowerSave);
            for (id, to) in [(1, ALL), (2, CLIENT_B)] {
                around.net.offer(id, UP0, to);
            }
            let _ = engine.offered(&mut around.turn());
            assert_eq!(around.port.published().len(), 1, "B sleeps");
            // B's identifier is two.
            pass_to(engine, &mut around, INTERVAL + 10);
            assert_eq!(beacons(&around)[1..], [[1, 2, 0, 0b100]]);
            assert_eq!(around.port.published().len(), 2);
            pass_to(engine, &mut around, 2 * INTERVAL + 10);
            assert_eq!(beacons(&around)[2..], [[0, 2, 1, 0b100]]);
            assert_eq!(went(&around, 2), [0x80, 0x08], "the group's behind it");
        });
    }
}

/// From a target time until its beacon ended nothing else of the access point's starts. The beacon
/// goes as soon as the chain before it was settled, also where voice has its queue.
#[test]
fn nothing_starts_between_a_target_time_and_its_beacons_end() {
    for queue in QUEUES {
        on(queue, |engine, mut around| {
            start(engine, &mut around, 1);
            settle(engine, &mut around);
            let voice = WmmAccessCategory::Voice;
            around.port.set_air(voice, Air::Hold);
            around.port.set_air_of(TxContender::Beacon, Air::Hold);
            around.net.offer(1, WmmUserPriority::UP6, CLIENT_A);
            let _ = engine.offered(&mut around.turn());
            assert_eq!(went(&around, 1), [0x88], "voice is on the air");
            around.micros = INTERVAL + 10;
            let _ = engine.due(&mut around.turn());
            around.net.offer(2, UP0, CLIENT_B);
            let _ = engine.offered(&mut around.turn());
            let apart = queue == BeaconQueue::Apart;
            assert_eq!(went(&around, 2).len(), usize::from(apart));
            // Voice is answered, and more of it waits: the beacon goes first.
            around.net.offer(3, WmmUserPriority::UP6, CLIENT_A);
            let _ = engine.offered(&mut around.turn());
            around.port.set_air(voice, Air::Ack);
            let _ = engine.transmitted(&mut around.turn());
            assert_eq!(went(&around, 2), [0x80]);
            around.port.set_air_of(TxContender::Beacon, Air::Ack);
            settle(engine, &mut around);
            assert_eq!(went(&around, 3).len(), 2, "both go behind its end");
        });
    }
}

/// The rest ends at the next target time though the last beacon is on the air yet and has the one
/// block: none is written then, and the data goes on.
#[test]
fn a_beacon_that_does_not_end_holds_nobody_past_the_next_time() {
    on(BeaconQueue::Apart, |engine, mut around| {
        around.port.set_air_of(TxContender::Beacon, Air::Hold);
        start(engine, &mut around, 1);
        around.net.offer(1, UP0, CLIENT_A);
        let _ = engine.offered(&mut around.turn());
        assert_eq!(went(&around, 0), [0x80]);
        around.micros = INTERVAL + 10;
        let _ = engine.due(&mut around.turn());
        assert_eq!(went(&around, 0), [0x80, 0x88]);
        assert_eq!(
            engine.deadline(),
            Some(Instant::from_micros(2 * INTERVAL)),
            "the one after it is awaited"
        );
    });
}

/// A beacon that never went opens no window, and the next one is written anew.
#[test]
fn a_beacon_that_did_not_go_lets_nobody_go() {
    on(BeaconQueue::WithVoice, |engine, mut around| {
        start(engine, &mut around, 1);
        settle(engine, &mut around);
        let _ = powers(engine, &mut around, CLIENT_A, StaPowerManagement::PowerSave);
        around.net.offer(1, UP0, ALL);
        let _ = engine.offered(&mut around.turn());
        // Voice has the queue for a whole interval.
        around.port.set_air(WmmAccessCategory::Voice, Air::Hold);
        around.net.offer(2, WmmUserPriority::UP6, CLIENT_B);
        let _ = engine.offered(&mut around.turn());
        around.micros = INTERVAL + 10;
        let _ = engine.due(&mut around.turn());
        around.micros = 2 * INTERVAL + 10;
        let _ = engine.due(&mut around.turn());
        assert_eq!(went(&around, 1), [0x88], "neither a beacon nor the group's");
        around.port.set_air(WmmAccessCategory::Voice, Air::Ack);
        settle(engine, &mut around);
        assert_eq!(
            went(&around, 2),
            [0x80, 0x08],
            "the second beacon, then the group's"
        );
    });
}

/// Who looks for the network or for any is answered, one at a time and once, from what the beacons
/// say; who looks for another is not, and no controller hears of either.
#[test]
fn who_looks_for_the_network_is_answered_once() {
    on(BeaconQueue::Apart, |engine, mut around| {
        start(engine, &mut around, 1);
        settle(engine, &mut around);
        around.port.set_air(WmmAccessCategory::Voice, Air::Hold);
        asks(engine, &mut around, 0x71, b"other");
        assert!(went(&around, 1).is_empty());
        asks(engine, &mut around, 0x72, b"");
        assert_eq!(went(&around, 1), [0x50]);
        // While it is on its way one waits, and the next is dropped.
        asks(engine, &mut around, 0x73, SSID);
        asks(engine, &mut around, 0x74, SSID);
        around.port.set_air(WmmAccessCategory::Voice, Air::NoAck);
        settle(engine, &mut around);
        let answers: Vec<_> = around.port.published()[1..]
            .iter()
            .map(|went| went.frames[0][9])
            .collect();
        assert_eq!(
            answers,
            [0x72, 0x73],
            "each once, though nobody acknowledged"
        );
        assert!(around.told.frames.is_empty());
        assert!(around.told.strangers.is_empty());
    });
}

/// The members' protection is in the next beacon and in the next answer.
#[test]
fn the_beacon_says_what_the_members_ask() {
    on(BeaconQueue::Apart, |engine, mut around| {
        start(engine, &mut around, 1);
        settle(engine, &mut around);
        let asks = ApBssProtection {
            non_erp_present: true,
            ..ApBssProtection::default()
        };
        let command = BssCommand::Protection(tickets().protection, asks);
        let _ = engine.bss(command, &mut around.turn());
        pass_to(engine, &mut around, INTERVAL + 10);
        let erp: Vec<_> = around
            .port
            .published()
            .iter()
            .map(|went| {
                let frame = &went.frames[0];
                let at = frame.windows(2).position(|element| element == [42, 1]);
                frame[at.unwrap() + 2]
            })
            .collect();
        assert_eq!(erp, [0, 1]);
    });
}

/// What a BSS asks of its transmitters by itself, its basic rates and its preamble, holds from its
/// start: a network whose members ask for nothing is told no protection.
#[test]
fn a_bss_goes_by_its_own_rates_from_its_start() {
    on(BeaconQueue::Apart, |engine, mut around| {
        start(engine, &mut around, 1);
        let asks = engine.parts.0.plane.bss().protection;
        let rates = &ADVERTISEMENT.legacy_rates;
        assert_eq!(
            asks,
            BssProtection {
                basic_rates: BasicRates::from_rate_elements(rates.supported(), rates.extended()),
                short_preamble: true,
                ..BssProtection::UNPROTECTED
            }
        );
    });
}

/// The radio stops under a BSS that runs, and nothing beacons any more. Its stop brings the place of
/// its facts back all the same, and another one starts.
#[test]
fn a_radio_that_stopped_under_a_bss_gives_its_facts_back() {
    on(BeaconQueue::Apart, |engine, mut around| {
        start(engine, &mut around, 1);
        settle(engine, &mut around);
        let _ = ap_flowing(&mut *engine).stop(&mut around.turn());
        assert_eq!(engine.deadline(), None);
        let _ = engine.bss(BssCommand::Stop(tickets().stop), &mut around.turn());
        let end = engine.bss_ended(&mut around.port).expect("the stop ended");
        assert!(matches!(end.part().1, BssEndWord::Stopped(Some(_))));
    });
}

/// A stop ends the beacons and the TSF, with one on the air told behind its end.
#[test]
fn a_stop_ends_the_beacons() {
    on(BeaconQueue::Apart, |engine, mut around| {
        around.port.set_air_of(TxContender::Beacon, Air::Hold);
        start(engine, &mut around, 1);
        let _ = engine.bss(BssCommand::Stop(tickets().stop), &mut around.turn());
        assert_eq!(around.port.state().access_point.tsf, None);
        assert_eq!(engine.deadline(), None);
        assert!(engine.bss_ended(&mut around.port).is_none());
        around.port.set_air_of(TxContender::Beacon, Air::Ack);
        settle(engine, &mut around);
        let end = engine.bss_ended(&mut around.port).expect("the stop ended");
        assert!(matches!(end.part().1, BssEndWord::Stopped(Some(_))));
        assert_eq!(around.port.published().len(), 1);
    });
}
