//! The receive half's cases (C1): a round a section over the model port.
//! The deleted actor's receive tests (`b88a3d2cc`, the reading's section 5,
//! rows 10, 13, 14, 17, 18 and 29) as the engine's; 15 and 16 are the
//! reorder's (C2).

use super::sleep::power;
use super::*;
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_contracts_lower_mac::ManagementTxPlan;
use oer_protocols_ieee80211_contracts_lower_mac::VifRole;
use oer_protocols_ieee80211_contracts_lower_mac::{
    Aggregation, RxCryptoStatus, RxEvidence, RxMeta,
};
use oer_protocols_ieee80211_testing_model::AccessPointModel;
use oer_protocols_ieee80211_testing_model::Programmed;
use oer_protocols_ieee80211_testing_model::StationModel;
use oer_protocols_ieee80211_wire::block_ack::frame::{
    AmsduSupport, DelbaInitiator, parse_block_ack_action,
};
use oer_protocols_ieee80211_wire::ccmp::{CcmpPacketNumber, GroupKeyId};
use oer_protocols_ieee80211_wire::channel::{Channel, ChannelWidth};
use oer_protocols_ieee80211_wire::frame::FrameProtection;
use oer_protocols_ieee80211_wire::management::DialogToken;
use oer_protocols_ieee80211_wire::qos::Tid;

std::thread_local! {
    /// How often this test's engine looked up who sent a frame.
    pub(in crate::engine) static LOOKED_UP: core::cell::Cell<usize> = const { core::cell::Cell::new(0) };
}

/// A source behind the access point.
const SOURCE: [u8; 6] = [2, 0, 0, 0, 0, 0x20];
pub(super) const IPV4: u16 = 0x0800;

pub(super) fn meta() -> RxMeta {
    RxMeta::unavailable(Channel::ghz2_4(6, ChannelWidth::Mhz20).unwrap())
}

pub(super) fn verified() -> RxMeta {
    RxMeta {
        crypto: RxEvidence::HardwareObserved(RxCryptoStatus::DecryptedAndIntegrityVerified),
        ..meta()
    }
}

/// A data MPDU from the access point to the station: `ether_type` and a
/// payload of `tag`.
pub(super) fn data(sequence: u16, ether_type: u16, tag: u8) -> Vec<u8> {
    let mut frame = std::vec![0x08, 0x02, 0, 0];
    frame.extend_from_slice(&STATION);
    frame.extend_from_slice(&ACCESS_POINT_ADDRESS);
    frame.extend_from_slice(&SOURCE);
    frame.extend_from_slice(&(sequence << 4).to_le_bytes());
    frame.extend_from_slice(&[0xaa, 0xaa, 0x03, 0, 0, 0]);
    frame.extend_from_slice(&ether_type.to_be_bytes());
    frame.extend_from_slice(&[tag; 8]);
    frame
}

/// The Ethernet frame `data(_, ether_type, tag)` carries.
fn ethernet(ether_type: u16, tag: u8) -> Vec<u8> {
    let mut frame = STATION.to_vec();
    frame.extend_from_slice(&SOURCE);
    frame.extend_from_slice(&ether_type.to_be_bytes());
    frame.extend_from_slice(&[tag; 8]);
    frame
}

/// The same data MPDU, protected with packet number 1.
fn protected(sequence: u16, tag: u8) -> Vec<u8> {
    ciphered(&data(sequence, IPV4, tag), 1)
}

/// `plain`, a data MPDU, as the port gives it once decrypted: the CCMP
/// header of packet number `number` under the pairwise key before its body.
pub(super) fn ciphered(plain: &[u8], number: u8) -> Vec<u8> {
    under(plain, number, 0)
}

/// The same under the key of `key_id`.
pub(super) fn under(plain: &[u8], number: u8, key_id: u8) -> Vec<u8> {
    let body = if plain[0] == 0x88 { 26 } else { 24 };
    let mut frame = plain[..body].to_vec();
    frame[1] |= 0x40;
    frame.extend_from_slice(&[number, 0, 0, 0x20 | (key_id << 6), 0, 0, 0, 0]);
    frame.extend_from_slice(&plain[body..]);
    frame
}

/// `frame` with its Retry bit set.
pub(super) fn retry(mut frame: Vec<u8>) -> Vec<u8> {
    frame[1] |= 0x08;
    frame
}

/// `frame`, a data MPDU without a CCMP header, as EAPOL.
pub(super) fn as_eapol(mut frame: Vec<u8>) -> Vec<u8> {
    let body = if frame[0] == 0x88 { 26 } else { 24 };
    frame[body + 6..body + 8].copy_from_slice(&[0x88, 0x8e]);
    frame
}

/// Link the station's access point anew, its link protected, with a key.
pub(super) fn protect<'id, const LENT: usize, const P: usize, const W: usize>(
    engine: &mut StationEngineOn<'_, 'id, LENT, P, W>,
    around: &mut Around<'id, StationModel, P>,
) {
    {
        let mut data = station_flowing(&mut *engine);
        let PeerPlace::Linked(peer) = data.access_point() else {
            panic!("the access point is linked");
        };
        let _ = peer.unlink(&mut around.turn());
    }
    link_protected(engine, around);
    let mut data = station_flowing(&mut *engine);
    let PeerPlace::Linked(mut linked) = data.access_point() else {
        panic!("the access point is linked");
    };
    let KeyPlace::Empty(empty) = linked.key() else {
        panic!("no key is installed");
    };
    let _ = empty.install(new_key(1), &mut around.turn());
}

/// Link the station's access point, free now, by a protected link.
pub(super) fn link_protected<'id, const LENT: usize, const P: usize, const W: usize>(
    engine: &mut StationEngineOn<'_, 'id, LENT, P, W>,
    around: &mut Around<'id, StationModel, P>,
) {
    let mut data = station_flowing(&mut *engine);
    let mut link = station_link(2, HOUR);
    link.link.data.ends = DataLinkEnds::to_access_point(
        OwnAddress::new(IndividualAddress::new(Eui48::new(STATION)).unwrap()),
        Bssid::new(IndividualAddress::new(Eui48::new(ACCESS_POINT_ADDRESS)).unwrap()).unwrap(),
        PeerQos::Qos,
    );
    rule_is!(data, station, CCMP, around);
    let PeerPlace::Free(free) = data.access_point() else {
        panic!("the access point is free");
    };
    let _ = free.link(link, Carrying::Carrying, &mut around.turn());
}

/// A QoS data MPDU of number 0 carrying an A-MSDU of one subframe a tag.
fn amsdu(tags: &[u8]) -> Vec<u8> {
    amsdu_numbered(0, tags)
}

/// A QoS data MPDU of `sequence` carrying an A-MSDU of one subframe a tag.
pub(super) fn amsdu_numbered(sequence: u16, tags: &[u8]) -> Vec<u8> {
    let msdus: Vec<_> = tags.iter().map(|tag| (STATION, SOURCE, *tag)).collect();
    amsdu_of([STATION, ACCESS_POINT_ADDRESS, SOURCE], sequence, &msdus)
}

/// A QoS data MPDU of `sequence` with these Addresses 1 to 3, to the DS when it is for the
/// access point and from it else, carrying an A-MSDU: the destination, the source and the tag
/// of each MSDU.
fn amsdu_of(addresses: [[u8; 6]; 3], sequence: u16, msdus: &[([u8; 6], [u8; 6], u8)]) -> Vec<u8> {
    let ds = if addresses[0] == ACCESS_POINT_ADDRESS {
        1
    } else {
        2
    };
    let mut frame = std::vec![0x88, ds, 0, 0];
    frame.extend(addresses.into_iter().flatten());
    frame.extend_from_slice(&(sequence << 4).to_le_bytes());
    // QoS Control: TID 0, A-MSDU Present.
    frame.extend_from_slice(&[0x80, 0]);
    for (index, (destination, source, tag)) in msdus.iter().enumerate() {
        let mut msdu = std::vec![0xaa, 0xaa, 0x03, 0, 0, 0];
        msdu.extend_from_slice(&IPV4.to_be_bytes());
        msdu.extend_from_slice(&[*tag; 8]);
        frame.extend_from_slice(destination);
        frame.extend_from_slice(source);
        frame.extend_from_slice(&(msdu.len() as u16).to_be_bytes());
        frame.extend_from_slice(&msdu);
        if index + 1 < msdus.len() {
            while frame.len() % 4 != 26 % 4 {
                frame.push(0);
            }
        }
    }
    frame
}

/// A beacon of the access point.
pub(super) fn beacon(sequence: u16) -> Vec<u8> {
    let mut frame = std::vec![0x80, 0x00, 0, 0];
    frame.extend_from_slice(&[0xff; 6]);
    frame.extend_from_slice(&ACCESS_POINT_ADDRESS);
    frame.extend_from_slice(&ACCESS_POINT_ADDRESS);
    frame.extend_from_slice(&(sequence << 4).to_le_bytes());
    frame.extend_from_slice(&[0; 12]);
    frame
}

/// The Ethernet frames of the MSDUs of a unit that is lent.
fn lent_frames<L: Queues>(around: &Around<'_, L>, index: usize) -> Vec<Vec<u8>> {
    let (unit, msdus) = &around.net.lent[index];
    msdus.each(unit.as_ref()).map(whole).collect()
}

pub(super) fn refusals<const LENT: usize, const P: usize, const W: usize>(
    engine: &mut StationEngineOn<'_, '_, LENT, P, W>,
) -> RxRefusals {
    station_flowing(engine).refusals()
}

/// The deleted actor's `received_data_reaches_the_network_without_the_lifecycle`:
/// a data frame of the access point is lent to the network as an Ethernet
/// frame, written in its place, and the controller is told nothing.
#[test]
fn received_data_is_lent_to_the_network_as_an_ethernet_frame_and_the_controller_is_told_nothing() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        around.port.land(&data(1, IPV4, 9), meta());
        assert_eq!(engine.received(&mut around.turn()), Rest::Event);
        assert_eq!(around.net.lent.len(), 1);
        assert_eq!(lent_frames(&around, 0), [ethernet(IPV4, 9)]);
        assert!(around.told.frames.is_empty());
        assert_eq!(
            around.port.places_held(),
            1,
            "the lent unit keeps its place"
        );
        around.net.lent.clear();
        let _ = engine.returned(&mut around.turn());
        assert_eq!(around.port.places_held(), 0, "it came home");
    });
}

/// The deleted actor's `a_frame_whose_header_does_not_decode_goes_to_the_station_whole`,
/// as the contract has it: the port does not stage a frame whose header
/// does not decode, so it reaches neither the network nor the controller.
#[test]
fn a_frame_whose_header_does_not_decode_reaches_no_one() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        around.port.land(&data(1, IPV4, 9)[..20], meta());
        let _ = engine.received(&mut around.turn());
        assert!(around.net.received.is_empty());
        assert!(around.told.frames.is_empty());
        assert_eq!(around.port.counts().dropped, 1, "counted by the port");
        assert_eq!(around.port.ring_len(), 0);
    });
}

/// A management frame and EAPOL go to the controller, read in place inside
/// the round, and back to the ring at its close.
#[test]
fn management_and_eapol_are_lent_to_the_controller() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        around.port.land(&beacon(1), meta());
        around.port.land(
            &data(2, oer_protocols_ieee802_wire::EtherType::EAPOL.value(), 7),
            meta(),
        );
        let _ = engine.received(&mut around.turn());
        assert_eq!(around.told.frames.len(), 2);
        assert_eq!(around.told.frames[0], (Some(0), beacon(1)));
        assert_eq!(
            around.told.frames[1].1,
            data(2, oer_protocols_ieee802_wire::EtherType::EAPOL.value(), 7)
        );
        assert!(around.net.received.is_empty());
        assert_eq!(around.port.places_held(), 2, "it has both");
        let _ = engine.returned(&mut around.turn());
        assert_eq!(around.port.places_held(), 0, "both came home");
    });
}

/// The deleted actor's `frames_for_the_station_wait_in_the_ring_while_the_lifecycle_holds_its_lane`,
/// as D4 has it: there is no lane, so six management frames are six reads,
/// and none waits in the ring.
#[test]
fn every_management_frame_is_read_in_its_round_and_none_waits() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        for sequence in 0..6 {
            around.port.land(&beacon(sequence), meta());
        }
        let _ = engine.received(&mut around.turn());
        assert_eq!(around.told.frames.len(), 6);
        assert_eq!(around.port.ring_len(), 0);
        let _ = engine.returned(&mut around.turn());
        assert_eq!(around.port.places_held(), 0);
    });
}

/// The deleted actor's `every_unit_the_port_gives_is_observed_once_before_the_reordering`:
/// each staged unit is routed once: the access point's data to the network,
/// another BSS's data back, a management frame to the controller.
#[test]
fn every_staged_unit_is_routed_once() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        let mut foreign = data(2, IPV4, 2);
        foreign[10..16].copy_from_slice(&[2, 0, 0, 0, 0, 0x30]);
        around.port.land(&data(1, IPV4, 1), meta());
        around.port.land(&foreign, meta());
        around.port.land(&beacon(3), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(around.net.received, [Got::Lent(Index::constant::<0>())]);
        assert_eq!(around.told.frames, [(Some(0), beacon(3))]);
        assert_eq!(around.port.places_held(), 2, "those that are lent");
        assert_eq!(around.port.counts().services, 1, "the ring serviced once");
        assert_eq!(refusals(&mut *engine), RxRefusals::default());
    });
}

/// Above the lend limit a unit is copied while the network has room to
/// copy; with room for neither it waits, and the ring is read on behind it
/// (a beacon after it is read in its round). Each unit waits from its own
/// moment: a return does not move it, and at the head's bound the head is
/// refused late while a younger unit waits on.
#[test]
fn above_the_lend_limit_a_unit_is_copied_then_waits_from_its_own_moment() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        around.net.lend_limit = 1;
        around.net.copy_room = 1;
        for tag in 1..=3 {
            around.port.land(&data(u16::from(tag), IPV4, tag), meta());
        }
        around.port.land(&beacon(9), meta());
        let start = around.micros + 1;
        let rest = engine.received(&mut around.turn());
        // 1 lent, 2 copied, 3 waits; the beacon, staged with them, is read.
        assert_eq!(
            around.net.received,
            [
                Got::Lent(Index::constant::<0>()),
                Got::Copied(ethernet(IPV4, 2))
            ]
        );
        assert_eq!(around.told.frames, [(Some(0), beacon(9))]);
        let bound = |start: u64| Instant::from_micros(start).checked_add(LATE).unwrap();
        assert_eq!(rest, Rest::Event);
        assert_eq!(engine.deadline(), Some(bound(start)));
        // The network consumed the copy: its room for one is back, 3 goes.
        around.net.copy_room = 1;
        assert_eq!(engine.returned(&mut around.turn()), Rest::Event);
        assert_eq!(around.net.received[2], Got::Copied(ethernet(IPV4, 3)));
        // No room to copy now: 4 waits from its moment.
        around.port.land(&data(4, IPV4, 4), meta());
        let four = around.micros + 1;
        assert_eq!(engine.received(&mut around.turn()), Rest::Event);
        assert_eq!(engine.deadline(), Some(bound(four)));
        // Later, 5 waits behind it from its own moment; a beacon landed
        // with it is read in the same round, past what waits.
        around.pass(LATE.as_micros() / 2);
        around.port.land(&data(5, IPV4, 5), meta());
        around.port.land(&beacon(10), meta());
        let five = around.micros + 1;
        assert_eq!(engine.received(&mut around.turn()), Rest::Event);
        assert_eq!(engine.deadline(), Some(bound(four)));
        assert_eq!(around.told.frames[1], (Some(0), beacon(10)));
        // The network gives 1 back: 4 is lent; the head is 5, and the bound
        // is its own.
        around.net.lent.clear();
        assert_eq!(engine.returned(&mut around.turn()), Rest::Event);
        assert_eq!(engine.deadline(), Some(bound(five)));
        assert_eq!(around.net.received.len(), 4);
        // At 5's bound: it has no room and is refused late.
        around.pass(LATE.as_micros());
        assert_eq!(engine.due(&mut around.turn()), Rest::Event);
        assert_eq!(
            refusals(&mut *engine),
            RxRefusals {
                late: 1,
                ..RxRefusals::default()
            }
        );
        assert_eq!(around.port.places_held(), 1, "4, lent");
        assert_eq!(around.port.ring_len(), 0);
    });
}

/// Every place may hold data that waits, the last one too: nothing is refused for that, what comes behind stays in
/// the ring, and one unit that the network takes brings all of it on, in its order.
#[test]
fn a_unit_waits_in_the_last_place_and_the_ring_stands_until_the_network_takes_one() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        around.told.unread();
        around.net.lend_limit = 1;
        around.net.copy_room = 0;
        // Eight places: 1 is lent and 2 to 8 wait. 9 and 10 have none.
        for tag in 1..=10 {
            around.port.land(&data(u16::from(tag), IPV4, tag), meta());
            let _ = engine.received(&mut around.turn());
        }
        assert_eq!(around.net.received, [Got::Lent(Index::constant::<0>())]);
        assert_eq!(around.port.places_held(), 8);
        assert_eq!(around.port.ring_len(), 2);
        assert_eq!(refusals(&mut *engine), RxRefusals::default());
        // The network takes copies of the seven, and has room for the two behind them.
        around.net.copy_room = 9;
        while engine.returned(&mut around.turn()) == Rest::Round || around.port.ring_len() != 0 {}
        assert_eq!(around.net.received.len(), 10);
        for (tag, got) in (2..=10).zip(&around.net.received[1..]) {
            assert_eq!(*got, Got::Copied(ethernet(IPV4, tag)));
        }
        assert_eq!(refusals(&mut *engine), RxRefusals::default());
        assert_eq!(around.port.places_held(), 1, "1, lent");
    });
}

/// The places ran out: one that comes free brings nothing out of the ring while another unit waits, so that no round
/// is made for each place. Once nobody waits one round takes all that lies there.
#[test]
fn a_ring_that_was_left_is_read_again_when_nobody_waits() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        around.told.unread();
        around.net.lend_limit = 1;
        around.net.copy_room = 0;
        for tag in 1..=8 {
            around.port.land(&data(u16::from(tag), IPV4, tag), meta());
        }
        assert_eq!(engine.reading(), Reading::Reads);
        let _ = engine.received(&mut around.turn());
        assert_eq!(engine.reading(), Reading::Drains);
        for tag in 9..=12 {
            around.port.land(&data(u16::from(tag), IPV4, tag), meta());
        }
        // The network takes one at a time.
        for waiting in (1..7).rev() {
            around.net.copy_room = 1;
            let _ = engine.returned(&mut around.turn());
            assert_eq!(around.port.places_held(), 1 + waiting);
            assert_eq!(around.port.ring_len(), 4);
            assert_eq!(engine.reading(), Reading::Drains);
        }
        around.net.copy_room = 1;
        let _ = engine.returned(&mut around.turn());
        assert_eq!(engine.reading(), Reading::Reads);
        assert_eq!(around.port.ring_len(), 0);
        assert_eq!(
            around.port.places_held(),
            5,
            "1, lent, and the four behind it"
        );
        assert_eq!(refusals(&mut *engine), RxRefusals::default());
    });
}

/// While places are free one that waits stops nobody: the ring is read in every round, and a beacon in it is heard.
#[test]
fn one_that_waits_leaves_the_ring_to_be_read() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        around.net.lend_limit = 0;
        around.net.copy_room = 0;
        around.port.land(&data(1, IPV4, 1), meta());
        let _ = engine.received(&mut around.turn());
        for number in 2..12 {
            around.told.desk = desk();
            around.port.land(&beacon(number), meta());
            let _ = engine.received(&mut around.turn());
            assert_eq!(engine.reading(), Reading::Reads);
            assert_eq!(around.told.frames.last(), Some(&(Some(0), beacon(number))));
        }
        assert_eq!(around.net.received, []);
    });
}

/// A network that takes nothing at all holds the ring for `late`: then those that waited are refused, and a
/// beacon behind them is read.
#[test]
fn a_beacon_behind_full_places_is_read_once_the_oldest_is_late() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        around.net.lend_limit = 1;
        around.net.copy_room = 0;
        for tag in 1..=8 {
            around.port.land(&data(u16::from(tag), IPV4, tag), meta());
        }
        around.port.land(&beacon(9), meta());
        let _ = engine.received(&mut around.turn());
        let _ = engine.received(&mut around.turn());
        assert_eq!(around.told.frames, []);
        assert_eq!(around.port.ring_len(), 1);
        around.pass(LATE.as_micros());
        let _ = engine.due(&mut around.turn());
        // Their places are free from that round's end on.
        let _ = engine.received(&mut around.turn());
        assert_eq!(around.told.frames, [(Some(0), beacon(9))]);
        assert_eq!(
            refusals(&mut *engine),
            RxRefusals {
                late: 7,
                ..RxRefusals::default()
            }
        );
    });
}

