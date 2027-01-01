//! The beacons of an access point that protects them, over whole links.

use oer_portable_crypto_contracts_engine::Aes128Key;
use oer_portable_crypto_software_aes::SoftwareAes128;
use oer_protocols_ieee80211_core_security_cipher::bip::protect;
use oer_protocols_ieee80211_core_security_rsn::Ptk;
use oer_protocols_ieee80211_core_security_rsn::bip::BipPacketNumber;
use oer_protocols_ieee80211_core_security_rsn::frames::RsnBigtk;
use oer_protocols_ieee80211_wire::bip::{BigtkKeyId, MANAGEMENT_MIC_ELEMENT_LEN};
use oer_protocols_ieee80211_wire::management::AidField;
use oer_protocols_ieee80211_wire::station_beacon::{HtOperationSaid, parse_sta_beacon};

use super::super::beacons::Beacons;
use super::management::{associated, message3_of, opened, rekey_of};
use super::*;
use crate::link_monitor::tests::POLICY as WATCH;

/// A key of beacons: its number, and the octet that it is of.
pub(super) type Key = (BigtkKeyId, u8);
pub(super) const OLD: Key = (BigtkKeyId::Six, 0x31);
const NEW: Key = (BigtkKeyId::Seven, 0x32);
/// One that the access point never gave.
const WRONG: Key = (BigtkKeyId::Six, 0x33);

/// Key data with a group key of `gtk`, an IGTK, and the BIGTK `bigtk` whose last beacon had `number`.
fn key_data(rsn: Option<&[u8]>, gtk: u8, bigtk: Key, number: u8) -> Vec<u8> {
    let mut plain = Vec::from(rsn.unwrap_or(&[]));
    plain.extend([0xdd, 22, 0, 0x0f, 0xac, 1, 1, 0]);
    plain.extend([gtk; 16]);
    plain.extend([0xdd, 28, 0, 0x0f, 0xac, 9, 4, 0, 1, 0, 0, 0, 0, 0]);
    plain.extend([0x77; 16]);
    let id = match bigtk.0 {
        BigtkKeyId::Six => 6,
        BigtkKeyId::Seven => 7,
    };
    plain.extend([0xdd, 28, 0, 0x0f, 0xac, 14, id, 0, number, 0, 0, 0, 0, 0]);
    plain.extend([bigtk.1; 16]);
    plain.push(0xdd);
    plain.resize(plain.len().next_multiple_of(8), 0);
    plain
}

pub(super) fn message3(ptk: &Ptk, counter: u64, bigtk: Key, number: u8) -> Vec<u8> {
    let mut rsn = RSN;
    rsn[20] |= 0x80;
    message3_of(ptk, counter, &key_data(Some(&rsn), 0x99, bigtk, number))
}

/// `beacon` protected under `key` as the access point's one numbered `number`.
pub(super) fn protected(beacon: &[u8], key: Key, number: u8) -> Vec<u8> {
    let mut frame = Vec::from(beacon);
    frame.resize(frame.len() + MANAGEMENT_MIC_ELEMENT_LEN, 0);
    let number = oer_portable_values_bounded::bits::U64::new(number.into()).unwrap();
    let octets = Aes128Key::copy_from(&[key.1; 16]);
    protect(&mut SoftwareAes128, key.0, &octets, number, &mut frame).unwrap();
    frame
}

/// The network's beacon on channel 6 with `elements` behind its own.
fn saying(elements: &[u8]) -> Vec<u8> {
    [&beacon()[..], elements].concat()
}

/// A link to an access point that protects its beacons by [`OLD`], the last one numbered 9, watched for its
/// silence.
fn connected<'id>(mint: Mint<'id, TestPools>) -> (World<'id>, Ptk) {
    let (mut world, ptk, _) = associated(mint);
    world.station.config.policy = waits(WATCH);
    world.receive(at(33), &message3(&ptk, 2, OLD, 9));
    assert!(world.station.is_connected());
    world.take();
    (world, ptk)
}

