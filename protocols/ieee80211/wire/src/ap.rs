//! Allocation-free AP association and power-save frame transforms.
//!
//! These pure transforms form the source-owned AP protocol boundary.
//! Association ownership, deferred
//! queues and wakeups stay with the radio owner.
//! Management decoding splits the fixed header and each fixed body as arrays
//! before accessing fields; variable information elements remain borrowed slices.

use crate::data::{IEEE80211_QOS_DATA_HEADER_LEN, LLC_SNAP_HEADER_LEN, MsduHeader, PeerQos};
use crate::element::ElementId;
use crate::frame::{
    ControlSubtype, FrameControlFields, FrameProtection, FrameType, ManagementSubtype, QosAckPolicy,
};
use crate::management::{
    AidField, AssociationId, TIMEOUT_INTERVAL_ELEMENT_LEN, association_comeback_element,
};
use crate::management::{AuthenticationAlgorithm, AuthenticationTransaction};
use crate::phy::DsssPreamble;
use crate::rates::{RateSelection, SupportedRate as SharedRate, of_rate_elements};
use crate::status::{ReasonCode, StatusCode};
use oer_portable_values_bounded::Length;
use oer_protocols_ieee802_wire::{EtherType, Eui48, IndividualAddress};

use crate::{
    block_ack::{BlockAckAction, parse_block_ack_action},
    ccmp::CCMP_HEADER_LEN,
    channel::{Band, Channel},
    channel_switch::{EXTENDED_CHANNEL_SWITCHING, SupportedOperatingClasses},
    country::BssCountry,
    data::{DataInterfaceRole, plan_data_encapsulation},
    he::{HE_NETWORK_ELEMENTS_LEN, HeCapabilities, HeNetwork, he_capabilities_among},
    ht::{
        HT_CAPABILITY_IE_LEN, HT_OPERATION_IE_LEN, HtPeerCapabilities, ht_capability_ie_for_peer,
        ht_operation_ie, ht_peer_capabilities,
    },
    protection::ApBssProtection,
    qos::WmmUserPriority,
    security::{BssSecurityElements, LinkProtection, overriding::RsnVariant},
    sequence::SequenceNumber,
};

pub mod probe;
pub mod profile;
use profile::Advertisement;

const AP_LEGACY_ASSOCIATION_RESPONSE_BODY_LEN: usize = 51;
pub const AP_ASSOCIATION_RESPONSE_BODY_LEN: usize =
    AP_LEGACY_ASSOCIATION_RESPONSE_BODY_LEN + HT_CAPABILITY_IE_LEN + HT_OPERATION_IE_LEN;
pub const AP_AUTHENTICATION_RESPONSE_LEN: usize = 30;
pub const AP_PEER_DISCONNECT_LEN: usize = MANAGEMENT_HEADER_LEN + 2;
/// No association response is longer: that of one which names a comeback time, repeats the
/// BSS's RSNXE and has its HE, though no one has both the first and the last.
pub const AP_ASSOCIATION_RESPONSE_LEN: usize = 24
    + AP_ASSOCIATION_RESPONSE_BODY_LEN
    + TIMEOUT_INTERVAL_ELEMENT_LEN
    + SupportedOperatingClasses::CAPACITY
    + EXTENDED_CHANNEL_SWITCHING.len()
    + crate::security::RSNXE_CAPACITY
    + HE_NETWORK_ELEMENTS_LEN;

const MANAGEMENT_HEADER_LEN: usize = 24;
/// Octets of an HT Control field behind it.
const HT_CONTROL_LEN: usize = 4;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApPeerDisconnectKind {
    Disassociation,
    Deauthentication,
}

/// One 802.11 data MPDU sent by an AP to its client.
///
/// It carries EAPOL, in the open before the controlled port opens and under the client's key behind it. The
/// frame shape is portable; descriptor metadata and queue selection remain in
/// the chip TX owner.
///
/// Its payload is at most `M` octets, so an array that holds the longest
/// frame is checked at build:
///
/// ```compile_fail,E0080
/// use oer_protocols_ieee80211_wire::ap::ApDataFrame;
/// fn short(frame: ApDataFrame<'_, 64>) {
///     let _length = frame.encode(&mut [0; 105]);
/// }
/// # let _built: fn(ApDataFrame<'_, 64>) = short;
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ApDataFrame<'payload, const M: usize> {
    pub access_point: Eui48,
    pub destination: Eui48,
    pub sequence_number: SequenceNumber,
    /// Its TID, where the client has QoS.
    pub priority: WmmUserPriority,
    /// Whether the client has QoS: such a one is sent QoS Data alone (IEEE Std 802.11-2024,
    /// 10.2.3.2).
    pub qos: PeerQos,
    /// Whether it goes under the client's pairwise key: a CCMP header lies behind its own then, empty, for who
    /// numbers it.
    pub protection: FrameProtection,
    pub ether_type: EtherType,
    /// The place of the payload and its length there.
    pub payload: (&'payload [u8; M], Length<M>),
}

