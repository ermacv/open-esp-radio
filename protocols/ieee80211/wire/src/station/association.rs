//! Station association request construction and response admission.

use super::{
    ASSOCIATION_FIXED_BODY_LEN, ASSOCIATION_REQUEST_FRAME_CONTROL,
    ASSOCIATION_RESPONSE_FRAME_CONTROL, HE_UL_MU_POWER_CAPABILITY_IE_LEN, LinkProtection,
    MANAGEMENT_HEADER_LEN, MAX_SSID_LEN, MAX_SUPPORTED_RATES_LEN, POWER_CAPABILITY_IE_LEN,
    SUPPORTED_RATES_ELEMENT_CAPACITY, ScanRecord, SelectedRsn, SequenceNumber, StationFrameError,
    WmmParameterSet, management_header, parse_wmm_parameter_element, split_received_management,
};
use crate::address::OwnAddress;
use crate::channel_switch::{
    EXTENDED_CHANNEL_SWITCHING, ExtendedCapabilities, OperatingClass, OperatingClassSaid,
    SupportedOperatingClasses,
};
use crate::element::{ElementId, ElementIdExtension};
use crate::ht::{HtPeerCapabilities, ht_peer_capabilities};
use crate::management::AidField;
use crate::station_beacon::HtOperationSaid;
use crate::status::StatusCode;
use oer_portable_values_bounded::Length;
use oer_protocols_ieee802_wire::Eui48;

/// Relative HE UL-MU transmit-power capability for MAC rates 16 through 25.
///
/// The caller supplies calibrated Rust-owned PHY gain-table indices. No ROM
/// function, C ABI callback or vendor global is retained at this boundary.
///
/// SOURCE(esp32s31): complete `libnet80211.a[ieee80211_he.o]::
/// ieee80211_add_ulmu_pwrcap` queries `phy_get_max_pwr` for rates 16..=25,
/// subtracts every rate 17..=25 primary byte from rate 16, then writes the
/// nine differences after Extension ID 60 and two reserved zero bytes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HeUlMuPowerCapability {
    relative_to_rate_16: [u8; 9],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HeUlMuPowerCapabilityError {
    HigherPowerThanRate16 { rate: u8 },
}

impl HeUlMuPowerCapability {
    pub fn from_rate_power_indices(
        rate_16_through_25: [i8; 10],
    ) -> Result<Self, HeUlMuPowerCapabilityError> {
        let base = i16::from(rate_16_through_25[0]);
        let mut relative_to_rate_16 = [0_u8; 9];
        for (rate, (relative, power)) in (17_u8..=25).zip(
            relative_to_rate_16
                .iter_mut()
                .zip(rate_16_through_25[1..].iter().copied()),
        ) {
            let difference = base
                .checked_sub(i16::from(power))
                .ok_or(HeUlMuPowerCapabilityError::HigherPowerThanRate16 { rate })?;
            *relative = u8::try_from(difference)
                .map_err(|_| HeUlMuPowerCapabilityError::HigherPowerThanRate16 { rate })?;
        }
        Ok(Self {
            relative_to_rate_16,
        })
    }

    pub const fn relative_to_rate_16(self) -> [u8; 9] {
        self.relative_to_rate_16
    }

    fn encode(self) -> [u8; HE_UL_MU_POWER_CAPABILITY_IE_LEN] {
        let mut element = [0_u8; HE_UL_MU_POWER_CAPABILITY_IE_LEN];
        element[0] = ElementId::EXTENSION.value();
        element[1] = 12;
        element[2] = ElementIdExtension::UL_MU_POWER_CAPABILITIES.value();
        crate::encoding::write_array::<3, _, _>(&mut element, &self.relative_to_rate_16);
        element
    }
}

