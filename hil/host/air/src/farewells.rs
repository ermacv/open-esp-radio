//! What a station was told as it was sent away.

use std::time::Duration;

use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_wire::frame::{AddressFields, FrameType, ManagementSubtype};

use crate::pcap::{Records, Refusal};
use crate::radiotap::{self, Fcs};

/// The octets before a management frame's body (IEEE Std 802.11-2024, 9.3.3.1), which has no HT Control here.
const HEADER: usize = 24;

/// A frame that ends an association or an authentication.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
pub enum Farewell {
    /// By its reason code (IEEE Std 802.11-2024, Table 9-79).
    Disassociation(u16),
    Deauthentication(u16),
    /// One of the two whose reason is encrypted.
    Protected,
}

/// What `from` told `to` in the capture `octets`, in its order, each once.
///
/// # Errors
/// It is no pcap file of radiotap, or it is cut.
pub fn farewells(octets: &[u8], from: Eui48, to: Eui48) -> Result<Vec<Farewell>, Refusal> {
    Ok(each(octets, from, to)?
        .into_iter()
        .filter_map(|(farewell, again)| (!again).then_some(farewell))
        .collect())
}

/// How often one of them went again: nobody had acknowledged it.
///
/// # Errors
/// As [`farewells`].
pub fn farewells_again(octets: &[u8], from: Eui48, to: Eui48) -> Result<usize, Refusal> {
    let each = each(octets, from, to)?;
    Ok(each.into_iter().filter(|(_, again)| *again).count())
}

/// How the receiver of a farewell was as that went, by its own word.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
pub enum Receiver {
    /// It had said nothing of a sleep since the farewell before.
    Listened,
    /// It slept.
    Slept,
    /// So long before it had said, after a sleep, that it listens again.
    Woke(Duration),
}

/// How the receiver was at each of them.
///
/// # Errors
/// As [`farewells`].
pub fn receivers(octets: &[u8], from: Eui48, to: Eui48) -> Result<Vec<Receiver>, Refusal> {
    let mut behind = Vec::new();
    let (mut asleep, mut woke) = (false, None);
    for record in Records::new(octets)? {
        let record = record?;
        let Some(received) = radiotap::read(record.octets).filter(|one| one.fcs != Fcs::Failed)
        else {
            continue;
        };
        let Ok(addresses) = AddressFields::parse(received.frame) else {
            continue;
        };
        let control = addresses.control();
        if addresses.transmitter() == Some(to) {
            let sleeps = control.power_management();
            if asleep && !sleeps {
                woke = Some(record.at);
            }
            asleep = sleeps;
        }
        let ends = matches!(
            control.management_subtype(),
            ManagementSubtype::Disassociation | ManagementSubtype::Deauthentication
        );
        if control.kind() == FrameType::Management
            && ends
            && (addresses.transmitter(), addresses.receiver()) == (Some(from), to)
            && !control.retry()
        {
            behind.push(match (asleep, woke.take()) {
                (true, _) => Receiver::Slept,
                (false, Some(woke)) => Receiver::Woke(record.at.saturating_sub(woke)),
                (false, None) => Receiver::Listened,
            });
        }
    }
    Ok(behind)
}

/// Each frame of them, and whether it is one that went before.
fn each(octets: &[u8], from: Eui48, to: Eui48) -> Result<Vec<(Farewell, bool)>, Refusal> {
    let mut told = Vec::new();
    for record in Records::new(octets)? {
        let record = record?;
        let Some(received) = radiotap::read(record.octets).filter(|one| one.fcs != Fcs::Failed)
        else {
            continue;
        };
        let Ok(addresses) = AddressFields::parse(received.frame) else {
            continue;
        };
        let control = addresses.control();
        if control.kind() != FrameType::Management
            || (addresses.transmitter(), addresses.receiver()) != (Some(from), to)
        {
            continue;
        }
        let reason = || {
            let body = received.frame.get(HEADER..)?;
            Some(u16::from_le_bytes(*body.first_chunk()?))
        };
        let farewell = match (control.management_subtype(), control.protected()) {
            (ManagementSubtype::Disassociation | ManagementSubtype::Deauthentication, true) => {
                Some(Farewell::Protected)
            }
            (ManagementSubtype::Disassociation, false) => reason().map(Farewell::Disassociation),
            (ManagementSubtype::Deauthentication, false) => {
                reason().map(Farewell::Deauthentication)
            }
            _ => None,
        };
        told.extend(farewell.map(|farewell| (farewell, control.retry())));
    }
    Ok(told)
}