/// Two links of an access point: a held client's unit in the middle of the
/// queue is refused when it reaches the head, the other's are delivered in
/// order, and a late head of one does not refuse the other's younger unit.
#[test]
fn a_held_clients_unit_leaves_at_the_head_and_the_others_go_in_order() {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = Ground::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::new();
        let (engine, mut around) = access_point(run, &mut slot, 4);
        around.net.lend_limit = 1;
        around.net.copy_room = 0;
        let from = |client: [u8; 6], tag: u8| {
            let mut to_ds = data(u16::from(tag), IPV4, tag);
            to_ds[1] = 0x01;
            to_ds[4..10].copy_from_slice(&ACCESS_POINT_ADDRESS);
            to_ds[10..16].copy_from_slice(&client);
            to_ds[16..22].copy_from_slice(&SOURCE);
            to_ds
        };
        // B1 lent; B2, A3 and B4 wait in that order.
        for (client, tag) in [(CLIENT_B, 1), (CLIENT_B, 2), (CLIENT_A, 3), (CLIENT_B, 4)] {
            around.port.land(&from(client, tag), meta());
        }
        let _ = engine.received(&mut around.turn());
        let mut tags = std::vec![lent_tag(&around)];
        // The controller holds client A.
        {
            let mut flowing = ap_flowing(&mut *engine);
            let PeerPlace::Linked(mut peer) = flowing.client(Client::new(0).unwrap()) else {
                panic!("client A is linked");
            };
            let _ = peer.hold(&mut around.turn());
        }
        // Each return lets one go: B2, then A3 refused at the head and B4.
        for _ in 0..2 {
            around.net.lent.clear();
            let _ = engine.returned(&mut around.turn());
            tags.push(lent_tag(&around));
        }
        assert_eq!(tags, [1, 2, 4], "B in order, A3 refused before B4");
        assert_eq!(refusals_ap(&mut *engine).link_held, 1);
        // B5 waits; later B6 waits behind it; at B5's bound only B5 is late.
        around.port.land(&from(CLIENT_B, 5), meta());
        let _ = engine.received(&mut around.turn());
        around.pass(LATE.as_micros() / 2);
        around.port.land(&from(CLIENT_B, 6), meta());
        let _ = engine.received(&mut around.turn());
        around.pass(LATE.as_micros() / 2);
        let _ = engine.due(&mut around.turn());
        assert_eq!(refusals_ap(&mut *engine).late, 1, "B5 alone");
        around.net.lent.clear();
        let _ = engine.returned(&mut around.turn());
        assert_eq!(lent_tag(&around), 6);
    });
}

pub(super) fn refusals_ap<const CLIENTS: usize, const PEERS: usize, const LENT: usize>(
    engine: &mut ApEngine<'_, '_, CLIENTS, PEERS, LENT>,
) -> RxRefusals
where
    AccessPointModel<CLIENTS>: Queues<Queue = TxList<PEERS>, Grant = Grant<ModelRoom, PEERS, MSDU>>,
{
    ap_flowing(engine).refusals()
}

/// The tag of the unit the network holds last: its frame's last octet.
fn lent_tag<L: Queues>(around: &Around<'_, L>) -> u8 {
    let last = around
        .net
        .lent
        .len()
        .checked_sub(1)
        .expect("a unit is lent");
    *lent_frames(around, last)[0].last().unwrap()
}

/// The deleted actor's `msdu_refusals_of_one_frame_aggregate_by_reason_whatever_their_order`:
/// the refusals are counted by reason, each saturating.
#[test]
fn refusals_are_counted_by_reason() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        // Protected without the port's evidence.
        around.port.land(&protected(1, 1), meta());
        // No RFC 1042 header.
        let mut bare = data(2, IPV4, 2);
        bare[24] = 0;
        around.port.land(&bare, meta());
        let _ = engine.received(&mut around.turn());
        linked(&mut *engine, |peer| {
            let _ = peer.hold(&mut around.turn());
        });
        around.port.land(&data(3, IPV4, 3), meta());
        around.port.land(&data(4, IPV4, 4), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(
            refusals(&mut *engine),
            RxRefusals {
                unverified: 1,
                undecapsulable: 1,
                link_held: 2,
                ..RxRefusals::default()
            }
        );
        assert!(around.net.received.is_empty());
        let mut saturated = RxRefusals {
            no_place_to_wait: u16::MAX,
            late: u16::MAX - 1,
            ..RxRefusals::default()
        };
        saturated.count(RxRefusal::NoPlaceToWait);
        saturated.count(RxRefusal::Late);
        saturated.count(RxRefusal::Late);
        assert_eq!(
            (saturated.no_place_to_wait, saturated.late),
            (u16::MAX, u16::MAX)
        );
    });
}

/// A frame that does not decapsulate is refused for its own reason in the
/// round that offers it, behind data that waits: it never waits, its place
/// is free at the round's close, and the good frame after it waits in its
/// order.
#[test]
fn a_frame_that_does_not_decapsulate_is_refused_at_once_behind_what_waits() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        around.net.lend_limit = 0;
        around.net.copy_room = 0;
        around.port.land(&data(1, IPV4, 1), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(around.port.places_held(), 1, "1 waits");
        // No RFC 1042 header, then a good frame, in one round.
        let mut bare = data(2, IPV4, 2);
        bare[24] = 0;
        around.port.land(&bare, meta());
        around.port.land(&data(3, IPV4, 3), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(
            refusals(&mut *engine),
            RxRefusals {
                undecapsulable: 1,
                ..RxRefusals::default()
            }
        );
        assert_eq!(
            around.port.places_held(),
            2,
            "1 and 3 wait; 2's place is free"
        );
        assert!(around.net.received.is_empty());
        // Room for both: 1, then 3, in their order.
        around.net.copy_room = 2;
        let _ = engine.received(&mut around.turn());
        assert_eq!(
            around.net.received,
            [
                Got::Copied(ethernet(IPV4, 1)),
                Got::Copied(ethernet(IPV4, 3))
            ]
        );
        assert_eq!(
            refusals(&mut *engine),
            RxRefusals {
                undecapsulable: 1,
                ..RxRefusals::default()
            }
        );
    });
}

/// A protected frame with the port's evidence goes to the network, its
/// CCMP header left before the Ethernet frame.
#[test]
fn verified_protected_data_is_delivered_after_its_ccmp_header() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        let _ = install_key(&mut *engine, &mut around, 1);
        around.port.land(&protected(1, 5), verified());
        let _ = engine.received(&mut around.turn());
        assert_eq!(lent_frames(&around, 0), [ethernet(IPV4, 5)]);
    });
}

/// A frame whose CCMP header says no extended IV, or is cut short, has no packet number: it is
/// refused though the port vouches for its MIC, and moves nothing that the next frame is held
/// against.
#[test]
fn a_verified_frame_without_a_whole_ccmp_header_is_refused() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        let _ = install_key(&mut *engine, &mut around, 1);
        let mut legacy = ciphered(&data(1, IPV4, 1), 9);
        legacy[27] &= !0x20;
        around.port.land(&legacy, verified());
        around
            .port
            .land(&ciphered(&data(2, IPV4, 2), 9)[..31], verified());
        around
            .port
            .land(&ciphered(&data(3, IPV4, 3), 1), verified());
        let _ = engine.received(&mut around.turn());
        assert_eq!(
            refusals(&mut *engine),
            RxRefusals {
                undecapsulable: 2,
                ..RxRefusals::default()
            }
        );
        assert_eq!(around.net.lent.len(), 1);
        assert_eq!(lent_frames(&around, 0), [ethernet(IPV4, 3)]);
    });
}

/// On a protected link, unprotected data is refused but for EAPOL, which
/// the controller reads; protected data with the port's evidence goes to
/// the network.
#[test]
fn a_protected_link_takes_unprotected_eapol_alone() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        protect(&mut *engine, &mut around);
        let eapol = oer_protocols_ieee802_wire::EtherType::EAPOL.value();
        around.port.land(&data(1, IPV4, 1), meta());
        around.port.land(&data(2, eapol, 2), meta());
        around.port.land(&protected(3, 3), verified());
        let _ = engine.received(&mut around.turn());
        assert_eq!(refusals(&mut *engine).unverified, 1);
        assert_eq!(around.told.frames, [(Some(0), data(2, eapol, 2))]);
        assert_eq!(around.net.lent.len(), 1);
        assert_eq!(lent_frames(&around, 0), [ethernet(IPV4, 3)]);
    });
}

/// An A-MSDU is one loan, whose MSDUs lie in it in order, and holds one place until it comes home.
/// Where the network lends nothing each is copied, as far as it takes them, and the unit waits with the
/// others.
#[test]
fn an_a_msdu_is_one_loan_or_a_copy_of_each_in_order() {
    for (loans, copies) in [(1, 0), (0, 3), (0, 2)] {
        running::<StationModel, _>(|run| {
            let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
            let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
            (around.net.lend_limit, around.net.copy_room) = (loans, copies);
            around.port.land(&amsdu(&[1, 2, 3]), meta());
            let _ = engine.received(&mut around.turn());
            let each = [1, 2, 3].map(|tag| ethernet(IPV4, tag));
            match (loans, copies) {
                (1, _) => {
                    assert_eq!(around.net.received, [Got::Lent(Index::constant::<0>())]);
                    assert_eq!(lent_frames(&around, 0), each);
                    assert_eq!(around.port.places_held(), 1, "one place, whatever it has");
                }
                (_, 3) => {
                    assert_eq!(around.net.received, each.map(Got::Copied));
                    assert_eq!(around.port.places_held(), 0, "copied: back at once");
                }
                _ => {
                    let went = each[..2].iter().cloned().map(Got::Copied);
                    assert!(went.eq(around.net.received.iter().cloned()));
                    assert_eq!(around.port.places_held(), 1, "it waits");
                }
            }
        });
    }
}

/// A station is given an MSDU of an A-MSDU for itself or for a group, of one device, and of a
/// frame to a group those for groups alone. One that breaks it takes the whole unit with it. A
/// group's of its own source is left out, and the others go on (IEEE Std 802.11-2024, 10.11
/// and 10.2.8).
#[test]
fn a_station_takes_no_msdu_that_its_frame_may_not_carry() {
    const ALL: [u8; 6] = [0xff; 6];
    const SOME: [u8; 6] = [1, 0, 0x5e, 0, 0, 1];
    const ANOTHER: [u8; 6] = [2, 0, 0, 0, 9, 9];
    let ours = (ALL, STATION, 2);
    // The receiver, the second of three MSDUs and what the network is given.
    type Msdu = ([u8; 6], [u8; 6], u8);
    let cases: [([u8; 6], Msdu, &[u8]); 9] = [
        (STATION, (STATION, SOURCE, 2), &[1, 2, 3]),
        (STATION, (SOME, SOURCE, 2), &[1, 2, 3]),
        (STATION, (ANOTHER, SOURCE, 2), &[]),
        (STATION, (STATION, SOME, 2), &[]),
        (STATION, ours, &[1, 3]),
        (ALL, (SOME, SOURCE, 2), &[1, 2, 3]),
        (ALL, (STATION, SOURCE, 2), &[]),
        (ALL, (ALL, SOME, 2), &[]),
        (ALL, ours, &[1, 3]),
    ];
    let each = |loans| cases.map(|case| (loans, case));
    let (copied, lent) = (each(0), each(1));
    for (loans, (receiver, second, expected)) in copied.into_iter().chain(lent) {
        running::<StationModel, _>(|run| {
            let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
            let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
            around.net.lend_limit = loans;
            let msdus = [(receiver, SOURCE, 1), second, (receiver, SOURCE, 3)];
            let addresses = [receiver, ACCESS_POINT_ADDRESS, ACCESS_POINT_ADDRESS];
            around.port.land(&amsdu_of(addresses, 1, &msdus), meta());
            let _ = engine.received(&mut around.turn());
            assert_eq!(given(&around), expected, "{loans} {receiver:?} {second:?}");
            let refused = u16::from(expected.is_empty());
            assert_eq!(engine.rx_refusals().amsdu_addresses, refused);
            assert_eq!(around.port.places_held(), around.net.lent.len());
        });
    }
    // Nothing but its own.
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        let addresses = [ALL, ACCESS_POINT_ADDRESS, ACCESS_POINT_ADDRESS];
        around.port.land(&amsdu_of(addresses, 1, &[ours]), meta());
        let _ = engine.received(&mut around.turn());
        assert!(tags(&around).is_empty());
        assert_eq!(engine.rx_refusals().own, 1);
    });
}

/// An access point takes the MSDUs of an A-MSDU in the name of the client that sent it, to
/// anybody, and refuses the unit whole when one has another's.
#[test]
fn an_access_point_takes_no_msdu_in_anothers_name() {
    for (source, expected) in [(CLIENT_A, &[1, 2][..]), (CLIENT_B, &[])] {
        running::<AccessPointModel<2>, _>(|run| {
            let mut slot = Ground::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::new();
            let (engine, mut around) = access_point(run, &mut slot, 8);
            let addresses = [ACCESS_POINT_ADDRESS, CLIENT_A, ACCESS_POINT_ADDRESS];
            let msdus = [(CLIENT_B, CLIENT_A, 1), ([0xff; 6], source, 2)];
            around.port.land(&amsdu_of(addresses, 1, &msdus), meta());
            let _ = engine.received(&mut around.turn());
            assert_eq!(given(&around), expected);
            let refused = u16::from(expected.is_empty());
            assert_eq!(engine.rx_refusals().amsdu_addresses, refused);
        });
    }
}

/// After the data's stop nothing is delivered: what waited for the network
/// goes back at the stop, what lands after it is nobody's and goes back too, so that the
/// port's signal is answered while the radio lives, and a lent unit is the machine's to wait
/// for.
#[test]
fn a_stop_delivers_nothing_and_sends_back_what_waited() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        around.net.lend_limit = 1;
        around.net.copy_room = 0;
        around.port.land(&data(1, IPV4, 1), meta());
        around.port.land(&data(2, IPV4, 2), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(around.port.places_held(), 2, "1 lent, 2 waits");
        let _ = stop_data!(engine, &mut around.turn());
        assert_eq!(around.port.places_held(), 1, "2 went back");
        around.port.land(&data(3, IPV4, 3), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(around.net.received, [Got::Lent(Index::constant::<0>())]);
        assert_eq!(around.port.ring_len(), 0, "3 was taken");
        assert_eq!(engine.rx_refusals().foreign, 1);
        assert_eq!(around.port.places_held(), 1, "1 is lent");
    });
}

/// An access point's client's data goes to the network; a management frame
/// of no linked client to the controller, of no peer.
#[test]
fn an_access_points_client_data_goes_to_the_network() {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = Ground::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::new();
        let (engine, mut around) = access_point(run, &mut slot, 4);
        let mut to_ds = data(1, IPV4, 6);
        to_ds[1] = 0x01;
        to_ds[4..10].copy_from_slice(&ACCESS_POINT_ADDRESS);
        to_ds[10..16].copy_from_slice(&CLIENT_B);
        to_ds[16..22].copy_from_slice(&SOURCE);
        around.port.land(&to_ds, meta());
        let mut request = beacon(2);
        request[0] = 0x00;
        request[4..10].copy_from_slice(&ACCESS_POINT_ADDRESS);
        request[10..16].copy_from_slice(&[2, 0, 0, 0, 0, 0x40]);
        around.port.land(&request, meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(around.net.received, [Got::Lent(Index::constant::<0>())]);
        assert_eq!(around.told.frames, [(None, request)]);
    });
}

/// A management frame of a linked client goes to the controller named by
/// that client's peer: client B's as the second, client A's as the first.
#[test]
fn an_access_points_management_frame_is_told_with_its_clients_peer() {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = Ground::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::new();
        let (engine, mut around) = access_point(run, &mut slot, 4);
        let from = |client: [u8; 6], sequence: u16| {
            let mut request = beacon(sequence);
            request[0] = 0x00;
            request[4..10].copy_from_slice(&ACCESS_POINT_ADDRESS);
            request[10..16].copy_from_slice(&client);
            request
        };
        around.port.land(&from(CLIENT_B, 2), meta());
        around.port.land(&from(CLIENT_A, 3), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(
            around.told.frames,
            [(Some(1), from(CLIENT_B, 2)), (Some(0), from(CLIENT_A, 3))]
        );
    });
}

/// A QoS data MPDU of TID 0 from the access point: sequence `sequence`, a
/// payload of `tag`.
pub(super) fn qos_data(sequence: u16, tag: u8) -> Vec<u8> {
    let plain = data(sequence, IPV4, tag);
    let mut frame = plain[..24].to_vec();
    frame[0] = 0x88;
    // QoS Control: TID 0.
    frame.extend_from_slice(&[0, 0]);
    frame.extend_from_slice(&plain[24..]);
    frame
}

/// The access point's ADDBA Request for TID 0: a window of 8 from
/// `starting`, no inactivity timeout.
pub(super) fn addba(starting: u16) -> Vec<u8> {
    addba_under(5, starting)
}

/// The same under the dialog `dialog`.
fn addba_under(dialog: u8, starting: u16) -> Vec<u8> {
    addba_of(0, dialog, starting)
}

/// The same for TID `tid`.
pub(super) fn addba_of(tid: u8, dialog: u8, starting: u16) -> Vec<u8> {
    use oer_protocols_ieee80211_wire::block_ack::frame::encode_addba_request;
    let mut frame = std::vec![0xd0, 0x00, 0, 0];
    frame.extend_from_slice(&STATION);
    frame.extend_from_slice(&ACCESS_POINT_ADDRESS);
    frame.extend_from_slice(&ACCESS_POINT_ADDRESS);
    frame.extend_from_slice(&[0, 0]);
    frame.extend_from_slice(&encode_addba_request(
        DialogToken::new(dialog),
        Tid::new(tid).unwrap(),
        oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::constant::<8>(),
        oer_protocols_ieee80211_wire::block_ack::frame::BlockAckTimeout::NEVER,
        AmsduSupport::NotSupported,
        SequenceNumber::new(starting).unwrap(),
    ));
    frame
}

/// The access point's BlockAckReq for TID 0 from `starting`.
pub(super) fn bar(starting: u16) -> Vec<u8> {
    oer_protocols_ieee80211_wire::block_ack::frame::encode_block_ack_request(
        Eui48::new(STATION),
        Eui48::new(ACCESS_POINT_ADDRESS),
        Tid::constant::<0>(),
        SequenceNumber::new(starting).unwrap(),
    )
    .to_vec()
}

/// The tags of all the MSDUs that the network got, by copies or by loans alone.
fn given<L: Queues>(around: &Around<'_, L>) -> Vec<u8> {
    let lent = (0..around.net.lent.len()).flat_map(|index| lent_frames(around, index));
    let copied = around.net.received.iter().filter_map(|got| match got {
        Got::Copied(frame) => Some(frame.clone()),
        Got::Lent(_) => None,
    });
    lent.chain(copied)
        .map(|frame| *frame.last().unwrap())
        .collect()
}

/// The tags of the data the network got, in order.
pub(super) fn tags<L: Queues, const P: usize>(around: &Around<'_, L, P>) -> Vec<u8> {
    around
        .net
        .received
        .iter()
        .filter_map(|got| match got {
            Got::Copied(frame) => frame.last().copied(),
            Got::Lent(place) => around
                .port
                .place_bytes(*place)
                .and_then(|bytes| bytes.last().copied()),
        })
        .collect()
}

/// A station whose access point's ADDBA Request for TID 0 from `starting`
/// was taken: the agreement added by its place's write, its reply sent.
pub(super) fn agreed<'id>(
    engine: &mut StationEngine<'_, 'id, 8>,
    around: &mut Around<'id, StationModel>,
    starting: u16,
) {
    around.port.land(&addba(starting), meta());
    let _ = engine.received(&mut around.turn());
    assert!(around.told.frames.is_empty(), "the agreements took it");
    let went = own_frames!(engine, *around);
    assert_eq!(named_own(&went), [(ACCESS_POINT_ADDRESS, Own::Response(0))]);
}

/// The access point's ADDBA Request is the agreements': its agreement is
/// written through the port in the same step, and its response goes with the round that is
/// owed at once.
#[test]
fn an_addba_request_adds_its_agreement_at_once_and_owes_its_response() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        around.port.land(&addba(100), meta());
        let rest = engine.received(&mut around.turn());
        assert_eq!(rest, Rest::Round, "the response is owed at once");
        assert_eq!(
            agreement_writes(&around),
            [(0, true)],
            "the agreement is the port's"
        );
    });
}

/// The station's agreement writes the port took, in order: a slot and
/// whether it runs.
pub(super) fn agreement_writes(around: &Around<'_, StationModel>) -> Vec<(u8, bool)> {
    writes_of(around.port.record(), VifRole::Station)
}

/// The agreement writes of `role` in `record`.
fn writes_of(record: &[Programmed], role: VifRole) -> Vec<(u8, bool)> {
    record
        .iter()
        .filter_map(|programmed| match *programmed {
            Programmed::Agreement(of, slot, running) if of == role => {
                Some((slot.number(), running.is_some()))
            }
            _ => None,
        })
        .collect()
}

/// The deleted actor's `a_frame_held_for_reorder_is_delivered_by_the_link_at_its_release`,
/// with the reorder's order: data after a hole waits, the frame that closes
/// it releases both in order; while the link is held its data is refused,
/// and what the reorder still holds when the link carries again goes once.
#[test]
fn a_frame_held_for_reorder_is_delivered_once_the_link_carries_again() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        agreed(&mut *engine, &mut around, 100);
        around.port.land(&qos_data(102, 2), meta());
        let _ = engine.received(&mut around.turn());
        assert!(around.net.received.is_empty(), "102 waits for 100 and 101");
        around.port.land(&qos_data(100, 0), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), [0], "100 at once; 102 waits for 101");
        linked(&mut *engine, |peer| {
            let _ = peer.hold(&mut around.turn());
        });
        around.port.land(&qos_data(101, 1), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(
            refusals(&mut *engine).link_held,
            1,
            "101: a held link's data"
        );
        linked(&mut *engine, |peer| {
            let _ = peer.release(&mut around.turn());
        });
        // Past the gap: what the window still holds goes, once.
        around.pass(POLICY.gap.get().as_micros());
        let _ = engine.due(&mut around.turn());
        assert_eq!(tags(&around), [0, 2]);
        let _ = engine.due(&mut around.turn());
        assert_eq!(tags(&around), [0, 2], "once");
    });
}