/// Minimum and maximum transmit power advertised by an HE STA, in dBm.
///
/// SOURCE(esp32s31): complete `libnet80211.a[ieee80211_he.o]::
/// ieee80211_add_power_cap` writes Element ID 33, the result of
/// `hal_get_tx_min_pwr`, and `hal_get_tx_pwr(16, 1)`. Complete
/// `ieee80211_assoc_req_construct` emits this element immediately after RSN
/// and before Extended Supported Rates whenever the HE cipher path is active.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StaPowerCapability {
    minimum: crate::power::Dbm,
    maximum: crate::power::Dbm,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StaPowerCapabilityError {
    MinimumAboveMaximum,
}

impl StaPowerCapability {
    pub const fn new(
        minimum: crate::power::Dbm,
        maximum: crate::power::Dbm,
    ) -> Result<Self, StaPowerCapabilityError> {
        if minimum.get() > maximum.get() {
            return Err(StaPowerCapabilityError::MinimumAboveMaximum);
        }
        Ok(Self { minimum, maximum })
    }

    pub const fn minimum(self) -> crate::power::Dbm {
        self.minimum
    }

    pub const fn maximum(self) -> crate::power::Dbm {
        self.maximum
    }

    fn encode(self) -> [u8; POWER_CAPABILITY_IE_LEN] {
        [
            ElementId::POWER_CAPABILITY.value(),
            2,
            self.minimum.get().cast_unsigned(),
            self.maximum.get().cast_unsigned(),
        ]
    }
}

/// Complete local capability elements supplied by the hardware/role profile.
///
/// The portable encoder owns peer admission, security selection and IE order.
/// The caller owns which local capabilities can be advertised; this type has
/// no default chip profile and does not derive capabilities from peer claims.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AssociationCapabilities {
    /// The HT Capabilities element of an HT request, for each channel width.
    pub ht: HtCapabilityElements,
    /// The HT Capabilities element an HE request carries beside its HE
    /// Capabilities.
    pub ht_with_he: [u8; 28],
    /// The HE Capabilities element of an HE request.
    pub he: [u8; 24],
    /// What an HE request's Extended Capabilities element says beside the extended channel switch,
    /// which every request says; `None` says that alone.
    pub he_extended: Option<[u8; EXTENDED_CAPABILITIES_LEN]>,
    pub wmm: [u8; 9],
}

/// The Extended Capabilities element of an HE request.
const EXTENDED_CAPABILITIES_LEN: usize = 14;

/// A station's HT Capabilities element for each channel width it requests
/// HT at: the element's Supported Channel Width Set and short guard
/// intervals follow the width (IEEE Std 802.11-2024, 9.4.2.54.2).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HtCapabilityElements {
    /// At 20 MHz.
    pub mhz20: [u8; 28],
    /// At 40 MHz.
    pub mhz40: [u8; 28],
}