impl<const M: usize> ApDataFrame<'_, M> {
    /// Write the frame: its length.
    pub fn encode<const N: usize>(self, output: &mut [u8; N]) -> Length<N> {
        const {
            match (IEEE80211_QOS_DATA_HEADER_LEN + CCMP_HEADER_LEN + LLC_SNAP_HEADER_LEN)
                .checked_add(M)
            {
                Some(longest) if longest <= N => {}
                _ => panic!("the longest data frame fits its array"),
            }
        }
        let mut plan = plan_data_encapsulation(
            DataInterfaceRole::AccessPoint,
            self.access_point,
            self.access_point,
            MsduHeader {
                destination: self.destination,
                source: self.access_point,
                ether_type: self.ether_type,
            },
            self.priority,
            self.qos,
            QosAckPolicy::Normal,
        );
        let ccmp: &[u8] = match self.protection {
            FrameProtection::Unprotected => &[],
            FrameProtection::Protected => {
                plan.set_protected();
                &[0; CCMP_HEADER_LEN]
            }
        };
        let mut header = plan.header;
        crate::encoding::write_array::<22, _, _>(
            &mut header,
            &self.sequence_number.sequence_control().to_bytes(),
        );
        let (payload, length) = self.payload;
        crate::encoding::FrameParts([
            plan.header_len.prefix(&header),
            ccmp,
            &plan.llc_snap,
            length.prefix(payload),
        ])
        .fit(output)
    }
}

/// One request to this access point. Its `peer` is the frame's transmitter,
/// a nonzero individual address: any other sends no request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApManagementRequest<'a> {
    Probe {
        peer: IndividualAddress,
        ssid: &'a [u8],
    },
    OpenAuthentication {
        peer: IndividualAddress,
    },
    /// An SAE Authentication frame: a Commit (transaction 1) or a Confirm
    /// (transaction 2) with its status and the body after the status.
    SaeAuthentication {
        peer: IndividualAddress,
        transaction: AuthenticationTransaction,
        status: StatusCode,
        body: &'a [u8],
    },
    /// An Association or a Reassociation Request.
    Association {
        peer: IndividualAddress,
        asked: ApAssociationAsked,
        /// How seldom it wakes to listen to beacons, in power save.
        listens: crate::management::ListenInterval,
        security: ApAssociationSecurityObservation<'a>,
        /// The legacy rates that the peer and this AP's advertisement share.
        legacy_rates: oer_portable_values_bounded::Set<SharedRate>,
        /// Complete one-stream HT receive facts supplied by the peer.
        ht_capabilities: Option<HtPeerCapabilities>,
        /// What the peer says of its HE.
        he_capabilities: Option<HeCapabilities>,
        /// The shortest DSSS preamble the peer receives: short when its
        /// Capability Information sets Short Preamble (IEEE Std
        /// 802.11-2024, 9.4.1.4).
        preamble: DsssPreamble,
    },
    Disassociation {
        peer: IndividualAddress,
        reason: ReasonCode,
    },
    Deauthentication {
        peer: IndividualAddress,
        reason: ReasonCode,
    },
    BlockAck {
        peer: IndividualAddress,
        action: BlockAckAction,
    },
    /// The association check of a peer protecting its management frames.
    SaQuery {
        peer: IndividualAddress,
        query: crate::management_protection::SaQuery,
    },
}

/// Which request asked for an association, which its response's subtype
/// repeats (IEEE Std 802.11-2024, 9.3.3.5 to 9.3.3.8).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApAssociationKind {
    Association,
    Reassociation,
}

/// Whether an association request carried WMM's Information element.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WmmInformation {
    Present,
    Absent,
}

impl WmmInformation {
    /// Whether the client's data has QoS framing: only if its request had the
    /// element. Its HT Capabilities change nothing in that: such a client
    /// has no agreement, and is sent single MPDUs.
    ///
    /// SOURCE: Wi-Fi Alliance WMM Specification 1.2.0, 3.1.1 (the procedure at
    /// an access point). The vendor's marks its node so at a request
    /// ([`ApAssociationResponse::write`]).
    pub const fn qos(self) -> crate::data::PeerQos {
        match self {
            Self::Present => crate::data::PeerQos::Qos,
            Self::Absent => crate::data::PeerQos::NonQos,
        }
    }
}

