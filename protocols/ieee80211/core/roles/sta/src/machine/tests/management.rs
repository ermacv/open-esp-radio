//! Full negotiated PMF exchanges: a frame to the station alone as the port gives it, opened behind
//! its CCMP header, and one to the group with independent CMAC wire vectors.
use super::*;
use oer_protocols_ieee80211_testing_model::engines::software;

const SA_QUERY: oer_protocols_ieee80211_core_security_rsn::sa_query::SaQueryNumbers =
    crate::policy::tests::VALUES.sa_query;
use oer_protocols_ieee80211_core_security_rsn::{Ptk, frames::RsnTxFrame};
use oer_protocols_ieee80211_wire::security::rsn::Akm;

#[test]
fn sa_query_requests_fresh_entropy_only_for_a_new_procedure() {
    let mut management = ManagementProtection::new();
    let mut random = Draws {
        draws: 0,
        gives: Gives::Nothing,
    };
    // Without a number none begins, and the next that is asked for draws again.
    assert_eq!(
        management.start_query(&mut random),
        Err(StaDisconnectReason::NoRandom)
    );
    assert!(management.turn(at(50), &SA_QUERY).is_none());
    random.gives = Gives::Octets;
    for _ in 0..2 {
        management.start_query(&mut random).unwrap();
        assert_eq!(random.draws, 2);
    }
    let Some(oer_protocols_ieee80211_wire::management_protection::SaQuery::Request { transaction }) =
        management.turn(at(50), &SA_QUERY)
    else {
        panic!("a new procedure owes its first request");
    };
    management.received_query(
        oer_protocols_ieee80211_wire::management_protection::SaQuery::Response { transaction },
    );
    management.start_query(&mut random).unwrap();
    assert_eq!(random.draws, 3);
}

// Generated with Python cryptography AES-CMAC.
// BIP IGTK id=4, key=[0x77;16] (NEW_KEY=[0x66;16]), initial IPN=1.
const GROUP_DEAUTH: &str =
    "c0000000ffffffffffff30055c11223330055c112233000007004c100400050000000000db3f777c91e12cc6";
const GROUP_DISASSOC: &str =
    "a0000000ffffffffffff30055c11223330055c112233000007004c10040005000000000063a38f10f91320f1";
const GROUP_ACTION: &str = "d0000000ffffffffffff30055c11223330055c11223300000302000001004c1004000500000000008999015cb0df67c2";
const GROUP_DEAUTH_NEXT: &str =
    "c0000000ffffffffffff30055c11223330055c112233000007004c10040006000000000009ec1021d7aa6cd8";
const GROUP_DEAUTH_NEW_KEY: &str =
    "c0000000ffffffffffff30055c11223330055c112233000007004c1004000200000000005bf93ec9371f8139";
/// The same key's Channel Switch Announcement and Protected Extended one, to channel 1 in one beacon.
pub(super) const GROUP_SWITCH: &str = "d0000000ffffffffffff30055c11223330055c1122330000000425030001014c10040005000000000003f7ec2f8cc42011";
pub(super) const GROUP_EXTENDED_SWITCH: &str = "d0000000ffffffffffff30055c11223330055c11223300000904005101014c10040005000000000013569eaff8fed859";

