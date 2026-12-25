//! The map's entries are each one key's, and the layouts it holds.

extern crate std;

use super::*;
use oer_portable_values_bounded::Index;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AccessPoint, GroupAt, InterfaceLayout, PairwiseAt, RadioLayout, Station,
};
use std::vec::Vec;

/// The widest layout the MAC's tables hold.
type Widest = RadioLayout<(
    InterfaceLayout<Station, 1, 2, 8>,
    InterfaceLayout<AccessPoint, 15, 2, 8>,
)>;

/// Every key place of the widest layout has an entry of its own.
#[test]
fn no_two_keys_of_both_interfaces_share_an_entry() {
    serves::<Widest>();
    let groups =
        |role| Index::<2>::every().map(move |at| entry(role, ChainKey::Group(GroupAt::at(at))));
    let clients = Index::<15>::every()
        .map(|at| entry(VifRole::AccessPoint, ChainKey::Pairwise(PairwiseAt::at(at))));
    let own = ChainKey::Pairwise(PairwiseAt::at(Index::<1>::FIRST));
    let every: Vec<usize> = groups(VifRole::Station)
        .chain(groups(VifRole::AccessPoint))
        .chain([entry(VifRole::Station, own)])
        .chain(clients)
        .map(MacKeyEntryIndex::get)
        .collect();
    let expected: Vec<usize> = (0..=4).chain(8..=22).collect();
    assert_eq!(every, expected, "they rise, so no two are one");
}

/// One place more of any kind than the widest layout has is not held.
#[test]
fn a_layout_of_one_place_more_is_not_held() {
    let station = InterfaceCounts {
        pairwise: 1,
        groups: 2,
        agreements: 8,
    };
    let access_point = InterfaceCounts {
        pairwise: 15,
        ..station
    };
    let more = |counts: InterfaceCounts| {
        [
            InterfaceCounts {
                pairwise: counts.pairwise + 1,
                ..counts
            },
            InterfaceCounts {
                groups: counts.groups + 1,
                ..counts
            },
            InterfaceCounts {
                agreements: counts.agreements + 1,
                ..counts
            },
        ]
    };
    let layout = |station, access_point| LayoutCounts {
        station: Some(station),
        access_point: Some(access_point),
    };
    assert!(held(layout(station, access_point)));
    for wide in more(station) {
        assert!(!held(layout(wide, access_point)), "{wide:?}");
    }
    for wide in more(access_point) {
        assert!(!held(layout(station, wide)), "{wide:?}");
    }
}
