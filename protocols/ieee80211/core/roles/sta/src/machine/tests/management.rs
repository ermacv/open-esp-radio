//! Full negotiated PMF exchanges with independent AESCCM/CMAC wire vectors.
use super::*;
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_core_security_rsn::{Ptk, frames::RsnTxFrame};
use oer_protocols_ieee80211_wire::management::DialogToken;
use oer_protocols_ieee80211_wire::qos::Tid;
use oer_protocols_ieee80211_wire::security::rsn::Akm;

#[test]
fn sa_query_requests_fresh_entropy_only_for_a_new_procedure() {
    let mut management = ManagementProtection::new(Ccmp128Key::new(&[0x11; 16]));
    let calls = core::cell::Cell::new(0);
    let start = |management: &mut ManagementProtection| {
        management
            .start_query(at(50), || {
                calls.set(calls.get() + 1);
                *SNONCE.octets()
            })
            .unwrap();
    };
    start(&mut management);
    start(&mut management);
    assert_eq!(calls.get(), 1);
    let Some(oer_protocols_ieee80211_wire::management_protection::SaQuery::Request { transaction }) =
        management.pending(at(50))
    else {
        panic!("a new procedure owes its first request");
    };
    management.received_query(
        oer_protocols_ieee80211_wire::management_protection::SaQuery::Response { transaction },
    );
    start(&mut management);
    assert_eq!(calls.get(), 2);
}

// Generated with Python cryptography AESCCM(tag_length=8) and AES-CMAC.
// PTK = WPA2 PRF(PMK=[7;32], LOCAL/BSSID, SNonce=[3;32], ANonce=[4;32]);
// CCMP nonce = 0x10 || BSSID || big-endian PN, AAD masks SN.
// BIP IGTK id=4, key=[0x77;16] (NEW_KEY=[0x66;16]), initial IPN=1.
const DEAUTH: &str =
    "c040000002000012345630055c11223330055c112233000014000020000000003f30f05c26540ce829d1";
const DISASSOC: &str =
    "a040000002000012345630055c11223330055c112233000014000020000000003f308bba994254b384b9";
const QUERY_REQUEST: &str =
    "d040000002000012345630055c11223330055c11223300000a000020000000006b95b1212ce85ff73d8c1d00";
const QUERY_RESPONSE: &str =
    "d040000002000012345630055c11223330055c11223300000b000020000000002466b98a523fa8d99bcb9d1c";
const QUERY_REQUEST_NEXT: &str =
    "d040000002000012345630055c11223330055c11223300000c00002000000000cdddb81459a2edf799b89e2a";
const GROUP_DEAUTH: &str =
    "c0000000ffffffffffff30055c11223330055c112233000007004c100400050000000000db3f777c91e12cc6";
const GROUP_DISASSOC: &str =
    "a0000000ffffffffffff30055c11223330055c112233000007004c10040005000000000063a38f10f91320f1";
const GROUP_ACTION: &str = "d0000000ffffffffffff30055c11223330055c11223300000302000001004c1004000500000000008999015cb0df67c2";
const GROUP_DEAUTH_NEXT: &str =
    "c0000000ffffffffffff30055c11223330055c112233000007004c10040006000000000009ec1021d7aa6cd8";
const GROUP_DEAUTH_NEW_KEY: &str =
    "c0000000ffffffffffff30055c11223330055c112233000007004c1004000200000000005bf93ec9371f8139";