pub(super) fn wire(hex: &str) -> Vec<u8> {
    hex.as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u8::from_str_radix(core::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

/// The access point's protected frame of `subtype`, packet number `number` and `body`, as the port
/// gives it: opened, its CCMP header before it.
pub(super) fn opened(subtype: u8, number: u8, body: &[u8]) -> Vec<u8> {
    let mut frame = plain_disconnect(subtype, 0);
    frame.truncate(24);
    frame[1] = 0x40;
    frame.extend_from_slice(&[number, 0, 0, 0x20, 0, 0, 0, 0]);
    frame.extend_from_slice(body);
    frame
}

const DEAUTHENTICATION: u8 = 0xc0;
const DISASSOCIATION: u8 = 0xa0;
const ACTION: u8 = 0xd0;

/// The access point's Deauthentication under the pairwise key, of reason 7.
pub(super) fn protected_deauthentication() -> Vec<u8> {
    opened(DEAUTHENTICATION, 0x14, &[7, 0])
}

pub(super) fn plain_disconnect(subtype: u8, reason: u16) -> Vec<u8> {
    let mut frame = std::vec![0; 26];
    frame[0] = subtype;
    frame[4..10].copy_from_slice(&LOCAL);
    frame[10..16].copy_from_slice(&BSSID);
    frame[16..22].copy_from_slice(&BSSID);
    frame[24..].copy_from_slice(&reason.to_le_bytes());
    frame
}

pub(super) fn key_data(rsn: Option<&[u8]>, gtk: u8, igtk: u8) -> Vec<u8> {
    let mut plain = Vec::from(rsn.unwrap_or(&[]));
    plain.extend_from_slice(&[0xdd, 22, 0, 0x0f, 0xac, 1, 1, 0]);
    plain.extend_from_slice(&[gtk; 16]);
    plain.extend_from_slice(&[0xdd, 28, 0, 0x0f, 0xac, 9, 4, 0, 1, 0, 0, 0, 0, 0]);
    plain.extend_from_slice(&[igtk; 16]);
    if plain.len() % 8 != 0 {
        plain.push(0xdd);
    }
    while plain.len() % 8 != 0 {
        plain.push(0);
    }
    plain
}

pub(super) fn associated<'id>(mint: Mint<'id, TestPools>) -> (World<'id>, Ptk, Vec<u8>) {
    let mut rsn = RSN;
    rsn[20] |= 0x80;
    let mut beacon = wpa2_beacon();
    beacon[55..].copy_from_slice(&rsn);
    let (world, ptk) = associated_by(mint, &beacon);
    let m3 = message3(&ptk, 2);
    (world, ptk, m3)
}

/// The same by this `beacon` of the access point, up to its Message 3.
pub(super) fn associated_by<'id>(mint: Mint<'id, TestPools>, beacon: &[u8]) -> (World<'id>, Ptk) {
    wpa2_associated_by::<2>(mint, beacon)
}

/// The access point's Message 3 under `counter`.
fn message3(ptk: &Ptk, counter: u64) -> Vec<u8> {
    let mut rsn = RSN;
    rsn[20] |= 0x80;
    message3_of(ptk, counter, &key_data(Some(&rsn), 0x99, 0x77))
}

/// The same with this padded key data.
pub(super) fn message3_of(ptk: &Ptk, counter: u64, plain: &[u8]) -> Vec<u8> {
    let wrapped = software_wrap(ptk.kek(), plain).unwrap();
    let m3 = RsnTxFrame::<512>::message3(
        Akm::Psk,
        Eui48::new(LOCAL),
        oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(counter),
        ANONCE,
        [0; 8],
        wrapped.as_bytes(),
    )
    .unwrap()
    .authenticate(ptk, &mut software())
    .unwrap();
    eapol_frame(m3.as_bytes())
}

pub(super) fn connected<'id>(mint: Mint<'id, TestPools>) -> (World<'id>, Ptk, Vec<u8>) {
    let (mut world, ptk, m3) = associated(mint);
    world.receive(at(33), &m3);
    assert!(world.station.is_connected());
    world.take();
    (world, ptk, m3)
}

fn rekey(ptk: &Ptk, counter: u64, gtk: u8, igtk: u8) -> Vec<u8> {
    rekey_of(ptk, counter, &key_data(None, gtk, igtk))
}

/// A Group Message 1 with this padded key data.
pub(super) fn rekey_of(ptk: &Ptk, counter: u64, plain: &[u8]) -> Vec<u8> {
    let wrapped = software_wrap(ptk.kek(), plain).unwrap();
    let message = RsnTxFrame::<512>::group_message1(
        Akm::Psk,
        Eui48::new(LOCAL),
        oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(counter),
        [0; 8],
        wrapped.as_bytes(),
    )
    .unwrap()
    .authenticate(ptk, &mut software())
    .unwrap();
    protected_received(eapol_frame(message.as_bytes()), counter)
}

fn assert_released(world: &mut World<'_>) {
    assert!(matches!(world.station.state, State::Idle));
    assert!(world.link.is_none());
    assert!(world.no_keys());
    assert!(world.submitted.is_empty());
}