/// Until when the link stands without another word of the access point's.
fn silent_until(world: &World<'_>) -> Option<Instant> {
    world.station.poll_deadline()
}

/// Run to the end of the link, no frame coming but `answer` to each probe: when, and why.
fn ends(world: &mut World<'_>, answer: Option<&[u8]>) -> (Instant, StaDisconnectReason) {
    let mut now = world.next();
    let mut asked = world.frames.len();
    for _ in 0..100 {
        now = world.advance();
        if let Some(answer) = answer
            && world.frames.len() > asked
            && world.station.is_connected()
        {
            world.receive(now, answer);
        }
        asked = world.frames.len();
        if !world.station.is_connected() {
            break;
        }
    }
    let why = world.take().into_iter().find_map(|seen| match seen {
        Seen::Notify(StaNotice::Disconnected(why)) => Some(why),
        _ => None,
    });
    (now, why.expect("the link ended"))
}

/// What every frame of nobody's does to a link: nothing, but for the count.
fn does_nothing(frame: &[u8], refused: Option<BeaconRefusal>) {
    installed(|mint| {
        let (mut world, _) = connected(mint);
        world.receive(at(1_000), &protected(&beacon(), OLD, 10));
        let (until, sent) = (silent_until(&world), world.frames.len());
        world.take();
        world.receive(at(2_000), frame);
        assert!(world.station.is_connected());
        assert_eq!(world.losses.refused, Vec::from_iter(refused));
        assert_eq!(world.take(), [], "{refused:?}");
        assert_eq!((silent_until(&world), world.frames.len()), (until, sent));
        // The network's next beacon is read as before.
        world.receive(at(2_100), &protected(&beacon(), OLD, 11));
        assert_eq!(silent_until(&world), Some(at(2_100 + 6_000)));
    });
}

/// A forged move, a forged channel and a forged beacon that says nothing new change nothing, whatever is wrong
/// with them, and hold no link.
#[test]
fn a_beacon_that_is_not_the_access_points_changes_nothing() {
    let moves = saying(&[37, 3, 1, 1, 0]);
    for forged in [beacon().to_vec(), moves, beacon_on(1).to_vec()] {
        does_nothing(&forged, Some(BeaconRefusal::Unprotected));
        does_nothing(&protected(&forged, WRONG, 11), Some(BeaconRefusal::Forged));
        does_nothing(&protected(&forged, OLD, 10), Some(BeaconRefusal::Replayed));
        does_nothing(
            &protected(&forged, NEW, 11),
            Some(BeaconRefusal::UnknownKey),
        );
        // Its transmitter's address or its BSSID alone is ours.
        for address in [10, 16] {
            let mut mixed = protected(&forged, OLD, 11);
            mixed[address + 5] ^= 1;
            does_nothing(&mixed, Some(BeaconRefusal::Unprotected));
        }
    }
}

/// The octets that the access point's MIC does not cover are its Timestamp's, and no others.
#[test]
fn a_beacon_is_proven_but_for_its_timestamp() {
    let whole = protected(&beacon(), OLD, 10);
    for octet in 24..whole.len() {
        installed(|mint| {
            let (mut world, _) = connected(mint);
            let mut changed = whole.clone();
            changed[octet] ^= 1;
            world.receive(at(1_000), &changed);
            assert_eq!(world.losses.refused.is_empty(), octet < 32, "octet {octet}");
        });
    }
}

/// A Probe Response says nothing of the network, whomever it is to: anybody can send it.
#[test]
fn a_probe_response_says_nothing() {
    let mut answer = saying(&[37, 3, 1, 1, 0]);
    answer[0] = 0x50;
    does_nothing(&answer, None);
    answer[4..10].copy_from_slice(&LOCAL);
    does_nothing(&answer, None);
}

