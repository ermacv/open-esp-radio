//! A data MPDU's prefix, of its link's ends and its interface's protection.

use super::{
    IEEE80211_LEGACY_DATA_HEADER_LEN, IEEE80211_QOS_DATA_HEADER_LEN, LLC_SNAP_HEADER_LEN,
    MsduHeader, PeerQos, RFC1042_LLC_SNAP_PREFIX,
};
use crate::address::{Bssid, OwnAddress};
use crate::ccmp::{CCMP_HEADER_LEN, CcmpHeader};
use crate::frame::{DataDirection, MacHeader, QosAckPolicy, QosControl};
use crate::qos::WmmUserPriority;
use crate::security::LinkProtection;
use crate::sequence::SequenceNumber;
use oer_portable_values_bounded::Length;
use oer_protocols_ieee802_wire::{EtherType, Eui48, IndividualAddress};

/// The prefix of every data MPDU of one link: the MAC header, the CCMP
/// header's room on a protected link and the LLC/SNAP header. It is made
/// of the link's ends and of how its interface's data is protected as a frame is written
/// ([`DataLinkEnds::under`]); [`Self::write_before`] fills in what changes
/// from one MPDU to the next ([`DataHeaderFields`]). A station's written
/// prefix is the one [`StaOpenDataFrame`](crate::station::StaOpenDataFrame)
/// and [`StaProtectedDataFrame`](crate::station::StaProtectedDataFrame)
/// encode with a zero CCMP header, which the backend fills from its key.
///
/// SOURCE: IEEE Std 802.11-2020, 9.3.2.1 (Data frame format: To DS set,
/// Address 1 the BSSID, Address 2 the source, Address 3 the destination;
/// From DS set, Address 1 the destination, Address 2 the BSSID, Address 3
/// the source; Sequence Control, QoS Control carrying the TID), 12.5.3.2
/// (CCMP MPDU format: the eight-octet CCMP header follows the MAC header)
/// and 5.1.4 (RFC 1042 LLC/SNAP encapsulation).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DataHeaderTemplate {
    /// The MAC header with a zero Address 3, Sequence Control and TID.
    header: MacHeader,
    end: LinkEnd,
    protection: LinkProtection,
}

/// Which end of the link sends: it decides what Address 3 names.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum LinkEnd {
    Station,
    AccessPoint,
    /// An access point to its group: Address 1 is each MSDU's destination.
    Group,
}

/// What changes from one data MPDU of a link to the next.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DataHeaderFields {
    /// The MSDU's addresses, of which Address 3 is the one the link's own
    /// do not name, and the EtherType the LLC/SNAP header names.
    pub msdu: MsduHeader,
    /// The Sequence Number of the unfragmented MPDU.
    pub sequence_number: SequenceNumber,
    /// The TID of a QoS data MPDU; unused without QoS.
    pub priority: WmmUserPriority,
}

/// The two ends of a link and whether it has QoS: what its controller knows of its data's headers. How
/// the data is protected is its interface's to say and no controller's, and there is no place for it
/// here:
///
/// ```compile_fail,E0061
/// use oer_protocols_ieee80211_wire::data::{DataLinkEnds, PeerQos};
/// use oer_protocols_ieee80211_wire::security::LinkProtection;
/// use oer_protocols_ieee802_wire::IndividualAddress;
/// fn protected(client: IndividualAddress, bssid: IndividualAddress) -> DataLinkEnds {
///     DataLinkEnds::to_client(client, bssid, PeerQos::Qos, LinkProtection::Ccmp)
/// }
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DataLinkEnds {
    receiver: Eui48,
    transmitter: Eui48,
    end: LinkEnd,
    qos: PeerQos,
}

impl DataLinkEnds {
    /// What a station sends its access point: the association of `source`
    /// with `bssid`, QoS data when the access point negotiated QoS.
    pub const fn to_access_point(source: OwnAddress, bssid: Bssid, peer_qos: PeerQos) -> Self {
        Self {
            receiver: bssid.get(),
            transmitter: source.get(),
            end: LinkEnd::Station,
            qos: peer_qos,
        }
    }

