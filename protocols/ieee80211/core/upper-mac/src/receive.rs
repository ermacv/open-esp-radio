//! A station's reading of a data MPDU, before its MSDUs are told apart. Its
//! packet number is the data engine's to check.
//!
//! Received bytes reach this module; nothing here panics on them.

use oer_protocols_ieee802_wire::Eui48Kind;
use oer_protocols_ieee80211_contracts_lower_mac::{RxCryptoStatus, RxEvidence};
use oer_protocols_ieee80211_wire::ccmp::CCMP_HEADER_LEN;
use oer_protocols_ieee80211_wire::frame::FrameProtection;
use oer_protocols_ieee80211_wire::{
    address::{Bssid, OwnAddress},
    ccmp::CcmpHeader,
    data::{MsduParts, decapsulate_payload},
    frame::DecodedHeader,
};

/// Why an RX frame or one of its MSDUs was refused.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RxDropReason {
    Header,
    FrameKind,
    Address,
    Fragmented,
    Protection,
    Integrity,
    Payload,
    /// Data, where only EAPOL is taken.
    Data,
    NotConnected,
}

/// RX integrity evidence projected by the port's consumer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Integrity {
    Unverified,
    DecryptedAndVerified,
}

impl Integrity {
    /// What the port's evidence `crypto` of a protected frame says.
    pub const fn of(crypto: RxEvidence<RxCryptoStatus>) -> Self {
        match crypto {
            RxEvidence::HardwareObserved(status) | RxEvidence::ProtocolValidated(status) => {
                match status {
                    RxCryptoStatus::DecryptedAndIntegrityVerified => Self::DecryptedAndVerified,
                    RxCryptoStatus::Unprotected | RxCryptoStatus::VerifiedUnderAnEarlierKey => {
                        Self::Unverified
                    }
                }
            }
            RxEvidence::Unavailable => Self::Unverified,
        }
    }

    /// The body of the protected management frame of `header`, behind the CCMP header that the
    /// port keeps; `None` for a frame that is not protected or that the port did not verify. That it
    /// is no replay is the data engine's word, which gives no other.
    pub fn management_body<'f>(self, header: &DecodedHeader<'f>) -> Option<&'f [u8]> {
        match self {
            Self::DecryptedAndVerified if header.control().protected() => {
                header.body().get(CCMP_HEADER_LEN..)
            }
            Self::DecryptedAndVerified | Self::Unverified => None,
        }
    }
}

/// A data MPDU admitted once, before demultiplexing its MSDUs by EtherType.
/// The private fields preserve its header and crypto checks.
pub struct AdmittedData<'a> {
    header: DecodedHeader<'a>,
    payload: &'a [u8],
    protection: FrameProtection,
}
impl<'a> AdmittedData<'a> {
    /// Admit one infrastructure downlink. Protected MPDUs require explicit
    /// integrity evidence. Null, QoS Null and other subtypes without an MSDU
    /// ([`carries_msdu`](oer_protocols_ieee80211_wire::frame::FrameControl::carries_msdu))
    /// are rejected, even when bytes resembling LLC/SNAP follow the header.
    pub fn admit(
        header: DecodedHeader<'a>,
        local: OwnAddress,
        bssid: Bssid,
        integrity: Integrity,
    ) -> Result<Self, RxDropReason> {
        let control = header.control();
        let fields = control.fields();
        if !control.carries_msdu() || !fields.from_ds() || fields.to_ds() {
            return Err(RxDropReason::FrameKind);
        }
        let receiver = header.receiver();
        if header.transmitter() != bssid.get()
            || (receiver != local.get() && matches!(receiver.kind(), Eui48Kind::Individual(_)))
        {
            return Err(RxDropReason::Address);
        }
        if control.more_fragments() || header.sequence_control().fragment().get() != 0 {
            return Err(RxDropReason::Fragmented);
        }
        let mut payload = header.body();
        if control.protected() {
            if integrity != Integrity::DecryptedAndVerified {
                return Err(RxDropReason::Integrity);
            }
            let (bytes, rest) = payload
                .split_first_chunk::<{ oer_protocols_ieee80211_wire::ccmp::CCMP_HEADER_LEN }>()
                .ok_or(RxDropReason::Header)?;
            CcmpHeader::parse(*bytes).map_err(|_| RxDropReason::Header)?;
            payload = rest;
        }
        Ok(Self {
            header,
            payload,
            protection: if control.protected() {
                FrameProtection::Protected
            } else {
                FrameProtection::Unprotected
            },
        })
    }
    /// How this MPDU came; the integrity of a protected one is verified.
    pub const fn protection(&self) -> FrameProtection {
        self.protection
    }
    /// Decode LLC/SNAP or prevalidate all A-MSDU subframes before exposing any.
    pub fn msdus(
        &self,
    ) -> Result<
        impl Iterator<Item = Result<MsduParts<'a>, RxDropReason>> + 'a + use<'a>,
        RxDropReason,
    > {
        let frames =
            decapsulate_payload(&self.header, self.payload).map_err(|_| RxDropReason::Payload)?;
        Ok(frames.map(|frame| frame.map_err(|_| RxDropReason::Payload)))
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use oer_protocols_ieee802_wire::{EtherType, Eui48, IndividualAddress};
    use oer_protocols_ieee80211_wire::ccmp::{CcmpKeyId, CcmpPacketNumber};
    use oer_protocols_ieee80211_wire::data::PeerQos;
    use oer_protocols_ieee80211_wire::security::LinkProtection;
    use std::vec::Vec;

    /// Whether a test frame carries an HT Control field.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum HtControl {
        Present,
        Absent,
    }