/// An open announcement of a move is dropped where the beacons are protected, and followed where they are not.
#[test]
fn an_open_announcement_moves_a_station_without_a_key_of_beacons_alone() {
    let mut announced = beacon()[..24].to_vec();
    (announced[0], announced[1]) = (0xd0, 0);
    announced.extend([4, 4, 0, 81, 1, 0]);
    does_nothing(&announced, None);
    installed(|mint| {
        let (mut world, _, _) = super::management::connected(mint);
        world.receive(at(2_000), &announced);
        assert!(world.take().contains(&Seen::Retune(1)));
    });
}

/// The words of how the beacons are read, of what was seen.
fn news(seen: Vec<Seen>) -> Vec<BeaconsStand> {
    let word = |seen| match seen {
        Seen::Notify(StaNotice::Beacons(stand)) => Some(stand),
        _ => None,
    };
    seen.into_iter().filter_map(word).collect()
}

/// The transaction of the SA Query Request that went last.
fn asked(world: &World<'_>) -> [u8; 2] {
    let request = world.frames.last().unwrap();
    assert_eq!(request[..2], [0xd0, 0x40], "under the pairwise key");
    assert_eq!(request[32..34], [8, 0]);
    request[34..36].try_into().unwrap()
}

/// An access point whose beacons the station cannot prove is asked by an SA Query, and its answer holds the link,
/// again and again. The application hears once that the beacons are not read, with their counts, and once that they
/// are again. A Probe Response holds nothing.
#[test]
fn a_link_stands_by_the_protected_answers_of_its_access_point() {
    let refused = BeaconRefusals {
        unprotected: 1,
        forged: 2,
        ..BeaconRefusals::NONE
    };
    installed(|mint| {
        let (mut world, _) = connected(mint);
        let before = world.frames.len();
        world.receive(at(900), &protected(&beacon(), WRONG, 11));
        world.receive(at(1_000), &protected(&beacon(), OLD, 11));
        assert_eq!(news(world.take()), [BeaconsStand::Proven]);
        for number in [12, 13] {
            world.receive(at(3_000), &protected(&beacon(), WRONG, number));
        }
        world.receive(at(3_000), &beacon());
        let mut now = at(1_000 + 6_000);
        for (round, number) in [(0, 40), (1, 41), (2, 42)] {
            assert_eq!(world.advance(), now);
            let told = news(world.take());
            assert_eq!(
                told,
                [BeaconsStand::Refused(refused)][..usize::from(round == 0)]
            );
            let [low, high] = asked(&world);
            let mut open = beacon();
            open[0] = 0x50;
            open[4..10].copy_from_slice(&LOCAL);
            world.receive(now, &open);
            let answered = now.saturating_add(Duration::from_millis(10));
            world.receive_verified(answered, &opened(0xd0, number, &[8, 1, low, high]));
            now = answered.saturating_add(WATCH.answered.get());
            assert_eq!(silent_until(&world), Some(now), "round {round}");
        }
        world.receive(now, &protected(&beacon(), OLD, 14));
        assert_eq!(news(world.take()), [BeaconsStand::Proven]);
        assert_eq!(
            silent_until(&world),
            Some(now.saturating_add(WATCH.silence.get()))
        );
        let probes = world.frames[before..]
            .iter()
            .filter(|frame| frame[0] == 0x40);
        assert_eq!(probes.count(), 0);
    });
}

/// One that does not answer is lost, whatever answers a probe in its name; the reason has the counts of what came
/// meanwhile, and is of any silent access point's where nothing did.
#[test]
fn an_access_point_that_does_not_answer_under_the_key_is_lost() {
    let mut open = beacon();
    open[0] = 0x50;
    open[4..10].copy_from_slice(&LOCAL);
    let over =
        at(1_000 + 6_000).saturating_add(crate::policy::tests::VALUES.sa_query.timeout.get());
    for forged in [0, 3] {
        installed(|mint| {
            let (mut world, _) = connected(mint);
            world.receive(at(1_000), &protected(&beacon(), OLD, 11));
            for _ in 0..forged {
                world.receive(at(3_000), &protected(&beacon(), NEW, 12));
            }
            let why = match forged {
                0 => StaDisconnectReason::Lost,
                unknown_key => StaDisconnectReason::BeaconsRefused(BeaconRefusals {
                    unknown_key,
                    ..BeaconRefusals::NONE
                }),
            };
            assert_eq!(ends(&mut world, Some(&open)), (over, why));
            assert!(world.deauthentications.contains(&ReasonCode::INACTIVITY));
        });
    }
}