#[test]
fn only_authenticated_management_disconnects_end_the_negotiated_link() {
    let alone = [DEAUTHENTICATION, DISASSOCIATION].map(|of| (opened(of, 0x14, &[7, 0]), true));
    let group = [GROUP_DEAUTH, GROUP_DISASSOC].map(|vector| (wire(vector), false));
    for (valid, alone) in alone.into_iter().chain(group) {
        installed(|mint| {
            let (mut world, _, _) = connected(mint);
            // One to the group has its own proof, which its last octet is of.
            let forged: &[usize] = if alone {
                &[4, 10, 16]
            } else {
                &[4, 10, 16, 24, valid.len() - 1]
            };
            for position in forged {
                let mut changed = valid.clone();
                changed[*position] ^= 1;
                world.receive_verified(at(40), &changed);
                assert!(
                    world.station.is_connected(),
                    "forged frame at octet {position}"
                );
            }
            if alone {
                world.receive(at(45), &valid);
                assert!(world.station.is_connected(), "the port verified nothing");
                world.receive_verified(at(50), &valid);
            } else {
                world.receive(at(50), &valid);
            }
            assert!(!world.station.is_connected());
            assert_released(&mut world);
            assert_eq!(
                world
                    .take()
                    .iter()
                    .filter(|seen| matches!(
                        seen,
                        Seen::Notify(StaNotice::Disconnected(StaDisconnectReason::Peer {
                            reason_code: oer_protocols_ieee80211_wire::status::ReasonCode::INVALID_CLASS3_FRAME
                        }))
                    ))
                    .count(),
                1
            );
        });
    }
}

#[test]
fn a_refused_engine_drops_a_group_disconnect_without_advancing_its_replay_state() {
    installed(|mint| {
        let (mut world, _, _) = connected(mint);
        let valid = wire(GROUP_DEAUTH);
        let loads = world.engines.aes.loads;
        world.engines.aes.refuse = true;
        world.receive_verified(at(40), &valid);
        assert!(world.station.is_connected(), "a refused BIP key");
        assert_eq!(world.engines.aes.loads, loads + 1);
        world.engines.aes.refuse = false;
        world.receive(at(50), &valid);
        assert!(
            !world.station.is_connected(),
            "the same packet number still verifies"
        );
        assert_released(&mut world);
    });
}

#[test]
fn a_verified_query_is_answered_under_protection() {
    installed(|mint| {
        let (mut world, _, _) = connected(mint);
        let count = world.frames.len();
        let first = opened(ACTION, 10, &[8, 0, 0x12, 0x34]);
        world.receive(at(39), &first);
        assert_eq!(world.frames.len(), count, "the port verified nothing");
        world.receive_verified(at(40), &first);
        let response = world.frames.last().unwrap();
        assert_eq!(response[..2], [0xd0, 0x40]);
        assert_eq!(response[32..36], [8, 1, 0x12, 0x34]);
        world.receive_verified(at(45), &opened(ACTION, 12, &[8, 0, 0x22, 0x34]));
        assert_eq!(world.frames.last().unwrap()[32..36], [8, 1, 0x22, 0x34]);
    });
}

/// The link the station hands over says whether the association protects
/// its management frames: by it the data engine leaves a Block Ack Action
/// to the station to verify.
#[test]
fn the_handed_over_link_says_whether_its_management_frames_are_protected() {
    use oer_protocols_ieee80211_wire::frame::FrameProtection;
    let management = |world: &mut World<'_>| {
        let link = world.link.as_mut().expect("the link is handed over");
        link.data.peer.management
    };
    installed(|mint| {
        let (mut world, _, _) = connected(mint);
        assert_eq!(management(&mut world), FrameProtection::Protected);
    });
    installed(|mint| {
        let (mut world, _) = super::wpa2_connected::<2>(mint);
        assert_eq!(management(&mut world), FrameProtection::Unprotected);
    });
}