/// Who sent a frame is looked up once where it goes straight up. What the reorder lets go is another
/// frame than the one that came: its sender is looked up once more, for all that go with it.
#[test]
fn a_frame_that_goes_straight_up_has_its_sender_looked_up_once() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        let mut lands = |frame: &[u8]| {
            let before = LOOKED_UP.with(core::cell::Cell::get);
            around.port.land(frame, meta());
            let _ = engine.received(&mut around.turn());
            LOOKED_UP.with(core::cell::Cell::get) - before
        };
        assert_eq!(lands(&data(7, IPV4, 7)), 1, "of no agreement");
        lands(&addba(100));
        assert_eq!(lands(&qos_data(100, 0)), 1, "in order");
        assert_eq!(lands(&qos_data(102, 2)), 1, "kept");
        assert_eq!(
            lands(&qos_data(101, 1)),
            2,
            "as it came, and once for all let go"
        );
        assert_eq!(tags(&around)[1..], [0, 1, 2]);
    });
}

/// The deleted actor's `a_frame_expires_from_reorder_while_the_link_is_still_held`:
/// what the reorder releases while the link is held is refused with its own
/// count, and the link's release delivers nothing of it.
#[test]
fn a_frame_the_reorder_releases_while_the_link_is_held_is_refused() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        agreed(&mut *engine, &mut around, 100);
        around.port.land(&qos_data(101, 1), meta());
        let _ = engine.received(&mut around.turn());
        linked(&mut *engine, |peer| {
            let _ = peer.hold(&mut around.turn());
        });
        around.pass(POLICY.gap.get().as_micros());
        let _ = engine.due(&mut around.turn());
        assert_eq!(refusals(&mut *engine).link_held, 1);
        linked(&mut *engine, |peer| {
            let _ = peer.release(&mut around.turn());
        });
        let _ = engine.due(&mut around.turn());
        assert!(around.net.received.is_empty());
        assert_eq!(around.port.places_held(), 0, "101 went back");
    });
}

/// A BlockAckReq moves the window: what the reorder held before its start
/// goes, and the request goes back to the ring.
#[test]
fn a_block_ack_request_releases_what_it_moves_past() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        agreed(&mut *engine, &mut around, 100);
        around.port.land(&qos_data(101, 1), meta());
        let mut to_all = bar(103);
        to_all[4..10].fill(0xff);
        around.port.land(&to_all, meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), [], "a group's request is no agreement's");
        around.port.land(&bar(102), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), [1]);
        assert_eq!(around.port.places_held(), 1, "101, lent; the request back");
    });
}

/// One unit lent and six retained in eight places: the last place is left
/// for the frame that closes the hole, which releases what was held, in
/// order.
#[test]
fn the_reorder_keeps_a_place_for_the_frame_that_closes_its_hole() {
    on_last_place(|engine, mut around| {
        around.port.land(&qos_data(101, 101), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), (100..108).collect::<Vec<_>>());
        assert_eq!(refusals(engine), RxRefusals::default());
    });
}

/// The hole's frame lies in the ring as the hole's time ends: the round reads the ring before
/// it judges the time, and gives nothing up that is there.
#[test]
fn a_frame_in_the_ring_closes_a_hole_whose_time_is_over() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        agreed(&mut *engine, &mut around, 100);
        around.port.land(&qos_data(101, 101), meta());
        let _ = engine.received(&mut around.turn());
        assert!(tags(&around).is_empty(), "101 waits behind the hole");
        around.port.land(&qos_data(100, 100), meta());
        around.pass(POLICY.gap.get().as_micros());
        assert!(engine.deadline().unwrap() <= Instant::from_micros(around.micros));
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), [100, 101]);
        assert_eq!(refusals(engine), RxRefusals::default());
        // Without it the round gives the hole up.
        around.port.land(&qos_data(103, 103), meta());
        let _ = engine.received(&mut around.turn());
        around.pass(POLICY.gap.get().as_micros());
        let _ = engine.due(&mut around.turn());
        assert_eq!(tags(&around), [100, 101, 103]);
    });
}

/// An agreement orders what is addressed to the station: a group frame of
/// its TID has a number of its own, passes, and moves no window.
#[test]
fn a_group_frame_is_no_agreements() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        agreed(&mut *engine, &mut around, 100);
        let mut group = qos_data(900, 1);
        group[4..10].fill(0xff);
        for frame in [group, qos_data(100, 2)] {
            around.port.land(&frame, meta());
            let _ = engine.received(&mut around.turn());
        }
        assert_eq!(tags(&around), [1, 2]);
    });
}

/// Another frame past the hole is kept in the last place, and the hole gives
/// way: all of it goes in order, the first by copy, so that the place is free
/// again, and the hole's own frame comes too late.
#[test]
fn a_frame_in_the_last_place_makes_the_hole_give_way() {
    on_last_place(|engine, mut around| {
        around.port.land(&qos_data(108, 108), meta());
        let _ = engine.received(&mut around.turn());
        let went: Vec<u8> = [100].into_iter().chain(102..109).collect();
        assert_eq!(tags(&around), went);
        assert!(matches!(around.net.received[1], Got::Copied(_)), "102");
        assert_eq!(refusals(engine), RxRefusals::default());
        around.port.land(&qos_data(101, 101), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), went);
        assert_eq!(refusals(engine).reorder, 1);
    });
}

/// The same with a network that takes nothing: all that was let go waits, in every place, and nothing is refused.
#[test]
fn a_hole_that_gives_way_to_a_full_network_costs_no_frame() {
    on_last_place(|engine, mut around| {
        around.net.lend_limit = 1;
        around.net.copy_room = 0;
        around.port.land(&qos_data(108, 108), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(refusals(engine), RxRefusals::default());
        assert_eq!(around.port.places_held(), 8, "100 lent; 102 to 108 wait");
        around.net.lent.clear();
        let _ = engine.returned(&mut around.turn());
        assert_eq!(lent_tag(&around), 102);
    });
}

/// The first joined unit is lent as any other. The last of the port's few places for them is not: behind
/// a hole the window begins at the unit in it, so what was retained goes before it and the hole's frame is
/// late, and it goes to the network an MSDU at a time, as that has places, what came later behind it.
#[test]
fn the_last_joined_unit_waits_for_no_hole_and_goes_in_parts() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        agreed(&mut *engine, &mut around, 100);
        around
            .port
            .land_joined(&amsdu_numbered(100, &[1, 2, 3, 4, 5]), meta());
        // 102 waits behind 101; 103 is missing too.
        around.port.land(&qos_data(102, 102), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(around.net.lent.len(), 1, "the first, whole");
        assert_eq!(lent_frames(&around, 0).len(), 5);
        around.net.copy_room = 2;
        around
            .port
            .land_joined(&amsdu_numbered(104, &[41, 42, 43, 44, 45]), meta());
        around.port.land(&qos_data(105, 105), meta());
        assert_eq!(engine.received(&mut around.turn()), Rest::Event);
        assert_eq!(tags(&around), [5, 102, 41, 42]);
        assert_eq!(station_flowing(&mut *engine).windows_moved(), 1);
        around.port.land(&qos_data(103, 103), meta());
        let _ = engine.received(&mut around.turn());
        let late = RxRefusals {
            reorder: 1,
            ..RxRefusals::default()
        };
        assert_eq!(refusals(&mut *engine), late);
        for (room, tags_now) in [
            (1, &[5, 102, 41, 42, 43][..]),
            (3, &[5, 102, 41, 42, 43, 44, 45, 105]),
        ] {
            around.net.copy_room = room;
            let _ = engine.returned(&mut around.turn());
            assert_eq!(tags(&around), tags_now);
        }
        assert_eq!(refusals(&mut *engine), late);
        assert_eq!(engine.deadline(), None, "nothing waits");
        assert_eq!(around.port.places_held(), 3, "100, 102 and 105, lent");
        let parts = UnitsInParts {
            begun: 1,
            lost: 0,
            gave_way: 0,
        };
        assert_eq!(station_flowing(&mut *engine).units_in_parts(), parts);
    });
}

/// What of a unit did not go in time is refused by the MSDU, and what waits behind it goes on.
#[test]
fn the_rest_of_a_unit_that_is_late_is_counted_by_the_msdu() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        around.port.keep_joined();
        around.net.copy_room = 1;
        around
            .port
            .land_joined(&amsdu_numbered(7, &[1, 2, 3, 4]), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), [1]);
        let until = engine.deadline().expect("the rest waits");
        around.micros = until.as_micros() - 1;
        around.port.land(&qos_data(8, 8), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), [1, 8]);
        assert_eq!(
            refusals(&mut *engine),
            RxRefusals {
                late: 3,
                ..RxRefusals::default()
            }
        );
        let parts = UnitsInParts {
            begun: 1,
            lost: 3,
            gave_way: 0,
        };
        assert_eq!(station_flowing(&mut *engine).units_in_parts(), parts);
        assert_eq!(around.port.places_held(), 1, "the one that is lent");
    });
}

/// While the last long place is nobody else's the unit in it waits. As the ring stands for that place the rest of
/// it goes back, behind all that the network had room for, and what lies behind in the ring comes: the next
/// joined unit, and the frames of everybody. What waits before it in its line stays.
#[test]
fn the_last_long_place_is_given_to_the_next_that_asks_for_it() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        // One long place is with the network, which has no more to lend to and nothing to copy into.
        around.net.lend_limit = 1;
        around.net.copy_room = 0;
        around.port.land_joined(&amsdu_numbered(1, &[1, 2]), meta());
        around.port.land(&qos_data(2, 3), meta());
        around
            .port
            .land_joined(&amsdu_numbered(3, &[31, 32, 33, 34]), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(around.port.places_held(), 3, "one is lent, and two wait");
        assert_eq!(refusals(&mut *engine), RxRefusals::default());
        // Room for the one before it and for a part of it; then another joined unit comes.
        around.net.copy_room = 2;
        let _ = engine.returned(&mut around.turn());
        assert_eq!(tags(&around), [2, 3, 31]);
        let _ = engine.returned(&mut around.turn());
        assert_eq!(refusals(&mut *engine), RxRefusals::default(), "nobody asks");
        around
            .port
            .land_joined(&amsdu_numbered(4, &[41, 42]), meta());
        around.port.land(&qos_data(5, 51), meta());
        around.net.copy_room = 1;
        let mut rest = engine.received(&mut around.turn());
        assert_eq!(tags(&around), [2, 3, 31, 32]);
        let refused = RxRefusals {
            no_place_to_wait: 2,
            ..RxRefusals::default()
        };
        assert_eq!(refusals(&mut *engine), refused);
        let parts = UnitsInParts {
            begun: 1,
            lost: 2,
            gave_way: 2,
        };
        assert_eq!(station_flowing(&mut *engine).units_in_parts(), parts);
        around.net.copy_room = 3;
        for _ in 0..3 {
            rest = engine.received(&mut around.turn());
        }
        assert_eq!(tags(&around), [2, 3, 31, 32, 41, 42, 51]);
        assert_eq!(refusals(&mut *engine), refused);
        assert_eq!(rest, Rest::Event);
    });
}

/// The controller is lent a frame that the port joined, in the last of its few places too.
#[test]
fn a_joined_frame_of_the_controllers_is_read_whole() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        around.port.keep_joined();
        let mut long = beacon(1);
        long.extend((0..2_000_u16).map(|at| at.to_le_bytes()[0]));
        around.port.land_joined(&long, meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(around.told.frames, [(Some(0), long)]);
        assert_eq!(around.told.up.len(), 1, "it has the unit itself");
    });
}

/// A station with 100 lent and 102 to 107 retained behind 101: one of its
/// eight places is free.
fn on_last_place(
    act: impl for<'e, 'id> FnOnce(&'e mut StationEngine<'e, 'id, 8>, Around<'id, StationModel>),
) {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        agreed(&mut *engine, &mut around, 100);
        around.told.unread();
        for sequence in [100, 102, 103, 104, 105, 106, 107] {
            around
                .port
                .land(&qos_data(sequence, sequence as u8), meta());
            let _ = engine.received(&mut around.turn());
        }
        assert_eq!(around.port.places_held(), 7);
        act(engine, around);
    });
}

/// P10 of the model: the frame that closes the hole
/// arrives at the last free place with a full network. It closes the hole
/// in the reorder and waits there; what it lets go waits behind it in the
/// places it holds, and all go in order at the network's return.
#[test]
fn the_holes_frame_at_the_last_place_moves_the_window_and_waits() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        agreed(&mut *engine, &mut around, 100);
        around.net.lend_limit = 1;
        around.net.copy_room = 0;
        around.told.unread();
        around.port.land(&qos_data(100, 100), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(around.net.lent.len(), 1);
        // 102 to 107 retained: with 100 lent, one place is left.
        for sequence in 102..108 {
            around
                .port
                .land(&qos_data(sequence, sequence as u8), meta());
            let _ = engine.received(&mut around.turn());
        }
        around.port.land(&qos_data(101, 101), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(refusals(&mut *engine), RxRefusals::default());
        assert_eq!(around.port.places_held(), 8, "100 lent; 101 to 107 wait");
        // The return: 101 goes first.
        around.net.lent.clear();
        let _ = engine.returned(&mut around.turn());
        assert_eq!(lent_tag(&around), 101);
    });
}

/// The access point uses an agreement that the station does not have, by a BlockAckReq or by data that
/// asks for a BlockAck alone. It is told so by a DELBA, once until that went, and such data is not
/// delivered (IEEE Std 802.11-2024, 11.5.4). Data of a common Ack Policy is taken without one.
#[test]
fn a_peer_that_uses_no_agreement_of_ours_is_told_so() {
    on_open(|engine, mut around| {
        let told = [(ACCESS_POINT_ADDRESS, Own::Delba(0))];
        around.port.land(&bar(5), meta());
        around.port.land(&bar(6), meta());
        assert_eq!(engine.received(&mut around.turn()), Rest::Round);
        let went = own_frames!(engine, around);
        assert_eq!(named_own(&went), told);
        assert_eq!(went[0][28..30], [38, 0], "the reason: no such agreement");
        assert_eq!(refusals(&mut *engine), RxRefusals::default());

        let mut data = qos_data(7, 7);
        data[24] |= 3 << 5;
        around.port.land(&data, meta());
        around.port.land(&qos_data(8, 8), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), [8]);
        assert_eq!(refusals(&mut *engine).no_agreement, 1);
        assert_eq!(named_own(&own_frames!(engine, around)), told);
    });
}

/// A repeat of what was taken keeps its agreement, on a protected link too, where its packet number
/// refuses it before the agreement sees it: the peer did not hear our acknowledgement (IEEE Std
/// 802.11-2024, 11.5.4).
#[test]
fn a_protected_repeat_keeps_its_agreement() {
    on_protected(|engine, mut around| {
        let mut asks = addba(100);
        // A Block Ack Timeout of one time unit.
        asks[29] = 1;
        around.port.land(&asks, meta());
        let _ = engine.received(&mut around.turn());
        drop(own_frames!(engine, around));
        let frame = ciphered(&qos_data(100, 1), 9);
        around.port.land(&frame, verified());
        let _ = engine.received(&mut around.turn());
        around.pass(900);
        around.port.land(&frame, verified());
        let _ = engine.received(&mut around.turn());
        let counts = refusals(&mut *engine);
        assert_eq!((counts.replayed, counts.duplicate), (1, 0));
        around.pass(900);
        let _ = engine.due(&mut around.turn());
        assert!(own_frames!(engine, around).is_empty(), "it was heard since");
        around.pass(200);
        let _ = engine.due(&mut around.turn());
        assert_eq!(
            named_own(&own_frames!(engine, around)),
            [(ACCESS_POINT_ADDRESS, Own::Delba(0))]
        );
    });
}

/// A control frame that names no agreement of the station's goes back to the ring: nothing
/// delivered, nothing refused.
#[test]
fn a_control_frame_for_somebody_else_goes_back() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        let mut of_another = bar(5);
        of_another[10] ^= 4;
        around.port.land(&of_another, meta());
        let _ = engine.received(&mut around.turn());
        assert!(own_frames!(engine, around).is_empty());
        assert!(around.net.received.is_empty());
        assert_eq!(refusals(&mut *engine), RxRefusals::default());
        assert_eq!(around.port.places_held(), 0);
    });
}

/// The data's stop ends the agreements at once: what the reorder holds
/// goes back undelivered and the agreement is ended by its place's write;
/// at the radio's stop each agreement's place rests free, and the data
/// flows again with no agreement.
#[test]
fn a_stop_ends_the_agreements_and_their_places_rest_free() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around, mut right) = station_with_radio(run, &mut slot, 8, 2, HOUR);
        agreed(&mut *engine, &mut around, 100);
        around.port.land(&qos_data(101, 1), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(around.port.places_held(), 1);
        let _ = stop_data!(engine, &mut around.turn());
        assert_eq!(around.port.places_held(), 0, "101 went back");
        assert!(around.net.received.is_empty());
        assert!(matches!(engine.data(), EngineData::Stopped(_)));
        let seen = &mut around.seen;
        let live = crate::model::cycle(
            &mut around.port,
            around.live.take().unwrap(),
            &mut right,
            |port, stopped| {
                let EngineData::Stopped(data) = engine.data() else {
                    panic!("the data is stopped");
                };
                data.rest(stopped, port, seen);
            },
        );
        assert_eq!(engine.parts.0.agreements.retained().get(), 0);
        assert!(engine.parts.0.agreements.is_free());
        let EngineData::Rested(data) = engine.data() else {
            panic!("the data is stopped");
        };
        let _ = data.flows(&live);
        assert!(matches!(engine.data(), EngineData::Flowing(_)));
    });
}

/// A halt with a receive agreement running: the data's stop writes no end
/// and the place still holds the agreement; the radio's reset ends it in
/// the hardware, and the rest writes its place a free slot without a write.
/// The second run adds its agreement as the first did: one write, no end.
#[test]
fn a_halt_with_an_agreement_running_rests_its_place_free_and_the_second_run_adds_as_the_first() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around, mut right) = station_with_radio(run, &mut slot, 8, 2, HOUR);
        agreed(&mut *engine, &mut around, 100);
        assert_eq!(agreement_writes(&around), [(0, true)]);
        assert!(!engine.parts.0.agreements.is_free(), "the agreement runs");
        let _ = stop_data!(engine, &mut around.turn());
        assert_eq!(
            agreement_writes(&around),
            [(0, true)],
            "the data's stop writes no end"
        );
        assert!(
            !engine.parts.0.agreements.is_free(),
            "the place holds the agreement until the rest"
        );
        let seen = &mut around.seen;
        let live = crate::model::cycle(
            &mut around.port,
            around.live.take().unwrap(),
            &mut right,
            |port, stopped| {
                let EngineData::Stopped(data) = engine.data() else {
                    panic!("the data is stopped");
                };
                data.rest(stopped, port, seen);
            },
        );
        around.live = Some(live);
        assert!(
            engine.parts.0.agreements.is_free(),
            "every agreement's place rests free"
        );
        assert_eq!(
            agreement_writes(&around),
            [],
            "nothing is written since the radio's stop"
        );
        super::flow_again(&mut *engine, &mut around);
        around.port.land(&addba(200), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(
            named_own(&own_frames!(engine, around)),
            [(ACCESS_POINT_ADDRESS, Own::Response(0))]
        );
        assert_eq!(
            agreement_writes(&around),
            [(0, true)],
            "added again in the same place, no end"
        );
        assert!(!engine.parts.0.agreements.is_free(), "the agreement runs");
    });
}

// An agreement's window beside the control plane's frames.

/// EAPOL sent as QoS data of the agreement's TID takes a number of its
/// window: the frame after it must not wait for the gap.
#[test]
fn architect_eapol_of_the_agreements_tid_leaves_no_hole() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        agreed(&mut *engine, &mut around, 100);
        around.port.land(&qos_data(100, 1), meta());
        let mut eapol = qos_data(101, 2);
        eapol[32] = 0x88;
        eapol[33] = 0x8e;
        around.port.land(&eapol, meta());
        around.port.land(&qos_data(102, 3), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(
            around.told.frames.len(),
            1,
            "the EAPOL frame is the controller's"
        );
        assert_eq!(tags(&around), [1, 3], "102 follows 101 at once");
    });
}

/// An A-MSDU that waits is not overtaken by a later unit that the network has room for.
#[test]
fn architect_a_later_unit_does_not_overtake_one_that_waits() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        around.net.lend_limit = 0;
        around.net.copy_room = 1;
        around.port.land(&amsdu(&[1, 2]), meta());
        around.port.land(&data(2, IPV4, 3), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), [1], "2 waits, and 3 behind it");
    });
}

/// The same under an agreement: what the reorder releases behind a unit that
/// waits does not overtake it.
#[test]
fn architect_a_released_unit_does_not_overtake_one_that_waits() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        agreed(&mut *engine, &mut around, 0);
        around.net.lend_limit = 0;
        around.net.copy_room = 1;
        // An A-MSDU of TID 0, number 0 (the helper's), then number 1.
        around.port.land(&amsdu(&[1, 2]), meta());
        around.port.land(&qos_data(1, 3), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), [1], "2 waits, and 3 behind it");
    });
}

/// The peer's ADDBA Request again, its agreement running, starts no second
/// agreement of the TID.
#[test]
fn architect_a_repeated_request_adds_one_agreement() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        around.port.land(&addba(100), meta());
        let _ = engine.received(&mut around.turn());
        around.port.land(&addba(100), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(
            named_own(&own_frames!(engine, around)),
            [(ACCESS_POINT_ADDRESS, Own::Response(0))],
            "one agreement of TID 0, one response"
        );
    });
}

/// The peer's DELBA ends its agreement through the port in the same step:
/// nothing waits after it, and the gate offers its closing.
#[test]
fn architect_a_peers_delba_ends_its_agreement_at_once() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        agreed(&mut *engine, &mut around, 100);
        // The peer's DELBA ends the agreement.
        let mut delba = std::vec![0xd0, 0x00, 0, 0];
        delba.extend_from_slice(&STATION);
        delba.extend_from_slice(&ACCESS_POINT_ADDRESS);
        delba.extend_from_slice(&ACCESS_POINT_ADDRESS);
        delba.extend_from_slice(&[0, 0]);
        delba.extend_from_slice(
            &oer_protocols_ieee80211_wire::block_ack::frame::encode_delba(
                Tid::constant::<0>(),
                oer_protocols_ieee80211_wire::block_ack::frame::DelbaInitiator::Originator,
                oer_protocols_ieee80211_wire::status::ReasonCode::UNSPECIFIED,
            ),
        );
        around.port.land(&delba, meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(
            agreement_writes(&around),
            [(0, true), (0, false)],
            "the end is the port's"
        );
        assert_eq!(engine.gate.is(), GateIs::Open);
        let _ = close_gate!(station_flowing(&mut *engine), around);
    });
}

