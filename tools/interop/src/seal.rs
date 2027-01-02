//! What a MAC does and the model of a port does not: it ciphers each protected frame with the keys that the port holds, and
//! writes the time into what tells it.
//!
//! The other side of each seal is the kernel's, so no fault of ours cancels itself here.

use oer_protocols_ieee802_wire::IndividualAddress;
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_core_security_cipher::ccmp_mpdu::CcmpAssociation;
use oer_protocols_ieee80211_testing_model::engines::software;
use oer_protocols_ieee80211_testing_radios::ether::Keys;
use oer_protocols_ieee80211_wire::ccmp::{CCMP_MIC_LEN, CcmpHeader};
use oer_protocols_ieee80211_wire::frame::{AddressFields, FrameType, ManagementSubtype};
use oer_protocols_ieee80211_wire::security::Spp;

use crate::names::{Side, body_at};

/// Why a protected frame has no clear text or no cipher.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Unsealed {
    /// The port holds no key for it.
    NoKey,
    /// It is not under that key, or it is no such frame.
    DoesNotFit,
}

const ASSOCIATION: CcmpAssociation = CcmpAssociation::new(Spp::NotNegotiated);

/// The key of the protected `frame`, which `side` sends, of those that our port holds.
fn key_of(frame: &[u8], side: Side, keys: &Keys) -> Option<[u8; 16]> {
    let addresses = AddressFields::parse(frame).ok()?;
    if let Some(receiver) = IndividualAddress::new(addresses.receiver()) {
        let peer = match side {
            Side::Ours => receiver,
            Side::Theirs | Side::Second => IndividualAddress::new(addresses.transmitter()?)?,
        };
        let held = keys.pairwise.iter().find(|held| held.peer == peer)?;
        return Some(held.key);
    }
    // The CCMP header lies before the body.
    let header = body_at(frame)?.checked_sub(8)?;
    let header = CcmpHeader::parse(*frame.get(header..)?.first_chunk()?).ok()?;
    let mut groups = keys.groups.iter();
    let held = groups.find(|held| held.key_id.key_id() == header.key_id())?;
    Some(held.key)
}

/// The packet number of `frame` of theirs, and the key that it counts under; `None` of one in the open.
pub fn numbered(frame: &[u8], keys: &Keys) -> Option<(u64, [u8; 16])> {
    if !is_protected(frame) {
        return None;
    }
    let header = body_at(frame)?.checked_sub(8)?;
    let header = CcmpHeader::parse(*frame.get(header..)?.first_chunk()?).ok()?;
    let key = key_of(frame, Side::Theirs, keys)?;
    Some((header.packet_number().value(), key))
}

fn is_protected(frame: &[u8]) -> bool {
    AddressFields::parse(frame).is_ok_and(|addresses| addresses.control().protected())
}

/// `frame` of ours as the air has it. One that is not protected stays as it is.
pub fn sealed(mut frame: Vec<u8>, keys: &Keys) -> Result<Vec<u8>, Unsealed> {
    if !is_protected(&frame) {
        return Ok(frame);
    }
    let key = key_of(&frame, Side::Ours, keys).ok_or(Unsealed::NoKey)?;
    let key = Ccmp128Key::new(&key);
    frame.extend([0; CCMP_MIC_LEN]);
    ASSOCIATION
        .seal(&mut software().aes, &key, &mut frame)
        .map_err(|_| Unsealed::DoesNotFit)?;
    Ok(frame)
}

/// `frame` of theirs in the clear, its header as it was.
pub fn opened(mut frame: Vec<u8>, keys: &Keys) -> Result<Vec<u8>, Unsealed> {
    if !is_protected(&frame) {
        return Ok(frame);
    }
    let key = key_of(&frame, Side::Theirs, keys).ok_or(Unsealed::NoKey)?;
    let key = Ccmp128Key::new(&key);
    ASSOCIATION
        .open(&mut software().aes, &key, &mut frame)
        .map_err(|_| Unsealed::DoesNotFit)?;
    frame.truncate(frame.len().saturating_sub(CCMP_MIC_LEN));
    Ok(frame)
}

/// Write the time `micros` into a beacon or a Probe Response of ours, as the MAC does.
pub fn timed(frame: &mut [u8], micros: u64) {
    const TIMESTAMP: usize = 24;
    if tells_of_a_network(frame)
        && let Some(field) = frame
            .get_mut(TIMESTAMP..)
            .and_then(|rest| rest.first_chunk_mut::<8>())
    {
        *field = micros.to_le_bytes();
    }
}