    /// What the access point of `bssid` sends its `client`, QoS data when the
    /// client negotiated QoS.
    pub const fn to_client(
        client: IndividualAddress,
        bssid: IndividualAddress,
        peer_qos: PeerQos,
    ) -> Self {
        Self {
            receiver: client.get(),
            transmitter: bssid.get(),
            end: LinkEnd::AccessPoint,
            qos: peer_qos,
        }
    }

    /// What the access point of `bssid` sends its group: without QoS, as a receiver may have
    /// none, and to the group address that each MSDU names (IEEE Std 802.11-2024, 9.3.2.1).
    ///
    /// DEPARTURE: IEEE Std 802.11-2024, 10.2.3.2, asks for QoS Data where the sender knows that every
    /// station of the BSS has QoS, though it allows this one while a receiver has none. Ours has one
    /// header whoever comes and goes: the frames of a group key go in one order of packet numbers,
    /// which each receiver counts in a lane of the frame's TID or of none, and a header that changed
    /// with the members would part what lies in the port already into two.
    /// The owner's word, 2026-12-26.
    pub const fn to_group(bssid: IndividualAddress) -> Self {
        Self {
            receiver: Eui48::BROADCAST,
            transmitter: bssid.get(),
            end: LinkEnd::Group,
            qos: PeerQos::NonQos,
        }
    }

    /// The template of the link's headers while its data is protected so.
    pub const fn under(self, protection: LinkProtection) -> DataHeaderTemplate {
        let Self {
            receiver,
            transmitter,
            end,
            qos,
        } = self;
        DataHeaderTemplate::of(end, [receiver, transmitter], qos, protection)
    }

    /// Write `ccmp` over the CCMP header of `mpdu`, one of the link's that was written under CCMP:
    /// the MPDU goes under another key and keeps the rest, its Sequence Number
    /// among it.
    pub fn renumber(self, mpdu: &mut [u8], ccmp: CcmpHeader) {
        // The CCMP header lies between the MAC header and LLC/SNAP.
        let at = self
            .under(LinkProtection::Ccmp)
            .prefix_len()
            .get()
            .saturating_sub(CCMP_HEADER_LEN + LLC_SNAP_HEADER_LEN);
        for (place, octet) in mpdu.iter_mut().skip(at).zip(ccmp.encode()) {
            *place = octet;
        }
    }

    /// Whether the peer negotiated QoS: QoS Data with a TID.
    pub const fn peer_qos(&self) -> PeerQos {
        self.qos
    }

    /// The peer the data goes to. Of a group's the broadcast address, though each MPDU has its MSDU's
    /// destination.
    pub const fn receiver(&self) -> Eui48 {
        self.receiver
    }

    /// This end's own address.
    pub const fn transmitter(&self) -> Eui48 {
        self.transmitter
    }
}

impl DataHeaderTemplate {
    const fn of(
        end: LinkEnd,
        [receiver, transmitter]: [Eui48; 2],
        peer_qos: PeerQos,
        protection: LinkProtection,
    ) -> Self {
        let direction = match end {
            LinkEnd::Station => DataDirection::ToDs,
            LinkEnd::AccessPoint | LinkEnd::Group => DataDirection::FromDs,
        };
        let qos = match peer_qos {
            PeerQos::Qos => {
                Some(QosControl::from_bytes([0; 2]).with_ack_policy(QosAckPolicy::Normal.field()))
            }
            PeerQos::NonQos => None,
        };
        Self {
            header: MacHeader::data(direction, receiver, transmitter, qos)
                .with_protected(protection.frame_protection()),
            end,
            protection,
        }
    }

    /// Whether the peer negotiated QoS: QoS Data with a TID.
    pub const fn peer_qos(&self) -> PeerQos {
        if self.header.qos().is_some() {
            PeerQos::Qos
        } else {
            PeerQos::NonQos
        }
    }