fn wire(hex: &str) -> Vec<u8> {
    hex.as_bytes()
        .chunks_exact(2)
        .map(|pair| u8::from_str_radix(core::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

/// The access point's Deauthentication under the first handshake's key.
pub(super) fn protected_deauthentication() -> Vec<u8> {
    wire(DEAUTH)
}

fn plain_disconnect(subtype: u8, reason: u16) -> Vec<u8> {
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

fn associated<'id>(mint: Mint<'id, TestPools>) -> (World<'id>, Ptk, Vec<u8>) {
    let mut rsn = RSN;
    rsn[20] |= 0x80;
    let mut beacon = wpa2_beacon();
    beacon[55..].copy_from_slice(&rsn);
    let (world, ptk) = wpa2_associated_by::<2>(mint, &beacon);
    let m3 = message3(&ptk, 2);
    (world, ptk, m3)
}

/// The access point's Message 3 under `counter`.
fn message3(ptk: &Ptk, counter: u64) -> Vec<u8> {
    let mut rsn = RSN;
    rsn[20] |= 0x80;
    let plain = key_data(Some(&rsn), 0x99, 0x77);
    let wrapped = software_wrap(ptk.kek(), &plain).unwrap();
    let m3 = RsnTxFrame::<512>::message3(
        Akm::Psk,
        Eui48::new(LOCAL),
        oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(counter),
        ANONCE,
        [0; 8],
        wrapped.as_bytes(),
    )
    .unwrap()
    .authenticate(ptk, &mut SoftwareAes128)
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
    let wrapped = software_wrap(ptk.kek(), &key_data(None, gtk, igtk)).unwrap();
    let message = RsnTxFrame::<512>::group_message1(
        Akm::Psk,
        Eui48::new(LOCAL),
        oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(counter),
        [0; 8],
        wrapped.as_bytes(),
    )
    .unwrap()
    .authenticate(ptk, &mut SoftwareAes128)
    .unwrap();
    protected_received(eapol_frame(message.as_bytes()), counter)
}

fn assert_released(world: &mut World<'_>) {
    assert!(matches!(world.station.state, State::Idle));
    assert!(world.link.is_none());
    assert!(world.station.keys.clear());
    assert!(world.submitted.is_empty() && world.pending_installs.is_empty());
}

#[test]
fn sa_query_deadline_overflow_disconnects_once_and_returns_every_key_and_credit() {
    installed(|mint| {
        let (mut world, _, _) = connected(mint);
        world.completed.clear();
        world.frames.clear();
        let late = Instant::from_micros(u64::MAX - 1);
        world.receive(late, &plain_disconnect(0xc0, 6));
        assert_released(&mut world);
        assert_eq!(
            world
                .take()
                .iter()
                .filter(|event| matches!(
                    event,
                    Seen::Notify(StaNotice::Disconnected(
                        StaDisconnectReason::DeadlineOverflow
                    ))
                ))
                .count(),
            1
        );
        assert!(
            world.completed.is_empty(),
            "a lifecycle exit is not a second Connect terminal"
        );
        assert!(
            !world.frames.iter().any(|frame| frame[0] == 0xd0),
            "no unschedulable SA Query is sent"
        );
        assert!(world.station.poll_deadline().is_none());
        assert!(poll!(world, late).is_none());
    });
}

#[test]
fn only_authenticated_management_disconnects_end_the_negotiated_link() {
    for vector in [DEAUTH, DISASSOC, GROUP_DEAUTH, GROUP_DISASSOC] {
        installed(|mint| {
            let (mut world, _, _) = connected(mint);
            let valid = wire(vector);
            for position in [4, 10, 16, 24, valid.len() - 1] {
                let mut changed = valid.clone();
                changed[position] ^= 1;
                world.receive_verified(at(40), &changed);
                assert!(
                    world.station.is_connected(),
                    "forged frame at octet {position}"
                );
            }
            world.receive(at(50), &valid);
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
fn a_refused_engine_drops_a_protected_disconnect_without_advancing_its_replay_state() {
    for vector in [DEAUTH, GROUP_DEAUTH] {
        installed(|mint| {
            let (mut world, _, _) = connected(mint);
            let valid = wire(vector);
            let loads = world.station.config.callbacks.blocks.loads;
            world.station.config.callbacks.blocks.refuse = true;
            world.receive_verified(at(40), &valid);
            assert!(world.station.is_connected(), "a refused CCMP or BIP key");
            assert_eq!(world.station.config.callbacks.blocks.loads, loads + 1);
            world.station.config.callbacks.blocks.refuse = false;
            world.receive(at(50), &valid);
            assert!(
                !world.station.is_connected(),
                "the same packet number still verifies"
            );
            assert_released(&mut world);
        });
    }
}

#[test]
fn query_requests_are_protected_and_replays_cannot_create_another_response() {
    installed(|mint| {
        let (mut world, ptk, _) = connected(mint);
        let first = wire(QUERY_REQUEST);
        world.receive(at(40), &first);
        let response = world.frames.last().unwrap();
        assert_eq!(response[..2], [0xd0, 0x40]);
        assert_eq!(response[32..36], [8, 1, 0x12, 0x34]);
        let count = world.frames.len();
        world.receive(at(41), &first);
        assert_eq!(world.frames.len(), count);
        // A Message 3 that comes again must not reset PMF's pairwise PN.
        world.receive(at(42), &message3(&ptk, 3));
        let count = world.frames.len();
        world.receive(at(43), &first);
        assert_eq!(world.frames.len(), count);
        let mut damaged = wire(QUERY_REQUEST_NEXT);
        *damaged.last_mut().unwrap() ^= 1;
        world.receive(at(44), &damaged);
        assert_eq!(world.frames.len(), count);
        world.receive(at(45), &wire(QUERY_REQUEST_NEXT));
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
fn addba_on_a_pmf_link_requires_authentication_and_responds_with_protection_once() {
    use oer_portable_time_contracts_clock::Clock;
    use oer_protocols_ieee80211_wire::{
        block_ack::frame::{BlockAckAction, encode_addba_request, parse_block_ack_action},
        ccmp::{CcmpHeader, CcmpKeyId, CcmpPacketNumber},
        sequence::SequenceNumber,
    };
    installed(|mint| {
        let (mut world, ptk, _) = connected(mint);
        let clock = oer_portable_time_model::VirtualClock::<8>::starting_at(at(40));
        world.frames.clear();
        let body = encode_addba_request(
            DialogToken::new(17),
            Tid::constant::<15>(),
            oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::constant::<16>(),
            oer_protocols_ieee80211_wire::tsf::TimeUnits::new(0),
            oer_protocols_ieee80211_wire::block_ack::frame::AmsduSupport::Supported,
            SequenceNumber::ZERO,
        );
        let mut request = plain_disconnect(0xd0, 0);
        request.truncate(24);
        request.extend_from_slice(&body);
        world.receive_verified(clock.now(), &request);
        assert!(
            world.frames.is_empty(),
            "RX integrity metadata cannot authenticate a clear action"
        );

        request.truncate(24);
        request[1] = 0x40;
        request.extend_from_slice(
            &CcmpHeader::new(
                CcmpPacketNumber::new(1).unwrap(),
                CcmpKeyId::new(0).unwrap(),
            )
            .encode(),
        );
        request.extend_from_slice(&body);
        request.extend_from_slice(&[0; 8]);
        oer_protocols_ieee80211_core_security_cipher::ccmp_mpdu::CcmpAssociation::new(
            oer_protocols_ieee80211_wire::security::Spp::NotNegotiated,
        )
        .seal(&mut SoftwareAes128, ptk.temporal_key(), &mut request)
        .unwrap();
        let mut damaged = request.clone();
        *damaged.last_mut().unwrap() ^= 1;
        world.receive_verified(clock.now(), &damaged);
        assert!(world.frames.is_empty());
        world.receive(clock.now(), &request);
        assert_eq!(world.frames.len(), 1);
        let response = &world.frames[0];
        assert_eq!(response[..2], [0xd0, 0x40]);
        assert!(matches!(
            parse_block_ack_action(&response[32..]),
            Some(BlockAckAction::AddbaResponse {
                dialog_token,
                status: oer_protocols_ieee80211_wire::status::StatusCode::REQUEST_DECLINED,
                parameters,
                ..
            }) if dialog_token == DialogToken::new(17)
                && parameters.tid() == Tid::constant::<15>()
        ));
        world.receive(clock.now(), &request);
        assert_eq!(
            world.frames.len(),
            1,
            "a replay cannot allocate another response"
        );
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
        assert!(world.station.is_connected());
        let mut unprotected = wire(QUERY_RESPONSE);
        unprotected[1] = 0;
        world.receive_verified(at(51), &unprotected);
        assert!(world.station.poll_deadline().is_some());
        world.receive(at(52), &wire(QUERY_RESPONSE));
        assert!(world.station.poll_deadline().is_none());
        world.run(at(1100));
        assert!(world.station.is_connected());
    });
}

#[test]
fn query_timeout_and_local_leave_keep_the_pairwise_key_until_protected_tx_returns() {
    for timeout in [false, true] {
        for outcome in [
            Some(ended(End::Delivered)),
            Some(ended(End::AckTimeout)),
            Some(TxOutcome::Withdrawn(
                oer_protocols_ieee80211_contracts_lower_mac::WithdrawCause::Disabled,
            )),
            Some(TxOutcome::Indeterminate(
                oer_protocols_ieee80211_contracts_lower_mac::IndeterminateCause::HardwareTimeout,
            )),
            None,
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
                // Its data is held first, by a station that leaves on its own
                // deadline in the same step.
                let mut polled = poll!(world, now);
                if let Some(StaAction::Link(action)) = polled {
                    world.link_action(action);
                    polled = poll!(world, now);
                }
                assert_eq!(world.link.as_ref().unwrap().carrying, Carrying::Held);
                // It goes under the link's key, which stays for it.
                let Some(StaAction::Transmit(transmit)) = polled else {
                    panic!("protected Deauthentication");
                };
                assert_eq!(
                    transmit.number,
                    FrameNumber::Link {
                        space: LinkSpace::Station,
                        protected: true,
                    }
                );
                transmitted(record!(world), transmit);
                assert_eq!(world.frames.last().unwrap()[..2], [0xc0, 0x40]);
                assert!(world.station.keys.keyed());
                assert!(poll!(world, now).is_none());
                match outcome {
                    Some(outcome) => world.outcomes.push_back((outcome, true)),
                    None => world.switches.on(Switch::UnsendNext),
                }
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

/// A leave in the handshake while the pairwise key is being written: the
/// protected Deauthentication waits for the key it goes under.
#[test]
fn a_protected_deauthentication_waits_for_the_key_that_is_being_written() {
    installed(|mint| {
        let (mut world, _, m3) = associated(mint);
        world.switches.on(Switch::HoldKeyInstalls);
        world.receive(at(33), &m3);
        let sent = world.frames.len();
        world.command(at(34), 2, StaCommand::Disconnect).unwrap();
        world.run(at(34));
        assert_eq!(world.frames.len(), sent);
        assert!(world.link.is_some());
        let written = world.pending_installs.pop().unwrap();
        world.input(at(35), written);
        world.run(at(35));
        assert_eq!(world.frames[sent][..2], [0xc0, 0x40]);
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
        // Until the frame ends the link is there, held.
        assert_eq!(world.link.as_ref().unwrap().carrying, Carrying::Held);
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
    use oer_protocols_ieee80211_wire::{
        address::{Bssid, OwnAddress},
        ccmp::{CcmpHeader, CcmpKeyId, CcmpPacketNumber},
    };
    const OTHER: [u8; 6] = [2, 0, 0, 0, 0, 0x77];
    let individual = |octets| IndividualAddress::new(Eui48::new(octets)).unwrap();
    let key = || Ccmp128Key::new(&[0x11; 16]);
    let received = |other: Option<usize>, fragment: u8| {
        let mut frame = plain_disconnect(0xc0, 7);
        frame.truncate(24);
        frame[1] = 0x40;
        frame[22] = fragment;
        if let Some(at) = other {
            frame[at..at + 6].copy_from_slice(&OTHER);
        }
        frame.extend_from_slice(
            &CcmpHeader::new(
                CcmpPacketNumber::new(1).unwrap(),
                CcmpKeyId::new(0).unwrap(),
            )
            .encode(),
        );
        frame.extend_from_slice(&7_u16.to_le_bytes());
        frame.extend_from_slice(&[0; 8]);
        oer_protocols_ieee80211_core_security_cipher::ccmp_mpdu::CcmpAssociation::new(
            oer_protocols_ieee80211_wire::security::Spp::NotNegotiated,
        )
        .seal(&mut SoftwareAes128, &key(), &mut frame)
        .unwrap();
        ManagementProtection::new(key())
            .receive(
                &mut SoftwareAes128,
                &frame,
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

fn is_sa_query_request(frame: &[u8]) -> bool {
    frame.get(..2) == Some(&[0xd0, 0x40][..]) && frame.get(32..34) == Some(&[8, 0][..])
}

/// An SA Query that starts while the station is away from its BSS's channel
/// (IEEE 802.11-2020, 11.13: the request goes to the AP) waits for the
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
/// 802.11-2020, 12.7.6.4: the Supplicant answers it with Message 4) gets its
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
/// (IEEE 802.11-2020, 12.7.7.2: the Supplicant answers it with Message 2)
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
