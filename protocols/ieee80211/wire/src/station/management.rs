//! Station authentication, disconnect, deauthentication and action frame
//! codecs.

use crate::frame::{FrameControlFields, ManagementSubtype};
use crate::management::{AuthenticationAlgorithm, AuthenticationTransaction};
use crate::status::{ReasonCode, StatusCode};
use oer_protocols_ieee802_wire::Eui48;

use super::{
    ACTION_FRAME_CONTROL, CCMP_HEADER_LEN, DEAUTHENTICATION_FRAME_CONTROL,
    OPEN_AUTHENTICATION_FRAME_CONTROL, SequenceNumber, StationFrameError, management_header,
    split_received_management,
};
use crate::address::{Bssid, OwnAddress};

/// An Open System request distinguishes the transmitter from the BSS.
///
/// ```compile_fail,E0308
/// use oer_protocols_ieee80211_wire::station::OpenAuthenticationRequest;
/// fn swapped(request: OpenAuthenticationRequest) -> OpenAuthenticationRequest {
///     OpenAuthenticationRequest {
///         source: request.bssid,
///         bssid: request.source,
///         sequence_number: request.sequence_number,
///     }
/// }
/// ```
///
/// ```
/// use oer_protocols_ieee80211_wire::station::OpenAuthenticationRequest;
/// fn unchanged(request: OpenAuthenticationRequest) -> OpenAuthenticationRequest {
///     OpenAuthenticationRequest {
///         source: request.source,
///         bssid: request.bssid,
///         sequence_number: request.sequence_number,
///     }
/// }
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OpenAuthenticationRequest {
    pub source: OwnAddress,
    pub bssid: Bssid,
    pub sequence_number: SequenceNumber,
}

impl OpenAuthenticationRequest {
    pub fn encode(self, output: &mut [u8]) -> Result<&mut [u8], StationFrameError> {
        let header = management_header(
            OPEN_AUTHENTICATION_FRAME_CONTROL,
            self.bssid.get(),
            self.source.get(),
            self.bssid.get(),
            self.sequence_number,
        );
        crate::encoding::FrameParts([
            header.as_slice(),
            &crate::management::AuthenticationFields::of(
                AuthenticationAlgorithm::OPEN_SYSTEM,
                AuthenticationTransaction::OPEN_REQUEST,
                StatusCode::SUCCESS,
            )
            .to_bytes(),
        ])
        .write(output)
        .map_err(|required| StationFrameError::OutputTooSmall { required })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OpenAuthenticationResponse {
    pub status_code: StatusCode,
}

/// Management transition by which the selected AP ends the STA relationship.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StaDisconnectKind {
    Disassociation,
    Deauthentication,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StaDisconnect {
    pub kind: StaDisconnectKind,
    pub reason_code: ReasonCode,
}

/// Management subtype of a frame this station originates after association.
///
/// An Action frame carries a category-led body; a Deauthentication carries
/// its two-byte reason code. Both are robust under management frame
/// protection except the Action categories the standard exempts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StaManagementSubtype {
    Action,
    Deauthentication,
}

impl StaManagementSubtype {
    const fn frame_control(self) -> FrameControlFields {
        match self {
            Self::Action => ACTION_FRAME_CONTROL,
            Self::Deauthentication => DEAUTHENTICATION_FRAME_CONTROL,
        }
    }
}

/// One unprotected STA-originated management frame.
///
/// BlockAck negotiation sends an Action whose nine-byte body the MAC
/// BlockAck state machine owns; a leaving station sends a Deauthentication
/// with its reason code.
///
/// `SOURCE[PROMOTED_RX_AMPDU]`: reviewed promoted ADDBA response builder,
/// where the same header was constructed around
/// `block_ack::write_successful_addba_response`; the frame-control subtypes
/// are the IEEE 802.11 management subtypes also parsed by `libnet80211.a`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StaManagementFrame<'a> {
    pub subtype: StaManagementSubtype,
    pub source: OwnAddress,
    pub bssid: Bssid,
    pub sequence_number: SequenceNumber,
    pub body: &'a [u8],
}

impl StaManagementFrame<'_> {
    pub fn encode(self, output: &mut [u8]) -> Result<&mut [u8], StationFrameError> {
        let header = management_header(
            self.subtype.frame_control(),
            self.bssid.get(),
            self.source.get(),
            self.bssid.get(),
            self.sequence_number,
        );
        crate::encoding::FrameParts([header.as_slice(), self.body])
            .write(output)
            .map_err(|required| StationFrameError::OutputTooSmall { required })
    }
}

/// One robust STA-originated management frame under the pairwise key of an
/// association that protects its management frames.
///
/// The frame carries the Protected bit and the CCMP header; hardware appends
/// the MIC, as for protected data. The vendor protects a robust management
/// frame through the same `ieee80211_crypto_encap` key selection as data.
///
/// SOURCE(esp32s31): complete pinned `libnet80211[ieee80211_crypto.o]::ieee80211_crypto_encap` and `[ieee80211_crypto_ccmp.o]::ccmp_encap`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StaProtectedManagementFrame<'a> {
    pub subtype: StaManagementSubtype,
    pub source: OwnAddress,
    pub bssid: Bssid,
    pub sequence_number: SequenceNumber,
    pub ccmp_header: [u8; CCMP_HEADER_LEN],
    pub body: &'a [u8],
}

impl StaProtectedManagementFrame<'_> {
    pub fn encode(self, output: &mut [u8]) -> Result<&mut [u8], StationFrameError> {
        let header = management_header(
            self.subtype.frame_control().with_protected(true),
            self.bssid.get(),
            self.source.get(),
            self.bssid.get(),
            self.sequence_number,
        );
        crate::encoding::FrameParts([header.as_slice(), &self.ccmp_header, self.body])
            .write(output)
            .map_err(|required| StationFrameError::OutputTooSmall { required })
    }
}