/// Behind the network's move the station is silent until it hears its access point there, and cannot ask: a query
/// that was out is given up, and the watch counts the silence as without a key of beacons.
#[test]
fn a_station_that_may_not_ask_loses_a_silent_access_point_too() {
    installed(|mint| {
        let (mut world, _) = connected(mint);
        world.receive(at(1_000), &protected(&beacon(), OLD, 11));
        assert_eq!(world.advance(), at(7_000));
        asked(&world);
        let State::Associated(Associated {
            link: Link::Open(connected) | Link::Rsn(_, RsnStep::Connected(connected, _)),
            ..
        }) = &mut world.station.state
        else {
            panic!("it is connected");
        };
        connected.moves = Moves::Arrived;
        world.run(at(7_010));
        assert_eq!(
            ends(&mut world, None),
            (at(7_010 + 5 * 500), StaDisconnectReason::Lost)
        );
    });
}

/// A renewal brings the next key while the beacons go by the one before. The first beacon under the next one
/// ends that: who left the network knows it.
#[test]
fn both_keys_hold_until_the_first_beacon_under_the_new_one() {
    installed(|mint| {
        let (mut world, ptk) = connected(mint);
        world.receive(at(100), &protected(&beacon(), OLD, 10));
        let renewal = rekey_of(&ptk, 3, &key_data(None, 0x55, NEW, 4));
        world.receive_verified(at(200), &renewal);
        world.receive(at(300), &protected(&beacon(), OLD, 11));
        world.receive(at(400), &protected(&beacon(), OLD, 12));
        assert_eq!(world.losses.refused, []);
        world.receive(at(500), &protected(&beacon(), NEW, 4));
        assert_eq!(
            world.losses.refused,
            [BeaconRefusal::Replayed],
            "its last one's"
        );
        world.receive(at(600), &protected(&beacon(), NEW, 5));
        assert_eq!(world.losses.refused.len(), 1);
        world.receive(at(700), &protected(&beacon(), OLD, 13));
        assert_eq!(world.losses.refused[1..], [BeaconRefusal::UnknownKey]);
        assert_eq!(silent_until(&world), Some(at(600 + 6_000)));
    });
}

/// A key that comes again, by a Message 3 or by a renewal, does not open the numbers that were seen.
#[test]
fn a_key_that_comes_again_keeps_the_numbers_that_it_saw() {
    installed(|mint| {
        let (mut world, ptk) = connected(mint);
        world.receive(at(100), &protected(&beacon(), OLD, 20));
        world.receive_verified(at(200), &protected_received(message3(&ptk, 3, OLD, 9), 1));
        let renewal = rekey_of(&ptk, 4, &key_data(None, 0x55, OLD, 9));
        world.receive_verified(at(300), &renewal);
        world.receive(at(400), &protected(&beacon(), OLD, 20));
        assert_eq!(world.losses.refused, [BeaconRefusal::Replayed]);
        world.receive(at(500), &protected(&beacon(), OLD, 21));
        assert_eq!(world.losses.refused.len(), 1);
    });
}