/// The units the network gave back are no longer counted against the
/// reorder's room: after more loans than the port has places, each given
/// back, a frame after a hole is still retained, and the hole's frame
/// releases both.
#[test]
fn architect_units_given_back_leave_the_reorders_room() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        agreed(&mut *engine, &mut around, 100);
        for sequence in 100..112_u16 {
            around
                .port
                .land(&qos_data(sequence, sequence as u8), meta());
            let _ = engine.received(&mut around.turn());
            assert_eq!(around.net.lent.len(), 1, "{sequence} is lent");
            around.net.lent.clear();
            let _ = engine.returned(&mut around.turn());
        }
        // 113 after a hole at 112: retained, not refused.
        around.port.land(&qos_data(113, 113), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(refusals(&mut *engine).reorder, 0, "113 has a place");
        around.port.land(&qos_data(112, 112), meta());
        let _ = engine.received(&mut around.turn());
        let got = tags(&around);
        assert_eq!(&got[got.len() - 2..], [112, 113]);
    });
}

/// A management frame of the access point to the station: an Action of
/// `body`, its Protected Frame subfield as `protection`.
fn action_frame(
    protection: oer_protocols_ieee80211_wire::frame::FrameProtection,
    body: &[u8],
) -> Vec<u8> {
    let protected = match protection {
        FrameProtection::Protected => 0x40,
        FrameProtection::Unprotected => 0,
    };
    let mut frame = std::vec![0xd0, protected, 0, 0];
    frame.extend_from_slice(&STATION);
    frame.extend_from_slice(&ACCESS_POINT_ADDRESS);
    frame.extend_from_slice(&ACCESS_POINT_ADDRESS);
    frame.extend_from_slice(&[0, 0]);
    frame.extend_from_slice(body);
    frame
}

/// The access point's DELBA of TID 0's agreement, ended by `initiator`.
fn delba(
    initiator: oer_protocols_ieee80211_wire::block_ack::frame::DelbaInitiator,
) -> [u8; oer_protocols_ieee80211_wire::block_ack::frame::DELBA_ACTION_BODY_LEN] {
    oer_protocols_ieee80211_wire::block_ack::frame::encode_delba(
        Tid::constant::<0>(),
        initiator,
        oer_protocols_ieee80211_wire::status::ReasonCode::UNSPECIFIED,
    )
}

/// The frame of [`delba`], in the open.
pub(super) fn delba_frame(
    initiator: oer_protocols_ieee80211_wire::block_ack::frame::DelbaInitiator,
) -> Vec<u8> {
    let mut frame = std::vec![0xd0, 0x00, 0, 0];
    for address in [STATION, ACCESS_POINT_ADDRESS, ACCESS_POINT_ADDRESS] {
        frame.extend_from_slice(&address);
    }
    frame.extend_from_slice(&[0, 0]);
    frame.extend_from_slice(&delba(initiator));
    frame
}

/// The station's engine with its access point linked anew, an association
/// that protects its management frames.
pub(super) fn protecting<'e, 'id>(
    run: Running<'id, StationModel>,
    slot: &'e mut Ground<RoomOf<StationEngine<'e, 'id, 8>>>,
) -> (&'e mut StationEngine<'e, 'id, 8>, Around<'id, StationModel>) {
    let (engine, mut around) = station(run, slot, 8, 2, HOUR);
    let mut flowing = station_flowing(&mut *engine);
    let PeerPlace::Linked(linked) = flowing.access_point() else {
        panic!("the peer is linked");
    };
    let _ = linked.unlink(&mut around.turn());
    let PeerPlace::Free(free) = flowing.access_point() else {
        panic!("the peer is free");
    };
    let mut link = station_link(2, HOUR);
    link.link.data.management = oer_protocols_ieee80211_wire::frame::FrameProtection::Protected;
    let _ = free.link(link, Carrying::Carrying, &mut around.turn());
    (engine, around)
}

/// The same over a link with a key, whose data is protected too.
pub(super) fn protecting_over_qos<'e, 'id>(
    run: Running<'id, StationModel>,
    slot: &'e mut Ground<RoomOf<StationEngine<'e, 'id, 8>>>,
) -> (&'e mut StationEngine<'e, 'id, 8>, Around<'id, StationModel>) {
    let (engine, mut around) = station(run, slot, 8, 2, HOUR);
    let mut flowing = station_flowing(&mut *engine);
    let PeerPlace::Linked(linked) = flowing.access_point() else {
        panic!("the peer is linked");
    };
    let _ = linked.unlink(&mut around.turn());
    rule_is!(flowing, station, CCMP, around);
    let PeerPlace::Free(free) = flowing.access_point() else {
        panic!("the peer is free");
    };
    let mut link = station_link(2, HOUR);
    // What the engine writes goes twice at most.
    link.bss.own = ManagementTxPlan::new(LegacyRate::Ofdm6M, NonZeroU8::new(2).unwrap());
    link.link.data.management = oer_protocols_ieee80211_wire::frame::FrameProtection::Protected;
    link.link.data.ends = DataLinkEnds::to_access_point(
        OwnAddress::new(IndividualAddress::new(Eui48::new(STATION)).unwrap()),
        Bssid::new(IndividualAddress::new(Eui48::new(ACCESS_POINT_ADDRESS)).unwrap()).unwrap(),
        PeerQos::Qos,
    );
    let _ = free.link(link, Carrying::Carrying, &mut around.turn());
    let _ = install_key(&mut *engine, &mut around, 1);
    (engine, around)
}

/// The access point's protected Action of `body` and packet number `number`, which the port opened.
pub(super) fn protected_action(number: u8, body: &[u8]) -> Vec<u8> {
    let mut sealed = std::vec![number, 0, 0, 0x20, 0, 0, 0, 0];
    sealed.extend_from_slice(body);
    action_frame(FrameProtection::Protected, &sealed)
}

/// On a link that protects its management frames an open ADDBA Request
/// adds no agreement and owes no response: it goes to the controller.
#[test]
fn an_open_addba_request_on_a_protected_link_is_the_controllers() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = protecting(run, &mut slot);
        around.port.land(&addba(100), verified());
        let _ = engine.received(&mut around.turn());
        assert_eq!(
            around.told.frames,
            [(Some(0), addba(100))],
            "the port's evidence proves nothing of an open frame"
        );
        assert!(own_frames!(engine, around).is_empty());
        assert_eq!(agreement_writes(&around), []);
    });
}

/// On a link that protects its management frames an open DELBA ends no
/// agreement: it goes to the controller, and the agreement runs on.
#[test]
fn an_open_delba_on_a_protected_link_ends_no_agreement() {
    use oer_protocols_ieee80211_wire::block_ack::frame::DelbaInitiator;
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = protecting(run, &mut slot);
        let _ = install_key(&mut *engine, &mut around, 1);
        around
            .port
            .land(&protected_action(1, &addba(100)[24..]), verified());
        let _ = engine.received(&mut around.turn());
        assert_eq!(agreement_writes(&around), [(0, true)]);
        let forged = action_frame(
            FrameProtection::Unprotected,
            &delba(DelbaInitiator::Originator),
        );
        around.port.land(&forged, meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(around.told.frames, [(Some(0), forged)]);
        assert_eq!(agreement_writes(&around), [(0, true)], "it runs on");
    });
}

/// A protected Action's body begins with its CCMP header: packet number
/// 0x0003 has the octets of a Block Ack category and an ADDBA Request, and
/// 0x0203 those of a DELBA. No agreement reads them: the body behind the header is an SA Query's,
/// and the frame goes whole to the controller.
#[test]
fn a_protected_actions_packet_number_is_no_block_ack_category() {
    for link in [FrameProtection::Protected, FrameProtection::Unprotected] {
        for number in [[3, 0], [3, 2]] {
            running::<StationModel, _>(|run| {
                let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
                let (engine, mut around) = match link {
                    FrameProtection::Protected => protecting(run, &mut slot),
                    FrameProtection::Unprotected => station(run, &mut slot, 8, 2, HOUR),
                };
                let _ = install_key(&mut *engine, &mut around, 1);
                // The CCMP header (PN0, PN1, reserved, key ID, PN2 to PN5).
                let mut body = std::vec![number[0], number[1], 0, 0x20, 0, 0, 0, 0];
                body.extend_from_slice(&[8, 0, 1, 2]);
                body.resize(25, 0);
                assert!(
                    parse_block_ack_action(&body).is_some(),
                    "its octets read as a Block Ack Action"
                );
                let frame = action_frame(FrameProtection::Protected, &body);
                around.port.land(&frame, verified());
                let _ = engine.received(&mut around.turn());
                assert_eq!(around.told.frames, [(Some(0), frame)]);
                assert_eq!(agreement_writes(&around), []);
                assert!(own_frames!(engine, around).is_empty());
            });
        }
    }
}

/// A protected Action of the access point is the agreements' once the port says that it was
/// verified: the request adds its agreement and is answered under the key, and the DELBA ends it,
/// the frame it retained delivered in the same step.
#[test]
fn a_verified_action_is_taken_and_what_it_releases_is_delivered() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = protecting(run, &mut slot);
        let _ = install_key(&mut *engine, &mut around, 1);
        let asks = protected_action(1, &addba(100)[24..]);
        around.port.land(&asks, verified());
        assert_eq!(engine.received(&mut around.turn()), Rest::Round);
        assert_eq!(agreement_writes(&around), [(0, true)]);
        let went = own_frames!(engine, around);
        assert_eq!(named_own(&went), [(ACCESS_POINT_ADDRESS, Own::Response(0))]);
        // It is laid open behind the CCMP header of the key's first number, and the port seals it.
        assert_eq!(went[0][1], 0x40);
        assert_eq!(went[0][4..10], ACCESS_POINT_ADDRESS);
        assert_eq!(went[0][10..16], STATION);
        assert_eq!(went[0][16..22], ACCESS_POINT_ADDRESS);
        assert_eq!(went[0][24..32], [1, 0, 0, 0x20, 0, 0, 0, 0]);
        assert_eq!(went[0].len(), 24 + 8 + 9);
        assert!(around.port.counts().sealed_well());
        // 100 is missing: 101 waits in the reorder.
        around
            .port
            .land(&ciphered(&qos_data(101, 1), 1), verified());
        let _ = engine.received(&mut around.turn());
        assert!(tags(&around).is_empty());
        let ends = protected_action(2, &delba(DelbaInitiator::Originator));
        around.port.land(&ends, verified());
        let _ = engine.received(&mut around.turn());
        assert_eq!(agreement_writes(&around), [(0, true), (0, false)]);
        assert_eq!(tags(&around), [1], "what the agreement retained");
        assert!(around.told.frames.is_empty(), "the controller read none");
    });
}

/// A protected management frame counts under the pairwise key alone, from its first number on: a
/// header that names another key, or that is none, a number that no frame has, and an address of a
/// group, which such a frame never has, are refused before the counter moves.
#[test]
fn a_protected_management_frame_names_the_pairwise_key() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = protecting(run, &mut slot);
        let _ = install_key(&mut *engine, &mut around, 1);
        let query = protected_action(1, &[8, 0, 1, 2]);
        for (at, octet) in [(27, 0x60), (27, 0), (26, 1), (24, 0), (4, 0xff)] {
            let mut frame = query.clone();
            frame[at] = octet;
            around.port.land(&frame, verified());
            let _ = engine.received(&mut around.turn());
            assert!(around.told.frames.is_empty(), "octet {at} is {octet:#x}");
        }
        around.port.land(&query, verified());
        let _ = engine.received(&mut around.turn());
        assert_eq!(around.told.frames, [(Some(0), query)]);
    });
}

/// A protected management frame is taken once, by a counter of its own: what is not above the last
/// one is refused, also a frame that is the controller's; the counter of data is beside it; and a
/// new key begins it anew. One that the port did not verify moves nothing.
#[test]
fn a_protected_management_frame_is_taken_once() {
    let query = |number: u8| protected_action(number, &[8, 0, 1, 2]);
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = protecting(run, &mut slot);
        around.port.land(&query(1), verified());
        let _ = engine.received(&mut around.turn());
        assert!(around.told.frames.is_empty(), "there is no key");
        let _ = install_key(&mut *engine, &mut around, 1);
        // The data's counter stands at 9.
        around.port.land(&ciphered(&qos_data(1, 1), 9), verified());
        for (number, said) in [
            (9, meta()),
            (5, verified()),
            (5, verified()),
            (4, verified()),
            (6, verified()),
        ] {
            around.port.land(&query(number), said);
        }
        let _ = engine.received(&mut around.turn());
        let _ = engine.round(&mut around.turn());
        let _ = engine.received(&mut around.turn());
        let told: Vec<u8> = around
            .told
            .frames
            .iter()
            .map(|(_, frame)| frame[24])
            .collect();
        assert_eq!(told, [5, 6]);
        let refused = refusals(&mut *engine);
        assert_eq!(
            (refused.no_key, refused.unverified, refused.replayed),
            (1, 1, 2)
        );
        super::renewal::renew(engine, &mut around);
        around.port.land(&query(1), verified());
        let _ = engine.received(&mut around.turn());
        assert_eq!(around.told.frames.len(), 3);
    });
}

/// An ADDBA Response and a recipient's DELBA are of a transmit agreement,
/// which the controller negotiates: also on an open link they go to it.
#[test]
fn an_action_of_a_transmit_agreement_is_the_controllers() {
    use oer_protocols_ieee80211_core_upper_mac::block_ack::{AddbaResponse, AddbaStatus};
    use oer_protocols_ieee80211_wire::block_ack::frame::{
        BlockAckWindow, BufferSize, DelbaInitiator,
    };
    let response = AddbaResponse {
        dialog_token: DialogToken::new(5),
        status: AddbaStatus::Success,
        tid: Tid::constant::<0>(),
        window: BufferSize::Window(BlockAckWindow::constant::<8>()),
        timeout: oer_protocols_ieee80211_wire::block_ack::frame::BlockAckTimeout::NEVER,
        amsdu: AmsduSupport::NotSupported,
    }
    .encode();
    for body in [response.to_vec(), delba(DelbaInitiator::Recipient).to_vec()] {
        running::<StationModel, _>(|run| {
            let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
            let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
            agreed(&mut *engine, &mut around, 100);
            let frame = action_frame(FrameProtection::Unprotected, &body);
            around.port.land(&frame, meta());
            let _ = engine.received(&mut around.turn());
            assert_eq!(around.told.frames, [(Some(0), frame)]);
            assert_eq!(
                agreement_writes(&around),
                [(0, true)],
                "the receive agreement runs on"
            );
        });
    }
}

// The receive checks.

/// The station's engine, its link protected and its key installed.
pub(super) fn on_protected(
    test: impl for<'e, 'id> FnOnce(&'e mut StationEngine<'e, 'id, 8>, Around<'id, StationModel>),
) {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 8, HOUR);
        protect(&mut *engine, &mut around);
        test(engine, around);
    });
}

/// The station's engine on an open link.
pub(super) fn on_open(
    test: impl for<'e, 'id> FnOnce(&'e mut StationEngine<'e, 'id, 8>, Around<'id, StationModel>),
) {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, around) = station(run, &mut slot, 8, 8, HOUR);
        test(engine, around);
    });
}

/// `frame` of TID `tid`.
fn of_tid(mut frame: Vec<u8>, tid: u8) -> Vec<u8> {
    frame[24] = tid;
    frame
}

/// Each packet number of the key reaches the network once and in rising
/// order: one repeated, and one below the highest taken, are refused.
#[test]
fn a_packet_number_is_taken_once_and_in_rising_order() {
    on_protected(|engine, mut around| {
        for (sequence, number) in [(1, 1), (2, 5), (3, 5), (4, 4), (5, 6)] {
            let frame = ciphered(&data(sequence, IPV4, sequence as u8), number);
            around.port.land(&frame, verified());
        }
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), [1, 2, 5]);
        assert_eq!(
            refusals(&mut *engine),
            RxRefusals {
                replayed: 2,
                ..RxRefusals::default()
            }
        );
    });
}

/// Each TID counts by itself, a lower number of another is fresh; and the frames without one count
/// with TID 0 (IEEE Std 802.11-2024, 12.5.2.4.4, note 3).
#[test]
fn each_lane_has_its_own_highest_number() {
    on_protected(|engine, mut around| {
        around
            .port
            .land(&ciphered(&of_tid(qos_data(1, 1), 6), 9), verified());
        around
            .port
            .land(&ciphered(&of_tid(qos_data(1, 2), 0), 2), verified());
        around
            .port
            .land(&ciphered(&data(1, IPV4, 3), 2), verified());
        around
            .port
            .land(&ciphered(&data(2, IPV4, 4), 3), verified());
        around
            .port
            .land(&ciphered(&of_tid(qos_data(2, 5), 6), 8), verified());
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), [1, 2, 4]);
        assert_eq!(refusals(&mut *engine).replayed, 2);
    });
}

/// A protected EAPOL frame counts as data does: recorded and sent again it
/// does not reach the controller twice.
#[test]
fn a_protected_eapol_frame_reaches_the_controller_once() {
    on_protected(|engine, mut around| {
        let eapol = ciphered(&as_eapol(data(1, IPV4, 1)), 1);
        around.port.land(&eapol, verified());
        around.port.land(&eapol, verified());
        let _ = engine.received(&mut around.turn());
        assert_eq!(around.told.frames.len(), 1);
        assert_eq!(refusals(&mut *engine).replayed, 1);
    });
}

/// Of a peer's retries the network gets one: a retry is the last frame of
/// its sequence space again. Without the Retry bit, of another number or
/// of another TID it is another frame.
#[test]
fn a_retry_is_delivered_once() {
    on_open(|engine, mut around| {
        around.port.land(&qos_data(7, 1), meta());
        around.port.land(&retry(qos_data(7, 2)), meta());
        around.port.land(&retry(of_tid(qos_data(7, 3), 5)), meta());
        around.port.land(&retry(data(7, IPV4, 4)), meta());
        around.port.land(&retry(data(7, IPV4, 5)), meta());
        around.port.land(&retry(qos_data(8, 6)), meta());
        around.port.land(&qos_data(8, 7), meta());
        around.net.copy_room = 8;
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), [1, 3, 4, 6, 7]);
        assert_eq!(
            refusals(&mut *engine),
            RxRefusals {
                duplicate: 2,
                ..RxRefusals::default()
            }
        );
    });
}

/// A group frame has no retry and is not remembered: a retry of the frame
/// before it, of the same sequence space, is a duplicate all the same.
#[test]
fn a_group_frame_between_a_frame_and_its_retry_hides_nothing() {
    on_open(|engine, mut around| {
        let mut group = data(8, IPV4, 2);
        group[4..10].fill(0xff);
        around.port.land(&data(7, IPV4, 1), meta());
        around.port.land(&group, meta());
        around.port.land(&retry(data(7, IPV4, 3)), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), [1, 2]);
        assert_eq!(refusals(&mut *engine).duplicate, 1);
    });
}

/// A frame refused was not taken: its retry is no duplicate.
#[test]
fn a_retry_of_a_frame_the_held_link_refused_is_delivered() {
    on_open(|engine, mut around| {
        linked(&mut *engine, |peer| {
            let _ = peer.hold(&mut around.turn());
        });
        around.port.land(&data(1, IPV4, 1), meta());
        let _ = engine.received(&mut around.turn());
        linked(&mut *engine, |peer| {
            let _ = peer.release(&mut around.turn());
        });
        around.port.land(&retry(data(1, IPV4, 1)), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), [1]);
        assert_eq!(refusals(&mut *engine).duplicate, 0);
    });
}

/// On an open link nothing but the filter knows a frame again: one
/// delivered under an agreement and sent again after its end is delivered
/// once.
#[test]
fn a_retry_after_its_agreements_end_is_a_duplicate() {
    on_open(|engine, mut around| {
        agreed(&mut *engine, &mut around, 100);
        around.port.land(&qos_data(100, 1), meta());
        let end = action_frame(
            FrameProtection::Unprotected,
            &delba(DelbaInitiator::Originator),
        );
        around.port.land(&end, meta());
        around.port.land(&retry(qos_data(100, 1)), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), [1]);
        assert_eq!(refusals(&mut *engine).duplicate, 1);
    });
}

/// The filter is the link's: the first frame of a new link is no retry of
/// the last link's.
#[test]
fn a_new_link_knows_no_retry_of_the_last() {
    on_open(|engine, mut around| {
        around.port.land(&data(1, IPV4, 1), meta());
        let _ = engine.received(&mut around.turn());
        let mut flowing = station_flowing(&mut *engine);
        let PeerPlace::Linked(peer) = flowing.access_point() else {
            panic!("the peer is linked");
        };
        let _ = peer.unlink(&mut around.turn());
        let PeerPlace::Free(free) = flowing.access_point() else {
            panic!("the peer is free");
        };
        let _ = free.link(
            station_link(2, HOUR),
            Carrying::Carrying,
            &mut around.turn(),
        );
        around.port.land(&retry(data(1, IPV4, 2)), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), [1, 2]);
    });
}