/// What an association request asked that its response follows.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ApAssociationAsked {
    pub kind: ApAssociationKind,
    pub wmm: WmmInformation,
}

/// What an access point answers an association's request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApAssociationAnswer {
    /// The association is accepted under this identifier.
    Accepted(AssociationId),
    Refused(ApAssociationRefusal),
}

/// Why an access point refuses an association's request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApAssociationRefusal {
    /// With this status, which is not success.
    Status(StatusCode),
    /// For now, status 30: the station asks again after this time (IEEE Std
    /// 802.11-2024, 11.3.5.3, and the association comeback time of
    /// 9.4.2.47).
    ComeBack(crate::tsf::ComebackTime),
}

/// Exact on-air security facts from one Association Request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ApAssociationSecurityObservation<'a> {
    /// The request's Capability Information field.
    pub capability: crate::management::CapabilityInformation,
    /// The RSN element (IEEE Std 802.11-2024, 9.4.2.23).
    pub rsn_ie: crate::scan::ElementOccurrence<'a>,
    /// The RSN Extension element (IEEE Std 802.11-2024, 9.4.2.240).
    pub rsnxe: crate::scan::ElementOccurrence<'a>,
    /// The RSN Selection element (Wi-Fi Alliance, WPA3 Specification 4.0, 15.4).
    pub rsn_selection: crate::scan::ElementOccurrence<'a>,
    /// A legacy WPA vendor IE (00:50:f2:01). It is never an acceptable
    /// substitute for RSN and makes a mixed request invalid.
    pub legacy_wpa: crate::scan::ElementPresence,
    /// Whether an IE header or payload was truncated. Absence inferred from
    /// a malformed tail is never an Open-security proof.
    pub information_elements: crate::scan::ElementList,
}

impl ApAssociationSecurityObservation<'_> {
    /// The Privacy subfield of the request's Capability Information.
    pub const fn privacy(&self) -> bool {
        self.capability.privacy()
    }
}