    /// How the link's data is protected.
    pub const fn protection(&self) -> LinkProtection {
        self.protection
    }

    /// The longest prefix a template writes: a QoS data header, the CCMP
    /// header and LLC/SNAP.
    pub const MAX_PREFIX_LEN: usize =
        IEEE80211_QOS_DATA_HEADER_LEN + CCMP_HEADER_LEN + LLC_SNAP_HEADER_LEN;

    /// The length of the prefix [`Self::write_before`] writes.
    pub const fn prefix_len(&self) -> Length<{ Self::MAX_PREFIX_LEN }> {
        const LEGACY_OPEN: usize = IEEE80211_LEGACY_DATA_HEADER_LEN + LLC_SNAP_HEADER_LEN;
        const QOS_OPEN: usize = IEEE80211_QOS_DATA_HEADER_LEN + LLC_SNAP_HEADER_LEN;
        const LEGACY_CCMP: usize =
            IEEE80211_LEGACY_DATA_HEADER_LEN + CCMP_HEADER_LEN + LLC_SNAP_HEADER_LEN;
        match (self.peer_qos(), self.protection) {
            (PeerQos::NonQos, LinkProtection::Open) => Length::constant::<LEGACY_OPEN>(),
            (PeerQos::Qos, LinkProtection::Open) => Length::constant::<QOS_OPEN>(),
            (PeerQos::NonQos, LinkProtection::Ccmp) => Length::constant::<LEGACY_CCMP>(),
            (PeerQos::Qos, LinkProtection::Ccmp) => {
                Length::constant::<{ DataHeaderTemplate::MAX_PREFIX_LEN }>()
            }
        }
    }

    /// The MAC header of the MPDU of `fields`.
    fn header(&self, fields: DataHeaderFields) -> MacHeader {
        let (address1, address3) = match self.end {
            LinkEnd::Station => (self.header.address1(), fields.msdu.destination),
            LinkEnd::AccessPoint => (self.header.address1(), fields.msdu.source),
            LinkEnd::Group => (fields.msdu.destination, fields.msdu.source),
        };
        let header = self
            .header
            .with_address1(address1)
            .with_address3(address3)
            .with_sequence_control(fields.sequence_number.sequence_control());
        header.map_qos(|qos| qos.with_tid(fields.priority.tid()))
    }

    /// The prefix's octets: the MAC header, a zero CCMP header on a
    /// protected link (the backend writes the packet number and key ID) and
    /// LLC/SNAP naming `ether_type`; [`Self::prefix_len`] of them.
    fn octets(
        &self,
        header: &MacHeader,
        ether_type: EtherType,
    ) -> impl Iterator<Item = u8> + use<> {
        let ccmp = match self.protection {
            LinkProtection::Open => 0,
            LinkProtection::Ccmp => CCMP_HEADER_LEN,
        };
        header
            .octets()
            .chain(core::iter::repeat_n(0, ccmp))
            .chain(RFC1042_LLC_SNAP_PREFIX)
            .chain(ether_type.octets())
    }