/// Two frames of one packet number wait behind a hole: a frame heard may be sent
/// again under another Sequence Number, which the CCMP AAD masks (IEEE Std
/// 802.11-2024, 12.5.2.3.3). Both pass the check before the reorder, since neither
/// was taken yet; the second is refused as they are taken in order.
#[test]
fn a_frame_sent_again_under_another_sequence_number_is_delivered_once() {
    on_protected(|engine, mut around| {
        agreed(&mut *engine, &mut around, 100);
        for (sequence, tag) in [(101, 2), (102, 3)] {
            around
                .port
                .land(&ciphered(&qos_data(sequence, tag), 2), verified());
        }
        let _ = engine.received(&mut around.turn());
        assert!(tags(&around).is_empty(), "both wait behind 100");
        around
            .port
            .land(&ciphered(&qos_data(100, 1), 1), verified());
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), [1, 2]);
        let expected = RxRefusals {
            replayed: 1,
            ..RxRefusals::default()
        };
        assert_eq!(refusals(&mut *engine), expected);
        assert_eq!(
            around.port.places_held(),
            2,
            "the network has the two, and the third went back"
        );
    });
}

/// Land a frame that waits behind a hole, its retry twice and the frame of the
/// hole, each as `land` makes it of its plain frame and packet number: each MSDU
/// is delivered once, and the window refused both retries.
fn a_retry_beside_its_waiting_frame<'id>(
    engine: &mut StationEngine<'_, 'id, 8>,
    mut around: Around<'id, StationModel>,
    land: impl Fn(Vec<u8>, u8) -> (Vec<u8>, RxMeta),
) {
    agreed(&mut *engine, &mut around, 100);
    let waits = qos_data(101, 2);
    for (frame, number) in [
        (waits.clone(), 2),
        (retry(waits.clone()), 2),
        (retry(waits), 3),
        (qos_data(100, 1), 1),
    ] {
        let (frame, meta) = land(frame, number);
        around.port.land(&frame, meta);
        let _ = engine.received(&mut around.turn());
    }
    assert_eq!(tags(&around), [1, 2]);
    let expected = RxRefusals {
        reorder: 2,
        ..RxRefusals::default()
    };
    assert_eq!(refusals(&mut *engine), expected);
    assert_eq!(
        around.port.places_held(),
        2,
        "the network has the two, and both retries went back"
    );
}

/// A retry heard before the first of it is taken, both behind a hole, passes the
/// duplicate filter, which knows what was taken alone: the window refuses it, by
/// its Sequence Number, on a protected link and on an open one.
#[test]
fn a_retry_of_a_frame_that_waits_is_delivered_once() {
    on_protected(|engine, around| {
        a_retry_beside_its_waiting_frame(engine, around, |frame, number| {
            (ciphered(&frame, number), verified())
        });
    });
    on_open(|engine, around| {
        a_retry_beside_its_waiting_frame(engine, around, |frame, _| (frame, meta()));
    });
}

/// A Sequence Number is not authenticated: a frame recorded from the air
/// and sent again as a far later one is refused before the reorder, and the
/// frames after it are delivered.
#[test]
fn a_recorded_frame_moves_no_window() {
    on_protected(|engine, mut around| {
        agreed(&mut *engine, &mut around, 100);
        around
            .port
            .land(&ciphered(&qos_data(100, 1), 1), verified());
        around
            .port
            .land(&ciphered(&qos_data(1000, 1), 1), verified());
        around
            .port
            .land(&ciphered(&qos_data(101, 2), 2), verified());
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), [1, 2]);
        assert_eq!(
            refusals(&mut *engine),
            RxRefusals {
                replayed: 1,
                ..RxRefusals::default()
            }
        );
    });
}

/// What moves the window of an agreement can be anybody's: an ADDBA Request
/// under another dialog, from far ahead, and a BlockAckReq. The access point's
/// next frame lies behind the window then, and its packet number says that it
/// is not old: the window goes back to it, in the port too, and nothing of the
/// access point is lost.
#[test]
fn a_strangers_window_goes_back_to_the_access_points_next_frame() {
    for (stranger, replaced) in [(addba_under(6, 1100), 1), (bar(1100), 0)] {
        on_protected(|engine, mut around| {
            agreed(&mut *engine, &mut around, 100);
            let frame = |sequence, tag| ciphered(&qos_data(sequence, tag), tag);
            around.port.land(&frame(100, 1), verified());
            around.port.land(&stranger, meta());
            for (sequence, tag) in [(101, 2), (102, 3), (104, 5), (103, 4)] {
                around.port.land(&frame(sequence, tag), verified());
            }
            let _ = engine.received(&mut around.turn());
            let _ = engine.round(&mut around.turn());
            assert_eq!(tags(&around), [1, 2, 3, 4, 5]);
            assert_eq!(refusals(&mut *engine), RxRefusals::default());
            // Added, replaced by the stranger's when it asked anew, and begun
            // again once.
            let anew = [(0, false), (0, true)];
            let mut writes = std::vec![(0, true)];
            for _ in 0..=replaced {
                writes.extend(anew);
            }
            assert_eq!(agreement_writes(&around), writes);
        });
    }
}

/// With nobody's request the window is right: a frame whose hole was given up
/// comes late, its packet number below what went past it. It is refused as
/// one taken before, and the window stays.
#[test]
fn a_late_frame_of_a_hole_given_up_moves_no_window() {
    on_protected(|engine, mut around| {
        agreed(&mut *engine, &mut around, 100);
        around
            .port
            .land(&ciphered(&qos_data(101, 2), 2), verified());
        let _ = engine.received(&mut around.turn());
        around.pass(POLICY.gap.get().as_micros());
        let _ = engine.due(&mut around.turn());
        assert_eq!(tags(&around), [2], "100 was given up");
        around
            .port
            .land(&ciphered(&qos_data(100, 1), 1), verified());
        around
            .port
            .land(&ciphered(&qos_data(102, 3), 3), verified());
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), [2, 3]);
        let replayed = RxRefusals {
            replayed: 1,
            ..RxRefusals::default()
        };
        assert_eq!(refusals(&mut *engine), replayed);
        assert_eq!(agreement_writes(&around), [(0, true)]);
    });
}

/// An open network has no packet number, and the vendor's rule alone: the
/// first frames after an agreement's start bring its window back. Later one
/// behind it is an old one, whoever moved it.
#[test]
fn an_open_networks_window_goes_back_at_its_agreements_start_alone() {
    let alone = RxMeta {
        aggregation: RxEvidence::HardwareObserved(Aggregation::Single),
        ..meta()
    };
    on_open(|engine, mut around| {
        agreed(&mut *engine, &mut around, 100);
        around.port.land(&addba_under(6, 1100), meta());
        around.port.land(&qos_data(100, 1), alone);
        around.port.land(&qos_data(101, 2), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), [1, 2]);
        around.port.land(&bar(1100), meta());
        around.port.land(&qos_data(102, 3), alone);
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), [1, 2]);
        assert_eq!(refusals(&mut *engine).reorder, 1);
    });
}

/// Where the vendor's rule begins a window, by how the port says the frame
/// came: at a frame alone and at one of an HE aggregate, which goes on at
/// once; for one of an aggregate of an older format, or one the port says
/// nothing of, so that the window ends at it, and it waits out the gap.
#[test]
fn an_open_networks_window_begins_by_how_its_frame_came() {
    use oer_protocols_ieee80211_wire::phy::{
        Dcm, FecCoding, HeGiLtf, HeMcs, HeRate, PhyRate, PpduBandwidth, SpatialStreams,
    };
    let he = HeRate::new(
        HeMcs::new(7).unwrap(),
        SpatialStreams::ONE,
        PpduBandwidth::Mhz20,
        HeGiLtf::Ltf2xGi800Ns,
        FecCoding::Bcc,
        Dcm::NotUsed,
    );
    let he = RxEvidence::HardwareObserved(PhyRate::He(he.unwrap()));
    let observed = RxEvidence::HardwareObserved;
    for (aggregation, rate, goes) in [
        (observed(Aggregation::Single), RxEvidence::Unavailable, true),
        (observed(Aggregation::Single), he, true),
        (
            RxEvidence::ProtocolValidated(Aggregation::Single),
            RxEvidence::Unavailable,
            true,
        ),
        (observed(Aggregation::Ampdu), he, true),
        (observed(Aggregation::Ampdu), RxEvidence::Unavailable, false),
        (RxEvidence::Unavailable, RxEvidence::Unavailable, false),
    ] {
        on_open(|engine, mut around| {
            agreed(&mut *engine, &mut around, 1100);
            let came = RxMeta {
                aggregation,
                rate,
                ..meta()
            };
            around.port.land(&qos_data(100, 1), came);
            let _ = engine.received(&mut around.turn());
            assert_eq!(tags(&around).len(), usize::from(goes), "{came:?}");
            around.pass(POLICY.gap.get().as_micros());
            let _ = engine.due(&mut around.turn());
            assert_eq!(tags(&around), [1]);
        });
    }
}

/// Anybody can send unprotected EAPOL in the access point's name: on a
/// protected link it reaches the controller, takes no number of the window
/// and makes no later frame a duplicate.
#[test]
fn unprotected_eapol_moves_no_window_and_no_filter_of_a_protected_link() {
    on_protected(|engine, mut around| {
        agreed(&mut *engine, &mut around, 100);
        around
            .port
            .land(&ciphered(&qos_data(100, 1), 1), verified());
        around.port.land(&as_eapol(qos_data(1000, 9)), meta());
        around
            .port
            .land(&ciphered(&qos_data(101, 2), 2), verified());
        // Of a TID without an agreement: the genuine frame of the same
        // number comes as a retry, its first copy lost.
        around
            .port
            .land(&as_eapol(of_tid(qos_data(5, 9), 6)), meta());
        around
            .port
            .land(&retry(ciphered(&of_tid(qos_data(5, 3), 6), 1)), verified());
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), [1, 2, 3]);
        assert_eq!(around.told.frames.len(), 2);
        assert_eq!(refusals(&mut *engine), RxRefusals::default());
    });
}

/// The numbers live and end with their key: without one a protected frame
/// is refused, and the next key counts from its beginning.
#[test]
fn a_keys_numbers_end_with_it() {
    on_protected(|engine, mut around| {
        around
            .port
            .land(&ciphered(&data(1, IPV4, 1), 200), verified());
        let _ = engine.received(&mut around.turn());
        let _ = remove_key(&mut *engine, &mut around);
        around
            .port
            .land(&ciphered(&data(2, IPV4, 2), 201), verified());
        let _ = engine.received(&mut around.turn());
        assert_eq!(refusals(&mut *engine).no_key, 1);
        let _ = install_key(&mut *engine, &mut around, 2);
        around
            .port
            .land(&ciphered(&data(3, IPV4, 3), 1), verified());
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), [1, 3]);
    });
}

/// What the reorder retains was received under the installed key: it goes
/// back with the key's removal, and its
/// agreement ends. It is counted as lost with its key, for our MAC acknowledged it. No number of it
/// is counted under the next key.
#[test]
fn a_keys_removal_gives_back_what_the_reorder_retains() {
    on_protected(|engine, mut around| {
        agreed(&mut *engine, &mut around, 100);
        around
            .port
            .land(&ciphered(&qos_data(101, 2), 200), verified());
        let _ = engine.received(&mut around.turn());
        assert_eq!(engine.rx_held(), (0, 1));
        let _ = remove_key(&mut *engine, &mut around);
        assert_eq!(
            key_ends(&around),
            [KeyWritten::Installed, KeyWritten::Removed]
        );
        let refused = refusals(&mut *engine);
        assert_eq!((refused.earlier_key, refused.no_link), (1, 0));
        assert_eq!(engine.rx_held(), (0, 0));
        assert_eq!(around.port.places_held(), 0);
        assert_eq!(agreement_writes(&around), [(0, true), (0, false)]);
        let _ = install_key(&mut *engine, &mut around, 2);
        around
            .port
            .land(&ciphered(&qos_data(100, 1), 1), verified());
        around
            .port
            .land(&ciphered(&qos_data(101, 3), 2), verified());
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), [1, 3]);
    });
}

/// What the reorder retains as its link ends goes back too, and is counted as of no link.
#[test]
fn a_links_end_counts_what_the_reorder_retains() {
    on_protected(|engine, mut around| {
        agreed(&mut *engine, &mut around, 100);
        for (number, tag, packet) in [(101, 2, 200), (103, 3, 201)] {
            let unit = ciphered(&qos_data(number, tag), packet);
            around.port.land(&unit, verified());
        }
        let _ = engine.received(&mut around.turn());
        assert_eq!(engine.rx_held(), (0, 2));
        let mut flowing = station_flowing(&mut *engine);
        let PeerPlace::Linked(peer) = flowing.access_point() else {
            panic!("the access point is linked");
        };
        let _ = peer.unlink(&mut around.turn());
        assert_eq!(engine.rx_held(), (0, 0));
        assert_eq!(around.port.places_held(), 0);
        let refused = engine.rx_refusals();
        assert_eq!((refused.earlier_key, refused.no_link), (0, 2));
    });
}

/// The round of a key's removal leaves what waits for the network, and with
/// it the bound of its head: the section that wrote the removal answers it.
/// Two can: the removal itself, the air being quiet, and the settlement of
/// the last chain a removal waited for.
#[test]
fn what_a_removed_keys_round_leaves_is_answered() {
    for on_air in [false, true] {
        on_protected(|engine, mut around| {
            around.net.lend_limit = 0;
            around.net.copy_room = 0;
            if on_air {
                around.net.offer(1, WmmUserPriority::UP0, DESTINATION);
                let _ = engine.offered(&mut around.turn());
                assert_eq!(around.port.published().len(), 1);
            }
            around
                .port
                .land(&ciphered(&data(1, IPV4, 1), 1), verified());
            let since = around.micros + 1;
            let waits = Some(Instant::from_micros(since + LATE.as_micros()));
            assert_eq!(engine.received(&mut around.turn()), Rest::Event);
            assert_eq!(engine.deadline(), waits);
            let mut rest = remove_key(&mut *engine, &mut around);
            if on_air {
                assert!(key_waits(&mut *engine), "the chain is on the air");
                around.port.set_air(BEST_EFFORT, Air::Ack);
                rest = engine.transmitted(&mut around.turn());
            }
            assert_eq!(
                key_ends(&around),
                [KeyWritten::Installed, KeyWritten::Removed]
            );
            assert_eq!(rest, Rest::Event);
            assert_eq!(engine.deadline(), waits);
        });
    }
}

/// `plain`, addressed to the whole BSS, protected with packet number
/// `number` of the group key `key_id`.
pub(super) fn to_all(plain: &[u8], number: u8, key_id: u8) -> Vec<u8> {
    let mut frame = under(plain, number, key_id);
    frame[4..10].fill(0xff);
    frame
}

/// The access point's word of its group key `key_id` comes to the station's engine.
pub(super) fn group_key<'id, const LENT: usize>(
    engine: &mut StationEngine<'_, 'id, LENT>,
    around: &mut Around<'id, StationModel>,
    key_id: u8,
    ask: GroupAsk,
) {
    let id = GroupKeyId::new(key_id).unwrap();
    let word = match ask {
        GroupAsk::Install(received) => GroupWord::Key(
            id,
            oer_protocols_ieee80211_contracts_security::Ccmp128Key::new(&[key_id; 16]),
            CcmpPacketNumber::new(received).unwrap(),
        ),
        GroupAsk::Raise(used) => GroupWord::Raise(id, CcmpPacketNumber::new(used).unwrap()),
    };
    engine.parts.0.group_word(&word, &mut around.port);
    let _ = engine.round(&mut around.turn());
}

/// What the access point tells of a group key.
#[derive(Clone, Copy)]
pub(super) enum GroupAsk {
    /// It is new, its highest packet number used so far as given.
    Install(u64),
    /// It is told again, its highest packet number used now as given.
    Raise(u64),
}

/// "Hole 196": every client of a BSS holds its group key, so a frame
/// addressed to one station is not taken under it, whatever its number; the
/// same key's group frame is.
#[test]
fn a_group_key_protects_no_individually_addressed_frame() {
    on_protected(|engine, mut around| {
        group_key(engine, &mut around, 1, GroupAsk::Install(0));
        around
            .port
            .land(&under(&data(1, IPV4, 1), 9, 1), verified());
        around
            .port
            .land(&to_all(&data(2, IPV4, 2), 9, 1), verified());
        // Nor a group frame under the pairwise key's ID.
        around
            .port
            .land(&to_all(&data(3, IPV4, 3), 9, 0), verified());
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), [2]);
        assert_eq!(
            refusals(&mut *engine),
            RxRefusals {
                no_key: 2,
                ..RxRefusals::default()
            }
        );
    });
}

/// A group key's frames count from what the access point said it used, each
/// key by itself and beside the pairwise key: an old one and one sent twice
/// are refused.
#[test]
fn each_group_key_counts_from_its_receive_sequence() {
    on_protected(|engine, mut around| {
        group_key(engine, &mut around, 1, GroupAsk::Install(20));
        group_key(engine, &mut around, 2, GroupAsk::Install(5));
        let frames = [
            to_all(&data(1, IPV4, 1), 20, 1),
            to_all(&data(2, IPV4, 2), 21, 1),
            to_all(&data(4, IPV4, 4), 21, 1),
            ciphered(&data(5, IPV4, 5), 1),
            to_all(&data(6, IPV4, 6), 22, 1),
            to_all(&data(3, IPV4, 3), 6, 2),
        ];
        for frame in frames {
            around.port.land(&frame, verified());
        }
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), [2, 5, 6, 3]);
        assert_eq!(
            refusals(&mut *engine),
            RxRefusals {
                replayed: 2,
                ..RxRefusals::default()
            }
        );
    });
}

/// A slot holds one group key, and with every slot taken the oldest goes for one of another ID.
#[test]
fn a_group_key_has_one_slot_of_the_interfaces() {
    on_protected(|engine, mut around| {
        group_key(engine, &mut around, 1, GroupAsk::Install(0));
        group_key(engine, &mut around, 2, GroupAsk::Install(0));
        group_key(engine, &mut around, 3, GroupAsk::Install(0));
        let written: Vec<(u8, bool)> = around
            .port
            .record()
            .iter()
            .filter_map(|programmed| match *programmed {
                Programmed::Group(VifRole::Station, slot, installed) => {
                    Some((slot.number(), installed.is_some()))
                }
                _ => None,
            })
            .collect();
        assert_eq!(written, [(0, true), (1, true), (0, false), (0, true)]);
        around
            .port
            .land(&to_all(&data(1, IPV4, 1), 1, 1), verified());
        around
            .port
            .land(&to_all(&data(2, IPV4, 2), 1, 2), verified());
        around
            .port
            .land(&to_all(&data(3, IPV4, 3), 1, 3), verified());
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), [2, 3]);
        assert_eq!(refusals(&mut *engine).no_key, 1);
    });
}

/// A data frame of a subtype that has no LLC/SNAP behind its header is nobody's, though its octets
/// look like one: EBCS Data and the reserved ones (IEEE Std 802.11-2024, 9.2.4.1.3, Table 9-1).
#[test]
fn a_data_subtype_without_an_msdu_is_not_read_as_one() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        for subtype in 0..8_u8 {
            let mut frame = data(u16::from(subtype) + 1, IPV4, subtype);
            frame[0] |= subtype << 4;
            around.port.land(&frame, meta());
        }
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), [0]);
        assert_eq!(engine.rx_refusals(), RxRefusals::default());
        assert!(around.told.frames.is_empty());
    });
}

/// The first frame under a newer group key takes the older one down, and one under the older does
/// not; a key told again takes nothing at or below the number told, and one told with a lower
/// number keeps what it had.
#[test]
fn a_group_key_goes_as_a_newer_one_is_heard_and_is_raised_alone() {
    fn hears<'id>(
        engine: &mut StationEngine<'_, 'id, 8>,
        around: &mut Around<'id, StationModel>,
        number: u8,
        key_id: u8,
    ) {
        let frame = to_all(&data(u16::from(number), IPV4, number), number, key_id);
        around.port.land(&frame, verified());
        let _ = engine.received(&mut around.turn());
    }
    on_protected(|engine, mut around| {
        group_key(engine, &mut around, 1, GroupAsk::Install(0));
        hears(engine, &mut around, 1, 1);
        group_key(engine, &mut around, 2, GroupAsk::Install(0));
        hears(engine, &mut around, 2, 1);
        hears(engine, &mut around, 3, 2);
        hears(engine, &mut around, 4, 1);
        assert_eq!(refusals(&mut *engine).no_key, 1, "it is gone");
        group_key(engine, &mut around, 2, GroupAsk::Raise(9));
        group_key(engine, &mut around, 2, GroupAsk::Raise(5));
        hears(engine, &mut around, 9, 2);
        hears(engine, &mut around, 10, 2);
        assert_eq!(tags(&around), [1, 2, 3, 10]);
    });
}

/// The units a ring of the model holds and a round of two takes at a time.
const OLD: u8 = oer_protocols_ieee80211_testing_model::MODEL_RING as u8;

/// A group key renewed under its own ID takes nothing of the old one's frames, those
/// that lay in the ring and the one that ran at the write: each is refused as an earlier
/// key's when it is read, and the first number of the new key is fresh.
#[test]
fn a_group_key_renewed_under_its_id_counts_none_of_the_old_ones_frames() {
    on_protected(|engine, mut around| {
        group_key(engine, &mut around, 1, GroupAsk::Install(0));
        around.port.set_frontier(2);
        let old = |number: u8| to_all(&data(u16::from(number), IPV4, 1), 200 + number, 1);
        for number in 1..OLD {
            around.port.land(&old(number), verified());
        }
        let _ = around.port.begin_protected(&old(0), meta());
        group_key(engine, &mut around, 1, GroupAsk::Install(0));
        around.port.end_protected();
        while around.port.ring_len() > 0 {
            let _ = engine.received(&mut around.turn());
        }
        around
            .port
            .land(&to_all(&data(100, IPV4, 7), 1, 1), verified());
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), [7]);
        assert_eq!(refusals(&mut *engine).earlier_key, u16::from(OLD));
    });
}