/// Parse requests addressed to this AP, including broadcast probe discovery.
///
/// Beacons, responses, foreign BSS traffic and unsupported authentication
/// algorithms are intentionally ignored rather than being promoted into AP
/// state transitions.
pub fn parse_ap_management_request<'a>(
    profile: &Advertisement,
    frame: &'a [u8],
    access_point: Eui48,
) -> Option<ApManagementRequest<'a>> {
    let mut reader = oer_portable_values_wire::Reader::new(frame);
    let header = reader.array::<MANAGEMENT_HEADER_LEN>().ok()?;
    let [
        fc0,
        fc1,
        _duration0,
        _duration1,
        d0,
        d1,
        d2,
        d3,
        d4,
        d5,
        p0,
        p1,
        p2,
        p3,
        p4,
        p5,
        b0,
        b1,
        b2,
        b3,
        b4,
        b5,
        sc0,
        sc1,
    ] = *header;
    let destination = Eui48::new([d0, d1, d2, d3, d4, d5]);
    let peer = IndividualAddress::for_interface(Eui48::new([p0, p1, p2, p3, p4, p5])).ok()?;
    let bssid = Eui48::new([b0, b1, b2, b3, b4, b5]);
    let frame_control = FrameControlFields::from_bytes([fc0, fc1]);
    if frame_control.kind() != FrameType::Management {
        return None;
    }
    // An HT Control field, which the +HTC bit announces (IEEE Std 802.11-2024, 9.2.4.1.10).
    if frame_control.order() {
        reader.take(HT_CONTROL_LEN).ok()?;
    }
    let body = reader.remaining();
    let subtype = frame_control.management_subtype();
    if subtype == ManagementSubtype::ProbeRequest {
        if (frame_control.version() != 0
            || frame_control.kind() != FrameType::Management
            || frame_control.ds() != 0
            || frame_control.more_fragments()
            || frame_control.protected())
            || crate::sequence::SequenceControl::from_bytes([sc0, sc1])
                .fragment()
                .get()
                != 0
            || (destination != access_point && destination != Eui48::BROADCAST)
            || (bssid != access_point && bssid != Eui48::BROADCAST)
        {
            return None;
        }
        return Some(ApManagementRequest::Probe {
            peer,
            ssid: probe::ssid(body)?,
        });
    }
    if (frame_control.version() != 0
        || frame_control.kind() != FrameType::Management
        || frame_control.ds() != 0)
        || destination != access_point
        || bssid != access_point
    {
        return None;
    }
    // Parsing is not authentication. The caller must verify the pairwise
    // integrity and replay state before acting on a protected request.
    let protected = frame_control.protected();
    if protected
        && !matches!(
            subtype,
            ManagementSubtype::Disassociation
                | ManagementSubtype::Deauthentication
                | ManagementSubtype::Action
        )
    {
        return None;
    }
    let management_body = if protected {
        {
            let mut reader = oer_portable_values_wire::Reader::new(body);
            reader.take(CCMP_HEADER_LEN).ok()?;
            reader.remaining()
        }
    } else {
        body
    };
    match subtype {
        ManagementSubtype::Authentication => {
            let mut reader = oer_portable_values_wire::Reader::new(management_body);
            let fields = crate::management::AuthenticationFields::from_bytes(reader.read().ok()?);
            let body = reader.remaining();
            let algorithm = fields.algorithm();
            let transaction = fields.transaction();
            let status = fields.status_code();
            match algorithm {
                AuthenticationAlgorithm::OPEN_SYSTEM => (transaction
                    == AuthenticationTransaction::OPEN_REQUEST
                    && status == StatusCode::SUCCESS)
                    .then_some(ApManagementRequest::OpenAuthentication { peer }),
                AuthenticationAlgorithm::SAE => Some(ApManagementRequest::SaeAuthentication {
                    peer,
                    transaction,
                    status,
                    body,
                }),
                _ => None,
            }
        }
        ManagementSubtype::AssociationRequest | ManagementSubtype::ReassociationRequest => {
            let kind = if subtype == ManagementSubtype::ReassociationRequest {
                ApAssociationKind::Reassociation
            } else {
                ApAssociationKind::Association
            };
            let mut reader = oer_portable_values_wire::Reader::new(management_body);
            let capabilities =
                crate::management::CapabilityInformation::from_bytes(reader.read().ok()?);
            let listens =
                crate::management::ListenIntervalField::from_bytes(reader.read().ok()?).interval();
            if kind == ApAssociationKind::Reassociation {
                // The access point the client is associated with now, which
                // no decision reads (IEEE Std 802.11-2024, 9.3.3.7).
                let _current: [u8; 6] = reader.read().ok()?;
            }
            let information_elements = reader.remaining();
            let ht_capabilities = ht_peer_capabilities(information_elements);
            let he_capabilities = he_capabilities_among(information_elements);
            let wmm = wmm_information(information_elements);
            let preamble = if capabilities.short_preamble() {
                DsssPreamble::Short
            } else {
                DsssPreamble::Long
            };
            Some(ApManagementRequest::Association {
                peer,
                asked: ApAssociationAsked { kind, wmm },
                listens,
                security: association_security_observation(information_elements, capabilities),
                legacy_rates: shared_legacy_rates(profile, information_elements),
                ht_capabilities,
                he_capabilities,
                preamble,
            })
        }
        ManagementSubtype::Disassociation | ManagementSubtype::Deauthentication => {
            let mut reader = oer_portable_values_wire::Reader::new(management_body);
            let reason = crate::management::ReasonCodeField::from_bytes(reader.read().ok()?).code();
            if subtype == ManagementSubtype::Disassociation {
                Some(ApManagementRequest::Disassociation { peer, reason })
            } else {
                Some(ApManagementRequest::Deauthentication { peer, reason })
            }
        }
        ManagementSubtype::Action => {
            if let Some(query) = crate::management_protection::SaQuery::parse(management_body) {
                Some(ApManagementRequest::SaQuery { peer, query })
            } else {
                Some(ApManagementRequest::BlockAck {
                    peer,
                    action: parse_block_ack_action(management_body)?,
                })
            }
        }
        _ => None,
    }
}

/// Management frames an access point originates after association.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApManagementSubtype {
    Action,
    Disassociation,
    Deauthentication,
}

impl ApManagementSubtype {
    const fn frame_control(self) -> FrameControlFields {
        macro_rules! of {
            ($subtype:ident) => {
                match FrameControlFields::management(ManagementSubtype::$subtype) {
                    Some(fields) => fields,
                    None => panic!("a named management subtype fits its field"),
                }
            };
        }
        const ACTION: FrameControlFields = of!(Action);
        const DISASSOCIATION: FrameControlFields = of!(Disassociation);
        const DEAUTHENTICATION: FrameControlFields = of!(Deauthentication);
        const {
            if ACTION.to_bytes()[0] != 0xd0
                || DISASSOCIATION.to_bytes()[0] != 0xa0
                || DEAUTHENTICATION.to_bytes()[0] != 0xc0
            {
                panic!("a named management subtype has its Frame Control field");
            }
        }
        match self {
            Self::Action => ACTION,
            Self::Disassociation => DISASSOCIATION,
            Self::Deauthentication => DEAUTHENTICATION,
        }
    }
}

