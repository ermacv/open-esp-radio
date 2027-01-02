//! The writes of a link and of an interface over the journal of register accesses.

extern crate std;

use super::*;
use std::vec::Vec;

use crate::hooked::with_mac;
use oer_ip_espressif_wifi_mac_block::registers::dictionaries::TriggerBasedTid;
use oer_ip_espressif_wifi_mac_block::{MacKeyEntryIndex, MacRxAgreementIndex};
use oer_portable_machine_model::JournalPlaces;
use oer_portable_machine_model::{Access, Direction, JournalLog, Place, Unmarked};
use oer_portable_values_bounded::Index;
use oer_portable_values_bounded::bits::U32;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AccessPoint, AccessPointReceive, GroupAt, PairwiseAt, Station, SupportedFilter, SupportedTid,
};
use oer_protocols_ieee80211_testing_model::ModelCaps;
use oer_protocols_ieee80211_wire::{
    block_ack::frame::WindowWithin, qos::Tid, sequence::SequenceNumber,
};
use oer_soc_espressif_esp32s31_testing_models::air::Air;
use oer_soc_espressif_esp32s31_testing_models::radio::mac_words as words;

type Mac<'j> = OpenMac<JournalPlaces<'j, Air, Unmarked>>;

const OURS: Eui48 = Eui48::new([2, 0, 0, 0, 0, 1]);
const BSS: Eui48 = Eui48::new([2, 0, 0, 0, 0, 9]);
const OTHER: Eui48 = Eui48::new([2, 0, 0, 0, 0, 7]);

fn one(address: Eui48) -> IndividualAddress {
    IndividualAddress::new(address).unwrap()
}

