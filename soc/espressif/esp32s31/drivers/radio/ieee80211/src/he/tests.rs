//! The HE state of the station's interface over the journal of register accesses.

extern crate std;

use super::*;
use std::vec::Vec;

use oer_portable_machine_model::{AsWritten, JournalLog};
use oer_protocols_ieee80211_wire::he::{HeOperationFields, HePeerState};
use oer_protocols_ieee80211_wire::ht::MinimumMpduStartSpacing;
use oer_protocols_ieee80211_wire::management::AidField;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::journal::with_mac;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::RadioMemories;

/// What the MAC holds after each of `states`, written one behind another.
fn held(states: &[StationHe]) -> Vec<Vec<u32>> {
    let mut log = JournalLog::new(AsWritten);
    let memories = RadioMemories::new(&mut log, 0);
    let mut held = Vec::new();
    with_mac(&log, memories, |registers| {
        for state in states {
            set(&mut WifiMacHal::over(registers), *state);
            let words = log.memories().into_iter().flat_map(|(_, words)| words);
            held.push(words.collect());
        }
    })
    .expect("each memory holds its block's window");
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
    StationHe::He(
        HeAssociation::new(&peer, identifier, MinimumMpduStartSpacing::Us8).expect("in range"),
    )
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
    let bss = StationHe::Bss(
        match associated_as(5, 1, HePacketPaddings::all(HePacketPadding::None)) {
            StationHe::He(association) => association.color(),
            _ => unreachable!(),
        },
    );
    let states = held(&[StationHe::Off, bss]);
    assert_ne!(states[1], states[0], "a BSS is matched");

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