/// A pairwise-protected AP management MPDU. The lower MAC encrypts the
/// body and appends the CCMP MIC; it receives an explicit key selector.
///
/// An array that cannot hold the frame does not build:
///
/// ```compile_fail,E0080
/// use oer_protocols_ieee80211_wire::ap::ApProtectedManagementFrame;
/// fn short(frame: ApProtectedManagementFrame<'_, 4>) {
///     let _length = frame.encode(&mut [0; 35]);
/// }
/// # let _built: fn(ApProtectedManagementFrame<'_, 4>) = short;
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ApProtectedManagementFrame<'a, const B: usize> {
    pub subtype: ApManagementSubtype,
    pub access_point: Eui48,
    pub peer: Eui48,
    pub sequence_number: SequenceNumber,
    pub ccmp_header: [u8; CCMP_HEADER_LEN],
    pub body: &'a [u8; B],
}

impl<const B: usize> ApProtectedManagementFrame<'_, B> {
    /// Write the frame, without the MIC: its length.
    pub fn encode<const N: usize>(self, output: &mut [u8; N]) -> Length<N> {
        const {
            match (MANAGEMENT_HEADER_LEN + CCMP_HEADER_LEN).checked_add(B) {
                Some(length) if length <= N => {}
                _ => panic!("the protected management frame fits its array"),
            }
        }
        let header = management_header(
            self.subtype.frame_control().with_protected(true),
            self.access_point,
            self.peer,
            self.sequence_number,
        );
        crate::encoding::FrameParts([header.as_slice(), &self.ccmp_header, self.body]).fit(output)
    }
}

/// Whether `bytes` hold WMM's Information element, which a request carries.
///
/// SOURCE: Wi-Fi Alliance WMM Specification 1.2.0, 2.2.1 (the element's OUI,
/// type and subtype). The vendor's access point reads the same fields
/// ([`ApAssociationResponse::write`]).
fn wmm_information(bytes: &[u8]) -> WmmInformation {
    let mut remaining = oer_portable_values_wire::Reader::new(bytes);
    while let [id, length, ..] = *remaining.remaining() {
        let length = usize::from(length);
        let Some(record) = length
            .checked_add(2)
            .and_then(|record_len| remaining.take(record_len).ok())
        else {
            return WmmInformation::Absent;
        };
        if ElementId::new(id) == ElementId::VENDOR_SPECIFIC
            && length >= 6
            && matches!(record, [_, _, 0x00, 0x50, 0xf2, 0x02, 0x00, ..])
        {
            return WmmInformation::Present;
        }
    }
    WmmInformation::Absent
}

fn association_security_observation(
    bytes: &[u8],
    capability: crate::management::CapabilityInformation,
) -> ApAssociationSecurityObservation<'_> {
    let mut remaining = oer_portable_values_wire::Reader::new(bytes);
    let mut observation = ApAssociationSecurityObservation {
        capability,
        rsn_ie: crate::scan::ElementOccurrence::Absent,
        rsnxe: crate::scan::ElementOccurrence::Absent,
        rsn_selection: crate::scan::ElementOccurrence::Absent,
        legacy_wpa: crate::scan::ElementPresence::Absent,
        information_elements: crate::scan::ElementList::Complete,
    };
    while !remaining.is_empty() {
        let [id, length, ..] = *remaining.remaining() else {
            observation.information_elements = crate::scan::ElementList::Truncated;
            break;
        };
        let length = usize::from(length);
        let Some(record) = length
            .checked_add(2)
            .and_then(|record_len| remaining.take(record_len).ok())
        else {
            observation.information_elements = crate::scan::ElementList::Truncated;
            break;
        };
        let id = ElementId::new(id);
        if id == ElementId::RSN {
            observation.rsn_ie = observation.rsn_ie.and(record);
        }
        if id == ElementId::RSNX {
            observation.rsnxe = observation.rsnxe.and(record);
        }
        if RsnVariant::is_selection(record) {
            observation.rsn_selection = observation.rsn_selection.and(record);
        }
        if id == ElementId::VENDOR_SPECIFIC
            && length >= 4
            && matches!(record, [_, _, 0x00, 0x50, 0xf2, 0x01, ..])
        {
            observation.legacy_wpa = crate::scan::ElementPresence::Present;
        }
    }
    observation
}