    /// Write the prefix of the MPDU of `fields` flush against the end of
    /// `headroom`, the octets in front of the MPDU's body, and return its
    /// MAC header; the prefix begins [`Self::prefix_len`] octets before the
    /// end. It cannot fail: `headroom` holds the longest prefix, which the
    /// build checks.
    ///
    /// ```compile_fail,E0080
    /// # use oer_protocols_ieee80211_wire::data::{DataHeaderFields, DataHeaderTemplate};
    /// fn short(template: &DataHeaderTemplate, fields: DataHeaderFields) {
    ///     let mut headroom = [0; DataHeaderTemplate::MAX_PREFIX_LEN - 1];
    ///     let _ = template.write_before(fields, &mut headroom);
    /// }
    /// // Instantiated, so its check runs.
    /// let _: fn(&DataHeaderTemplate, DataHeaderFields) = short;
    /// ```
    pub fn write_before<const N: usize>(
        &self,
        fields: DataHeaderFields,
        headroom: &mut [u8; N],
    ) -> MacHeader {
        const {
            if N < Self::MAX_PREFIX_LEN {
                panic!("the headroom holds the longest prefix");
            }
        }
        // The prefix is at most `MAX_PREFIX_LEN`, which `N` holds.
        let at = N.saturating_sub(self.prefix_len().get());
        let header = self.header(fields);
        let octets = self.octets(&header, fields.msdu.ether_type);
        for (place, octet) in headroom.iter_mut().skip(at).zip(octets) {
            *place = octet;
        }
        header
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::station::{StaOpenDataFrame, StaProtectedDataFrame};

    const LOCAL: [u8; 6] = [2, 0, 0, 0, 0, 1];
    const BSSID: [u8; 6] = [2, 0, 0, 0, 0, 2];

    fn source() -> OwnAddress {
        OwnAddress::new(IndividualAddress::new(Eui48::new(LOCAL)).unwrap())
    }

    fn bssid() -> Bssid {
        Bssid::new(IndividualAddress::new(Eui48::new(BSSID)).unwrap()).unwrap()
    }

    fn msdu(destination: Eui48, ether_type: EtherType) -> MsduHeader {
        MsduHeader {
            destination,
            source: Eui48::new(LOCAL),
            ether_type,
        }
    }

    /// A frame to a group goes to the group its MSDU names, from the access point, and names the
    /// MSDU's source (IEEE Std 802.11-2020, 9.3.2.1, Table 9-26).
    #[test]
    fn a_frame_to_a_group_has_its_msdus_destination_for_address_1() {
        let access_point = IndividualAddress::new(Eui48::new(BSSID)).unwrap();
        for (protection, length) in [(LinkProtection::Open, 32), (LinkProtection::Ccmp, 40)] {
            let template = DataLinkEnds::to_group(access_point).under(protection);
            let group = Eui48::new([1, 0, 0x5e, 0, 0, 0xfb]);
            let mut front = [0; DataHeaderTemplate::MAX_PREFIX_LEN];
            let fields = DataHeaderFields {
                msdu: msdu(group, EtherType::IPV4),
                sequence_number: SequenceNumber::ZERO,
                priority: WmmUserPriority::UP0,
            };
            let _ = template.write_before(fields, &mut front);
            assert_eq!(template.prefix_len().get(), length);
            let frame = &front[front.len() - length..];
            let protected = if protection == LinkProtection::Ccmp {
                0x40
            } else {
                0
            };
            assert_eq!(frame[..2], [0x08, 0x02 | protected]);
            assert_eq!(frame[4..10], group.octets());
            assert_eq!(frame[10..16], BSSID);
            assert_eq!(frame[16..22], LOCAL);
        }
    }

    /// The full encode of the same MPDU without payload: the oracle.
    fn encoded(
        peer_qos: PeerQos,
        protection: LinkProtection,
        fields: DataHeaderFields,
        output: &mut [u8],
    ) -> usize {
        match protection {
            LinkProtection::Open => StaOpenDataFrame {
                source: source(),
                bssid: bssid(),
                destination: fields.msdu.destination,
                sequence_number: fields.sequence_number,
                priority: fields.priority,
                peer_qos,
                ether_type: fields.msdu.ether_type,
                payload: &[],
            }
            .encode(output),
            LinkProtection::Ccmp => StaProtectedDataFrame {
                source: source(),
                bssid: bssid(),
                destination: fields.msdu.destination,
                sequence_number: fields.sequence_number,
                user_priority: fields.priority,
                peer_qos,
                ccmp_header: [0; CCMP_HEADER_LEN],
                ether_type: fields.msdu.ether_type,
                payload: &[],
            }
            .encode(output),
        }
        .unwrap()
        .len()
    }

    const MODES: [(PeerQos, LinkProtection); 4] = [
        (PeerQos::NonQos, LinkProtection::Open),
        (PeerQos::Qos, LinkProtection::Open),
        (PeerQos::NonQos, LinkProtection::Ccmp),
        (PeerQos::Qos, LinkProtection::Ccmp),
    ];

    /// An MPDU put under another key differs in its CCMP header alone.
    #[test]
    fn a_renumbered_mpdu_differs_in_its_ccmp_header_alone() {
        use crate::ccmp::{CcmpKeyId, CcmpPacketNumber};
        let ccmp = CcmpHeader::new(
            CcmpPacketNumber::new(0x0605_0403_0201).unwrap(),
            CcmpKeyId::PAIRWISE,
        );
        for (peer_qos, at) in [(PeerQos::NonQos, 24), (PeerQos::Qos, 26)] {
            let before = [0xee; 64];
            let mut mpdu = before;
            DataLinkEnds::to_access_point(source(), bssid(), peer_qos).renumber(&mut mpdu, ccmp);
            assert_eq!(mpdu[at..at + 8], ccmp.encode());
            assert_eq!(mpdu[..at], before[..at]);
            assert_eq!(mpdu[at + 8..], before[at + 8..]);
        }
    }

    #[test]
    fn a_links_ends_are_its_bssid_and_its_source() {
        let ends = DataLinkEnds::to_access_point(source(), bssid(), PeerQos::Qos);
        assert_eq!(ends.receiver(), Eui48::new(BSSID));
        assert_eq!(ends.transmitter(), Eui48::new(LOCAL));
    }

    #[test]
    fn the_template_writes_the_bytes_and_header_of_the_full_encode_in_every_mode() {
        for (peer_qos, protection) in MODES {
            let template =
                DataLinkEnds::to_access_point(source(), bssid(), peer_qos).under(protection);
            for priority in 0..8 {
                for sequence in [0, 1, 42, 2_048, 4_095] {
                    for (destination, ether_type) in [
                        ([2, 0, 0, 0, 0, 3], 0x0800),
                        ([0xff; 6], 0x0806),
                        ([0x33, 0x33, 0, 0, 0, 1], 0x86dd),
                        (BSSID, 0x888e),
                    ] {
                        let fields = DataHeaderFields {
                            msdu: msdu(Eui48::new(destination), EtherType::new(ether_type)),
                            sequence_number: SequenceNumber::new(sequence).unwrap(),
                            priority: WmmUserPriority::new(priority).unwrap(),
                        };
                        let mut expected = [0xee; 64];
                        let length = encoded(peer_qos, protection, fields, &mut expected);
                        let mut written = [0xee; 64];
                        let header = template.write_before(fields, &mut written);
                        assert_eq!(template.prefix_len().get(), length);
                        assert_eq!(written[64 - length..], expected[..length]);
                        assert!(written[..64 - length].iter().all(|octet| *octet == 0xee));
                        // The returned header is the one decoded from the
                        // full encode.
                        assert_eq!(Some(header), MacHeader::decode(&expected[..length]));
                    }
                }
            }
        }
    }

    #[test]
    fn each_write_replaces_the_sequence_tid_and_msdu_fields_of_the_last() {
        for (peer_qos, protection) in MODES {
            let template =
                DataLinkEnds::to_access_point(source(), bssid(), peer_qos).under(protection);
            let first = DataHeaderFields {
                msdu: msdu(Eui48::new([2, 0, 0, 0, 0, 3]), EtherType::new(0x86dd)),
                sequence_number: SequenceNumber::new(4_095).unwrap(),
                priority: WmmUserPriority::UP7,
            };
            let second = DataHeaderFields {
                msdu: msdu(Eui48::new([2, 0, 0, 0, 0, 4]), EtherType::new(0x0800)),
                sequence_number: SequenceNumber::new(1).unwrap(),
                priority: WmmUserPriority::UP2,
            };
            let mut output = [0; 64];
            template.write_before(first, &mut output);
            let header = template.write_before(second, &mut output);
            assert_eq!(header.address3(), Eui48::new([2, 0, 0, 0, 0, 4]));
            assert_eq!(
                SequenceNumber::from_sequence_control(header.sequence_control()),
                SequenceNumber::new(1).unwrap()
            );
            assert_eq!(
                header.qos().map(|qos| qos.tid().get()),
                (peer_qos == PeerQos::Qos).then_some(2)
            );
            assert_eq!(
                header.control().protected(),
                protection == LinkProtection::Ccmp
            );
            let mut expected = [0; 64];
            let length = encoded(peer_qos, protection, second, &mut expected);
            assert_eq!(output[64 - length..], expected[..length]);
        }
    }

    #[test]
    fn a_write_before_puts_the_written_prefix_flush_against_the_body_in_every_mode() {
        for (peer_qos, protection) in MODES {
            let template =
                DataLinkEnds::to_access_point(source(), bssid(), peer_qos).under(protection);
            let length = template.prefix_len().get();
            assert!(length <= DataHeaderTemplate::MAX_PREFIX_LEN);
            let fields = DataHeaderFields {
                msdu: msdu(Eui48::new([2, 0, 0, 0, 0, 3]), EtherType::new(0x0800)),
                sequence_number: SequenceNumber::new(42).unwrap(),
                priority: WmmUserPriority::UP5,
            };
            let mut expected = [0xee; 64];
            encoded(peer_qos, protection, fields, &mut expected);
            let mut headroom = [0xdd; 64];
            let header = template.write_before(fields, &mut headroom);
            assert_eq!(Some(header), MacHeader::decode(&expected[..length]));
            // The octets before the prefix keep what was there.
            assert!(headroom[..64 - length].iter().all(|octet| *octet == 0xdd));
            assert_eq!(headroom[64 - length..], expected[..length]);
            // The shortest headroom the build admits holds every prefix.
            let mut exact = [0xdd; DataHeaderTemplate::MAX_PREFIX_LEN];
            template.write_before(fields, &mut exact);
            let at = DataHeaderTemplate::MAX_PREFIX_LEN - length;
            assert_eq!(exact[at..], expected[..length]);
        }
    }

    /// What an access point sends its client is the encapsulation of the
    /// same MSDU, its addresses the other way round.
    #[test]
    fn an_access_points_template_writes_its_encapsulation() {
        use crate::data::{DataInterfaceRole, plan_data_encapsulation};
        let bssid = IndividualAddress::new(Eui48::new(BSSID)).unwrap();
        let client = IndividualAddress::new(Eui48::new(LOCAL)).unwrap();
        for (peer_qos, protection) in MODES {
            let ends = DataLinkEnds::to_client(client, bssid, peer_qos);
            let template = ends.under(protection);
            assert_eq!(ends.receiver(), client.get());
            assert_eq!(ends.transmitter(), bssid.get());
            for priority in [WmmUserPriority::UP0, WmmUserPriority::UP6] {
                let msdu = MsduHeader {
                    destination: client.get(),
                    source: Eui48::new([2, 0, 0, 0, 0, 7]),
                    ether_type: EtherType::new(0x0800),
                };
                let plan = plan_data_encapsulation(
                    DataInterfaceRole::AccessPoint,
                    bssid.get(),
                    bssid.get(),
                    msdu,
                    priority,
                    peer_qos,
                    QosAckPolicy::Normal,
                );
                let sequence_number = SequenceNumber::new(42).unwrap();
                let mut prefix = [0xee; DataHeaderTemplate::MAX_PREFIX_LEN];
                let header = template.write_before(
                    DataHeaderFields {
                        msdu,
                        sequence_number,
                        priority,
                    },
                    &mut prefix,
                );
                let expected = MacHeader::decode(&plan.header[..plan.header_len.get()])
                    .unwrap()
                    .with_sequence_control(sequence_number.sequence_control())
                    .with_protected(protection.frame_protection());
                assert_eq!(header, expected);
                assert!(prefix.ends_with(&plan.llc_snap));
            }
        }
    }
}