/// The PHY elements a request carries, chosen with its access point
/// before the request is built: an HE request carries its power elements
/// by type, and a request of another format carries none.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AssociationPhyElements<'a> {
    /// Non-HT: no HT or HE element.
    NonHt,
    /// HT: its HT Capabilities.
    Ht { ht_capability: &'a [u8; 28] },
    /// HE: the HT Capabilities beside it, its HE Capabilities, the HE Power
    /// Capability and the HE UL-MU power capability.
    He {
        ht_capability: &'a [u8; 28],
        he_capability: &'a [u8; 24],
        power_capability: StaPowerCapability,
        he_ul_mu_power: HeUlMuPowerCapability,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AssociationRequest<'a> {
    pub source: OwnAddress,
    pub access_point: &'a ScanRecord,
    pub sequence_number: SequenceNumber,
    pub listen_interval: crate::management::ListenInterval,
    /// The PHY elements chosen with the access point.
    pub phy: AssociationPhyElements<'a>,
    /// The operating classes of the station, which follows an extended channel switch and says so.
    pub operates: SupportedOperatingClasses,
    /// The security elements this station selected for the access point.
    pub security: &'a SelectedRsn,
}

/// The longest Association Request that [`AssociationRequest::encode`] writes, without its FCS: each
/// element that it may have, at its longest.
pub const ASSOCIATION_REQUEST_CAPACITY: usize = {
    const ELEMENT_HEADER_LEN: usize = 2;
    let AssociationCapabilities {
        ht_with_he,
        he,
        wmm,
        ..
    } = AssociationCapabilities {
        ht: HtCapabilityElements {
            mhz20: [0; 28],
            mhz40: [0; 28],
        },
        ht_with_he: [0; 28],
        he: [0; 24],
        he_extended: None,
        wmm: [0; 9],
    };
    MANAGEMENT_HEADER_LEN
        + ASSOCIATION_FIXED_BODY_LEN
        + ELEMENT_HEADER_LEN
        + MAX_SSID_LEN
        // The rates stand in two elements.
        + ELEMENT_HEADER_LEN
        + ELEMENT_HEADER_LEN
        + MAX_SUPPORTED_RATES_LEN
        + super::SELECTED_SECURITY_IES_CAPACITY
        + super::POWER_CAPABILITY_IE_LEN
        + SupportedOperatingClasses::CAPACITY
        + ht_with_he.len()
        + he.len()
        + super::HE_UL_MU_POWER_CAPABILITY_IE_LEN
        + wmm.len()
        + EXTENDED_CAPABILITIES_LEN
};

impl AssociationRequest<'_> {
    pub fn encode<'o>(
        self,
        output: &'o mut [u8],
        capabilities: &AssociationCapabilities,
    ) -> Result<&'o mut [u8], AssociationRequestError> {
        let ssid = self.access_point.ssid_bytes();
        let ssid_len = Length::<MAX_SSID_LEN>::new(ssid.len())
            .map_err(|_| AssociationRequestError::Frame(StationFrameError::SsidTooLong))?;

        let rates_len = self
            .access_point
            .supported_rates_bytes()
            .len()
            .checked_add(self.access_point.extended_supported_rates_bytes().len())
            .ok_or(AssociationRequestError::Frame(
                StationFrameError::OutputTooSmall {
                    required: usize::MAX,
                },
            ))?;
        if rates_len == 0 {
            return Err(AssociationRequestError::Frame(
                StationFrameError::NoSupportedRates,
            ));
        }
        if rates_len > MAX_SUPPORTED_RATES_LEN {
            return Err(AssociationRequestError::Frame(
                StationFrameError::TooManySupportedRates,
            ));
        }
        let first_rates_len = rates_len.min(SUPPORTED_RATES_ELEMENT_CAPACITY);
        let selected_rsn = self.security;
        let (ht_capability, he_capability, power_capability, he_ul_mu_power) = match self.phy {
            AssociationPhyElements::NonHt => (None, None, None, None),
            AssociationPhyElements::Ht { ht_capability } => (Some(ht_capability), None, None, None),
            AssociationPhyElements::He {
                ht_capability,
                he_capability,
                power_capability,
                he_ul_mu_power,
            } => (
                Some(ht_capability),
                Some(he_capability),
                Some(power_capability),
                Some(he_ul_mu_power),
            ),
        };
        let mut fixed = [0; MANAGEMENT_HEADER_LEN + ASSOCIATION_FIXED_BODY_LEN];
        crate::encoding::write_array::<0, _, _>(
            &mut fixed,
            &management_header(
                ASSOCIATION_REQUEST_FRAME_CONTROL,
                self.access_point.bssid.get(),
                self.source.get(),
                self.access_point.bssid.get(),
                self.sequence_number,
            ),
        );
        // Privacy comes from the selected security mode, not an untrusted
        // scan record, even if that record bypassed candidate admission.
        let advertised = self.access_point.capability_info;
        let capability = crate::management::CapabilityInformation::from_bytes([0; 2])
            .with_ess(true)
            .with_short_preamble(advertised.short_preamble())
            .with_short_slot(advertised.short_slot())
            .with_privacy(matches!(
                self.security.security().link_protection(),
                LinkProtection::Ccmp
            ));
        crate::encoding::write_array::<24, _, _>(&mut fixed, &capability.to_bytes());
        crate::encoding::write_array::<26, _, _>(
            &mut fixed,
            &crate::management::ListenIntervalField::of(self.listen_interval).to_bytes(),
        );
        let mut rates = [0; MAX_SUPPORTED_RATES_LEN];
        let rates = rates
            .get_mut(..rates_len)
            .ok_or(AssociationRequestError::Frame(
                StationFrameError::TooManySupportedRates,
            ))?;
        copy_rates(self.access_point, rates);
        let mut reader = oer_portable_values_wire::Reader::new(rates);
        let first_rates = reader.take(first_rates_len).map_err(|_| {
            AssociationRequestError::Frame(StationFrameError::TooManySupportedRates)
        })?;
        let extended_rates = reader.remaining();
        let too_many = AssociationRequestError::Frame(StationFrameError::TooManySupportedRates);
        let first_rates_len = Length::<SUPPORTED_RATES_ELEMENT_CAPACITY>::new(first_rates.len())
            .map_err(|_| too_many)?;
        let extended_rates_len =
            Length::<MAX_SUPPORTED_RATES_LEN>::new(extended_rates.len()).map_err(|_| too_many)?;
        let extended_header = [
            ElementId::EXTENDED_SUPPORTED_RATES.value(),
            extended_rates_len.to_u8(),
        ];
        let power_capability = power_capability.map(|value| value.encode());
        let he_ul_mu_power = he_ul_mu_power.map(|value| value.encode());
        // Where an HE request has its Extended Capabilities, behind the WMM element, is the vendor's
        // place for it; every other request has them in the standard's, before it
        // (IEEE Std 802.11-2024, Table 9-64).
        let extended = capabilities
            .he_extended
            .map(with_extended_channel_switching);
        let (before_wmm, behind_wmm): (&[u8], &[u8]) = match (he_capability, &extended) {
            (None, _) => (&EXTENDED_CHANNEL_SWITCHING, &[]),
            (Some(_), None) => (&[], &EXTENDED_CHANNEL_SWITCHING),
            (Some(_), Some(extended)) => (&[], extended),
        };
        // SOURCE(esp32s31): complete `libnet80211.a[ieee80211_output.o]::
        // ieee80211_assoc_req_construct` appends Extended Supported Rates
        // only after the selected RSN and the HE Power Capability.
        crate::encoding::FrameParts([
            fixed.as_slice(),
            &[ElementId::SSID.value(), ssid_len.to_u8()],
            ssid,
            &[ElementId::SUPPORTED_RATES.value(), first_rates_len.to_u8()],
            first_rates,
            selected_rsn.as_bytes(),
            power_capability
                .as_ref()
                .map_or(&[], |value| value.as_slice()),
            if extended_rates.is_empty() {
                &[]
            } else {
                &extended_header
            },
            extended_rates,
            self.operates.as_bytes(),
            ht_capability.map_or(&[], |value| value.as_slice()),
            he_capability.map_or(&[], |value| value.as_slice()),
            he_ul_mu_power
                .as_ref()
                .map_or(&[], |value| value.as_slice()),
            before_wmm,
            if ht_capability.is_some() {
                &capabilities.wmm
            } else {
                &[]
            },
            behind_wmm,
        ])
        .write(output)
        .map_err(|required| {
            AssociationRequestError::Frame(StationFrameError::OutputTooSmall { required })
        })
    }
}