/// A renewal reads what came under the old key while its numbers hold, also from a ring
/// that does not empty: for each unit taken another lands. It reads what the ring held
/// as it was asked and waits for no silence.
#[test]
fn a_renewals_reading_ends_under_a_ring_that_does_not_empty() {
    const TRAFFIC: usize = 1000;
    for frontier in [1, 3, usize::MAX] {
        on_protected(|engine, mut around| {
            around.net.lend_limit = 0;
            around.net.copy_room = OLD;
            around.port.set_frontier(frontier);
            for number in 0..OLD {
                let old = ciphered(&data(u16::from(number), IPV4, number), 200 + number);
                around.port.land(&old, verified());
            }
            // Another BSS's frames.
            let mut foreign = data(1, IPV4, 9);
            foreign[10..16].copy_from_slice(&SOURCE);
            around.port.set_traffic(&foreign, TRAFFIC);
            super::renewal::renew(engine, &mut around);
            assert_eq!(key_ends(&around).last(), Some(&KeyWritten::Installed));
            assert_eq!(key_writes(&around), [true, false, true]);
            assert_eq!(tags(&around), (0..OLD).collect::<Vec<_>>());
            assert_eq!(
                around.port.ring_len(),
                usize::from(OLD),
                "the ring is as full as it was"
            );
            let read = TRAFFIC - around.port.traffic_left();
            assert!(
                read < usize::from(OLD) + MODEL_PLACES,
                "{read} units were read for a ring of {OLD}"
            );
        });
    }
}

/// A round takes a unit of the ring at least, whether it staged one or the
/// port dropped it: a renewal's reading ends after as many rounds as the ring holds
/// units, or as many units, or at an empty ring.
#[test]
fn a_backlog_ends_in_as_many_rounds_as_the_ring_holds_units() {
    let rounds = |staged: usize, ring: Ring| {
        core::iter::successors(Some(Backlog::of(RingUnits::constant::<10>())), |backlog| {
            backlog.after(staged, ring)
        })
        .take(100)
        .count()
    };
    assert_eq!(rounds(0, Ring::Holds), 10);
    assert_eq!(rounds(1, Ring::Holds), 10);
    assert_eq!(rounds(3, Ring::Holds), 4);
    assert_eq!(rounds(64, Ring::Holds), 1);
    assert_eq!(rounds(0, Ring::Empty), 1);
}

/// A link's end takes its keys down. Whoever has the last network's group key, each of its
/// clients, is not heard on the next link.
#[test]
fn a_link_made_anew_takes_nothing_under_the_last_links_keys() {
    on_protected(|engine, mut around| {
        group_key(engine, &mut around, 1, GroupAsk::Install(0));
        {
            let mut data = station_flowing(&mut *engine);
            let PeerPlace::Linked(peer) = data.access_point() else {
                panic!("the access point is linked");
            };
            let _ = peer.unlink(&mut around.turn());
        }
        assert_eq!(
            key_ends(&around),
            [KeyWritten::Installed, KeyWritten::Removed]
        );
        link_protected(engine, &mut around);
        around
            .port
            .land(&to_all(&data(1, IPV4, 1), 9, 1), verified());
        around
            .port
            .land(&ciphered(&data(2, IPV4, 2), 9), verified());
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), Vec::<u8>::new());
        assert_eq!(refusals(&mut *engine).no_key, 2);
    });
}

/// A link that ends while its frame is on the air asks for its key's
/// removal: the port still decrypts under it, and a link made meanwhile
/// takes nothing of that; it gets its own key once the air is quiet.
#[test]
fn a_key_that_waits_for_the_air_is_heard_no_more_on_the_next_link() {
    on_protected(|engine, mut around| {
        around.net.offer(1, WmmUserPriority::UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        assert_eq!(around.port.published().len(), 1);
        {
            let mut data = station_flowing(&mut *engine);
            let PeerPlace::Linked(peer) = data.access_point() else {
                panic!("the access point is linked");
            };
            let _ = peer.unlink(&mut around.turn());
        }
        link_protected(engine, &mut around);
        assert!(key_waits(&mut *engine), "the chain is on the air");
        around
            .port
            .land(&ciphered(&data(1, IPV4, 1), 200), verified());
        let _ = engine.received(&mut around.turn());
        assert!(around.net.received.is_empty());
        assert_eq!(refusals(&mut *engine).no_key, 1);
        around.port.set_air(BEST_EFFORT, Air::Ack);
        let _ = engine.transmitted(&mut around.turn());
        assert_eq!(
            key_ends(&around),
            [KeyWritten::Installed, KeyWritten::Removed]
        );
        let _ = install_key(&mut *engine, &mut around, 2);
        around
            .port
            .land(&ciphered(&data(2, IPV4, 2), 1), verified());
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), [2]);
    });
}

/// The access point sends a station's group frame to the whole BSS, the
/// station with it: its own comes back and is refused. Another's group
/// frame is delivered, and so is a frame to the station alone.
#[test]
fn the_stations_own_group_frame_is_not_delivered_to_it() {
    on_open(|engine, mut around| {
        let from = |sequence: u16, to: [u8; 6], source: [u8; 6]| {
            let mut frame = data(sequence, IPV4, sequence as u8);
            frame[4..10].copy_from_slice(&to);
            frame[16..22].copy_from_slice(&source);
            frame
        };
        around.port.land(&from(1, [0xff; 6], STATION), meta());
        around.port.land(&from(2, [0xff; 6], SOURCE), meta());
        around.port.land(&from(3, STATION, SOURCE), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), [2, 3]);
        assert_eq!(
            refusals(&mut *engine),
            RxRefusals {
                own: 1,
                ..RxRefusals::default()
            }
        );
    });
}

/// `amsdu(tags)` whose subframe `index` is EAPOL.
fn amsdu_with_eapol(tags: &[u8], index: usize) -> Vec<u8> {
    let mut frame = amsdu(tags);
    // Each subframe: its header of 14 octets, LLC/SNAP, a payload of 8, and
    // two octets of padding before the next.
    let ether_type = 26 + index * 32 + 14 + 6;
    assert_eq!(frame[ether_type..ether_type + 2], IPV4.to_be_bytes());
    frame[ether_type..ether_type + 2].copy_from_slice(&[0x88, 0x8e]);
    frame
}

/// EAPOL inside an A-MSDU, wherever it lies, is refused with its unit: the
/// network gets no EAPOL, and no MSDU beside it vanishes uncounted.
#[test]
fn eapol_inside_an_a_msdu_is_refused_with_the_unit() {
    on_open(|engine, mut around| {
        around.net.copy_room = 8;
        for index in 0..2 {
            around.port.land(&amsdu_with_eapol(&[1, 2], index), meta());
        }
        let _ = engine.received(&mut around.turn());
        assert!(around.net.received.is_empty());
        assert!(around.told.frames.is_empty());
        assert_eq!(
            refusals(&mut *engine),
            RxRefusals {
                aggregated_eapol: 2,
                ..RxRefusals::default()
            }
        );
    });
}

/// CVE-2020-26144 and CVE-2020-24588: a frame whose A-MSDU flag was turned
/// on, so that its LLC/SNAP header stands for the first subframe's. Plain,
/// it is no EAPOL and is refused as plain data; protected, it does not
/// decapsulate and nothing of it is delivered.
#[test]
fn an_a_msdu_flag_turned_on_delivers_nothing() {
    on_protected(|engine, mut around| {
        around.net.copy_room = 8;
        let mut plain = as_eapol(qos_data(1, 1));
        plain[24] |= 0x80;
        around.port.land(&plain, meta());
        let mut turned = ciphered(&qos_data(2, 2), 1);
        turned[24] |= 0x80;
        around.port.land(&turned, verified());
        let _ = engine.received(&mut around.turn());
        assert!(around.net.received.is_empty());
        assert!(around.told.frames.is_empty());
        assert_eq!(
            refusals(&mut *engine),
            RxRefusals {
                unverified: 1,
                undecapsulable: 1,
                ..RxRefusals::default()
            }
        );
    });
}

/// An access point's clients have a filter each, and no key of the
/// engine's yet: a client's protected frame is refused.
#[test]
fn an_access_points_clients_are_checked_each_by_itself() {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = Ground::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::new();
        let (engine, mut around) = access_point(run, &mut slot, 4);
        let from = |client: [u8; 6], tag: u8| {
            let mut frame = data(7, IPV4, tag);
            frame[1] = 0x01;
            frame[4..10].copy_from_slice(&ACCESS_POINT_ADDRESS);
            frame[10..16].copy_from_slice(&client);
            frame
        };
        around.net.copy_room = 8;
        around.port.land(&from(CLIENT_A, 1), meta());
        around.port.land(&retry(from(CLIENT_B, 2)), meta());
        around.port.land(&retry(from(CLIENT_A, 3)), meta());
        around
            .port
            .land(&ciphered(&from(CLIENT_A, 4), 1), verified());
        let _ = engine.received(&mut around.turn());
        assert_eq!(around.net.received.len(), 2);
        assert_eq!(
            refusals_ap(&mut *engine),
            RxRefusals {
                duplicate: 1,
                no_key: 1,
                ..RxRefusals::default()
            }
        );
    });
}

// MSDUs in fragments. What the engine adds to the
// contexts' own rules (`upper-mac`'s `fragmentation`): the checks before
// them, whose contexts they are, and the way of a whole MSDU to the network.

/// A station's engine with room for three MSDUs in fragments, its link protected and its key
/// installed.
fn on_fragments(
    test: impl for<'e, 'id> FnOnce(&'e mut StationEngine<'e, 'id, 8>, Around<'id, StationModel>),
) {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around, _) = station_with_radio(run, &mut slot, 8, 8, HOUR);
        protect(&mut *engine, &mut around);
        test(engine, around);
    });
}

/// The fragments of the data MPDU `plain`, its MSDU cut into `parts`: each
/// with its number and, but for the last, More Fragments.
fn cut(plain: &[u8], parts: u8) -> Vec<Vec<u8>> {
    let body = if plain[0] == 0x88 { 26 } else { 24 };
    let msdu = &plain[body..];
    let size = msdu.len().div_ceil(usize::from(parts));
    msdu.chunks(size)
        .zip(0_u8..)
        .map(|(part, number)| {
            let mut frame = plain[..body].to_vec();
            frame[22] = (frame[22] & 0xf0) | number;
            if number + 1 < parts {
                frame[1] |= 0x04;
            }
            frame.extend_from_slice(part);
            frame
        })
        .collect()
}

/// The same, protected with packet numbers from `number` on.
fn cut_ciphered(plain: &[u8], parts: u8, number: u8) -> Vec<Vec<u8>> {
    cut(plain, parts)
        .iter()
        .zip(number..)
        .map(|(part, number)| ciphered(part, number))
        .collect()
}

/// Land `frames`, decrypted if protected, and read them.
fn read_all<'id>(
    engine: &mut StationEngine<'_, 'id, 8>,
    around: &mut Around<'id, StationModel>,
    frames: &[Vec<u8>],
) -> Rest {
    let mut rest = Rest::Event;
    for frame in frames {
        let meta = if frame[1] & 0x40 != 0 {
            verified()
        } else {
            meta()
        };
        around.port.land(frame, meta);
        rest = engine.received(&mut around.turn());
    }
    rest
}

fn fragment_refusals(count: u16) -> RxRefusals {
    RxRefusals {
        fragment: count,
        ..RxRefusals::default()
    }
}

/// An MSDU in fragments reaches the network once, whole, as the frame it was
/// cut from, and none of its fragments keeps a place of the port.
#[test]
fn an_msdu_in_fragments_is_delivered_whole() {
    on_fragments(|engine, mut around| {
        let mut parts = cut_ciphered(&qos_data(7, 5), 3, 1);
        let last = parts.pop().unwrap();
        let _ = read_all(engine, &mut around, &parts);
        assert_eq!(around.port.places_held(), 0);
        assert!(around.net.received.is_empty());
        let _ = read_all(engine, &mut around, &[last]);
        assert_eq!(around.net.received, [Got::Copied(ethernet(IPV4, 5))]);
        assert_eq!(around.port.places_held(), 0);
        // The next frame of the lane counts on from the last fragment.
        let _ = read_all(
            engine,
            &mut around,
            &[ciphered(&qos_data(8, 6), 3), ciphered(&qos_data(9, 7), 4)],
        );
        assert_eq!(tags(&around), [5, 7]);
        assert_eq!(refusals(&mut *engine).replayed, 1);
    });
}

/// A whole MSDU that finds no room waits in its context, behind what waits
/// and before what comes after, with its own bound; it holds no place.
#[test]
fn a_whole_msdu_waits_in_its_order_and_holds_no_place() {
    on_fragments(|engine, mut around| {
        around.net.lend_limit = 0;
        around.net.copy_room = 0;
        let _ = read_all(engine, &mut around, &[ciphered(&data(1, IPV4, 1), 1)]);
        let _ = read_all(engine, &mut around, &cut_ciphered(&data(2, IPV4, 2), 2, 2));
        let _ = read_all(engine, &mut around, &[ciphered(&data(3, IPV4, 3), 4)]);
        assert_eq!(around.port.places_held(), 2, "the two units'");
        around.net.copy_room = 3;
        let _ = engine.returned(&mut around.turn());
        assert_eq!(tags(&around), [1, 2, 3]);
    });
    // Alone, it arms its own bound, and is refused at it.
    on_fragments(|engine, mut around| {
        around.net.lend_limit = 0;
        around.net.copy_room = 0;
        let parts = cut_ciphered(&data(2, IPV4, 2), 2, 1);
        let rest = read_all(engine, &mut around, &parts);
        let bound = Instant::from_micros(around.micros + LATE.as_micros());
        assert_eq!(rest, Rest::Event);
        assert_eq!(engine.deadline(), Some(bound));
        around.pass(LATE.as_micros());
        let _ = engine.due(&mut around.turn());
        assert_eq!(
            refusals(&mut *engine),
            RxRefusals {
                late: 1,
                ..RxRefusals::default()
            }
        );
        // Its context is free again, and so is every one.
        around.net.copy_room = 8;
        for (sequence, number) in [(3, 3), (4, 5), (5, 7)] {
            let parts = cut_ciphered(&data(sequence, IPV4, sequence as u8), 2, number);
            let _ = read_all(engine, &mut around, &parts);
        }
        assert_eq!(tags(&around), [3, 4, 5]);
    });
}

/// A whole MSDU that waits is its link's: refused once the link is held, and
/// given back, uncounted, at the data's stop.
#[test]
fn a_whole_msdu_that_waits_goes_with_its_link() {
    on_fragments(|engine, mut around| {
        around.net.lend_limit = 0;
        around.net.copy_room = 0;
        let _ = read_all(engine, &mut around, &cut_ciphered(&data(1, IPV4, 1), 2, 1));
        linked(&mut *engine, |peer| {
            let _ = peer.hold(&mut around.turn());
        });
        assert_eq!(refusals(&mut *engine).link_held, 1);
        linked(&mut *engine, |peer| {
            let _ = peer.release(&mut around.turn());
        });
        let _ = read_all(engine, &mut around, &cut_ciphered(&data(2, IPV4, 2), 2, 3));
        around.net.copy_room = 8;
        assert_eq!(engine.rx_held(), (1, 0));
        let _ = stop_data!(engine, &mut around.turn());
        assert_eq!(engine.rx_held(), (0, 0));
        assert!(around.net.received.is_empty());
        assert_eq!(engine.rx_refusals().link_held, 1);
    });
}

/// CVE-2020-26146, 26147, 26143, 26142: on a protected link nothing is
/// delivered of an MSDU whose packet numbers do not follow, of one with an
/// unprotected part, of one all unprotected, nor of a part alone.
#[test]
fn a_protected_msdu_is_whole_and_consecutive_or_nothing() {
    let plain = data(7, IPV4, 5);
    let parts = cut_ciphered(&plain, 2, 1);
    let open = cut(&plain, 2);
    let skipped = std::vec![parts[0].clone(), cut_ciphered(&plain, 2, 2)[1].clone()];
    let cases: [(&str, Vec<Vec<u8>>, RxRefusals); 6] = [
        ("numbers that skip one", skipped, fragment_refusals(1)),
        (
            "an open last",
            std::vec![parts[0].clone(), open[1].clone()],
            RxRefusals {
                unverified: 1,
                ..RxRefusals::default()
            },
        ),
        (
            "an open first",
            std::vec![open[0].clone(), parts[1].clone()],
            RxRefusals {
                unverified: 1,
                fragment: 1,
                ..RxRefusals::default()
            },
        ),
        (
            "all open",
            open,
            RxRefusals {
                unverified: 2,
                ..RxRefusals::default()
            },
        ),
        (
            "a first alone",
            std::vec![parts[0].clone()],
            RxRefusals::default(),
        ),
        (
            "a last alone",
            std::vec![parts[1].clone()],
            fragment_refusals(1),
        ),
    ];
    for (name, frames, refused) in cases {
        on_fragments(|engine, mut around| {
            let _ = read_all(engine, &mut around, &frames);
            assert!(around.net.received.is_empty(), "{name}");
            assert_eq!(refusals(&mut *engine), refused, "{name}");
        });
    }
}

/// CVE-2020-26145: a group frame never comes in fragments, open or under the
/// group's key; and an A-MSDU does not either.
#[test]
fn no_fragment_is_a_groups_or_an_a_msdus() {
    on_fragments(|engine, mut around| {
        group_key(engine, &mut around, 1, GroupAsk::Install(0));
        let parts = cut(&data(7, IPV4, 5), 2);
        let mut open = parts[1].clone();
        open[4..10].fill(0xff);
        let mut frames = std::vec![open];
        frames.extend(parts.iter().zip(1..).map(|(part, n)| to_all(part, n, 1)));
        let _ = read_all(engine, &mut around, &frames);
        let mut aggregate = cut_ciphered(&qos_data(8, 6), 2, 1);
        for part in &mut aggregate {
            part[24] |= 0x80;
        }
        let _ = read_all(engine, &mut around, &aggregate);
        assert!(around.net.received.is_empty());
        assert_eq!(
            refusals(&mut *engine),
            RxRefusals {
                unverified: 1,
                fragment: 4,
                ..RxRefusals::default()
            }
        );
    });
}

/// CVE-2020-24587: a part decrypted under one key goes on with nothing
/// under the next, though its number would follow.
#[test]
fn an_msdu_is_of_one_keys_installation() {
    on_fragments(|engine, mut around| {
        let parts = cut_ciphered(&data(7, IPV4, 5), 2, 1);
        let _ = read_all(engine, &mut around, &parts[..1]);
        let _ = remove_key(&mut *engine, &mut around);
        let _ = install_key(&mut *engine, &mut around, 2);
        let _ = read_all(engine, &mut around, &parts[1..]);
        assert!(around.net.received.is_empty());
        assert_eq!(refusals(&mut *engine), fragment_refusals(1));
    });
}

/// CVE-2020-24586: nor one that came before the link's end, on an open link,
/// where nothing but the end tells the two apart.
#[test]
fn an_msdu_is_of_one_link() {
    for ended in [false, true] {
        running::<StationModel, _>(|run| {
            let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
            let (engine, mut around, _) = station_with_radio(run, &mut slot, 8, 8, HOUR);
            let parts = cut(&data(7, IPV4, 5), 2);
            let _ = read_all(engine, &mut around, &parts[..1]);
            if ended {
                let mut flowing = station_flowing(&mut *engine);
                let PeerPlace::Linked(peer) = flowing.access_point() else {
                    panic!("the peer is linked");
                };
                let _ = peer.unlink(&mut around.turn());
                let PeerPlace::Free(free) = flowing.access_point() else {
                    panic!("the peer is free");
                };
                let _ = free.link(
                    station_link(2, HOUR),
                    Carrying::Carrying,
                    &mut around.turn(),
                );
            }
            let _ = read_all(engine, &mut around, &parts[1..]);
            assert_eq!(around.net.received.is_empty(), ended);
            assert_eq!(refusals(&mut *engine), fragment_refusals(u16::from(ended)));
        });
    }
}

/// A fragment of a TID that an agreement orders is refused before its number
/// is taken: the frames the reorder holds are of lower numbers and are
/// delivered.
#[test]
fn a_fragment_under_an_agreement_is_refused_and_bars_nothing() {
    on_fragments(|engine, mut around| {
        agreed(&mut *engine, &mut around, 100);
        let mut frames = std::vec![ciphered(&qos_data(101, 2), 2)];
        frames.extend(cut_ciphered(&qos_data(102, 9), 2, 5));
        frames.push(ciphered(&qos_data(100, 1), 1));
        let _ = read_all(engine, &mut around, &frames);
        assert_eq!(tags(&around), [1, 2]);
        assert_eq!(refusals(&mut *engine), fragment_refusals(2));
        // Another TID has none, and its MSDU is whole.
        let other: Vec<Vec<u8>> = cut(&of_tid(qos_data(5, 3), 6), 2)
            .iter()
            .zip(1..)
            .map(|(part, number)| ciphered(part, number))
            .collect();
        let _ = read_all(engine, &mut around, &other);
        assert_eq!(tags(&around), [1, 2, 3]);
    });
}

/// A fragment's retry is a duplicate, and the MSDU goes on.
#[test]
fn a_fragments_retry_is_a_duplicate() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around, _) = station_with_radio(run, &mut slot, 8, 8, HOUR);
        let parts = cut(&data(7, IPV4, 5), 3);
        let frames: Vec<Vec<u8>> = parts
            .iter()
            .flat_map(|part| [part.clone(), retry(part.clone())])
            .collect();
        let _ = read_all(engine, &mut around, &frames);
        assert_eq!(tags(&around), [5]);
        assert_eq!(
            refusals(&mut *engine),
            RxRefusals {
                duplicate: 3,
                ..RxRefusals::default()
            }
        );
    });
}