    fn packet(qos: PeerQos, ht: HtControl, protection: LinkProtection) -> Vec<u8> {
        let qos = qos == PeerQos::Qos;
        let ht = ht == HtControl::Present;
        let protected = protection == LinkProtection::Ccmp;
        let mut frame = std::vec![0; 24];
        let control: u16 = 0x0208
            | if qos { 0x80 } else { 0 }
            | if ht { 0x8000 } else { 0 }
            | if protected { 0x4000 } else { 0 };
        frame[..2].copy_from_slice(&control.to_le_bytes());
        frame[4..10].copy_from_slice(&[2; 6]);
        frame[10..16].copy_from_slice(&[4; 6]);
        frame[16..22].copy_from_slice(&[6; 6]);
        if qos {
            frame.extend_from_slice(&[7, 0]);
        }
        if ht {
            frame.extend_from_slice(&[0; 4]);
        }
        if protected {
            frame.extend_from_slice(
                &CcmpHeader::new(
                    CcmpPacketNumber::new(1).unwrap(),
                    CcmpKeyId::new(0).unwrap(),
                )
                .encode(),
            );
        }
        frame.extend_from_slice(&[0xaa, 0xaa, 3, 0, 0, 0, 0x88, 0x8e, 1, 2, 3]);
        frame
    }
    fn admit<'a>(frame: &'a [u8], integrity: Integrity) -> Result<AdmittedData<'a>, RxDropReason> {
        AdmittedData::admit(
            DecodedHeader::decode(frame).ok_or(RxDropReason::Header)?,
            OwnAddress::new(IndividualAddress::new(Eui48::new([2; 6])).unwrap()),
            Bssid::new(IndividualAddress::new(Eui48::new([4; 6])).unwrap()).unwrap(),
            integrity,
        )
    }
    #[test]
    fn a_downlink_is_the_bss_s_to_this_station_or_to_a_group() {
        let address = |at: usize, octets: [u8; 6]| {
            let mut frame = packet(PeerQos::NonQos, HtControl::Absent, LinkProtection::Open);
            frame[at..at + 6].copy_from_slice(&octets);
            admit(&frame, Integrity::Unverified).err()
        };
        assert_eq!(address(4, [2; 6]), None);
        assert_eq!(address(4, [0xff; 6]), None);
        assert_eq!(address(4, [6; 6]), Some(RxDropReason::Address));
        assert_eq!(address(10, [6; 6]), Some(RxDropReason::Address));
    }

    #[test]
    fn eapol_follows_the_checked_qos_ht_and_ccmp_boundary() {
        for (qos, ht) in [
            (PeerQos::NonQos, HtControl::Absent),
            (PeerQos::Qos, HtControl::Absent),
            (PeerQos::Qos, HtControl::Present),
        ] {
            for protected in [LinkProtection::Open, LinkProtection::Ccmp] {
                let frame = packet(qos, ht, protected);
                if protected == LinkProtection::Ccmp {
                    assert!(matches!(
                        admit(&frame, Integrity::Unverified),
                        Err(RxDropReason::Integrity)
                    ));
                }
                let admitted = admit(&frame, Integrity::DecryptedAndVerified).unwrap();
                let parts = admitted.msdus().unwrap().next().unwrap().unwrap();
                assert_eq!(parts.ether_type, EtherType::new(0x888e));
                assert_eq!(parts.payload, [1, 2, 3]);
            }
        }
    }
    #[test]
    fn ccmp_integrity_does_not_admit_an_llc_aliased_amsdu() {
        let mut frame = packet(PeerQos::Qos, HtControl::Absent, LinkProtection::Ccmp);
        frame.truncate(26 + oer_protocols_ieee80211_wire::ccmp::CCMP_HEADER_LEN);
        frame[24] |= 0x80;
        frame.extend_from_slice(&[
            0xaa, 0xaa, 3, 0, 0, 0, // Ordinary MSDU LLC prefix, forged DA.
            0x08, 0, 0, 0, 0, 0, // Ordinary EtherType plus attacker data.
            0, 10, // Subframe length.
            0xaa, 0xaa, 3, 0, 0, 0, 0x08, 0, 1, 2,
        ]);
        frame.extend_from_slice(&[
            2, 2, 2, 2, 2, 2, // Injected destination.
            6, 6, 6, 6, 6, 6, // Injected source.
            0, 10, 0xaa, 0xaa, 3, 0, 0, 0, 0x08, 0x06, 0xde, 0xad,
        ]);
        let admitted = admit(&frame, Integrity::DecryptedAndVerified).unwrap();
        assert_eq!(admitted.protection(), FrameProtection::Protected);
        assert!(matches!(admitted.msdus(), Err(RxDropReason::Payload)));
    }

    #[test]
    fn only_payload_bearing_data_subtypes_admit_msdus() {
        for subtype in 0..16 {
            for protected in [LinkProtection::Open, LinkProtection::Ccmp] {
                let mut frame = packet(
                    if subtype >= 8 {
                        PeerQos::Qos
                    } else {
                        PeerQos::NonQos
                    },
                    HtControl::Absent,
                    protected,
                );
                frame[0] = 0x08 | (subtype << 4);
                let result = admit(&frame, Integrity::DecryptedAndVerified);
                if matches!(subtype, 0 | 8..=11) {
                    let admitted = result.unwrap();
                    let parts = admitted.msdus().unwrap().next().unwrap().unwrap();
                    assert_eq!(parts.ether_type, EtherType::new(0x888e));
                    assert_eq!(parts.payload, [1, 2, 3]);
                } else {
                    assert!(
                        matches!(result, Err(RxDropReason::FrameKind)),
                        "subtype {subtype}"
                    );
                }
            }
        }
    }
    #[test]
    fn a_short_header_is_refused() {
        let frame = packet(PeerQos::Qos, HtControl::Present, LinkProtection::Ccmp);
        for length in 0..38 {
            assert!(matches!(
                admit(&frame[..length], Integrity::DecryptedAndVerified),
                Err(RxDropReason::Header)
            ));
        }
    }

    /// Admit and demultiplex one input with each integrity verdict.
    fn admit_all(frame: &[u8]) {
        let Some(header) = DecodedHeader::decode(frame) else {
            return;
        };
        for integrity in [Integrity::Unverified, Integrity::DecryptedAndVerified] {
            let Ok(admitted) = AdmittedData::admit(
                header,
                OwnAddress::new(IndividualAddress::new(Eui48::new([2; 6])).unwrap()),
                Bssid::new(IndividualAddress::new(Eui48::new([4; 6])).unwrap()).unwrap(),
                integrity,
            ) else {
                continue;
            };
            let _ = admitted.protection();
            if let Ok(msdus) = admitted.msdus() {
                for msdu in msdus {
                    let _ = msdu.map(|parts| parts.payload.len());
                }
            }
        }
    }

    fn run(count: usize) {
        let mut seeds = Vec::new();
        for (qos, ht) in [
            (PeerQos::NonQos, HtControl::Absent),
            (PeerQos::Qos, HtControl::Absent),
            (PeerQos::Qos, HtControl::Present),
        ] {
            for protected in [LinkProtection::Open, LinkProtection::Ccmp] {
                seeds.push(packet(qos, ht, protected));
            }
        }
        let mut amsdu = packet(PeerQos::Qos, HtControl::Absent, LinkProtection::Ccmp);
        amsdu.truncate(26 + oer_protocols_ieee80211_wire::ccmp::CCMP_HEADER_LEN);
        amsdu[24] |= 0x80;
        amsdu.extend_from_slice(&[2, 2, 2, 2, 2, 2, 6, 6, 6, 6, 6, 6, 0, 10]);
        amsdu.extend_from_slice(&[0xaa, 0xaa, 3, 0, 0, 0, 0x08, 0, 1, 2]);
        amsdu.extend_from_slice(&[2, 2, 2, 2, 2, 2, 6, 6, 6, 6, 6, 6, 0, 10]);
        amsdu.extend_from_slice(&[0xaa, 0xaa, 3, 0, 0, 0, 0x08, 0x06, 0xde, 0xad]);
        seeds.push(amsdu);
        let seeds: Vec<&[u8]> = seeds.iter().map(Vec::as_slice).collect();
        oer_protocols_ieee80211_wire::fuzz::inputs(&seeds, count, 96, admit_all);
    }

    #[test]
    fn admission_never_panics() {
        run(oer_protocols_ieee80211_wire::fuzz::QUICK);
    }

    #[test]
    #[ignore = "the full run"]
    fn admission_never_panics_full() {
        run(oer_protocols_ieee80211_wire::fuzz::FULL);
    }
}