#[test]
fn same_igtk_rekey_keeps_its_ipn_and_a_new_igtk_activates_with_its_group_key() {
    installed(|mint| {
        let (mut world, ptk, _) = connected(mint);
        world.receive(at(40), &wire(GROUP_ACTION)); // authenticates IPN 5
        world.receive_verified(at(41), &rekey(&ptk, 3, 0x55, 0x77));
        world.receive(at(42), &wire(GROUP_DEAUTH));
        assert!(
            world.station.is_connected(),
            "same IGTK did not reset IPN 5"
        );
        world
            .deliver(at(43), &rekey(&ptk, 4, 0x44, 0x66), verified_meta())
            .unwrap();
        let _ = world.deliver(at(44), &wire(GROUP_DEAUTH_NEW_KEY), meta());
        assert!(
            world.station.is_connected(),
            "new IGTK not active before its group key is asked for"
        );
        world.run(at(45));
        world.receive(at(46), &wire(GROUP_DEAUTH_NEXT));
        assert!(
            world.station.is_connected(),
            "old IGTK cannot disconnect after it"
        );
        world.receive(at(47), &wire(GROUP_DEAUTH_NEW_KEY));
        assert_released(&mut world);
    });
}

#[test]
fn a_forged_disconnect_starts_query_and_only_a_protected_matching_response_ends_it() {
    installed(|mint| {
        let (mut world, _, _) = connected(mint);
        world.receive(at(50), &plain_disconnect(0xc0, 7));
        let request = world.frames.last().unwrap();
        assert_eq!(request[..2], [0xd0, 0x40]);
        assert_eq!(request[32..34], [8, 0]);
        let answer = opened(ACTION, 11, &[8, 1, request[34], request[35]]);
        assert!(world.station.is_connected());
        let mut unprotected = answer.clone();
        unprotected[1] = 0;
        world.receive_verified(at(51), &unprotected);
        assert!(world.station.poll_deadline().is_some());
        world.receive_verified(at(52), &answer);
        assert!(world.deadline().is_none());
        world.run(at(1100));
        assert!(world.station.is_connected());
    });
}

#[test]
fn query_timeout_and_local_leave_keep_the_pairwise_key_until_protected_tx_returns() {
    for timeout in [false, true] {
        for outcome in [
            FrameEnd::Delivered,
            FrameEnd::NotAcknowledged,
            FrameEnd::NotSent(Unsent::Stopped),
            FrameEnd::NotSent(Unsent::Over),
            FrameEnd::NotSent(Unsent::NoKey),
        ] {
            installed(|mint| {
                let (mut world, _, _) = connected(mint);
                let now = if timeout {
                    world.receive(at(50), &plain_disconnect(0xa0, 6));
                    world.input(at(1074), StaInput::Tick);
                    at(1074)
                } else {
                    world.command(at(50), 8, StaCommand::Disconnect).unwrap();
                    at(50)
                };
                let polled = poll!(world, now);
                assert!(world.link.is_some());
                // It goes under the link's key, which stays for it.
                let Some(StaAction::Command(StationCommand::Frame(_, transmit))) = polled else {
                    panic!("protected Deauthentication");
                };
                assert_eq!(transmit.order().sealed, FrameProtection::Protected);
                world.transmitted(transmit);
                assert_eq!(world.frames.last().unwrap()[..2], [0xc0, 0x40]);
                assert!(world.station.keys.keyed());
                assert!(poll!(world, now).is_none());
                world.outcomes.push_back(outcome);
                world.end_transmissions(now);
                world.run(now);
                assert_released(&mut world);
                assert_eq!(
                    world
                        .take()
                        .iter()
                        .filter(|seen| matches!(seen, Seen::Notify(StaNotice::Disconnected(_))))
                        .count(),
                    1
                );
            });
        }
    }
}

/// A leave in the handshake before Message 4 went: neither side has the key, so the
/// Deauthentication goes open, behind the link's end.
#[test]
fn a_deauthentication_before_message_4_goes_open() {
    installed(|mint| {
        let (mut world, _, m3) = associated(mint);
        let before = world.out(TxPurpose::HandshakeResponse);
        world.receive(at(33), &m3);
        let sent = world.frames.len();
        world.command(at(34), 2, StaCommand::Disconnect).unwrap();
        world.run(at(34));
        assert_eq!(world.frames.len(), sent);
        assert!(world.link.is_none());
        world.end_transmission(at(35), before, FrameEnd::Delivered);
        world.run(at(35));
        assert_eq!(world.frames[sent][..2], [0xc0, 0]);
        assert_released(&mut world);
    });
}

