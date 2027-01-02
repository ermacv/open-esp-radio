//! The beacons of an access point that tell of another network of its (IEEE Std 802.11-2024, 11.1.3.8).

use oer_protocols_ieee80211_wire::element::{Element, ElementId, Elements};
use oer_protocols_ieee80211_wire::frame::{AddressFields, FrameType, ManagementSubtype};
use oer_protocols_ieee80211_wire::multiple_bssid::MultipleBssid;
use oer_protocols_ieee80211_wire::scan::ScanFrame;
use serde::Serialize;

use crate::pcap::{Records, Refusal};
use crate::radiotap::{self, Fcs};

/// What the first beacon that tells of a network says of its set, and how many told of it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Told {
    /// Whether the network's own BSSID is another than the one that sends the beacon.
    pub by_another: bool,
    /// The network's index, and how many a set of this size has.
    pub index: u8,
    pub members: u16,
    /// Whether the beacon says that it tells of all the set's networks.
    pub of_all: bool,
    /// Each element of the network's own profile, by its ID and that of its extension.
    pub profile: Vec<(u8, Option<u8>)>,
    pub beacons: u64,
}

/// What the capture `octets` has of the network called `name` in beacons of sets; `None` where none tells of it.
///
/// # Errors
/// It is no pcap file of radiotap, or it is cut.
pub fn told(octets: &[u8], name: &[u8]) -> Result<Option<Told>, Refusal> {
    let mut found: Option<Told> = None;
    for record in Records::new(octets)? {
        let record = record?;
        let Some(received) = radiotap::read(record.octets).filter(|one| one.fcs != Fcs::Failed)
        else {
            continue;
        };
        let is_beacon = AddressFields::parse(received.frame).is_ok_and(|addresses| {
            let control = addresses.control();
            control.kind() == FrameType::Management
                && control.management_subtype() == ManagementSubtype::Beacon
        });
        let Some(frame) = ScanFrame::parse(received.frame).filter(|_| is_beacon) else {
            continue;
        };
        let Some(said) = of(&frame, received.frame, name) else {
            continue;
        };
        match &mut found {
            Some(first) => first.beacons = first.beacons.saturating_add(1),
            None => found = Some(said),
        }
    }
    Ok(found)
}

/// The octets in front of a beacon's elements.
const FIXED: usize = 36;

fn of(frame: &ScanFrame<'_>, octets: &[u8], name: &[u8]) -> Option<Told> {
    let elements = octets.get(FIXED..)?;
    let set = MultipleBssid::read(elements)?;
    let profile = frame.profiles().find(|profile| profile.ssid() == name);
    let is_the_sender = Elements::new(elements)
        .find(|element| element.id == ElementId::SSID)
        .is_some_and(|element| element.body == name);
    if profile.is_none() && !is_the_sender {
        return None;
    }
    let inherited: Vec<&[u8]> = Elements::new(elements)
        .map(|element| element.bytes)
        .collect();
    let ids = |element: Element<'_>| {
        let extension = (element.id == ElementId::EXTENSION).then(|| element.body.first().copied());
        (element.id.value(), extension.flatten())
    };
    Some(Told {
        by_another: !is_the_sender,
        index: profile.as_ref().map_or(0, |profile| profile.set().index()),
        members: u16::from(set.size().differ()).saturating_add(1),
        of_all: set.tells_of_all(),
        profile: profile.map_or_else(Vec::new, |profile| {
            let own = profile.elements();
            own.filter(|element| {
                !inherited
                    .iter()
                    .any(|one| one.as_ptr() == element.bytes.as_ptr())
            })
            .map(ids)
            .collect()
        }),
        beacons: 1,
    })
}