/// `element`, which says too that the station follows an extended channel switch.
fn with_extended_channel_switching(
    mut element: [u8; EXTENDED_CAPABILITIES_LEN],
) -> [u8; EXTENDED_CAPABILITIES_LEN] {
    let [_, _, first, ..] = &mut element;
    [*first] = ExtendedCapabilities::from_bytes([*first])
        .with_extended_channel_switching(true)
        .to_bytes();
    element
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AssociationRequestError {
    Frame(StationFrameError),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AssociationResponse {
    pub capability_info: crate::management::CapabilityInformation,
    pub status_code: StatusCode,
    pub association_id: AidField,
    /// What its HT Capabilities element says of the access point; none without an element that names
    /// a one-stream MCS.
    pub ht_peer: Option<HtPeerCapabilities>,
    pub ht_operation: HtOperationSaid,
    pub class: OperatingClassSaid,
    /// The response's HE Capabilities and HE Operation elements.
    pub he: ResponseHeElements,
    /// A WMM vendor element (OUI 00:50:f2, type 2) of at least six octets.
    pub wmm_element: crate::scan::ElementPresence,
    pub wmm_parameters: Option<WmmParameterSet>,
    /// Association comeback time from a Timeout Interval element of type 3;
    /// an access point that refuses a protected association temporarily
    /// (status 30) names it.
    pub association_comeback: Option<crate::tsf::ComebackTime>,
}

impl AssociationResponse {
    /// Whether the access point accepted the WMM/QoS data path: a WMM
    /// element, or HT or HE Capabilities, as an AP that returned HT
    /// Capabilities accepted it even if a bounded RX prefix omitted a later
    /// vendor WMM element.
    pub fn wmm(&self) -> bool {
        self.wmm_element == crate::scan::ElementPresence::Present
            || self.ht_peer.is_some()
            || !self.he.capability().is_empty()
    }
}

/// The HE Capabilities and HE Operation elements of an Association
/// Response, as received: each empty when the response carries none.
///
/// An element longer than the response keeps, or a second element of either
/// kind, makes the pair unusable ([`Self::unusable`]); the bytes kept are
/// then not the access point's whole statement.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ResponseHeElements {
    capability: [u8; crate::scan::HE_CAPABILITY_IE_CAPACITY],
    capability_len: oer_portable_values_bounded::Length<{ crate::scan::HE_CAPABILITY_IE_CAPACITY }>,
    operation: [u8; crate::scan::HE_OPERATION_IE_CAPACITY],
    operation_len: oer_portable_values_bounded::Length<{ crate::scan::HE_OPERATION_IE_CAPACITY }>,
    unusable: bool,
}

impl ResponseHeElements {
    /// A response without HE elements.
    pub const NONE: Self = Self {
        capability: [0; crate::scan::HE_CAPABILITY_IE_CAPACITY],
        capability_len: oer_portable_values_bounded::Length::ZERO,
        operation: [0; crate::scan::HE_OPERATION_IE_CAPACITY],
        operation_len: oer_portable_values_bounded::Length::ZERO,
        unusable: false,
    };

    /// The complete elements `capability` and `operation`, each empty for
    /// its absence; `None` when one does not fit.
    pub fn new(capability: &[u8], operation: &[u8]) -> Option<Self> {
        let mut elements = Self::NONE;
        elements.capability_len = crate::scan::store_value(&mut elements.capability, capability)?;
        elements.operation_len = crate::scan::store_value(&mut elements.operation, operation)?;
        Some(elements)
    }

    /// The complete HE Capabilities element; empty without one.
    pub fn capability(&self) -> &[u8] {
        self.capability_len.prefix(&self.capability)
    }

    /// The complete HE Operation element; empty without one.
    pub fn operation(&self) -> &[u8] {
        self.operation_len.prefix(&self.operation)
    }

    /// Whether either element was too long to keep or repeated.
    pub const fn unusable(&self) -> bool {
        self.unusable
    }

    /// Keep `element` (header included), the response's HE Capabilities or
    /// HE Operation by its Element ID Extension; mark the pair unusable for
    /// a repeated element or one that does not fit.
    fn record(&mut self, element: &[u8]) {
        let kept = match ElementIdExtension::read(element) {
            Some(ElementIdExtension::HE_CAPABILITIES) if self.capability().is_empty() => {
                crate::scan::store_value(&mut self.capability, element)
                    .map(|length| self.capability_len = length)
            }
            Some(ElementIdExtension::HE_OPERATION) if self.operation().is_empty() => {
                crate::scan::store_value(&mut self.operation, element)
                    .map(|length| self.operation_len = length)
            }
            Some(ElementIdExtension::HE_CAPABILITIES | ElementIdExtension::HE_OPERATION) => None,
            _ => Some(()),
        };
        if kept.is_none() {
            self.unusable = true;
        }
    }
}

impl AssociationResponse {
    /// Match the AP's successful response to the exact security mode selected
    /// from scan admission. There is no fallback between Open and WPA2.
    pub const fn matches_security(self, security: LinkProtection) -> bool {
        let privacy = self.capability_info.privacy();
        match security {
            LinkProtection::Open => !privacy,
            LinkProtection::Ccmp => privacy,
        }
    }
}

pub fn parse_association_response(
    frame: &[u8],
    local: Eui48,
    bssid: Eui48,
) -> Option<AssociationResponse> {
    let (header, [c0, c1, s0, s1, a0, a1], information_elements) =
        split_received_management(frame)?;
    let capability_info = crate::management::CapabilityInformation::from_bytes([c0, c1]);
    let status_code = crate::management::StatusCodeField::from_bytes([s0, s1]).code();
    let association_id = AidField::from_bytes([a0, a1]);
    if header.frame_control.type_and_subtype()
        != ASSOCIATION_RESPONSE_FRAME_CONTROL.type_and_subtype()
        || header.receiver != local
        || header.transmitter != bssid
        || header.bssid != bssid
    {
        return None;
    }

    let mut ht_peer = None;
    let mut ht_operation = HtOperationSaid::Nothing;
    let mut class = OperatingClassSaid::Nothing;
    let mut he = ResponseHeElements::NONE;
    let mut wmm_element = crate::scan::ElementPresence::Absent;
    let mut wmm_parameters = None;
    let mut association_comeback = None;
    let mut remaining = information_elements;
    while let [id, length, ..] = *remaining {
        let length = usize::from(length);
        let mut reader = oer_portable_values_wire::Reader::new(remaining);
        let element = reader.take(length.checked_add(2)?).ok()?;
        let tail = reader.remaining();
        let id = ElementId::new(id);
        match (id, element) {
            (ElementId::HT_CAPABILITIES, _) => ht_peer = ht_peer_capabilities(element).or(ht_peer),
            (ElementId::HT_OPERATION, [_, 22, _, first, second, ..]) => {
                ht_operation = HtOperationSaid::of(*first, *second);
            }
            (ElementId::SUPPORTED_OPERATING_CLASSES, [_, _, current, ..]) => {
                class = OperatingClassSaid::Operates(OperatingClass::new(*current));
            }
            _ => {}
        }
        he.record(element);
        let is_wmm = id == ElementId::VENDOR_SPECIFIC
            && length >= 6
            && matches!(element, [_, _, 0x00, 0x50, 0xf2, 0x02, ..]);
        if is_wmm {
            wmm_element = crate::scan::ElementPresence::Present;
            wmm_parameters = parse_wmm_parameter_element(element).or(wmm_parameters);
        }
        if id == ElementId::TIMEOUT_INTERVAL
            && let [
                _,
                _,
                crate::management::TIMEOUT_INTERVAL_ASSOCIATION_COMEBACK,
                a,
                b,
                c,
                d,
                ..,
            ] = *element
        {
            let comeback =
                crate::management::TimeoutIntervalValue::from_bytes([a, b, c, d]).value();
            association_comeback =
                (comeback != 0).then_some(crate::tsf::ComebackTime::new(comeback));
        }
        remaining = tail;
    }

    Some(AssociationResponse {
        capability_info,
        status_code,
        association_id,
        ht_peer,
        ht_operation,
        class,
        he,
        wmm_element,
        wmm_parameters,
        association_comeback,
    })
}

fn copy_rates(access_point: &ScanRecord, output: &mut [u8]) {
    let rates = access_point
        .supported_rates_bytes()
        .iter()
        .chain(access_point.extended_supported_rates_bytes());
    for (destination, &rate) in output.iter_mut().zip(rates) {
        *destination = rate;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// IEEE Std 802.11-2024, 9.4.2.13 (Power Capability element): both
    /// powers are signed, in dBm.
    #[test]
    fn a_power_capability_carries_both_powers_in_two_s_complement() {
        let capability =
            StaPowerCapability::new(crate::power::Dbm::new(-2), crate::power::Dbm::new(20))
                .unwrap();
        assert_eq!(capability.encode(), [33, 2, 0xfe, 20]);
    }

    #[test]
    fn a_ul_mu_power_capability_is_its_extension_element() {
        let capability = HeUlMuPowerCapability::from_rate_power_indices([
            20, 19, 18, 17, 16, 15, 14, 13, 12, 11,
        ])
        .unwrap();
        assert_eq!(
            capability.encode(),
            [255, 12, 60, 1, 2, 3, 4, 5, 6, 7, 8, 9, 0, 0][..HE_UL_MU_POWER_CAPABILITY_IE_LEN]
        );
    }

    /// An HE element is kept once; a second of its kind makes the pair
    /// unusable, and another extension changes nothing.
    #[test]
    fn an_he_element_is_kept_once() {
        let capability = [255, 3, 35, 1, 2];
        let operation = [255, 3, 36, 3, 4];
        let mut he = ResponseHeElements::NONE;
        he.record(&[255, 3, 37, 5, 6]);
        he.record(&[254, 3, 35, 5, 6]);
        assert_eq!(he, ResponseHeElements::NONE);
        he.record(&capability);
        assert_eq!(
            (he.capability(), he.operation()),
            (&capability[..], &[][..])
        );
        he.record(&operation);
        assert_eq!(
            (he.capability(), he.operation()),
            (&capability[..], &operation[..])
        );
        assert!(!he.unusable());
        for again in [[255, 3, 35, 7, 8], [255, 3, 36, 7, 8]] {
            let mut repeated = he;
            repeated.record(&again);
            assert!(repeated.unusable());
            assert_eq!(
                (repeated.capability(), repeated.operation()),
                (&capability[..], &operation[..])
            );
        }
    }

    /// HT is an element of its identifier and length; WMM a vendor element
    /// of at least six octets with its OUI and type.
    #[test]
    fn ht_and_wmm_are_elements_of_their_identifier_and_length() {
        use crate::scan::ElementPresence::{Absent, Present};
        let local = [2, 0, 0, 0, 0, 2];
        let bssid = [2, 0, 0, 0, 0, 1];
        let mut ht = [0_u8; 28];
        ht[..6].copy_from_slice(&[45, 26, 0, 0, 0, 0xff]);
        let mut no_mcs = ht;
        no_mcs[5] = 0;
        let mut other = ht;
        other[0] = 46;
        for (element, ht_present, wmm_present) in [
            (&ht[..], true, Absent),
            (&other[..], false, Absent),
            (&no_mcs[..], false, Absent),
            (&[45, 1, 0], false, Absent),
            (&[221, 6, 0, 0x50, 0xf2, 2, 0, 1], false, Present),
            (&[221, 5, 0, 0x50, 0xf2, 2, 0], false, Absent),
            (&[220, 6, 0, 0x50, 0xf2, 2, 0, 1], false, Absent),
            (&[221, 6, 0, 0x50, 0xf3, 2, 0, 1], false, Absent),
        ] {
            let mut frame = std::vec![0_u8; 30];
            frame[..2].copy_from_slice(&ASSOCIATION_RESPONSE_FRAME_CONTROL.to_bytes());
            frame[4..10].copy_from_slice(&local);
            frame[10..16].copy_from_slice(&bssid);
            frame[16..22].copy_from_slice(&bssid);
            frame.extend_from_slice(element);
            let response =
                parse_association_response(&frame, Eui48::new(local), Eui48::new(bssid)).unwrap();
            assert_eq!(response.ht_peer.is_some(), ht_present, "{element:?}");
            assert_eq!(response.wmm_element, wmm_present, "{element:?}");
        }
    }
}