/// The rates of the request's elements `bytes` that `profile` has too.
fn shared_legacy_rates(
    profile: &Advertisement,
    bytes: &[u8],
) -> oer_portable_values_bounded::Set<SharedRate> {
    let mut asked = oer_portable_values_bounded::Set::EMPTY;
    let mut remaining = oer_portable_values_wire::Reader::new(bytes);
    while let Ok(&[id, length]) = remaining.array::<2>() {
        let Ok(value) = remaining.take(usize::from(length)) else {
            break;
        };
        if matches!(
            ElementId::new(id),
            ElementId::SUPPORTED_RATES | ElementId::EXTENDED_SUPPORTED_RATES
        ) {
            asked = asked.union(of_rate_elements(value, &[], RateSelection::All));
        }
    }
    asked.intersection(profile.legacy_rates.all())
}

/// Encode the response to one successful or rejected Open System request:
/// its length.
pub fn write_open_authentication_response<const N: usize>(
    output: &mut [u8; N],
    access_point: Eui48,
    peer: Eui48,
    status: StatusCode,
    management_sequence: SequenceNumber,
) -> Length<N> {
    const {
        if N < AP_AUTHENTICATION_RESPONSE_LEN {
            panic!("the Authentication response fits its array");
        }
    }
    let header = management_header(
        AUTHENTICATION_FRAME_CONTROL,
        access_point,
        peer,
        management_sequence,
    );
    crate::encoding::FrameParts([
        header.as_slice(),
        // Open System, the second frame of its exchange.
        &crate::management::AuthenticationFields::of(
            AuthenticationAlgorithm::OPEN_SYSTEM,
            AuthenticationTransaction::OPEN_RESPONSE,
            status,
        )
        .to_bytes(),
    ])
    .fit(output)
}

/// Encode one SAE Authentication frame to `peer`: a Commit or Confirm, or
/// the refusal of one, whose `body`, its place and its length there, follows
/// the status. Its length; an array that cannot hold the longest does not
/// build:
///
/// ```compile_fail,E0080
/// use oer_protocols_ieee80211_wire::{ap, management, sequence, status};
/// use oer_protocols_ieee802_wire::Eui48;
/// fn short(body: (&[u8; 98], oer_portable_values_bounded::Length<98>)) {
///     let _length = ap::write_sae_authentication(
///         &mut [0; 127],
///         Eui48::BROADCAST,
///         Eui48::BROADCAST,
///         management::AuthenticationTransaction::SAE_COMMIT,
///         status::StatusCode::SUCCESS,
///         body,
///         sequence::SequenceNumber::ZERO,
///     );
/// }
/// # let _built: fn((&[u8; 98], oer_portable_values_bounded::Length<98>)) = short;
/// ```
pub fn write_sae_authentication<const N: usize, const B: usize>(
    output: &mut [u8; N],
    access_point: Eui48,
    peer: Eui48,
    transaction: AuthenticationTransaction,
    status: StatusCode,
    body: (&[u8; B], Length<B>),
    management_sequence: SequenceNumber,
) -> Length<N> {
    const {
        match AP_AUTHENTICATION_RESPONSE_LEN.checked_add(B) {
            Some(longest) if longest <= N => {}
            _ => panic!("the longest SAE Authentication frame fits its array"),
        }
    }
    let (body, length) = body;
    let header = management_header(
        AUTHENTICATION_FRAME_CONTROL,
        access_point,
        peer,
        management_sequence,
    );
    crate::encoding::FrameParts([
        header.as_slice(),
        &crate::management::AuthenticationFields::of(
            AuthenticationAlgorithm::SAE,
            transaction,
            status,
        )
        .to_bytes(),
        length.prefix(body),
    ])
    .fit(output)
}

/// What an access point answers one association request.
#[derive(Clone, Copy, Debug)]
pub struct ApAssociationResponse<'a> {
    pub advertisement: &'a Advertisement,
    pub access_point: Eui48,
    pub peer: Eui48,
    pub asked: ApAssociationAsked,
    pub answer: ApAssociationAnswer,
    pub sequence: SequenceNumber,
    pub channel: Channel,
    /// Where the network may be.
    pub country: &'a BssCountry,
    /// The peer's HT capabilities, which bound the ones it is told.
    pub peer_ht: Option<HtPeerCapabilities>,
    /// The HE network, to a peer that asked for the association with HE.
    pub he: Option<&'a HeNetwork>,
    /// The BSS's data protection, which its Privacy bit says.
    pub security: LinkProtection,
    /// The BSS's security elements, whose RSNXE the response repeats.
    pub elements: BssSecurityElements,
    /// The BSS's current ERP and HT protection.
    pub protection: ApBssProtection,
}