/// Take the Country element out of a beacon or a Probe Response of ours.
///
/// The kernel takes it for a hint of where the computer is, and that is one for all of its radios, in every space: a run would
/// change it for the computer, and end the links of the runs beside it. Our exchanges do not need it.
pub fn without_a_country(frame: Vec<u8>) -> Vec<u8> {
    /// IEEE Std 802.11-2024, Table 9-130.
    const COUNTRY: u8 = 7;
    /// The timestamp, the interval and the capabilities lie before the elements.
    const ELEMENTS: usize = 24 + 12;
    if !tells_of_a_network(&frame) {
        return frame;
    }
    let Some((fixed, mut rest)) = frame.split_at_checked(ELEMENTS) else {
        return frame;
    };
    let mut without = fixed.to_vec();
    while let [kind, length, ..] = rest {
        let length = usize::from(*length).saturating_add(2);
        let (element, behind) = rest.split_at_checked(length).unwrap_or((rest, &[]));
        if *kind != COUNTRY {
            without.extend(element);
        }
        rest = behind;
    }
    without.extend(rest);
    without
}

/// Whether `frame` is a beacon or a Probe Response.
fn tells_of_a_network(frame: &[u8]) -> bool {
    AddressFields::parse(frame).is_ok_and(|addresses| {
        let control = addresses.control();
        control.kind() == FrameType::Management
            && matches!(
                control.management_subtype(),
                ManagementSubtype::Beacon | ManagementSubtype::ProbeResponse
            )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_protocols_ieee802_wire::Eui48;
    use oer_protocols_ieee80211_testing_model::{HeldGroup, HeldPairwise};
    use oer_protocols_ieee80211_wire::ccmp::GroupKeyId;

    const OURS: [u8; 6] = [2, 0, 0, 0, 0, 1];
    const THEIRS: [u8; 6] = [2, 0, 0, 0, 3, 0];

    fn keys(key: u8) -> Keys {
        Keys {
            pairwise: vec![HeldPairwise {
                peer: IndividualAddress::new(Eui48::new(THEIRS)).unwrap(),
                key: [key; 16],
            }],
            groups: vec![HeldGroup {
                key_id: GroupKeyId::new(2).unwrap(),
                key: [key + 1; 16],
            }],
        }
    }

    /// A data frame under the key `id`, from `from` to `to`.
    fn frame(from: [u8; 6], to: [u8; 6], id: u8) -> Vec<u8> {
        let mut frame = vec![0x08, 0x42, 0, 0];
        for address in [to, from, from] {
            frame.extend(address);
        }
        frame.extend([0x10, 0, 1, 0, 0, 0x20 | id << 6, 0, 0, 0, 0]);
        frame.extend(b"some text");
        frame
    }

    /// What was sealed for a peer opens as that peer's with the same keys, and with no others.
    #[test]
    fn a_seal_opens_with_its_own_key_alone() {
        let clear = frame(THEIRS, THEIRS, 0);
        let air = sealed(clear.clone(), &keys(5)).unwrap();
        assert_eq!(air.len(), clear.len() + CCMP_MIC_LEN);
        assert_ne!(air[32..41], clear[32..41]);
        assert_eq!(opened(air.clone(), &keys(5)), Ok(clear));
        assert_eq!(opened(air.clone(), &keys(6)), Err(Unsealed::DoesNotFit));
        assert_eq!(opened(air, &Keys::default()), Err(Unsealed::NoKey));
    }

    /// The group's goes by the Key ID that it names.
    #[test]
    fn the_groups_key_is_the_one_that_is_named() {
        let all = [0xff; 6];
        let clear = frame(OURS, all, 2);
        let air = sealed(clear.clone(), &keys(5)).unwrap();
        assert_eq!(opened(air, &keys(5)), Ok(clear));
        assert_eq!(sealed(frame(OURS, all, 1), &keys(5)), Err(Unsealed::NoKey));
    }

    /// The Country element goes, and nothing else, wherever it lies.
    #[test]
    fn a_beacon_says_nothing_of_a_country() {
        let fixed = [&[0x80][..], &[0; 35]].concat();
        let (ssid, country, rates) = ([0, 1, b'a'], [7, 3, b'Z', b'Z', 4], [1, 1, 0x82]);
        let whole = [&fixed[..], &ssid, &country, &rates].concat();
        let without = [&fixed[..], &ssid, &rates].concat();
        assert_eq!(without_a_country(whole), without);
        assert_eq!(without_a_country(without.clone()), without);
        // Another frame is not read.
        let data = vec![0x08; 60];
        assert_eq!(without_a_country(data.clone()), data);
    }
}