/// `run` over a MAC whose words are zero, and what it wrote.
fn written(run: impl FnOnce(&mut Mac<'_>)) -> Vec<Access> {
    // No code of ours reads the receiver's status beside the noise floor.
    let log = JournalLog::new(Air::new(0, U32::ZERO));
    with_mac(&log, |registers| {
        run(registers);
    });
    log.accesses()
        .into_iter()
        .filter(|access| access.direction == Direction::Write)
        .collect()
}

/// The place of the cipher's word of the interface of `role`.
fn cipher_of(role: VifRole) -> Place {
    let index = Index::new(usize::from(role == VifRole::AccessPoint)).unwrap();
    Place::of(|at| words(at).read_interface_control(index))
}

/// Whether the words that the cipher of `role` had one after the other are `expected`, each whole.
fn has_ciphers(made: &[Access], role: VifRole, expected: &[u32]) -> bool {
    let place = cipher_of(role);
    let mut stores: Vec<Access> = made
        .iter()
        .filter(|write| write.place() == place)
        .copied()
        .collect();
    stores.dedup();
    stores
        .iter()
        .copied()
        .eq(expected.iter().map(|word| place.stores(*word)))
}

/// The word of an interface at the MAC's cold start, and with CCMP.
///
/// SOURCE(esp32s31): `BLOB_COLD_START_WHOLE_STORES_20261224`; complete
/// `libpp[hal_crypto.o]::hal_crypto_enable`.
const COLD: u32 = 0x0003_0000;
const CCMP: u32 = 0x0003_0103;

const PAIRWISE: ChainKey = ChainKey::Pairwise(PairwiseAt::at(Index::<1>::FIRST));
const GROUP: ChainKey = ChainKey::Group(GroupAt::at(Index::<2>::FIRST));
const SEALED: InterfaceProtection = InterfaceProtection::Ccmp128(Spp::NotNegotiated);

fn key() -> Ccmp128Key {
    Ccmp128Key::new(&[7; 16])
}

fn station(rules: ReceiveFilter) -> Receives<ModelCaps> {
    Receives::Station(StationReceive::Bss {
        network: oer_protocols_ieee80211_wire::multiple_bssid::NamedBss::alone(one(BSS)).unwrap(),
        filter: SupportedFilter::<_, Station>::new(rules).unwrap(),
    })
}

fn access_point(rules: ReceiveFilter) -> Receives<ModelCaps> {
    Receives::AccessPoint(AccessPointReceive {
        filter: SupportedFilter::<_, AccessPoint>::new(rules).unwrap(),
    })
}

fn member(role: VifRole) -> Receives<ModelCaps> {
    match role {
        VifRole::Station => station(ReceiveRule::BSS_MEMBER),
        VifRole::AccessPoint => access_point(ReceiveRule::BSS_MEMBER),
    }
}

/// An interface's cipher stands from its rule to the end of both: its rule and the last of its
/// keys, in either order. A key that goes under a rule leaves it, and the other interface's word
/// is not written.
#[test]
fn an_interfaces_cipher_ends_with_its_rule_and_its_last_key() {
    for (role, other) in [
        (VifRole::Station, VifRole::AccessPoint),
        (VifRole::AccessPoint, VifRole::Station),
    ] {
        for rule_first in [true, false] {
            let made = written(|mac| {
                let mut writes = LinkWrites::new();
                writes.set_receive(mac, role, one(OURS), (member(role), SEALED));
                writes.install_pairwise(mac, (role, PAIRWISE), one(OTHER), &key());
                writes.install_group(mac, (role, GROUP), GroupKeyId::new(1).unwrap(), &key());
                for at in [PAIRWISE, GROUP] {
                    assert!(mac.mac().ccmp_entry_is_valid(entries::entry(role, at)));
                }
                writes.remove_key(mac, role, PAIRWISE);
                if rule_first {
                    writes.end_receive(mac, role);
                    writes.remove_key(mac, role, GROUP);
                } else {
                    writes.remove_key(mac, role, GROUP);
                    // A key renewed under the rule finds the word as it was.
                    writes.install_pairwise(mac, (role, PAIRWISE), one(OTHER), &key());
                    writes.remove_key(mac, role, PAIRWISE);
                    writes.end_receive(mac, role);
                }
                let every = MacKeyEntryIndex::every();
                assert!(
                    !every
                        .into_iter()
                        .any(|at| mac.mac().ccmp_entry_is_valid(at))
                );
            });
            assert!(
                has_ciphers(&made, role, &[CCMP, COLD]),
                "{role:?}: {made:?}"
            );
            assert!(has_ciphers(&made, other, &[]));
        }
    }
}

/// The last key goes while the rule stands, as in a renewal: the cipher's word stays, before the
/// next key and with it.
#[test]
fn a_cipher_outlives_the_last_key_under_its_rule() {
    for role in [VifRole::Station, VifRole::AccessPoint] {
        let made = written(|mac| {
            let mut writes = LinkWrites::new();
            writes.set_receive(mac, role, one(OURS), (member(role), SEALED));
            for _ in 0..2 {
                writes.install_pairwise(mac, (role, PAIRWISE), one(OTHER), &key());
                writes.remove_key(mac, role, PAIRWISE);
            }
        });
        assert!(has_ciphers(&made, role, &[CCMP]), "{role:?}: {made:?}");
    }
}

/// The rule given again, as after a background scan, writes the cipher's word no second time; an
/// open interface's is never written.
#[test]
fn a_rule_given_again_does_not_touch_the_cipher() {
    let role = VifRole::Station;
    for (protection, expected) in [(SEALED, &[CCMP][..]), (InterfaceProtection::Open, &[][..])] {
        let made = written(|mac| {
            let mut writes = LinkWrites::new();
            writes.set_receive(mac, role, one(OURS), (member(role), protection));
            for _ in 0..2 {
                writes.change_receive(mac, role, (member(role), protection));
            }
        });
        assert!(has_ciphers(&made, role, expected), "{made:?}");
        let place = cipher_of(role);
        let stores = made.iter().filter(|write| write.place() == place).count();
        // The vendor's store, and his change of two bits behind it.
        assert_eq!(stores, 2 * expected.len(), "once");
    }
}

/// Each role's agreements lie in a bank of their own, and one that ends touches the other bank
/// with no write.
#[test]
fn each_roles_agreements_have_their_bank() {
    let agreement = SupportedBlockAck::<ModelCaps>::new::<8>(
        one(OTHER),
        SupportedTid::new(Tid::constant::<5>()).unwrap(),
        SequenceNumber::new(100).unwrap(),
        WindowWithin::WHOLE,
    );
    let ordinary: Vec<_> = Index::every()
        .map(|at| Place::of(|probe| words(probe).read_rx_block_ack_entry_control(at)))
        .collect();
    let second = [Place::of(|at| {
        words(at).read_extra_softap_rx_block_ack_control()
    })];
    let touches =
        |made: &[Access], bank: &[Place]| made.iter().any(|write| bank.contains(&write.place()));
    for at in MacRxAgreementIndex::every() {
        for role in [VifRole::Station, VifRole::AccessPoint] {
            let at = AgreementAt::at(at);
            let made = written(|mac| {
                add_agreement(mac, role, at, &agreement);
                end_agreement(mac, role, at, Tid::constant::<5>());
            });
            let station = role == VifRole::Station;
            assert_eq!(touches(&made, &ordinary), station, "{role:?} {at:?}");
            assert_eq!(touches(&made, &second), !station, "{role:?} {at:?}");
        }
    }
    let of = |at: usize| {
        let at = AgreementAt::at(MacRxAgreementIndex::new(at).unwrap());
        written(|mac| add_agreement(mac, VifRole::Station, at, &agreement))
    };
    assert_ne!(of(0), of(1), "each place has its entry");
}

/// A station's MAC counts an identifier from its agreement on until its end, another's beside it, and
/// an access point's counts none.
#[test]
fn a_station_s_mac_counts_the_identifiers_of_its_agreements() {
    let agreement = |tid| {
        SupportedBlockAck::<ModelCaps>::new::<8>(
            one(OTHER),
            SupportedTid::new(tid).unwrap(),
            SequenceNumber::new(100).unwrap(),
            WindowWithin::WHOLE,
        )
    };
    let (three, five) = (Tid::constant::<3>(), Tid::constant::<5>());
    let place = |at| AgreementAt::at(MacRxAgreementIndex::new(at).unwrap());
    let counts = |role| -> Vec<(bool, bool)> {
        let made = written(|mac| {
            add_agreement(mac, role, place(0), &agreement(five));
            add_agreement(mac, role, place(1), &agreement(three));
            end_agreement(mac, role, place(0), five);
            end_agreement(mac, role, place(1), three);
        });
        let counted = |write: &Access| {
            write.by(|at| {
                let word = words(at).read_he_buffer_status_control();
                let on = |of| of == TriggerBasedTid::Enabled;
                (
                    on(word.trigger_based_tid_3_enabled()),
                    on(word.trigger_based_tid_5_enabled()),
                )
            })
        };
        made.iter().filter_map(counted).collect()
    };
    assert_eq!(
        counts(VifRole::Station),
        [(false, true), (true, true), (true, false), (false, false)]
    );
    assert!(counts(VifRole::AccessPoint).is_empty());
}

/// A station's group key lies under its BSSID, an access point's under the broadcast address, and
/// so does one of a station that is in no BSS.
#[test]
fn a_group_key_lies_under_its_bss() {
    let elsewhere = Receives::Station(StationReceive::OtherBssManagement);
    for (role, receives, address) in [
        (VifRole::Station, member(VifRole::Station), BSS),
        (VifRole::Station, elsewhere, Eui48::BROADCAST),
        (
            VifRole::AccessPoint,
            member(VifRole::AccessPoint),
            Eui48::BROADCAST,
        ),
    ] {
        let made = written(|mac| {
            let mut writes = LinkWrites::new();
            writes.set_receive(mac, role, one(OURS), (receives, SEALED));
            writes.install_group(mac, (role, GROUP), GroupKeyId::new(1).unwrap(), &key());
        });
        // The entry is emptied first: its last words that are not zero are the address's.
        let mut lows = Index::every().filter_map(|entry| {
            let low =
                |write: &Access| write.by(|at| words(at).read_entry_peer_low(entry).peer_low());
            made.iter().rev().filter_map(low).find(|low| *low != 0)
        });
        let mut highs = Index::every().filter_map(|entry| {
            let high = |write: &Access| {
                write.by(|at| words(at).read_entry_peer_control(entry).peer_high())
            };
            made.iter().rev().filter_map(high).find(|high| *high != 0)
        });
        let [a, b, c, d] = lows.next().expect("the entry is written").to_le_bytes();
        let [e, f] = highs.next().expect("the entry is written").to_le_bytes();
        assert_eq!([a, b, c, d, e, f], address.octets(), "{role:?} {address:?}");
    }
}

fn head(kind: [u8; 2], addresses: [Eui48; 3]) -> RxHead {
    let mut frame = std::vec![kind[0], kind[1], 0, 0];
    frame.extend(addresses.into_iter().flat_map(Eui48::octets));
    frame.extend([0; 16]);
    RxHead::of(&frame).unwrap()
}

const BEACON: [u8; 2] = [0x80, 0];
const FROM_DS: [u8; 2] = [0x08, 2];
const ALL: Eui48 = Eui48::BROADCAST;

/// What the MAC passes is narrowed to the rules: a frame that none admits is asked for by none,
/// and each rule admits its own kind.
#[test]
fn a_frame_is_asked_for_by_the_rule_that_admits_it() {
    const PROBE_REQUEST: [u8; 2] = [0x40, 0];
    const PROBE_RESPONSE: [u8; 2] = [0x50, 0];
    const TO_DS: [u8; 2] = [0x08, 1];
    const BLOCK_ACK_REQUEST: [u8; 2] = [0x84, 0];
    use ReceiveRule::{
        OtherBssManagement, OwnBssBeacons, OwnBssGroup, OwnControl, OwnUnicast, ProbeRequests,
    };
    let by = |head: &RxHead, role: VifRole, rule: ReceiveRule| {
        let mut writes = LinkWrites::new();
        written(|mac| {
            let rules = match role {
                VifRole::Station => station(rule.set()),
                VifRole::AccessPoint => access_point(rule.set()),
            };
            writes.set_receive(mac, role, one(OURS), (rules, InterfaceProtection::Open));
        });
        writes.asks(head) == Asked::For
    };
    let supported =
        |role: VifRole, rule: ReceiveRule| ModelCaps::CAPS.receive_filters(role).contains(rule);
    let (sta, ap) = (VifRole::Station, VifRole::AccessPoint);
    for (name, role, head, rules) in [
        (
            "our beacon",
            sta,
            head(BEACON, [ALL, BSS, BSS]),
            &[OwnBssBeacons, OtherBssManagement][..],
        ),
        (
            "another's",
            sta,
            head(BEACON, [ALL, OTHER, OTHER]),
            &[OtherBssManagement],
        ),
        (
            "an answer to us",
            sta,
            head(PROBE_RESPONSE, [OURS, OTHER, OTHER]),
            &[OwnUnicast, OtherBssManagement],
        ),
        (
            "data to us",
            sta,
            head(FROM_DS, [OURS, BSS, OTHER]),
            &[OwnUnicast],
        ),
        (
            "data to another",
            sta,
            head(FROM_DS, [OTHER, BSS, BSS]),
            &[],
        ),
        (
            "our group's",
            sta,
            head(FROM_DS, [ALL, BSS, OTHER]),
            &[OwnBssGroup],
        ),
        (
            "another BSS's group",
            sta,
            head(FROM_DS, [ALL, OTHER, OTHER]),
            &[],
        ),
        (
            "a client's data",
            ap,
            head(TO_DS, [OURS, OTHER, BSS]),
            &[OwnUnicast],
        ),
        (
            "a request to all",
            ap,
            head(PROBE_REQUEST, [ALL, OTHER, ALL]),
            &[ProbeRequests],
        ),
        (
            "a request about us",
            ap,
            head(PROBE_REQUEST, [ALL, OTHER, OURS]),
            &[ProbeRequests],
        ),
        (
            "a request about another",
            ap,
            head(PROBE_REQUEST, [ALL, OTHER, BSS]),
            &[],
        ),
        (
            "a request for an answer",
            ap,
            head(BLOCK_ACK_REQUEST, [OURS, OTHER, OTHER]),
            &[OwnControl],
        ),
    ] {
        let every = [
            OwnUnicast,
            OwnBssGroup,
            OwnBssBeacons,
            OtherBssManagement,
            OwnControl,
            ProbeRequests,
        ];
        for rule in every.into_iter().filter(|rule| supported(role, *rule)) {
            assert_eq!(
                by(&head, role, rule),
                rules.contains(&rule),
                "{name} by {rule:?}"
            );
        }
        assert_eq!(
            LinkWrites::new().asks(&head),
            Asked::ByNone,
            "{name}, with no rule set"
        );
    }
}

/// The MAC passes the whole of a set of BSSIDs, and its rule asks for the beacons of the one that sends them for all and for the
/// group's frames of the station's own network.
///
/// SOURCE(esp32s31): `HW_WIFIMAC_A_SET_OF_BSSIDS_BESIDE_HE_20270101`.
#[test]
fn of_a_set_the_rule_asks_for_the_station_s_own_network() {
    use oer_protocols_ieee80211_wire::address::Bssid;
    use oer_protocols_ieee80211_wire::multiple_bssid::{BssidSet, BssidSetSize, NamedBss};
    const TRANSMITTING: Eui48 = Eui48::new([2, 0, 0, 0, 0, 8]);
    const NEIGHBOUR: Eui48 = Eui48::new([2, 0, 0, 0, 0, 10]);
    let size = BssidSetSize::of_indicator(2).unwrap();
    let set = BssidSet::new(size, 1, Bssid::new(one(TRANSMITTING)).unwrap()).unwrap();
    assert_eq!(set.network().get(), BSS);
    let mut writes = LinkWrites::new();
    written(|mac| {
        let rule = Receives::<ModelCaps>::Station(StationReceive::Bss {
            network: NamedBss::OfSet(set),
            filter: SupportedFilter::<_, Station>::new(ReceiveRule::BSS_MEMBER).unwrap(),
        });
        writes.set_receive(
            mac,
            VifRole::Station,
            one(OURS),
            (rule, InterfaceProtection::Open),
        );
    });
    for (from, beacon, group) in [
        (TRANSMITTING, Asked::For, Asked::ByNone),
        (BSS, Asked::ByNone, Asked::For),
        (NEIGHBOUR, Asked::ByNone, Asked::ByNone),
    ] {
        assert_eq!(writes.asks(&head(BEACON, [ALL, from, from])), beacon);
        assert_eq!(writes.asks(&head(FROM_DS, [ALL, from, OTHER])), group);
    }
}

/// A rule that ended asks for nothing, and the other interface's still does.
#[test]
fn an_ended_rule_asks_for_nothing_of_its_own() {
    let to_us = head([0x08, 2], [OURS, BSS, OTHER]);
    let mut writes = LinkWrites::new();
    written(|mac| {
        for role in [VifRole::Station, VifRole::AccessPoint] {
            writes.set_receive(
                mac,
                role,
                one(OURS),
                (member(role), InterfaceProtection::Open),
            );
        }
        writes.end_receive(mac, VifRole::Station);
        assert_eq!(writes.asks(&to_us), Asked::For, "the access point's");
        writes.end_receive(mac, VifRole::AccessPoint);
        assert_eq!(writes.asks(&to_us), Asked::ByNone);
    });
}

/// A frame that began behind the last removal of a key of its kind is the present key's, and every
/// other is an earlier one's, over the turn of the counter too. The doubt ends with a round that
/// began the longest frame's time behind the removal and read the queue down to empty; a key of the
/// other kind changes nothing of it, nor one of the other interface.
#[test]
fn a_frame_is_an_earlier_keys_unless_it_began_behind_the_removal() {
    use RxCryptoStatus::{
        DecryptedAndIntegrityVerified as Present, VerifiedUnderAnEarlierKey as Earlier,
    };
    const LONGEST: u32 = 31_000;
    // The counter's word is zero in these registers: so is the reading of each removal.
    let time = Reading::<MacTime>::new;
    let said = |writes: &LinkWrites, to: Eui48, (began, now): (u32, u32)| {
        let head = head([0x08, 0x42], [to, BSS, OTHER]);
        writes.verified((head.header().unwrap(), time(began)), || time(now))
    };
    let all = Eui48::BROADCAST;
    let mut writes = LinkWrites::new();
    written(|mac| {
        writes.set_receive(
            mac,
            VifRole::Station,
            one(OURS),
            (member(VifRole::Station), SEALED),
        );
        writes.install_pairwise(mac, (VifRole::Station, PAIRWISE), one(BSS), &key());
        // The first key of a link: nothing was verified before it, and no clock is read.
        assert_eq!(said(&writes, OURS, (0, 9)), Present);
        assert!(writes.round_begins(|| panic!("no key is gone")).is_none());
        writes.remove_key(mac, VifRole::Station, PAIRWISE);
        writes.install_pairwise(mac, (VifRole::Station, PAIRWISE), one(BSS), &key());
        for (began, now, expected) in [
            // At the reading, and before it, over the counter's turn.
            (0, 9, Earlier),
            (u32::MAX, 9, Earlier),
            // The time that an 802.11b frame keeps of a PPDU long ago.
            (1 << 31, 9, Earlier),
            (10, 9, Earlier),
            (1, 9, Present),
            (9, 9, Present),
            // The first frame since the removal, more than half a turn behind it.
            (0xc000_0000, 0xc000_0400, Present),
        ] {
            assert_eq!(said(&writes, OURS, (began, now)), expected, "{began} {now}");
            assert_eq!(
                said(&writes, all, (began, now)),
                Present,
                "no group key went"
            );
        }
        assert_eq!(writes.round_begins(|| time(7)).map(Reading::count), Some(7));
        writes.round_emptied(time(LONGEST));
        assert_eq!(said(&writes, OURS, (0, 9)), Earlier, "it may run yet");
        writes.round_emptied(time(LONGEST + 1));
        assert_eq!(said(&writes, OURS, (0, 9)), Present);
        writes.install_group(
            mac,
            (VifRole::Station, GROUP),
            GroupKeyId::new(1).unwrap(),
            &key(),
        );
        writes.remove_key(mac, VifRole::Station, GROUP);
        assert_eq!(said(&writes, all, (0, 9)), Earlier);
        assert_eq!(said(&writes, OURS, (0, 9)), Present);
        writes.install_pairwise(mac, (VifRole::AccessPoint, PAIRWISE), one(OTHER), &key());
        writes.remove_key(mac, VifRole::AccessPoint, PAIRWISE);
        assert_eq!(said(&writes, OURS, (0, 9)), Present, "the station's");
    });
}