impl ApAssociationResponse<'_> {
    /// Write the frame: its length, at most [`AP_ASSOCIATION_RESPONSE_LEN`].
    /// In the 5 GHz band the BSS has no ERP element, and only a refusal for
    /// now carries a comeback time.
    ///
    /// The elements go in the order of their frame's table, the vendor's own,
    /// WMM's, last. The ERP element is in neither table: it goes where the
    /// vendor's access point puts it. WMM's Parameter element answers the
    /// request's Information element: a request without one gets none. The Supported Operating Classes
    /// element is in neither table too, and is asked of the frame all the same (IEEE Std 802.11-2024,
    /// 10.22.3): it goes where the request has it, before the HT ones. A Country element is asked of
    /// the beacon and the Probe Response alone. The Extended Capabilities say that the access point
    /// announces extended channel switches (11.9.1).
    ///
    /// SOURCE: IEEE Std 802.11-2024, 9.3.3.1 (elements go in the order
    /// specified), 9.3.3.6, Table 9-65 (Association Response) and 9.3.3.8,
    /// Table 9-67 (Reassociation Response), which order these elements alike.
    /// SOURCE(esp32s31): `libnet80211[ieee80211_output.o]::ieee80211_assoc_resp_construct`
    /// at esp32-wifi-lib revision `66c5b501748947811e5d6d33f4c70ab3e05944ff`:
    /// it writes the ERP element at `+0x1c0`, after the Extended Supported
    /// Rates (`+0x194`) and before the HT Capabilities (`+0x1fe`) and
    /// Operation (`+0x20a`), and WMM's after them (`+0x2a2`).
    /// SOURCE(esp32s31): Wi-Fi Alliance WMM Specification 1.2.0, 2.2.7 (Association
    /// Response), 2.2.9 (Reassociation Response) and 3.1.1 (the procedure at
    /// an access point). The vendor's does the same: the write at `+0x2a2` is
    /// under bit 1 of the node's flags (`+0x298`), which
    /// `libnet80211[ieee80211_hostap.o]::hostap_recv_mgmt` sets at `+0x1050`
    /// for a request with the element of type 2 and subtype 0 (`+0xdfe` to
    /// `+0xe0c`) and clears at `+0x10c0` for one without.
    pub fn write<const N: usize>(&self, output: &mut [u8; N]) -> Length<N> {
        const {
            if N < AP_ASSOCIATION_RESPONSE_LEN {
                panic!("the longest association response fits its array");
            }
        }
        let header = management_header(
            match self.asked.kind {
                ApAssociationKind::Association => ASSOCIATION_RESPONSE_FRAME_CONTROL,
                ApAssociationKind::Reassociation => REASSOCIATION_RESPONSE_FRAME_CONTROL,
            },
            self.access_point,
            self.peer,
            self.sequence,
        );
        // The AID field: the association ID with both marker bits set, or
        // zero when the association is refused (IEEE Std 802.11-2024,
        // 9.4.1.8).
        let (status, association_id) = match self.answer {
            ApAssociationAnswer::Accepted(id) => (StatusCode::SUCCESS, id.field()),
            ApAssociationAnswer::Refused(refusal) => (
                match refusal {
                    ApAssociationRefusal::Status(status) => status,
                    ApAssociationRefusal::ComeBack(_) => StatusCode::REFUSED_TEMPORARILY,
                },
                AidField::from_bytes([0; 2]),
            ),
        };
        let comeback = match self.answer {
            ApAssociationAnswer::Refused(ApAssociationRefusal::ComeBack(time)) => {
                Some(association_comeback_element(time))
            }
            ApAssociationAnswer::Accepted(_)
            | ApAssociationAnswer::Refused(ApAssociationRefusal::Status(_)) => None,
        };
        let rates = &self.advertisement.legacy_rates;
        let [information] = self.protection.erp_information().to_bytes();
        let erp = [ElementId::ERP.value(), 1, information];
        let wmm = self.advertisement.wmm.element();
        crate::encoding::FrameParts([
            header.as_slice(),
            &self.advertisement.capabilities(self.security).to_bytes(),
            &crate::management::StatusCodeField::of(status).to_bytes(),
            &association_id.to_bytes(),
            &[
                ElementId::SUPPORTED_RATES.value(),
                profile::LegacyRates::SUPPORTED_LEN,
            ],
            &rates.supported(),
            &[
                ElementId::EXTENDED_SUPPORTED_RATES.value(),
                profile::LegacyRates::EXTENDED_LEN,
            ],
            &rates.extended(),
            if self.channel.band() == Band::Ghz2_4 {
                &erp
            } else {
                &[]
            },
            comeback.as_ref().map_or(&[], <[u8; _]>::as_slice),
            SupportedOperatingClasses::of(self.channel, self.country.classes()).as_bytes(),
            &ht_capability_ie_for_peer(self.advertisement.ht, self.channel, self.peer_ht),
            &ht_operation_ie(self.channel, self.protection.ht),
            &EXTENDED_CHANNEL_SWITCHING,
            self.elements.rsnxe(),
            self.he.map_or(&[], |he| he.elements()),
            match self.asked.wmm {
                WmmInformation::Present => wmm.as_slice(),
                WmmInformation::Absent => &[],
            },
        ])
        .fit(output)
    }
}