/// EAPOL in fragments reaches neither the network nor the controller, which
/// reads frames of the ring.
#[test]
fn eapol_in_fragments_goes_nowhere() {
    on_fragments(|engine, mut around| {
        // As many as there are contexts.
        for (sequence, number) in [(5, 1), (6, 3), (7, 5)] {
            let parts = cut_ciphered(&as_eapol(data(sequence, IPV4, 5)), 2, number);
            let _ = read_all(engine, &mut around, &parts);
        }
        assert!(around.net.received.is_empty());
        assert!(around.told.frames.is_empty());
        assert_eq!(refusals(&mut *engine), fragment_refusals(3));
        // Their contexts are free: two more MSDUs are put together at once.
        for number in [7, 9] {
            let parts = cut_ciphered(&data(8, IPV4, number), 2, number);
            let _ = read_all(engine, &mut around, &parts);
        }
        assert_eq!(tags(&around), [7, 9]);
    });
}

/// An access point's clients: each one's MSDU is its own, whatever the
/// other sends beside it, and ends with its link.
#[test]
fn a_clients_msdu_in_fragments_is_its_own() {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = Ground::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::new();
        let (engine, mut around) = access_point(run, &mut slot, 4);
        let from = |client: [u8; 6], tag: u8| {
            let mut frame = data(7, IPV4, tag);
            frame[1] = 0x01;
            frame[4..10].copy_from_slice(&ACCESS_POINT_ADDRESS);
            frame[10..16].copy_from_slice(&client);
            frame[16..22].copy_from_slice(&DESTINATION);
            cut(&frame, 2)
        };
        let whole = |client: [u8; 6], tag: u8| {
            let mut frame = DESTINATION.to_vec();
            frame.extend_from_slice(&client);
            frame.extend_from_slice(&IPV4.to_be_bytes());
            frame.extend_from_slice(&[tag; 8]);
            Got::Copied(frame)
        };
        let (a, b) = (from(CLIENT_A, 1), from(CLIENT_B, 2));
        for frame in [&a[0], &b[0], &b[1], &a[1], &a[0]] {
            around.port.land(frame, meta());
        }
        let _ = engine.received(&mut around.turn());
        assert_eq!(
            around.net.received,
            [whole(CLIENT_B, 2), whole(CLIENT_A, 1)]
        );
        // CVE-2020-24586 at an access point: A's second MSDU was begun
        // before its link's end.
        {
            let mut flowing = ap_flowing(&mut *engine);
            let PeerPlace::Linked(peer) = flowing.client(Client::new(0).unwrap()) else {
                panic!("client A is linked");
            };
            let _ = peer.unlink(&mut around.turn());
            let PeerPlace::Free(free) = flowing.client(Client::new(0).unwrap()) else {
                panic!("client A is free");
            };
            let _ = free.link(
                client_link(CLIENT_A),
                Carrying::Carrying,
                &mut around.turn(),
            );
        }
        around.port.land(&a[1], meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(around.net.received.len(), 2);
        assert_eq!(refusals_ap(&mut *engine), fragment_refusals(1));
        // Protected fragments wait for the clients' keys to be the engine's.
        around.port.land(&ciphered(&b[0], 1), verified());
        let _ = engine.received(&mut around.turn());
        assert_eq!(refusals_ap(&mut *engine).no_key, 1);
    });
}

// What an access point is told of its clients.

const ASLEEP: StaPowerManagement = StaPowerManagement::PowerSave;
const AWAKE: StaPowerManagement = StaPowerManagement::Active;

/// A frame of `control` from `transmitter` to the access point: a header of
/// three addresses, and an MSDU behind that of a data frame.
pub(super) fn uplink(control: u16, transmitter: [u8; 6]) -> Vec<u8> {
    let mut frame = data(1, IPV4, 5);
    frame[..2].copy_from_slice(&control.to_le_bytes());
    frame[4..10].copy_from_slice(&ACCESS_POINT_ADDRESS);
    frame[10..16].copy_from_slice(&transmitter);
    frame
}

/// A PS-Poll of `transmitter` by the identifier `association`.
pub(super) fn ps_poll(association: u16, receiver: [u8; 6], transmitter: [u8; 6]) -> Vec<u8> {
    let mut frame = std::vec![0xa4, 0x10];
    frame.extend_from_slice(&(association | 0xc000).to_le_bytes());
    frame.extend_from_slice(&receiver);
    frame.extend_from_slice(&transmitter);
    frame
}

/// The access point's engine with clients A and B linked, once `frames` were read, each in its own
/// round: the strangers that it told of, and how each client is then.
fn heard_of(frames: &[Vec<u8>]) -> (Vec<[u8; 6]>, [StaPowerManagement; 2]) {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = Ground::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::new();
        let (engine, mut around) = access_point(run, &mut slot, 4);
        for frame in frames {
            around.port.land(frame, meta());
            let _ = engine.received(&mut around.turn());
        }
        let powers = [0, 1].map(|client| power(engine, client));
        (around.told.strangers, powers)
    })
}

const DATA: u16 = 0x0108;
const NULL: u16 = 0x0148;
/// An Action of a client: To DS is a data frame's alone.
const ACTION: u16 = 0x00d0;
const PM: u16 = 0x1000;
const MORE_FRAGMENTS: u16 = 0x0400;

/// A client listens from its link's making on, and its state is what its last exchange said,
/// each client's by itself, from data, a Null and a management frame alike.
#[test]
fn a_clients_power_state_is_its_last_exchanges() {
    for kind in [DATA, NULL, ACTION] {
        let frames = [
            uplink(kind, CLIENT_A),
            uplink(kind | PM, CLIENT_A),
            uplink(kind | PM, CLIENT_B),
            uplink(kind | PM, CLIENT_A),
            uplink(kind, CLIENT_A),
            uplink(kind, CLIENT_A),
        ];
        let expected = [
            [AWAKE, AWAKE],
            [AWAKE, AWAKE],
            [ASLEEP, AWAKE],
            [ASLEEP, ASLEEP],
            [ASLEEP, ASLEEP],
            [AWAKE, ASLEEP],
            [AWAKE, ASLEEP],
        ];
        for (count, powers) in expected.into_iter().enumerate() {
            let heard = heard_of(&frames[..count]);
            assert_eq!(heard, (std::vec![], powers), "{kind:04x} {count}");
        }
    }
}

/// A frame that asks to join says nothing of whether its client sleeps, for anybody can send it:
/// one that sleeps is not taken for awake, nor one that listens for asleep.
#[test]
fn a_request_to_join_says_nothing_of_power() {
    const AUTHENTICATION: u16 = 0x00b0;
    const ASSOCIATION: u16 = 0x0000;
    const REASSOCIATION: u16 = 0x0020;
    for kind in [AUTHENTICATION, ASSOCIATION, REASSOCIATION] {
        let heard = heard_of(&[
            uplink(NULL | PM, CLIENT_A),
            uplink(kind, CLIENT_A),
            uplink(kind | PM, CLIENT_B),
        ]);
        assert_eq!(heard, (std::vec![], [ASLEEP, AWAKE]), "{kind:04x}");
    }
}

/// The bit counts from the end of an exchange: a fragment that others follow
/// says nothing. Nor does a frame that is not to the access point.
#[test]
fn a_frame_inside_an_exchange_or_for_another_says_nothing_of_power() {
    let mut group = uplink(ACTION | PM, CLIENT_A);
    group[4..10].fill(0xff);
    let mut other = uplink(DATA | PM, CLIENT_A);
    other[4..10].copy_from_slice(&DESTINATION);
    let from_ds = uplink(0x0208 | PM, CLIENT_A);
    let heard = heard_of(&[
        uplink(DATA | PM | MORE_FRAGMENTS, CLIENT_A),
        group,
        other,
        from_ds,
    ]);
    assert_eq!(heard, (std::vec![], [AWAKE, AWAKE]));
}

/// A client listens upon its association, whatever its last link said (IEEE Std
/// 802.11-2024, 11.2.3.2).
#[test]
fn a_new_link_begins_with_a_client_that_listens() {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = Ground::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::new();
        let (engine, mut around) = access_point(run, &mut slot, 4);
        for anew in [false, true] {
            if anew {
                let mut flowing = ap_flowing(&mut *engine);
                let PeerPlace::Linked(peer) = flowing.client(Client::new(0).unwrap()) else {
                    panic!("client A is linked");
                };
                let _ = peer.unlink(&mut around.turn());
                let PeerPlace::Free(free) = flowing.client(Client::new(0).unwrap()) else {
                    panic!("client A is free");
                };
                let _ = free.link(
                    client_link(CLIENT_A),
                    Carrying::Carrying,
                    &mut around.turn(),
                );
            }
            assert_eq!(power(engine, 0), AWAKE);
            around.port.land(&uplink(NULL | PM, CLIENT_A), meta());
            let _ = engine.received(&mut around.turn());
            assert_eq!(power(engine, 0), ASLEEP);
        }
    });
}

/// A PS-Poll of a client that sleeps brings what waits for it, when it names the client's own
/// identifier and asks this BSS; any other brings nothing.
#[test]
fn a_ps_poll_asks_by_the_clients_own_identifier() {
    for (association, receiver, brings) in [
        (2, ACCESS_POINT_ADDRESS, 1),
        (1, ACCESS_POINT_ADDRESS, 0),
        (7, ACCESS_POINT_ADDRESS, 0),
        (2, DESTINATION, 0),
    ] {
        running::<AccessPointModel<2>, _>(|run| {
            let mut slot = Ground::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::new();
            let (engine, mut around) = access_point(run, &mut slot, 4);
            around.port.land(&uplink(NULL | PM, CLIENT_B), meta());
            let _ = engine.received(&mut around.turn());
            around.net.offer(1, WmmUserPriority::UP0, CLIENT_B);
            let _ = engine.offered(&mut around.turn());
            assert!(around.port.published().is_empty(), "B sleeps");
            let poll = ps_poll(association, receiver, CLIENT_B);
            around.port.land(&poll, meta());
            let mut rest = engine.received(&mut around.turn());
            while rest == Rest::Round {
                rest = engine.round(&mut around.turn());
            }
            assert_eq!(around.port.published().len(), brings, "{association}");
        });
    }
}

/// Data, a Null and a PS-Poll of an address without a link are a stranger's;
/// a management frame is the controller's to judge, and one of a group
/// address is nobody's. Without any client linked it is the same.
#[test]
fn data_without_a_link_is_a_strangers() {
    const STRANGER: [u8; 6] = [2, 0, 0, 0, 0, 0x77];
    let frames = [
        uplink(DATA, STRANGER),
        uplink(NULL | PM, STRANGER),
        ps_poll(1, ACCESS_POINT_ADDRESS, STRANGER),
        uplink(ACTION, STRANGER),
        uplink(DATA, [3, 0, 0, 0, 0, 0x77]),
    ];
    let expected = [STRANGER; 3];
    assert_eq!(heard_of(&frames).0, expected);
    let of_an_agreement = [bar_to_us(STRANGER), bar_to_us(CLIENT_A)];
    assert_eq!(heard_of(&of_an_agreement).0, [STRANGER]);
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = Ground::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::new();
        let (engine, mut around) = access_point(run, &mut slot, 4);
        for peer in 0..2 {
            let mut flowing = ap_flowing(&mut *engine);
            let PeerPlace::Linked(peer) = flowing.client(Client::new(peer).unwrap()) else {
                panic!("the client is linked");
            };
            let _ = peer.unlink(&mut around.turn());
        }
        for frame in &frames {
            around.port.land(frame, meta());
        }
        let _ = engine.received(&mut around.turn());
        assert_eq!(around.told.strangers, expected);
        assert!(around.net.received.is_empty());
    });
}

/// A BlockAckReq of `transmitter` to the access point.
fn bar_to_us(transmitter: [u8; 6]) -> Vec<u8> {
    oer_protocols_ieee80211_wire::block_ack::frame::encode_block_ack_request(
        Eui48::new(ACCESS_POINT_ADDRESS),
        Eui48::new(transmitter),
        Tid::constant::<0>(),
        SequenceNumber::new(100).unwrap(),
    )
    .to_vec()
}

/// Data sealed under a key that the port lacks is a stranger's where its address has no link, and of a client that has one it says
/// nothing at all: not that it was heard, nor that it sleeps, and the network and the controller have nothing of it. One that
/// says that we sent it is nobody's.
#[test]
fn a_sealed_frame_without_a_key_tells_of_a_stranger_and_nothing_of_a_client() {
    const STRANGER: [u8; 6] = [2, 0, 0, 0, 0, 0x77];
    let mut sealed = meta();
    sealed.crypto = RxEvidence::Unavailable;
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = Ground::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::new();
        let (engine, mut around) = access_point(run, &mut slot, 4);
        let first = Client::new(0).unwrap();
        let before = engine.parts.0.last_heard(first).unwrap();
        for sender in [STRANGER, CLIENT_A, ACCESS_POINT_ADDRESS] {
            around.pass(1_000);
            around
                .port
                .land(&ciphered(&uplink(NULL | PM, sender), 1), sealed);
            around
                .port
                .land(&ciphered(&uplink(DATA, sender), 2), sealed);
            let _ = engine.received(&mut around.turn());
        }
        assert_eq!(around.told.strangers, [STRANGER; 2]);
        assert_eq!(engine.parts.0.last_heard(first).unwrap(), before);
        assert_eq!(power(engine, 0), StaPowerManagement::Active);
        assert!(around.net.received.is_empty() && around.told.frames.is_empty());
    });
}

/// A client was last heard with its last frame to the access point, of any
/// kind, taken or refused; before the first, as its link was made. On an open link none of them
/// verifies it.
#[test]
fn a_client_was_last_heard_with_its_last_frame() {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = Ground::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::new();
        let (engine, mut around) = access_point(run, &mut slot, 4);
        let heard = |engine: &ApEngine<'_, '_, 2, 3, 8>, client: u8| {
            let client = Client::new(client).unwrap();
            engine.parts.0.last_heard(client).unwrap()
        };
        let made = [heard(engine, 0), heard(engine, 1)];
        let frames = [
            uplink(DATA, CLIENT_A),
            // The same number, a retry: a duplicate.
            retry(uplink(DATA, CLIENT_A)),
            uplink(NULL, CLIENT_A),
            uplink(ACTION, CLIENT_A),
            ps_poll(1, ACCESS_POINT_ADDRESS, CLIENT_A),
            // No key: refused.
            ciphered(&uplink(DATA, CLIENT_A), 1),
        ];
        for frame in frames {
            around.pass(1_000);
            around.port.land(&frame, verified());
            let _ = engine.received(&mut around.turn());
            let now = LastHeard {
                frame: Instant::from_micros(around.micros),
                verified: made[0].verified,
            };
            assert_eq!(heard(engine, 0), now);
        }
        assert!(heard(engine, 0).frame > made[0].frame);
        assert_eq!(heard(engine, 1), made[1], "client B said nothing");
    });
}

/// A link made anew was heard as it was made: a client that says nothing yet
/// is not one that has been silent since the last link, or for ever.
#[test]
fn a_new_link_is_heard_as_it_is_made() {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = Ground::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::new();
        let (engine, mut around) = access_point(run, &mut slot, 4);
        around.pass(5_000_000);
        let mut flowing = ap_flowing(&mut *engine);
        let PeerPlace::Linked(peer) = flowing.client(Client::new(0).unwrap()) else {
            panic!("client A is linked");
        };
        let _ = peer.unlink(&mut around.turn());
        let PeerPlace::Free(free) = flowing.client(Client::new(0).unwrap()) else {
            panic!("client A is free");
        };
        let _ = free.link(
            client_link(CLIENT_A),
            Carrying::Carrying,
            &mut around.turn(),
        );
        let made = Instant::from_micros(around.micros);
        let heard = LastHeard {
            frame: made,
            verified: made,
        };
        let client = Client::new(0).unwrap();
        assert_eq!(engine.parts.0.last_heard(client), Some(heard));
    });
}

/// A station has no clients: nothing is told of any.
#[test]
fn a_station_is_told_of_no_client() {
    on_open(|engine, mut around| {
        for frame in [
            data(1, IPV4, 1),
            uplink(DATA | PM, CLIENT_A),
            ps_poll(1, STATION, CLIENT_A),
        ] {
            around.port.land(&frame, meta());
        }
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), [1]);
    });
}

// The receive agreements of an access point's clients.

/// `frame` of the tests' station, from `client` to the access point.
pub(super) fn from_client(client: [u8; 6], mut frame: Vec<u8>) -> Vec<u8> {
    if frame[0] == 0x88 {
        // To DS: Address 3 is the destination.
        frame[1] = 0x01;
        frame[16..22].copy_from_slice(&DESTINATION);
    }
    frame[4..10].copy_from_slice(&ACCESS_POINT_ADDRESS);
    frame[10..16].copy_from_slice(&client);
    frame
}

/// `client`'s request for TID 0 from 100, idle for `timeout` time units at
/// most (none: 0).
pub(super) fn asks(client: [u8; 6], timeout: u16) -> Vec<u8> {
    let mut frame = from_client(client, addba(100));
    // Category, action, dialog and the parameter set before it.
    frame[29..31].copy_from_slice(&timeout.to_le_bytes());
    frame
}

/// What `client` is answered next: each frame's Block Ack action and its status or reason.
pub(super) fn owed<'id>(
    engine: &mut ApEngine<'_, 'id, 2, 3, 8>,
    around: &mut Around<'id, AccessPointModel<2>>,
    client: [u8; 6],
) -> Vec<(u8, u16)> {
    let went = own_frames!(engine, *around);
    let to_it = went.iter().filter(|frame| frame[4..10] == client);
    to_it
        .map(|frame| {
            let body = &frame[if frame[1] & 0x40 == 0 { 24 } else { 32 }..];
            let said = match body.len() {
                9 => [body[3], body[4]],
                6 => [body[4], body[5]],
                other => panic!("a body of {other} octets"),
            };
            (body[1], u16::from_le_bytes(said))
        })
        .collect()
}

const RESPONSE: u8 = 1;
const DELBA: u8 = 2;
const DECLINED: u16 = 37;
const TIMED_OUT: u16 = 39;

/// An access point whose clients A and B each have an agreement of TID 0
/// from 100, their responses sent.
fn on_agreed_clients(
    act: impl for<'e, 'id> FnOnce(&'e mut ApEngine<'e, 'id, 2, 3, 8>, Around<'id, AccessPointModel<2>>),
) {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = Ground::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::new();
        let (engine, mut around) = access_point(run, &mut slot, 4);
        for client in [CLIENT_A, CLIENT_B] {
            around.port.land(&asks(client, 0), meta());
            let _ = engine.received(&mut around.turn());
            assert_eq!(owed(engine, &mut around, client), [(RESPONSE, 0)]);
        }
        assert!(around.told.frames.is_empty(), "the agreements took them");
        act(engine, around);
    });
}

fn ap_writes(around: &Around<'_, AccessPointModel<2>>) -> Vec<(u8, bool)> {
    writes_of(around.port.record(), VifRole::AccessPoint)
}

/// Two clients under one TID have a window each: a hole of one holds no
/// frame of the other, and a BlockAckReq moves its sender's alone.
#[test]
fn each_clients_agreement_orders_its_own_frames() {
    on_agreed_clients(|engine, mut around| {
        assert_eq!(ap_writes(&around), [(0, true), (1, true)]);
        let mut land = |client, sequence: u16, tag| {
            around
                .port
                .land(&from_client(client, qos_data(sequence, tag)), meta());
            let _ = engine.received(&mut around.turn());
            tags(&around)
        };
        assert_eq!(land(CLIENT_A, 101, 1), []);
        assert_eq!(land(CLIENT_B, 100, 2), [2]);
        assert_eq!(land(CLIENT_B, 102, 3), [2]);
        assert_eq!(land(CLIENT_A, 100, 4), [2, 4, 1]);
        let asked = |receiver: [u8; 6], client: [u8; 6]| {
            let mut frame = bar(103);
            frame[4..10].copy_from_slice(&receiver);
            frame[10..16].copy_from_slice(&client);
            frame
        };
        for (receiver, client, goes) in [
            (ACCESS_POINT_ADDRESS, CLIENT_A, &[2, 4, 1][..]),
            (DESTINATION, CLIENT_B, &[2, 4, 1]),
            (ACCESS_POINT_ADDRESS, CLIENT_B, &[2, 4, 1, 3]),
        ] {
            around.port.land(&asked(receiver, client), meta());
            let _ = engine.received(&mut around.turn());
            assert_eq!(tags(&around), goes);
        }
    });
}

/// A client's end takes its own agreement down at once, and what it retained
/// goes back undelivered; the other's runs on. Linked again, it asks anew.
#[test]
fn a_clients_end_ends_its_own_agreement() {
    on_agreed_clients(|engine, mut around| {
        for (client, tag) in [(CLIENT_A, 1), (CLIENT_B, 2)] {
            around
                .port
                .land(&from_client(client, qos_data(101, tag)), meta());
        }
        let _ = engine.received(&mut around.turn());
        assert_eq!(around.port.places_held(), 2);
        unlink(engine, &mut around);
        assert_eq!(ap_writes(&around)[2..], [(0, false)]);
        assert_eq!(around.port.places_held(), 1, "B's 101 alone");
        assert_eq!(
            ap_flowing(&mut *engine).refusals(),
            RxRefusals {
                no_link: 1,
                ..RxRefusals::default()
            },
            "A's went back, counted"
        );
        around
            .port
            .land(&from_client(CLIENT_B, qos_data(100, 3)), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), [3, 2], "A's 101 is nobody's");
        relink(engine, &mut around, client_link(CLIENT_A));
        around
            .port
            .land(&from_client(CLIENT_A, qos_data(300, 4)), meta());
        around.port.land(&asks(CLIENT_A, 0), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), [3, 2, 4], "no window of the last link");
        assert_eq!(ap_writes(&around)[3..], [(0, true)]);
    });
}

