//! The station's receive classifier, shared with anything that reads the
//! air the way the station does.
//!
//! [`classify`] decodes one MPDU's MAC header and sorts it into a management
//! or a data frame; [`observe_scan`] records a management frame in a scan
//! table with the channel and signal the receiver reported. A
//! [`Management`] frame is made only by [`classify`], so it always holds a
//! decoded management header.
//!
//! `eapol` reads the EAPOL packets of a data frame, all a station takes of
//! data: the rest is the data engine's, which also checked the frame's packet
//! number.
//!
//! Received bytes reach this module; nothing here panics on them.

use oer_portable_crypto_contracts_engine::engines::Engines;
use oer_protocols_ieee802_wire::EtherType;
use oer_protocols_ieee80211_contracts_lower_mac::{RxCryptoStatus, RxEvidence, RxMetadata};
use oer_protocols_ieee80211_core_upper_mac::receive::{AdmittedData, Integrity, RxDropReason};
use oer_protocols_ieee80211_wire::address::{Bssid, OwnAddress};
use oer_protocols_ieee80211_wire::eapol::PAE_GROUP_ADDRESS;
use oer_protocols_ieee80211_wire::frame::DecodedHeader;
use oer_protocols_ieee80211_wire::frame::FrameProtection;
use oer_protocols_ieee80211_wire::security::LinkProtection;

use crate::machine::EapolProtection;
use crate::scan::{ScanObservation, ScanTable};
use crate::security::StaSecurityPolicy;

/// A received management frame: its decoded MAC header.
///
/// Only [`classify`] makes one.
#[derive(Clone, Copy, Debug)]
pub struct Management<'frame>(DecodedHeader<'frame>);

impl<'frame> Management<'frame> {
    /// The complete MPDU.
    pub const fn frame(&self) -> &'frame [u8] {
        self.0.frame()
    }

    /// The decoded MAC header.
    pub const fn header(&self) -> &DecodedHeader<'frame> {
        &self.0
    }

    /// Whether it is a whole one of the access point at `bssid`: no fragment, no HT Control field, its To
    /// DS and From DS bits clear, as those of a management frame are (IEEE Std 802.11-2024, 9.2.4.1.4).
    pub(crate) fn is_of(&self, bssid: Bssid) -> bool {
        let fields = self.0.control().fields();
        !fields.to_ds_bit()
            && !fields.from_ds_bit()
            && !fields.more_fragments()
            && self.0.sequence_control().fragment().get() == 0
            && self.0.ht_control().is_none()
            && self.0.transmitter() == bssid.get()
            && self.0.address3() == bssid.get()
    }

    /// The Frame Control subtype.
    pub const fn subtype(&self) -> oer_protocols_ieee80211_wire::frame::ManagementSubtype {
        self.0.control().management_subtype()
    }
}

/// One received MPDU, sorted by its frame kind.
#[derive(Clone, Copy, Debug)]
pub enum Received<'frame> {
    /// A management frame.
    Management(Management<'frame>),
    /// A data frame, before admission.
    Data(DecodedHeader<'frame>),
}

/// Decode `frame`'s MAC header and sort it by kind.
///
/// A control frame, a frame of another protocol version and a frame shorter
/// than its header are refused with [`RxDropReason::Header`].
pub fn classify(frame: &[u8]) -> Result<Received<'_>, RxDropReason> {
    DecodedHeader::decode(frame)
        .map(sort)
        .ok_or(RxDropReason::Header)
}

/// Sort a decoded `header` by kind, as [`classify`] sorts its frame.
pub const fn sort(header: DecodedHeader<'_>) -> Received<'_> {
    if header.control().is_data() {
        Received::Data(header)
    } else {
        Received::Management(Management(header))
    }
}

/// An EAPOL packet and how the MPDU that carried it was protected; none for
/// one that is not the station's.
type Eapol<'f> = Option<(&'f [u8], EapolProtection)>;