/// It draws the next packet number of the link's key, before the link ends;
/// then the keys go with the link.
#[test]
fn a_protected_deauthentication_goes_under_the_links_key_before_the_link_ends() {
    installed(|mint| {
        let (mut world, _, _) = connected(mint);
        // Data drew the link key's packet numbers up to here.
        let data = world.pairwise.as_mut().unwrap().allocate().unwrap().value();
        world.switches.on(Switch::HoldTransmissions);
        world.command(at(50), 8, StaCommand::Disconnect).unwrap();
        world.run(at(50));
        assert_eq!(world.frames.last().unwrap()[..2], [0xc0, 0x40]);
        assert_eq!(world.packet_numbers.last(), Some(&(data + 1)));
        // Until the frame ends the link is there.
        assert!(world.link.is_some());
        assert!(world.station.keys.keyed());
        assert_eq!(world.groups().len(), 1);
        world.switches.off(Switch::HoldTransmissions);
        world.end_transmissions(at(51));
        world.run(at(51));
        assert_released(&mut world);
        assert!(world.pairwise.is_none());
        assert_eq!(world.groups(), []);
    });
}

/// A sealed frame that names another receiver or another BSS is not the
/// link's, though its key is.
#[test]
fn a_sealed_disconnect_is_the_link_s_only_by_every_address() {
    use oer_protocols_ieee80211_wire::address::{Bssid, OwnAddress};
    const OTHER: [u8; 6] = [2, 0, 0, 0, 0, 0x77];
    let individual = |octets| IndividualAddress::new(Eui48::new(octets)).unwrap();
    let received = |other: Option<usize>, fragment: u8| {
        let mut frame = protected_deauthentication();
        frame[22] = fragment;
        if let Some(at) = other {
            frame[at..at + 6].copy_from_slice(&OTHER);
        }
        let Ok(Received::Management(heard)) = crate::receive::classify(&frame) else {
            panic!("a management frame");
        };
        ManagementProtection::new()
            .receive(
                &mut software().aes,
                Integrity::DecryptedAndVerified,
                heard,
                OwnAddress::new(individual(LOCAL)),
                Bssid::new(individual(BSSID)).unwrap(),
            )
            .is_some()
    };
    assert!(received(None, 0));
    assert!(!received(None, 1), "a fragment");
    for at in [4, 10, 16] {
        assert!(!received(Some(at), 0), "address at {at}");
    }
}

/// Send `StaCommand::BackgroundScan` and run until the station is away from
/// its BSS's channel: the link holds its data for the absence.
fn away(world: &mut World<'_>, now: Instant) -> Instant {
    world.link_actions.clear();
    world.command(now, 81, StaCommand::BackgroundScan).unwrap();
    world.run(now);
    let mut at = now;
    while !world.link_actions.contains(&LinkSeen::Hold) {
        at = world.advance();
    }
    assert!(!world.link_actions.contains(&LinkSeen::Release));
    at
}

/// Run until the station is home again: the link releases its data.
fn home(world: &mut World<'_>) -> Instant {
    let mut at = world.advance();
    while !world.link_actions.contains(&LinkSeen::Release) {
        at = world.advance();
    }
    at
}

pub(super) fn is_sa_query_request(frame: &[u8]) -> bool {
    frame.get(..2) == Some(&[0xd0, 0x40][..]) && frame.get(32..34) == Some(&[8, 0][..])
}

/// An SA Query that starts while the station is away from its BSS's channel
/// (IEEE 802.11-2024, 11.13: the request goes to the AP) waits for the
/// station's return: nothing reaches the AP while the station listens
/// elsewhere, and the request goes once it is home.
#[test]
fn an_sa_query_begun_away_waits_for_the_stations_return() {
    installed(|mint| {
        let (mut world, _, _) = connected(mint);
        let now = away(&mut world, at(40));
        let before = world.frames.len();
        world.receive(now, &plain_disconnect(0xc0, 7));
        assert!(world.station.is_connected());
        assert!(
            !world.frames[before..]
                .iter()
                .any(|frame| is_sa_query_request(frame)),
            "no SA Query Request while away"
        );
        let back = home(&mut world);
        world.run(back);
        assert!(
            world.frames[before..]
                .iter()
                .any(|frame| is_sa_query_request(frame)),
            "the SA Query Request once home"
        );
        assert!(world.station.is_connected());
    });
}