/// The next number of a key that never came to use is the next key's, and the one before both ends then.
#[test]
fn a_second_renewal_before_a_beacon_leaves_the_last_two_keys() {
    let key = |(id, octet): Key| RsnBigtk::new(id, BipPacketNumber::ZERO, &[octet; 16]);
    let (again, anew) = ((BigtkKeyId::Six, 0x34), (BigtkKeyId::Seven, 0x35));
    let holds = |keys: &[Key], of: Key| {
        let mut beacons = Beacons::Open;
        for given in keys {
            beacons.install(&key(*given));
        }
        let frame = protected(&beacon(), of, 1);
        let Ok(crate::receive::Received::Management(management)) = crate::receive::classify(&frame)
        else {
            panic!("a beacon");
        };
        let bssid = Bssid::new(IndividualAddress::new(Eui48::new(BSSID)).unwrap()).unwrap();
        beacons.believes(&mut SoftwareAes128, management, bssid) == Ok(Believed::Whole)
    };
    for (keys, held, gone) in [
        (&[OLD, NEW][..], &[OLD, NEW][..], &[][..]),
        (&[OLD, NEW, again], &[NEW, again], &[OLD]),
        (&[OLD, NEW, anew], &[OLD, anew], &[NEW]),
        (&[OLD, again], &[again], &[OLD]),
    ] {
        assert!(held.iter().all(|of| holds(keys, *of)), "{keys:?}");
        assert!(!gone.iter().any(|of| holds(keys, *of)), "{keys:?}");
    }
}

/// The first beacon that verifies ends a link to another channel or another name than the open ones said. A
/// later one that names another channel is followed, as one of a network that went.
#[test]
fn the_first_proven_beacon_holds_the_open_ones_to_their_word() {
    let mut named = beacon();
    named[38] ^= 1;
    for (first, what) in [
        (beacon_on(1), BeaconContradiction::Channel),
        (named, BeaconContradiction::Name),
    ] {
        installed(|mint| {
            let (mut world, _) = connected(mint);
            world.receive(at(100), &protected(&first, OLD, 10));
            assert!(!world.station.is_connected());
            let left = StaNotice::Disconnected(StaDisconnectReason::BeaconContradicts(what));
            assert!(world.take().contains(&Seen::Notify(left)));
            assert!(!world.deauthentications.is_empty());
        });
    }
    installed(|mint| {
        let (mut world, _) = connected(mint);
        // A hidden name is no other.
        let mut hidden = beacon();
        hidden[38..46].fill(0);
        world.receive(at(100), &protected(&hidden, OLD, 10));
        assert!(world.station.is_connected());
        world.receive(at(200), &protected(&beacon_on(1), OLD, 11));
        assert!(world.station.is_connected());
        assert!(world.take().contains(&Seen::Retune(1)));
    });
}

/// On our primary channel a network that narrowed to 20 MHz contradicts nothing; one with its secondary channel
/// on the other side does.
#[test]
fn a_network_that_narrowed_is_no_other() {
    let ht = |second: u8| {
        let mut element = std::vec![61, 22, 6, second];
        element.resize(24, 0);
        saying(&element)
    };
    let ours = |width| Channel::ghz2_4(6, width).unwrap();
    // The secondary channel above and any width, below and any width, and none.
    let (above, below, none) = (ht(0b101), ht(0b111), ht(0));
    for (frame, stands, contradicts) in [
        (&above, ChannelWidth::Mhz40Above, None),
        (&none, ChannelWidth::Mhz40Above, None),
        (&below, ChannelWidth::Mhz20, None),
        (
            &below,
            ChannelWidth::Mhz40Above,
            Some(BeaconContradiction::Channel),
        ),
        (
            &above,
            ChannelWidth::Mhz40Below,
            Some(BeaconContradiction::Channel),
        ),
    ] {
        let mut beacons = Beacons::Open;
        beacons.install(&RsnBigtk::new(OLD.0, BipPacketNumber::ZERO, &[OLD.1; 16]));
        let aid = AidField::from_bytes([1, 0xc0]);
        let address = IndividualAddress::new(Eui48::new(BSSID)).unwrap();
        let network =
            oer_protocols_ieee80211_wire::multiple_bssid::NamedBss::alone(address).unwrap();
        let beacon = parse_sta_beacon(frame, network, aid, Band::Ghz2_4).unwrap();
        assert_ne!(beacon.observation.operation.ht, HtOperationSaid::Nothing);
        assert_eq!(
            beacons.contradicts(&beacon, ours(stands), SSID),
            contradicts
        );
        assert_eq!(
            beacons.contradicts(&beacon, ours(stands), b"other"),
            None,
            "once"
        );
    }
}
