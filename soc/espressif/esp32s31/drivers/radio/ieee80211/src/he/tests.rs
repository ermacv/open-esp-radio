//! The HE state of the station's interface over the journal of register accesses.

extern crate std;

use super::*;
use std::vec::Vec;

use crate::hooked::with_mac;
use oer_portable_machine_model::JournalLog;
use oer_protocols_ieee80211_wire::he::{HeOperationFields, HePeerState};
use oer_protocols_ieee80211_wire::ht::MinimumMpduStartSpacing;
use oer_protocols_ieee80211_wire::management::AidField;
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;

/// What the MAC holds after each of `states`, written one behind another.
fn held(states: &[StationHe]) -> Vec<Vec<u32>> {
    let log = JournalLog::new(FromFacts);
    let mut held = Vec::new();
    with_mac(&log, |registers| {
        for state in states {
            set(registers, *state);
            let words = log.memories().into_iter().flat_map(|(_, words)| words);
            held.push(words.collect());
        }
    });
    held
}

fn fields(color: u8) -> HeOperationFields {
    HeOperationFields::from_bytes([0; 6])
        .with_bss_color(oer_portable_values_bounded::bits::U8::new(color).unwrap())
        .with_default_pe(DefaultPeDuration::Us8)
}

fn associated_as(color: u8, identifier: u16, padding: HePacketPaddings) -> StationHe {
    let peer = HePeerState {
        capability_prefix: [0; 24],
        packet_padding: padding,
        operation: fields(color),
        max_co_hosted_bssid_indicator: None,
    };
    let identifier = AidField::from_bytes(identifier.to_le_bytes());
    StationHe::He {
        association: HeAssociation::new(&peer, identifier, MinimumMpduStartSpacing::Us8)
            .expect("in range"),
        set: None,
    }
}

/// Each color, identifier and constellation's padding is another state of the MAC, and an association that
/// ended leaves one state, whichever it was.
#[test]
fn the_mac_holds_what_an_association_says() {
    let of = |state: StationHe| held(&[state]).remove(0);
    let given = [
        of(associated_as(
            5,
            1,
            HePacketPaddings::all(HePacketPadding::Us8),
        )),
        of(associated_as(
            6,
            1,
            HePacketPaddings::all(HePacketPadding::Us8),
        )),
        of(associated_as(
            5,
            2,
            HePacketPaddings::all(HePacketPadding::Us8),
        )),
        of(associated_as(
            5,
            1,
            HePacketPaddings::all(HePacketPadding::Us16),
        )),
        of(associated_as(
            5,
            1,
            HePacketPaddings {
                bpsk: HePacketPadding::None,
                ..HePacketPaddings::all(HePacketPadding::Us8)
            },
        )),
        of(associated_as(
            5,
            1,
            HePacketPaddings {
                qpsk: HePacketPadding::None,
                ..HePacketPaddings::all(HePacketPadding::Us8)
            },
        )),
        of(associated_as(
            5,
            1,
            HePacketPaddings {
                qam16: HePacketPadding::None,
                ..HePacketPaddings::all(HePacketPadding::Us8)
            },
        )),
        of(associated_as(
            5,
            1,
            HePacketPaddings {
                qam64: HePacketPadding::None,
                ..HePacketPaddings::all(HePacketPadding::Us8)
            },
        )),
        of(associated_as(
            5,
            1,
            HePacketPaddings {
                qam256: HePacketPadding::None,
                ..HePacketPaddings::all(HePacketPadding::Us8)
            },
        )),
    ];
    for (at, one) in given.iter().enumerate() {
        assert!(given[..at].iter().all(|other| other != one), "{at}");
    }
    let bss = StationHe::Bss {
        color: match associated_as(5, 1, HePacketPaddings::all(HePacketPadding::None)) {
            StationHe::He { association, .. } => association.color(),
            _ => unreachable!(),
        },
        set: None,
    };
    let states = held(&[StationHe::Off, bss]);
    assert_ne!(states[1], states[0], "a BSS is matched");

    // And what it was told of a set of BSSIDs, whether an association came of it or not.
    let StationHe::Bss { color, .. } = bss else {
        unreachable!();
    };
    let address = |last| {
        let address = oer_protocols_ieee802_wire::Eui48::new([2, 0, 0, 0, 0, last]);
        let address = oer_protocols_ieee802_wire::IndividualAddress::new(address).unwrap();
        oer_protocols_ieee80211_wire::address::Bssid::new(address).unwrap()
    };
    let size = oer_protocols_ieee80211_wire::multiple_bssid::BssidSetSize::of_indicator(3);
    let of_set = |index| BssidSet::new(size.unwrap(), index, address(0x68));
    let within = |index| StationHe::Bss {
        color,
        set: of_set(index),
    };
    let association = |index| {
        let padding = HePacketPaddings::all(HePacketPadding::Us8);
        match associated_as(5, 1, padding) {
            StationHe::He { association, .. } => StationHe::He {
                association,
                set: of_set(index),
            },
            _ => unreachable!(),
        }
    };
    let states = held(&[
        // An association without a set, ended: what the start sets and an association writes again stands from here on.
        bss,
        associated_as(5, 1, HePacketPaddings::all(HePacketPadding::Us8)),
        StationHe::Off,
        within(5),
        StationHe::Off,
        within(5),
        association(5),
        StationHe::Off,
        within(0),
        association(0),
        StationHe::Off,
    ]);
    for ended in [4, 7, 10] {
        assert_eq!(states[ended], states[2], "{ended}");
    }
    let told = [0, 1, 2, 3, 6, 8, 9].map(|at| &states[at]);
    for (at, one) in told.iter().enumerate() {
        assert!(told[..at].iter().all(|other| other != one), "{at}");
    }

    // Whatever the MAC was told of an association, it holds the same once that has ended.
    let states = held(&[
        associated_as(5, 1, HePacketPaddings::all(HePacketPadding::Us8)),
        StationHe::Off,
        associated_as(6, 2, HePacketPaddings::all(HePacketPadding::Us16)),
        StationHe::Off,
    ]);
    assert_ne!(states[0], states[1]);
    assert_eq!(states[1], states[3]);
}

/// A color that comes later leaves the MAC as an association made in it, whatever else that says.
#[test]
fn a_later_color_changes_the_color_alone() {
    let padding = HePacketPaddings::all(HePacketPadding::Us8);
    let color = |fields: HeOperationFields| HeBssColor::named(fields.color_information());
    let states = held(&[
        associated_as(5, 1, padding),
        StationHe::Color(color(fields(6))),
        StationHe::Color(color(fields(6).with_bss_color_disabled(true))),
        StationHe::Color(color(fields(5))),
    ]);
    assert_eq!(states[1], held(&[associated_as(6, 1, padding)])[0]);
    assert_ne!(
        states[2], states[1],
        "a disabled color tells no PPDU's network"
    );
    assert_eq!(states[3], states[0]);
}