/// Encode one AP-originated peer teardown frame: its length.
pub fn write_ap_peer_disconnect<const N: usize>(
    output: &mut [u8; N],
    access_point: Eui48,
    peer: Eui48,
    kind: ApPeerDisconnectKind,
    reason: ReasonCode,
    management_sequence: SequenceNumber,
) -> Length<N> {
    const {
        if N < AP_PEER_DISCONNECT_LEN {
            panic!("a teardown frame fits its array");
        }
    }
    let frame_control = match kind {
        ApPeerDisconnectKind::Disassociation => ApManagementSubtype::Disassociation,
        ApPeerDisconnectKind::Deauthentication => ApManagementSubtype::Deauthentication,
    }
    .frame_control();
    let header = management_header(frame_control, access_point, peer, management_sequence);
    crate::encoding::FrameParts([
        header.as_slice(),
        &crate::management::ReasonCodeField::of(reason).to_bytes(),
    ])
    .fit(output)
}

/// Association Response, management subtype 1 (IEEE Std 802.11-2024, 9.2.4.1.3, Table 9-1).
const ASSOCIATION_RESPONSE_FRAME_CONTROL: FrameControlFields =
    FrameControlFields::from_bytes([0x10, 0x00]);
/// Reassociation Response, management subtype 3 (IEEE Std 802.11-2024, 9.2.4.1.3, Table 9-1).
const REASSOCIATION_RESPONSE_FRAME_CONTROL: FrameControlFields =
    FrameControlFields::from_bytes([0x30, 0x00]);
/// Authentication, management subtype 11 (IEEE Std 802.11-2024, 9.2.4.1.3, Table 9-1).
const AUTHENTICATION_FRAME_CONTROL: FrameControlFields =
    FrameControlFields::from_bytes([0xb0, 0x00]);

fn management_header(
    frame_control: FrameControlFields,
    access_point: Eui48,
    peer: Eui48,
    management_sequence: SequenceNumber,
) -> [u8; MANAGEMENT_HEADER_LEN] {
    let mut frame = [0; MANAGEMENT_HEADER_LEN];
    crate::encoding::write_array::<0, _, _>(&mut frame, &frame_control.to_bytes());
    crate::encoding::write_array::<4, _, _>(&mut frame, &peer.octets());
    crate::encoding::write_array::<10, _, _>(&mut frame, &access_point.octets());
    crate::encoding::write_array::<16, _, _>(&mut frame, &access_point.octets());
    crate::encoding::write_array::<22, _, _>(
        &mut frame,
        &management_sequence.sequence_control().to_bytes(),
    );
    frame
}

/// A PS-Poll: a client that sleeps asks for one frame (IEEE Std 802.11-2024,
/// 9.3.1.5).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PsPoll {
    /// Who the client says it is: the AID field stands where other frames
    /// have a duration.
    pub association: AssociationId,
    /// The BSSID it asks.
    pub receiver: Eui48,
    pub transmitter: Eui48,
}

impl PsPoll {
    /// The PS-Poll of `frame`; `None` for any other frame, and for one whose
    /// AID field has not both its marker bits or no identifier.
    pub fn parse(frame: &[u8]) -> Option<Self> {
        let (header, _) = frame.split_first_chunk::<16>()?;
        let [
            f0,
            f1,
            a0,
            a1,
            r0,
            r1,
            r2,
            r3,
            r4,
            r5,
            t0,
            t1,
            t2,
            t3,
            t4,
            t5,
        ] = *header;
        let control = FrameControlFields::from_bytes([f0, f1]);
        let field = AidField::from_bytes([a0, a1]);
        if control.version() != 0
            || control.kind() != FrameType::Control
            || control.control_subtype() != ControlSubtype::PsPoll
            || field.marker().get() != 3
        {
            return None;
        }
        Some(Self {
            association: AssociationId::from_field(field)?,
            receiver: Eui48::new([r0, r1, r2, r3, r4, r5]),
            transmitter: Eui48::new([t0, t1, t2, t3, t4, t5]),
        })
    }
}

#[cfg(test)]
mod fuzz_tests;
#[cfg(test)]
mod tests;