/// The station asks its access point whether the link stands for a frame to itself alone: one
/// to everybody would have every station of the network ask at once (IEEE Std 802.11-2024, 11.13).
#[test]
fn a_disconnect_to_everybody_begins_no_query() {
    for (to_all, asks) in [(true, false), (false, true)] {
        installed(|mint| {
            let (mut world, _, _) = connected(mint);
            let before = world.frames.len();
            let mut frame = plain_disconnect(0xc0, 7);
            if to_all {
                frame[4..10].fill(0xff);
            }
            world.receive(at(50), &frame);
            assert!(world.station.is_connected());
            let mut sent = world.frames[before..].iter();
            assert_eq!(sent.any(|frame| is_sa_query_request(frame)), asks);
        });
    }
}

/// A repeated Message 3 that arrives while the station is away (IEEE
/// 802.11-2024, 12.7.6.4: the Supplicant answers it with Message 4) gets its
/// Message 4 once the station is home, not while it listens elsewhere.
#[test]
fn a_repeated_message_3_received_away_is_answered_once_home() {
    installed(|mint| {
        let (mut world, ptk, _) = connected(mint);
        let now = away(&mut world, at(40));
        let before = world.eapol.len();
        world.receive(now, &message3(&ptk, 3));
        assert!(world.station.is_connected());
        assert_eq!(world.eapol.len(), before, "no Message 4 while away");
        let back = home(&mut world);
        world.run(back);
        assert_eq!(world.eapol.len(), before + 1, "one Message 4 once home");
        assert!(world.station.is_connected());
    });
}

/// A group key handshake's Message 1 that arrives while the station is away
/// (IEEE 802.11-2024, 12.7.7.2: the Supplicant answers it with Message 2)
/// gets its Message 2 once the station is home, not while it listens
/// elsewhere.
#[test]
fn a_group_rekey_received_away_is_answered_once_home() {
    installed(|mint| {
        let (mut world, ptk, _) = connected(mint);
        let now = away(&mut world, at(40));
        let before = world.eapol.len();
        world.receive_verified(now, &rekey(&ptk, 3, 0x55, 0x77));
        assert!(world.station.is_connected());
        assert_eq!(world.eapol.len(), before, "no group Message 2 while away");
        let back = home(&mut world);
        world.run(back);
        assert_eq!(
            world.eapol.len(),
            before + 1,
            "one group Message 2 once home"
        );
        assert!(world.station.is_connected());
    });
}

/// The station said that it sleeps, and a frame of its own to its access point says that it does not: the access point
/// would send to a station that is not there (IEEE Std 802.11-2024, 9.2.4.1.7). So none goes to it between the two words,
/// whatever asks for one and whenever: before the radio moves, on the other channel or back home.
#[test]
fn nothing_goes_to_the_access_point_between_the_words_that_it_sleeps_and_that_it_is_back() {
    let word = |world: &World<'_>, subtype| {
        world
            .seen
            .iter()
            .position(|seen| *seen == Seen::Transmit { subtype, on: 6 })
    };
    let mut asked = [0; 3];
    for (what, asked) in asked.iter_mut().enumerate() {
        for turn in 0..12 {
            installed(|mint| {
                let (mut world, ptk, _) = connected(mint);
                world.take();
                let mut now = away(&mut world, at(40));
                assert!(word(&world, NULL_POWER_SAVE).is_some());
                for _ in 0..turn {
                    now = world.advance();
                    if word(&world, NULL_ACTIVE).is_some() {
                        return;
                    }
                }
                *asked += 1;
                match what {
                    0 => world.receive(now, &plain_disconnect(0xc0, 7)),
                    1 => world.receive(now, &message3(&ptk, 3)),
                    _ => world.receive_verified(now, &rekey(&ptk, 3, 0x55, 0x77)),
                }
                let mut turns = 0;
                while word(&world, NULL_ACTIVE).is_none() {
                    world.advance();
                    turns += 1;
                    assert!(turns < 100, "it is never back: {:?}", world.seen);
                }
                let (sleeps, back) = (word(&world, NULL_POWER_SAVE), word(&world, NULL_ACTIVE));
                let between = &world.seen[sleeps.unwrap() + 1..back.unwrap()];
                assert!(
                    !between
                        .iter()
                        .any(|seen| matches!(seen, Seen::Transmit { on: 6, .. })),
                    "message {what} at turn {turn}: {between:?}"
                );
            });
        }
    }
    // Before the radio moves and on the other channel.
    assert_eq!(asked, [2; 3]);
}