/// One SAE Authentication frame this station sends: a Commit or a Confirm.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SaeAuthenticationFrame<'a> {
    pub source: OwnAddress,
    pub bssid: Bssid,
    pub sequence_number: SequenceNumber,
    pub transaction: AuthenticationTransaction,
    pub status_code: StatusCode,
    pub body: &'a [u8],
}

impl SaeAuthenticationFrame<'_> {
    pub fn encode(self, output: &mut [u8]) -> Result<&mut [u8], StationFrameError> {
        let header = management_header(
            OPEN_AUTHENTICATION_FRAME_CONTROL,
            self.bssid.get(),
            self.source.get(),
            self.bssid.get(),
            self.sequence_number,
        );
        crate::encoding::FrameParts([
            header.as_slice(),
            &crate::management::AuthenticationFields::of(
                AuthenticationAlgorithm::SAE,
                self.transaction,
                self.status_code,
            )
            .to_bytes(),
            self.body,
        ])
        .write(output)
        .map_err(|required| StationFrameError::OutputTooSmall { required })
    }
}

/// One SAE Authentication frame the selected access point sent this station.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SaeAuthentication<'a> {
    pub transaction: AuthenticationTransaction,
    pub status_code: StatusCode,
    pub body: &'a [u8],
}

/// Parse an SAE Authentication frame addressed to this station and BSSID;
/// `None` for any other frame.
pub fn parse_sae_authentication(
    frame: &[u8],
    local: Eui48,
    bssid: Eui48,
) -> Option<SaeAuthentication<'_>> {
    let (header, fixed, body) = split_received_management(frame)?;
    let fixed = crate::management::AuthenticationFields::from_bytes(fixed);
    let (algorithm, transaction, status_code) =
        (fixed.algorithm(), fixed.transaction(), fixed.status_code());
    if header.frame_control.type_and_subtype()
        != OPEN_AUTHENTICATION_FRAME_CONTROL.type_and_subtype()
        || header.receiver != local
        || header.transmitter != bssid
        || header.bssid != bssid
        || algorithm != AuthenticationAlgorithm::SAE
    {
        return None;
    }
    Some(SaeAuthentication {
        transaction,
        status_code,
        body,
    })
}

/// Parse a response addressed to this station and BSSID.
///
/// `None` means that the frame is valid input but belongs to another
/// management exchange. This lets an RX loop ignore beacons and other peers
/// without treating them as protocol errors.
pub fn parse_open_authentication_response(
    frame: &[u8],
    local: Eui48,
    bssid: Eui48,
) -> Option<OpenAuthenticationResponse> {
    let (header, fixed, _) = split_received_management(frame)?;
    let fixed = crate::management::AuthenticationFields::from_bytes(fixed);
    let (algorithm, transaction, status_code) =
        (fixed.algorithm(), fixed.transaction(), fixed.status_code());
    if header.frame_control.type_and_subtype()
        != OPEN_AUTHENTICATION_FRAME_CONTROL.type_and_subtype()
        || header.receiver != local
        || header.transmitter != bssid
        || header.bssid != bssid
        || algorithm != AuthenticationAlgorithm::OPEN_SYSTEM
        || transaction != AuthenticationTransaction::OPEN_RESPONSE
    {
        return None;
    }
    Some(OpenAuthenticationResponse { status_code })
}

/// Parse a Disassociation or Deauthentication sent by the selected AP.
/// Accept only unfragmented, unprotected management addressed to this station
/// or broadcast. Protected management requires the separate PMF owner and its
/// authenticated body; this parser never interprets a CCMP header as a reason.
///
/// An authentication wait must treat this as a protocol transition rather
/// than an absent response. In particular, an AP may reject the first Open
/// Authentication after a rapid station reset by first clearing its previous
/// relationship with a Deauthentication frame.
///
/// SOURCE(esp32s31): complete
/// `libnet80211[ieee80211_sta.o]::sta_recv_mgmt`: branches `sta_recv_mgmt+0x9bc`
/// (Disassociation) and `sta_recv_mgmt+0x8c6` (Deauthentication) read the reason code at
/// management-body offset zero (`frame + 24`) and immediately call
/// `ieee80211_sta_new_state(g_ic, 0, (reason << 8) | subtype)`.
pub fn parse_sta_disconnect(
    frame: &[u8],
    local: OwnAddress,
    bssid: Bssid,
) -> Option<StaDisconnect> {
    let header = crate::frame::DecodedHeader::decode(frame)?;
    let control = header.control();
    if control.is_data()
        || control.ds() != 0
        || control.protected()
        || control.more_fragments()
        || crate::sequence::SequenceControl::from_bytes(header.sequence_control().to_bytes())
            .fragment()
            .get()
            != 0
        || (header.receiver() != local.get() && header.receiver() != Eui48::BROADCAST)
        || header.transmitter() != bssid.get()
        || header.address3() != bssid.get()
    {
        return None;
    }

    let kind = match control.management_subtype() {
        ManagementSubtype::Disassociation => StaDisconnectKind::Disassociation,
        ManagementSubtype::Deauthentication => StaDisconnectKind::Deauthentication,
        _ => return None,
    };
    let mut reader = oer_portable_values_wire::Reader::new(header.body());
    let reason_code = crate::management::ReasonCodeField::from_bytes(reader.read().ok()?);
    Some(StaDisconnect {
        kind,
        reason_code: reason_code.code(),
    })
}