/// The EAPOL packets of a data frame from the access point at `bssid` to the
/// station at `own`, of a link the profile protects or not (`protection`),
/// `crypto` being the port's evidence of a protected one. An unprotected
/// EAPOL frame of a protected link that names neither the station nor the PAE
/// group is nobody's (`None`).
///
/// # Errors
///
/// The frame is no data frame to the station, or an MSDU of it is data.
pub(crate) fn eapol<'f>(
    header: DecodedHeader<'f>,
    own: OwnAddress,
    bssid: Bssid,
    crypto: RxEvidence<RxCryptoStatus>,
    protection: LinkProtection,
) -> Result<impl Iterator<Item = Result<Eapol<'f>, RxDropReason>> + 'f, RxDropReason> {
    let receiver = header.receiver();
    let admitted = AdmittedData::admit(header, own, bssid, Integrity::of(crypto))?;
    let came = admitted.protection();
    // Under the pairwise key goes what is for the station's own address alone.
    let alone = receiver == own.get();
    let open_to_anybody =
        protection == LinkProtection::Ccmp && came == FrameProtection::Unprotected;
    Ok(admitted.msdus()?.map(move |parts| {
        let parts = parts?;
        if parts.ether_type != EtherType::EAPOL {
            return Err(RxDropReason::Data);
        }
        if open_to_anybody
            && parts.destination != own.get()
            && parts.destination != PAE_GROUP_ADDRESS
        {
            return Ok(None);
        }
        let protection = match came {
            FrameProtection::Protected if alone => EapolProtection::Pairwise,
            FrameProtection::Protected | FrameProtection::Unprotected => EapolProtection::Open,
        };
        Ok(Some((parts.payload, protection)))
    }))
}

/// Record `management` in `scan`; with `network`, a
/// BSS the table does not hold yet enters it only when it names that SSID
/// ([`ScanTable::observe_network`]).
///
/// A record without a DS Parameter Set element takes the channel the
/// receiver was configured to. A frame without a received signal level is
/// recorded without one.
///
/// # Errors
///
/// As [`ScanTable::observe_management`].
pub fn observe_scan<E: Engines, const N: usize>(
    scan: &mut ScanTable<'_, N>,
    management: Management<'_>,
    meta: &impl RxMetadata,
    (network, policy): (Option<&[u8]>, StaSecurityPolicy),
    engines: &mut E,
) -> Result<ScanObservation, E::Stop> {
    let common = meta.common();
    let rssi = match common.rssi_dbm {
        RxEvidence::HardwareObserved(rssi) | RxEvidence::ProtocolValidated(rssi) => Some(rssi),
        RxEvidence::Unavailable => None,
    };
    let channel = common.channel;
    match network {
        Some(ssid) => {
            scan.observe_network(management.frame(), channel, rssi, (ssid, policy), engines)
        }
        None => scan.observe_management(management.frame(), channel, rssi, policy, engines),
    }
}

/// What a scan reports of `meta`'s frame of Frame Control `subtype`, which
/// [`observe_scan`] recorded as `observation`.
pub(crate) fn scan_heard(
    subtype: oer_protocols_ieee80211_wire::frame::ManagementSubtype,
    addressing: crate::events::Addressing,
    meta: &impl RxMetadata,
    observation: ScanObservation,
) -> crate::events::ScanHeard {
    crate::events::ScanHeard {
        own: !matches!(observation, ScanObservation::Ignored),
        frame: if subtype == oer_protocols_ieee80211_wire::frame::ManagementSubtype::ProbeResponse {
            crate::events::ScanFrame::ProbeResponse
        } else {
            crate::events::ScanFrame::Beacon
        },
        addressing,
        rssi: match meta.common().rssi_dbm {
            RxEvidence::HardwareObserved(rssi) | RxEvidence::ProtocolValidated(rssi) => Some(rssi),
            RxEvidence::Unavailable => None,
        },
    }
}

#[cfg(test)]
mod tests;