/// A client's DELBA lets what its agreement retained go in the same round,
/// so that another client's end right after it takes nothing of it.
#[test]
fn what_a_delba_releases_goes_in_its_round() {
    on_agreed_clients(|engine, mut around| {
        around
            .port
            .land(&from_client(CLIENT_B, qos_data(101, 1)), meta());
        let mut frame = from_client(CLIENT_B, addba(0));
        frame.truncate(24);
        frame.extend_from_slice(&delba(DelbaInitiator::Originator));
        around.port.land(&frame, meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), [1]);
        unlink(engine, &mut around);
        assert_eq!(tags(&around), [1]);
        assert_eq!(ap_writes(&around)[2..], [(1, false), (0, false)]);
    });
}

/// The bank of a client that idles ends with a DELBA, and its client is
/// named; a request with no bank left is declined, and another of the TID is
/// answered in its place.
#[test]
fn an_idle_clients_agreement_ends_and_its_client_is_told() {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = Ground::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::new();
        let (engine, mut around) = access_point(run, &mut slot, 4);
        around.port.land(&asks(CLIENT_B, 1), meta());
        // Three TIDs beside it, then the banks are taken.
        let of_tid = |tid: u8, dialog: u8| {
            let mut frame = asks(CLIENT_A, 0);
            frame[26] = dialog;
            frame[27] = frame[27] & !0x3c | tid << 2;
            frame
        };
        for tid in 1..4 {
            around.port.land(&of_tid(tid, 5), meta());
        }
        for dialog in [6, 7] {
            around.port.land(&of_tid(4, dialog), meta());
        }
        let _ = engine.received(&mut around.turn());
        // The clients take turns.
        let went = own_frames!(engine, around);
        assert_eq!(
            named_own(&went),
            [
                (CLIENT_B, Own::Response(0)),
                (CLIENT_A, Own::Response(1)),
                (CLIENT_A, Own::Response(2)),
                (CLIENT_A, Own::Response(3)),
                (CLIENT_A, Own::Response(4))
            ]
        );
        assert_eq!(went[4][27..29], DECLINED.to_le_bytes());
        around.pass(1024);
        assert_eq!(engine.due(&mut around.turn()), Rest::Round);
        assert_eq!(owed(engine, &mut around, CLIENT_B), [(DELBA, TIMED_OUT)]);
        assert_eq!(
            ap_writes(&around),
            [(0, true), (1, true), (2, true), (3, true), (0, false)]
        );
    });
}

/// The windows of four TIDs together retain no more than one of them. So what the network and the controller are lent has
/// its places beside every hole, and a management frame is read as it comes.
#[test]
fn the_windows_of_all_tids_together_retain_one() {
    // A window of three, a unit of the network's, one of the controller's, and one through which the ring is read.
    crate::model::running_on::<StationModel, 6, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngineOn<'_, '_, 2, 6, 3>>>::new();
        let (engine, mut around) = station(run, &mut slot, 4, 2, HOUR);
        around.net.lend_limit = 1;
        around.net.copy_room = 0;
        for tid in 0..4 {
            around.port.land(&addba_of(tid, 5, 0), meta());
            let _ = engine.received(&mut around.turn());
        }
        let mut land = |frame: &[u8]| {
            around.port.land(frame, meta());
            let _ = engine.received(&mut around.turn());
            (tags(&around), engine.rx_held(), around.told.frames.len())
        };
        // The network has all that it is lent, and number 0 of three TIDs is lost.
        assert_eq!(land(&of_tid(qos_data(0, 1), 0)), (vec![1], (0, 0), 0));
        for tid in 1..4 {
            let held = usize::from(tid);
            assert_eq!(
                land(&of_tid(qos_data(1, 10 + tid), tid)),
                (vec![1], (0, held), 0)
            );
        }
        assert_eq!(land(&beacon(7)), (vec![1], (0, 3), 1));
        // One more: TID 1 waits no longer, and its frame is the network's as soon as that takes one.
        assert_eq!(
            land(&of_tid(qos_data(2, 23), 3)),
            (vec![1], (1, 3), 1),
            "a place is free yet"
        );
        assert_eq!(engine.reading(), Reading::Reads);
        around.net.lent.clear();
        let _ = engine.returned(&mut around.turn());
        assert_eq!(tags(&around), [11], "the first went home with its place");
        assert_eq!(refusals(engine), RxRefusals::default());
    });
}

/// An access point asks for the TID of its own few frames first and for that of all the others behind it: each has its
/// agreement. The TID past the last bank is declined, and neither the agreements nor the link hear of it.
#[test]
fn the_tid_that_asks_first_takes_no_agreement_from_the_next() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        let asked = [7, 0, 5, 6, 4];
        for tid in asked {
            around.port.land(&addba_of(tid, 1, 0), meta());
            let _ = engine.received(&mut around.turn());
        }
        let mut answers: Vec<(u8, u16)> = own_frames!(engine, around)
            .iter()
            .map(|answer| {
                let status = u16::from_le_bytes([answer[27], answer[28]]);
                (answer[29] >> 2 & 0xf, status)
            })
            .collect();
        answers.sort_unstable();
        assert_eq!(answers, [(0, 0), (4, DECLINED), (5, 0), (6, 0), (7, 0)]);
        // TID 0 is ordered, whoever came first, and TID 4 goes as it comes.
        for (tid, number, tag) in [(0, 1, 11), (4, 1, 41), (0, 0, 10), (4, 2, 42)] {
            around
                .port
                .land(&of_tid(qos_data(number, tag), tid), meta());
            let _ = engine.received(&mut around.turn());
        }
        assert_eq!(tags(&around), [41, 10, 11, 42]);
        assert_eq!(refusals(engine), RxRefusals::default());
    });
}

/// A client without QoS is declined, and has no agreement.
#[test]
fn a_client_without_qos_is_declined() {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = Ground::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::new();
        let (engine, mut around) = access_point(run, &mut slot, 4);
        unlink(engine, &mut around);
        let mut plain = client_link(CLIENT_A);
        plain.link.ends = DataLinkEnds::to_client(
            IndividualAddress::new(Eui48::new(CLIENT_A)).unwrap(),
            access_point_address(),
            PeerQos::NonQos,
        );
        relink(engine, &mut around, plain);
        around.port.land(&asks(CLIENT_A, 0), meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(owed(engine, &mut around, CLIENT_A), [(RESPONSE, DECLINED)]);
        assert_eq!(ap_writes(&around), []);
    });
}

/// The places are one pool: a frame of client B in the last place makes the
/// oldest hole, client A's, give way, and B's waits on.
#[test]
fn at_the_last_place_the_oldest_hole_of_all_clients_gives_way() {
    on_agreed_clients(|engine, mut around| {
        around.told.unread();
        let mut land = |client, sequence: u16, tag| {
            around.pass(1);
            around
                .port
                .land(&from_client(client, qos_data(sequence, tag)), meta());
            let _ = engine.received(&mut around.turn());
            (tags(&around), around.port.places_held())
        };
        for tag in 1..4 {
            assert_eq!(
                land(CLIENT_A, 100 + tag, tag as u8),
                (Vec::new(), usize::from(tag))
            );
        }
        for tag in 4..8 {
            let went = land(CLIENT_B, 100 + tag, tag as u8);
            assert_eq!(went, (Vec::new(), usize::from(tag)));
        }
        // A's first is copied out of the last place, the others are lent.
        assert_eq!(land(CLIENT_B, 103, 8).0, [1, 2, 3]);
    });
}

/// Client A's link ends.
fn unlink<'id>(
    engine: &mut ApEngine<'_, 'id, 2, 3, 8>,
    around: &mut Around<'id, AccessPointModel<2>>,
) {
    let mut flowing = ap_flowing(engine);
    let PeerPlace::Linked(peer) = flowing.client(Client::new(0).unwrap()) else {
        panic!("client A is linked");
    };
    let _ = peer.unlink(&mut around.turn());
}

/// Client A's place is linked again by `link`.
fn relink<'id>(
    engine: &mut ApEngine<'_, 'id, 2, 3, 8>,
    around: &mut Around<'id, AccessPointModel<2>>,
    link: ClientLink,
) {
    let mut flowing = ap_flowing(engine);
    let PeerPlace::Free(free) = flowing.client(Client::new(0).unwrap()) else {
        panic!("client A is free");
    };
    let _ = free.link(link, Carrying::Carrying, &mut around.turn());
}

/// The hole of a reorder has its time, and so has a unit that waits: the engine names the first of
/// them whichever section ran last, also one that read nothing.
#[test]
fn the_deadline_is_of_what_stands_and_not_of_the_last_section() {
    on_open(|engine, mut around| {
        assert_eq!(engine.deadline(), None);
        around.port.land(&addba(0), meta());
        let _ = engine.received(&mut around.turn());
        // The first of the window is missing.
        around.port.land(&qos_data(1, 1), meta());
        let _ = engine.received(&mut around.turn());
        let gap = Instant::from_micros(around.micros)
            .checked_add(POLICY.gap.get())
            .unwrap();
        assert_eq!(engine.deadline(), Some(gap));
        around.net.offer(1, WmmUserPriority::UP0, DESTINATION);
        assert_eq!(engine.offered(&mut around.turn()), Rest::Event);
        assert_eq!(engine.round(&mut around.turn()), Rest::Event);
        around.port.set_air(BEST_EFFORT, Air::Ack);
        assert_eq!(engine.transmitted(&mut around.turn()), Rest::Event);
        assert_eq!(engine.deadline(), Some(gap));
        around.micros = gap.as_micros();
        let _ = engine.due(&mut around.turn());
        assert_eq!(tags(&around), [1]);
        assert_eq!(engine.deadline(), None);
    });
}

/// What the frames of one round prove: a beacon and an open frame of the access point that the
/// station is linked to, or whose BSS its rule names before there is a link; and one of anybody.
#[test]
fn a_frame_for_the_controller_goes_up_by_what_it_proves() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        let other = |mut frame: Vec<u8>| {
            frame[10..16].copy_from_slice(&[2, 0, 0, 0, 0, 0x30]);
            frame
        };
        let probe = {
            let mut frame = beacon(2);
            frame[0] = 0x50;
            frame[4..10].copy_from_slice(&STATION);
            frame
        };
        let frames = [beacon(1), probe.clone(), other(beacon(3)), other(probe)];
        let known = [Class::Beacon, Class::Open, Class::Stranger, Class::Stranger];
        let nobodys = [Class::Stranger; 4];
        for (linked, named, expected) in [
            (true, false, known),
            (false, false, nobodys),
            (false, true, known),
        ] {
            let mut flowing = station_flowing(engine);
            if !linked && let PeerPlace::Linked(peer) = flowing.access_point() {
                let _ = peer.unlink(&mut around.turn());
            }
            if named {
                let ReceiveRule::Set(mut set) = flowing.rule() else {
                    panic!("the rule is set");
                };
                let rule = StationReceive::Bss {
                    network: access_point_network(),
                    filter: oer_protocols_ieee80211_contracts_lower_mac::SupportedFilter::new(
                        oer_protocols_ieee80211_contracts_lower_mac::ReceiveRule::BSS_MEMBER,
                    )
                    .unwrap(),
                };
                set.change(&rule, InterfaceProtection::Open, &mut around.port);
            }
            around.told.classes.clear();
            for frame in &frames {
                around.port.land(frame, meta());
            }
            let _ = engine.received(&mut around.turn());
            assert_eq!(around.told.classes, expected, "{linked} {named}");
        }
    });
}

/// The hardware passes what each network of a set sends, and answers for the station (`HW_WIFIMAC_A_SET_OF_BSSIDS_BESIDE_HE_20270101`): whose
/// it is, is said here alone. The network's beacons come from another address than its access point's. Of the rest what its own access
/// point sent goes up, and nothing of a neighbour's or of the one that sends the beacons.
#[test]
fn of_a_set_the_station_s_own_network_alone_is_heard() {
    use oer_protocols_ieee80211_wire::multiple_bssid::{BssidSet, BssidSetSize, NamedBss};
    on_open(|engine, mut around| {
        around.port.narrow();
        let transmitting = [2, 0, 0, 0, 0, 7];
        let neighbour = [2, 0, 0, 0, 0, 6];
        let set = BssidSet::new(
            BssidSetSize::of_indicator(3).unwrap(),
            3,
            Bssid::new(IndividualAddress::new(Eui48::new(transmitting)).unwrap()).unwrap(),
        );
        let set = NamedBss::OfSet(set.unwrap());
        assert_eq!(set.bssid(), access_point_network().bssid());
        let mut flowing = station_flowing(engine);
        let ReceiveRule::Set(mut rule) = flowing.rule() else {
            panic!("the rule is set");
        };
        let of_the_set = StationReceive::Bss {
            network: set,
            filter: oer_protocols_ieee80211_contracts_lower_mac::SupportedFilter::new(
                oer_protocols_ieee80211_contracts_lower_mac::ReceiveRule::BSS_MEMBER,
            )
            .unwrap(),
        };
        rule.change(&of_the_set, InterfaceProtection::Open, &mut around.port);

        let from = |mut frame: Vec<u8>, sender: [u8; 6]| {
            frame[10..16].copy_from_slice(&sender);
            frame
        };
        let managed = |frame: Vec<u8>, sender: [u8; 6]| {
            let mut frame = from(frame, sender);
            frame[16..22].copy_from_slice(&sender);
            frame
        };
        let to_all = |mut frame: Vec<u8>| {
            frame[4..10].fill(0xff);
            frame
        };
        let farewell = {
            let mut frame = beacon(5);
            frame[0] = 0xc0;
            frame[4..10].copy_from_slice(&STATION);
            frame
        };
        let eapol = data(4, oer_protocols_ieee802_wire::EtherType::EAPOL.value(), 7);
        for (sender, beacons, of_the_network) in [
            (transmitting, true, false),
            (ACCESS_POINT_ADDRESS, false, true),
            (neighbour, false, false),
        ] {
            around.told.classes.clear();
            around.net.received.clear();
            for frame in [
                managed(beacon(1), sender),
                from(data(2, IPV4, 2), sender),
                from(to_all(data(3, IPV4, 3)), sender),
                from(eapol.clone(), sender),
                managed(farewell.clone(), sender),
            ] {
                around.port.land(&frame, meta());
                let _ = engine.received(&mut around.turn());
            }
            // To the station alone a farewell comes from anybody; the station holds it against its network.
            let expected = match (beacons, of_the_network) {
                (true, _) => &[Class::Beacon, Class::Stranger][..],
                // EAPOL of an open link, and the farewell.
                (_, true) => &[Class::Open, Class::Open],
                _ => &[Class::Stranger],
            };
            assert_eq!(around.told.classes, expected, "{sender:?}");
            let data = if of_the_network { 2 } else { 0 };
            assert_eq!(around.net.received.len(), data, "{sender:?}");
        }
    });
}

/// EAPOL in the open that comes before the link is the station's to judge, with a handshake's place, when it is
/// to the station itself and of the access point that its rule names. No other data is.
#[test]
fn eapol_of_the_network_that_is_joined_comes_before_its_link() {
    on_open(|engine, mut around| {
        let mut flowing = station_flowing(engine);
        let PeerPlace::Linked(peer) = flowing.access_point() else {
            panic!("it is linked");
        };
        let _ = peer.unlink(&mut around.turn());
        let eapol = data(1, oer_protocols_ieee802_wire::EtherType::EAPOL.value(), 7);
        let with = |at: usize, octets: &[u8]| {
            let mut frame = eapol.clone();
            frame[at..at + octets.len()].copy_from_slice(octets);
            frame
        };
        let other = [2, 0, 0, 0, 0, 0x30];
        let frames = [
            eapol.clone(),
            with(10, &other),
            with(4, &other),
            with(4, &[0xff; 6]),
            // Protected, a fragment, and no EAPOL.
            with(1, &[0x42]),
            with(1, &[0x06]),
            data(1, IPV4, 7),
        ];
        macro_rules! hears {
            () => {
                around.told.frames.clear();
                around.told.classes.clear();
                for frame in &frames {
                    around.port.land(frame, meta());
                }
                let _ = engine.received(&mut around.turn());
                assert!(around.net.received.is_empty());
            };
        }
        // A rule that names no network.
        hears!();
        assert!(around.told.frames.is_empty());
        let mut flowing = station_flowing(engine);
        let ReceiveRule::Set(mut set) = flowing.rule() else {
            panic!("the rule is set");
        };
        let rule = StationReceive::Bss {
            network: access_point_network(),
            filter: oer_protocols_ieee80211_contracts_lower_mac::SupportedFilter::new(
                oer_protocols_ieee80211_contracts_lower_mac::ReceiveRule::BSS_MEMBER,
            )
            .unwrap(),
        };
        set.change(&rule, InterfaceProtection::Open, &mut around.port);
        hears!();
        assert_eq!(around.told.frames, [(None, eapol.clone())]);
        assert_eq!(around.told.classes, [Class::Handshake]);
    });
}

/// A controller that has read nothing yet, with the four tickets of an installation.
struct Sleeps<M> {
    desk: UnitDesk<(), 4>,
    unread: Vec<Heard<ModelLent, M, UnitTicket<(), 4>, 1>>,
}

impl<M> Sleeps<M> {
    fn new() -> Self {
        Self {
            desk: UnitDesk::new::<0, 5>([(); 4], Shares::constant::<2, 3, 4>()),
            unread: Vec::new(),
        }
    }

    fn classes(&self) -> Vec<Class> {
        self.unread.iter().map(Heard::class).collect()
    }
}

impl<M> Told<'_, ModelLent, M, 1> for Sleeps<M> {
    type Units = UnitDesk<(), 4>;

    fn units(&self) -> &Self::Units {
        &self.desk
    }

    fn units_mut(&mut self) -> &mut Self::Units {
        &mut self.desk
    }

    fn stranger(&mut self, _: Stranger<UnitTicket<(), 4>>) {
        panic!("a station's engine tells none");
    }

    fn heard(&mut self, unit: Heard<ModelLent, M, UnitTicket<(), 4>, 1>) {
        self.unread.push(unit);
    }
}

/// `engine` receives what landed, for a controller that `sleeps`.
macro_rules! receives_for {
    ($engine:expr, $around:expr, $sleeps:expr) => {{
        $around.micros += 1;
        let _ = $engine.received(&mut Turn::<_, (_, _, _, FixedDraws)> {
            port: &mut $around.port,
            network: &mut $around.net,
            events: &mut $around.seen,
            told: &mut $sleeps,
            draws: &mut $around.draws,
            now: Instant::from_micros($around.micros),
        });
    }};
}

/// A management frame of `kind` from the access point to the station.
fn from_the_access_point(kind: u8) -> Vec<u8> {
    let mut frame = beacon(2);
    frame[0] = kind;
    frame[4..10].copy_from_slice(&STATION);
    frame
}

/// The first message of a handshake, in the open.
fn first_message() -> Vec<u8> {
    data(1, oer_protocols_ieee802_wire::EtherType::EAPOL.value(), 7)
}

/// A station that comes back is sent three frames one behind the other: the farewell of its old link,
/// the Association Response and Message 1. Its controller has them all, also where
/// it read none of them meanwhile: without the third it would wait for the access point to say it again.
#[test]
fn a_station_that_comes_back_has_all_three_frames_of_one_turn() {
    on_open(|engine, mut around| {
        let mut flowing = station_flowing(engine);
        let PeerPlace::Linked(peer) = flowing.access_point() else {
            panic!("it is linked");
        };
        let _ = peer.unlink(&mut around.turn());
        rule_is!(flowing, joins, InterfaceProtection::Open, around);
        let frames = [
            from_the_access_point(0xa0),
            from_the_access_point(0x10),
            first_message(),
        ];
        for frame in &frames {
            around.port.land(frame, meta());
        }
        let mut sleeps = Sleeps::new();
        receives_for!(engine, around, sleeps);
        assert_eq!(
            sleeps.classes(),
            [Class::Open, Class::Open, Class::Handshake]
        );
        let read: Vec<_> = sleeps
            .unread
            .iter()
            .map(|unit| unit.frame().bytes.to_vec())
            .collect();
        assert_eq!(read, frames);
    });
}

/// Anybody can forge Message 1 before the link. However many come, one is unread, and beside it and the two open
/// frames of the access point that is verified has its place, once there is a key.
#[test]
fn a_forged_first_message_takes_no_place_of_what_is_verified() {
    on_open(|engine, mut around| {
        let mut flowing = station_flowing(engine);
        let PeerPlace::Linked(peer) = flowing.access_point() else {
            panic!("it is linked");
        };
        let _ = peer.unlink(&mut around.turn());
        rule_is!(flowing, joins, InterfaceProtection::Open, around);
        let mut sleeps = Sleeps::new();
        for _ in 0..5 {
            around.port.land(&first_message(), meta());
        }
        receives_for!(engine, around, sleeps);
        assert_eq!(sleeps.classes(), [Class::Handshake]);
        for kind in [0xa0, 0x10, 0xc0] {
            around.port.land(&from_the_access_point(kind), meta());
        }
        receives_for!(engine, around, sleeps);
        assert_eq!(
            sleeps.classes(),
            [Class::Handshake, Class::Open, Class::Open]
        );
        link_protected(engine, &mut around);
        let _ = install_key(engine, &mut around, 1);
        let message = as_eapol(qos_data(1, 7));
        around.port.land(&ciphered(&message, 1), verified());
        receives_for!(engine, around, sleeps);
        assert_eq!(sleeps.classes()[3..], [Class::Proven]);
    });
}

/// A frame for the controller that finds no ticket is dropped, and nobody waits for it.
#[test]
fn a_frame_without_a_ticket_holds_nothing_up() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<StationEngine<'_, '_, 8>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        around.told.unread();
        around.port.land(&beacon(1), meta());
        around.port.land(&data(2, IPV4, 7), meta());
        let _ = engine.received(&mut around.turn());
        assert!(around.told.frames.is_empty());
        assert_eq!(around.told.desk.unheard().beacons, 1);
        assert_eq!(lent_frames(&around, 0), [ethernet(IPV4, 7)]);
        assert_eq!(around.port.places_held(), 1);
    });
}