/// The end of an SA Query is told, whether its last Request went or waits: the association is over. An
/// answer in time ends it alone.
#[test]
fn an_sa_query_without_an_answer_says_so() {
    use oer_protocols_ieee80211_wire::management_protection::SaQuery;
    let started = || {
        let mut management = ManagementProtection::new();
        let mut random = Draws {
            draws: 0,
            gives: Gives::Octets,
        };
        management.start_query(&mut random).unwrap();
        management.turn(at(0), &SA_QUERY).unwrap();
        management
    };
    for goes in [false, true] {
        let mut management = started();
        for now in (0..1_024).step_by(100) {
            assert!(management.advance(at(now), &SA_QUERY).is_ok());
            if goes && let Some(request) = management.turn(at(0), &SA_QUERY) {
                management.submitted(request);
            }
        }
        assert!(management.advance(at(1_023), &SA_QUERY).is_ok());
        assert!(management.advance(at(1_024), &SA_QUERY).is_err());
    }
    let mut management = started();
    let Some(SaQuery::Request { transaction }) = management.turn(at(0), &SA_QUERY) else {
        panic!("its first Request is owed");
    };
    management.received_query(SaQuery::Response { transaction });
    assert!(management.advance(at(5_000), &SA_QUERY).is_ok());
}

/// While no frame can go, or a Request waits already, the procedure asks for a turn at its end alone.
/// Else it does as its next Request is due.
#[test]
fn an_sa_query_asks_for_a_turn_only_where_it_can_use_one() {
    use super::super::SendRoom;
    let mut management = ManagementProtection::new();
    assert_eq!(management.deadline(SendRoom::Free), None);
    let mut random = Draws {
        draws: 0,
        gives: Gives::Octets,
    };
    management.start_query(&mut random).unwrap();
    management.turn(at(0), &SA_QUERY).unwrap();
    let over = Some(at(1_024));
    // Its first Request waits.
    assert_eq!(management.deadline(SendRoom::Free), over);
    let request = management.turn(at(0), &SA_QUERY).unwrap();
    management.submitted(request);
    assert_eq!(management.deadline(SendRoom::Blocked), over);
    let next = management.deadline(SendRoom::Free).unwrap();
    assert!(next < at(1_024));
}

/// One answer to the access point's SA Query has a place: another Request that comes before it went waits for the
/// peer's retry, and once it went nothing is owed.
#[test]
fn a_second_sa_query_request_does_not_take_the_place_of_the_answer_to_the_first() {
    use oer_protocols_ieee80211_core_security_rsn::sa_query::SaQueryMatch;
    use oer_protocols_ieee80211_wire::management_protection::{SaQuery, SaQueryTransaction};
    let of = |identifier: u16| SaQueryTransaction::from_bytes([0; 2]).with_identifier(identifier);
    let mut protection = ManagementProtection::new();
    for identifier in [1, 1, 2] {
        let transaction = of(identifier);
        let heard = protection.received_query(SaQuery::Request { transaction });
        assert_eq!(heard, SaQueryMatch::Another);
    }
    let answer = SaQuery::Response { transaction: of(1) };
    assert_eq!(protection.turn(at(0), &SA_QUERY), Some(answer));
    protection.submitted(answer);
    assert_eq!(protection.turn(at(0), &SA_QUERY), None);
}
