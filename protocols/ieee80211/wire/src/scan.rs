//! Allocation-free scan records and management-frame parsing.
//!
//! A record describes one decoded beacon or probe response. Observation
//! retention and candidate selection belong to the station core; this module
//! only parses and stores bounded fields from one management frame.
//!
//! Received bytes reach this module; nothing here panics on them.

use crate::address::Bssid;
use crate::channel::{Band, Channel, ChannelError, ChannelWidth};
use crate::element::{Element, ElementId, ElementIdExtension, Elements};
use crate::ht::{
    HT_CAPABILITY_IE_LEN, HT_OPERATION_IE_LEN, HtPeerCapabilities, ht_peer_capabilities,
};
use crate::management::{BeaconIntervalField, CapabilityInformation};
use crate::multiple_bssid::{BssidSet, BssidSetSize, MultipleBssid, NamedBss, Profile};
use crate::network_power::NetworkPower;
use crate::protection::{ErpElements, ErpElementsError};
use crate::tsf::BeaconInterval;
use oer_protocols_ieee802_wire::IndividualAddress;

pub const RSN_IE_CAPACITY: usize = 64;
pub const RSNXE_CAPACITY: usize = 16;
pub const EXTENDED_RATES_CAPACITY: usize = 16;
pub const HE_CAPABILITY_IE_CAPACITY: usize = 64;
pub const HE_OPERATION_IE_CAPACITY: usize = 32;
pub const WMM_IE_CAPACITY: usize = 26;

/// Recover the Default PE Duration advertised in an HE Operation IE.
///
/// A stored extension IE includes `[element_id, length, extension_id]`
/// before its payload, so HE Operation Parameters byte zero is byte three.
/// The field is its low three bits. This layout and its direct use by the
/// ESP32-S31 MAC are independently confirmed by complete
/// `libnet80211.a[ieee80211_he.o]::ieee80211_parse_heopr` and
/// `libpp.a[hal_mac_ctl.o]::hal_he_set_default_pe`.
pub fn he_default_packet_extension_duration(
    he_operation_ie: &[u8],
) -> Option<crate::he::DefaultPeDuration> {
    match *he_operation_ie {
        [_, _, _, parameters, ..] if named_he_operation(he_operation_ie) => {
            Some(crate::he::HeOperationFields::from_bytes([parameters, 0, 0, 0, 0, 0]).default_pe())
        }
        _ => None,
    }
}

fn named_he_operation(element: &[u8]) -> bool {
    ElementIdExtension::read(element) == Some(ElementIdExtension::HE_OPERATION)
}

/// Recover the peer's HE Operation `ER-SU-Disable` bit.
///
/// Complete
/// `libnet80211.a[ieee80211_he.o]::ieee80211_parse_heopr`
/// logs complete-IE byte five bit zero as `ER-SU-Disable`, stores it at
/// peer-state bit 10 and passes it unchanged to `hal_he_set_ersu`.
pub fn he_extended_range_single_user_disabled(he_operation_ie: &[u8]) -> Option<bool> {
    match *he_operation_ie {
        [_, _, _, _, _, parameters, ..] if named_he_operation(he_operation_ie) => Some(
            crate::he::HeOperationFields::from_bytes([0, 0, parameters, 0, 0, 0]).er_su_disabled(),
        ),
        _ => None,
    }
}

/// Whether a frame's information elements were read to their end, or one
/// was cut short by the frame or by the buffer that keeps it. Absence of an
/// element after a cut is no proof that the frame lacks it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ElementList {
    Complete,
    Truncated,
}

/// Whether a frame carries an information element.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ElementPresence {
    Absent,
    Present,
}

/// How often a frame carries an element it may carry once: not at all,
/// once with its record (header and value), or more than once.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ElementOccurrence<'a> {
    Absent,
    Once(&'a [u8]),
    Repeated,
}

impl<'a> ElementOccurrence<'a> {
    /// The occurrence after one more copy, `record`.
    #[must_use]
    pub const fn and(self, record: &'a [u8]) -> Self {
        match self {
            Self::Absent => Self::Once(record),
            Self::Once(_) | Self::Repeated => Self::Repeated,
        }
    }
}

/// A value offered to a [`ScanRecord`] setter that its buffer cannot hold.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScanRecordError {
    /// The value has `length` bytes; the record holds at most `capacity`.
    TooLong { length: usize, capacity: usize },
}

/// What a record holds of one element or value: its octets and how many they are, nought for its absence.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Stored<const N: usize> {
    octets: [u8; N],
    length: oer_portable_values_bounded::Length<N>,
}

impl<const N: usize> Stored<N> {
    /// Nothing. A function and no constant: a record is cleared where it is made, and not copied from one that lies in the
    /// constant memory.
    const fn nothing() -> Self {
        Self {
            octets: [0; N],
            length: oer_portable_values_bounded::Length::ZERO,
        }
    }

    fn bytes(&self) -> &[u8] {
        self.length.prefix(&self.octets)
    }

    /// Replace what it holds by `value` and zero the rest, or refuse a value that is too long and change
    /// nothing.
    fn replace(&mut self, value: &[u8]) -> Result<(), ScanRecordError> {
        let too_long = ScanRecordError::TooLong {
            length: value.len(),
            capacity: N,
        };
        let length = oer_portable_values_bounded::Length::new(value.len()).map_err(|_| too_long)?;
        self.octets.fill(0);
        oer_portable_values_wire::Writer::new(length.prefix_mut(&mut self.octets))
            .write(value)
            .map_err(|_| too_long)?;
        self.length = length;
        Ok(())
    }

    /// Replace the element that it holds by one of `id` that says `said`, or refuse one that is too long and
    /// change nothing.
    fn say(&mut self, id: ElementId, said: &[u8]) -> Result<(), ScanRecordError> {
        let too_long = ScanRecordError::TooLong {
            length: said.len().saturating_add(2),
            capacity: N,
        };
        let octets = u8::try_from(said.len()).map_err(|_| too_long)?;
        let mut element = [0; N];
        let length = store_element(&mut element, [id.value(), octets], said).ok_or(too_long)?;
        (self.octets, self.length) = (element, length);
        Ok(())
    }
}

/// The RSN element of a record, kept while another one is tried in its place.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KeptRsn(Stored<RSN_IE_CAPACITY>);

/// What a join reads of the record of its access point: the scan's table goes on without it. The network's
/// name is the profile's, and the HT and HE Capabilities were read as the format was negotiated.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct JoinRecord {
    pub network: NamedBss,
    pub capability_info: crate::management::CapabilityInformation,
    pub beacon_interval: BeaconInterval,
    pub power: NetworkPower,
    supported_rates: Stored<8>,
    extended_supported_rates: Stored<EXTENDED_RATES_CAPACITY>,
    /// How the BSS operates by its HT Operation element.
    pub ht_operation: crate::station_beacon::HtOperationSaid,
    he_operation_ie: Stored<HE_OPERATION_IE_CAPACITY>,
    wmm_ie: Stored<WMM_IE_CAPACITY>,
    rsn_ie: Stored<RSN_IE_CAPACITY>,
    rsnxe: Stored<RSNXE_CAPACITY>,
}

impl JoinRecord {
    /// Of the access point that `record` is of.
    pub fn of(record: &ScanRecord) -> Self {
        Self {
            network: record.network(),
            capability_info: record.capability_info,
            beacon_interval: record.beacon_interval,
            power: record.power,
            supported_rates: record.supported_rates,
            extended_supported_rates: record.extended_supported_rates,
            ht_operation: record.ht_operation(),
            he_operation_ie: record.he_operation_ie,
            wmm_ie: record.wmm_ie,
            rsn_ie: record.rsn_ie,
            rsnxe: record.rsnxe,
        }
    }

    /// The network's own BSSID.
    pub const fn bssid(&self) -> Bssid {
        self.network.bssid()
    }

    pub fn supported_rates_bytes(&self) -> &[u8] {
        self.supported_rates.bytes()
    }

    pub fn extended_supported_rates_bytes(&self) -> &[u8] {
        self.extended_supported_rates.bytes()
    }

    pub fn he_operation_ie_bytes(&self) -> &[u8] {
        self.he_operation_ie.bytes()
    }

    pub fn wmm_ie_bytes(&self) -> &[u8] {
        self.wmm_ie.bytes()
    }

    pub fn wmm_parameters(&self) -> Option<crate::extensions::wmm::WmmParameterSet> {
        crate::extensions::wmm::parse_wmm_parameter_element(self.wmm_ie_bytes())
    }

    pub fn rsn_ie_bytes(&self) -> &[u8] {
        self.rsn_ie.bytes()
    }

    pub fn rsnxe_bytes(&self) -> &[u8] {
        self.rsnxe.bytes()
    }
}

/// One bounded, owned observation from a beacon or probe response.
///
/// Each element buffer and the length that names its bytes are private:
/// only [`parse_management`] and the checked setters write them, so a stored
/// length never exceeds its buffer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScanRecord {
    ssid: Stored<32>,
    /// Individual infrastructure BSS address, validated while parsing.
    pub bssid: Bssid,
    /// Whose beacons are the BSS's.
    pub beacons: Beacons,
    /// The channel that the DS Parameter Set names in the band in which the frame was heard; `None` when
    /// the frame carries no such element. Which channel the BSS is on is the receiver's
    /// decision.
    pub ds_channel: Option<Result<Channel, ChannelError>>,
    /// Number of RSN elements observed in this bounded record.
    pub rsn_ie_count: u8,
    /// A legacy WPA vendor element (OUI 00:50:f2, type 1).
    pub legacy_wpa: ElementPresence,
    pub information_elements: ElementList,
    pub capability_info: crate::management::CapabilityInformation,
    /// The Beacon Interval field (IEEE Std 802.11-2024 9.4.1.3).
    pub beacon_interval: BeaconInterval,
    /// The most power that the network lets a station send at.
    pub power: NetworkPower,
    supported_rates: Stored<8>,
    extended_supported_rates: Stored<EXTENDED_RATES_CAPACITY>,
    ht_capability_ie: Option<[u8; HT_CAPABILITY_IE_LEN]>,
    ht_operation_ie: Option<[u8; HT_OPERATION_IE_LEN]>,
    he_capability_ie: Stored<HE_CAPABILITY_IE_CAPACITY>,
    he_operation_ie: Stored<HE_OPERATION_IE_CAPACITY>,
    wmm_ie: Stored<WMM_IE_CAPACITY>,
    rsn_ie: Stored<RSN_IE_CAPACITY>,
    rsnxe: Stored<RSNXE_CAPACITY>,
}

/// Whose beacons tell of a BSS.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Beacons {
    /// Its own, and of nobody else.
    Own,
    /// Those that this one sends for a set of BSSIDs of this size, itself among them (IEEE Std 802.11-2024, 11.1.3.8).
    OfSet(BssidSetSize, Bssid),
}

impl ScanRecord {
    /// The BSS's place in a set of BSSIDs, where it is in one.
    pub fn set(&self) -> Option<BssidSet> {
        match self.beacons {
            Beacons::Own => None,
            Beacons::OfSet(size, transmitting) => BssidSet::of(size, transmitting, self.bssid),
        }
    }

    /// The BSS, and whose beacons tell of it.
    pub fn network(&self) -> NamedBss {
        self.set()
            .map_or(NamedBss::Alone(self.bssid), NamedBss::OfSet)
    }

    /// Whether another BSS's beacons tell of this one.
    pub fn is_told_by_another(&self) -> bool {
        matches!(self.beacons, Beacons::OfSet(_, transmitting) if transmitting != self.bssid)
    }

    /// The Privacy subfield of the record's Capability Information.
    pub const fn privacy(&self) -> bool {
        self.capability_info.privacy()
    }

    /// Whether the frame carried an RSN element.
    pub const fn rsn(&self) -> bool {
        self.rsn_ie_count != 0
    }

    /// A record's identity and its beacons' interval, before its information elements are decoded.
    /// Empty table slots use `None`, never this record.
    pub const fn new(bssid: Bssid, beacon_interval: BeaconInterval) -> Self {
        Self {
            ssid: Stored::nothing(),
            bssid,
            beacons: Beacons::Own,
            ds_channel: None,

            rsn_ie_count: 0,
            legacy_wpa: ElementPresence::Absent,
            information_elements: ElementList::Complete,
            capability_info: crate::management::CapabilityInformation::from_bytes([0; 2]),
            beacon_interval,
            power: NetworkPower::Unlimited,
            supported_rates: Stored::nothing(),
            extended_supported_rates: Stored::nothing(),
            ht_capability_ie: None,
            ht_operation_ie: None,
            he_capability_ie: Stored::nothing(),
            he_operation_ie: Stored::nothing(),
            wmm_ie: Stored::nothing(),
            rsn_ie: Stored::nothing(),
            rsnxe: Stored::nothing(),
        }
    }

    /// Copy the bounded SSID value of another decoded observation.
    pub fn copy_ssid_from(&mut self, other: &Self) {
        self.ssid = other.ssid;
    }

    pub fn ssid_bytes(&self) -> &[u8] {
        self.ssid.bytes()
    }

    pub fn supported_rates_bytes(&self) -> &[u8] {
        self.supported_rates.bytes()
    }

    pub fn extended_supported_rates_bytes(&self) -> &[u8] {
        self.extended_supported_rates.bytes()
    }

    pub fn ht_capability_ie_bytes(&self) -> Option<&[u8; HT_CAPABILITY_IE_LEN]> {
        self.ht_capability_ie.as_ref()
    }

    /// Parse the retained HT IE into peer receive capabilities.
    pub fn ht_peer_capabilities(&self) -> Option<HtPeerCapabilities> {
        ht_peer_capabilities(self.ht_capability_ie_bytes()?)
    }

    /// Whether this peer advertises the special 40-MHz HT Duplicate MCS32.
    pub fn supports_ht_duplicate_mcs32(&self) -> bool {
        self.ht_peer_capabilities()
            .is_some_and(HtPeerCapabilities::supports_ht_duplicate_mcs32)
    }

    /// The MCSs that an HT station of the BSS has to have; none are named without an HT Operation
    /// element.
    pub fn basic_ht_mcs(&self) -> Option<crate::ht::BasicHtMcsSet> {
        self.ht_operation_ie_bytes()
            .map(crate::ht::BasicHtMcsSet::of)
    }

    /// How the BSS operates by its HT Operation element.
    pub fn ht_operation(&self) -> crate::station_beacon::HtOperationSaid {
        match self.ht_operation_ie_bytes() {
            Some([_, _, _, first, second, ..]) => {
                crate::station_beacon::HtOperationSaid::of(*first, *second)
            }
            None => crate::station_beacon::HtOperationSaid::Nothing,
        }
    }

    pub fn ht_operation_ie_bytes(&self) -> Option<&[u8; HT_OPERATION_IE_LEN]> {
        self.ht_operation_ie.as_ref()
    }

    /// Whether the AP advertises reception with a 400 ns guard interval on a
    /// 20 MHz HT channel.
    pub fn supports_ht_short_guard_interval_20mhz(&self) -> bool {
        self.ht_capability_ie_bytes().is_some_and(|capability| {
            crate::ht::HtCapabilityInfo::from_bytes([capability[2], capability[3]]).short_gi20()
        })
    }

    /// Whether the AP advertises reception with a 400 ns guard interval on a
    /// 40 MHz HT channel.
    pub fn supports_ht_short_guard_interval_40mhz(&self) -> bool {
        self.ht_capability_ie_bytes().is_some_and(|capability| {
            crate::ht::HtCapabilityInfo::from_bytes([capability[2], capability[3]]).short_gi40()
        })
    }

    /// The channel of 40 MHz that the BSS operates on, `primary` its primary channel, on which the
    /// receiver decided that the BSS is. `None` for a BSS of 20 MHz.
    ///
    /// Its HT Capabilities have to name the width, its HT Operation to name `primary` and a second
    /// channel on which its stations may send, and the band to have that pair.
    ///
    /// SOURCE(esp32s31): the complete IEs copied by this module from Beacon/Probe
    /// Response frames; the ESP32-S31 mapping from above/below to CBW 2/3 is
    /// independently recovered in
    /// `oer-soc-espressif-esp32s31-pac/src/phy/frequency.rs::bss_tx_offset` from the
    /// complete rev0 ROM `phy_bb_bss_cbw40`.
    pub fn wide_channel(&self, primary: Channel) -> Option<Channel> {
        let capability = self.ht_capability_ie_bytes()?;
        let operation = self.ht_operation_ie_bytes()?;
        let capability_info =
            crate::ht::HtCapabilityInfo::from_bytes([capability[2], capability[3]]);
        if !capability_info.width40() || operation[2] != primary.number() {
            return None;
        }
        let width = crate::ht::HtOperationInfo::from_bytes([operation[3]]).width();
        Channel::new(primary.band(), primary.number(), width)
            .ok()
            .filter(|_| width != ChannelWidth::Mhz20)
    }

    pub fn he_capability_ie_bytes(&self) -> &[u8] {
        self.he_capability_ie.bytes()
    }

    pub fn he_operation_ie_bytes(&self) -> &[u8] {
        self.he_operation_ie.bytes()
    }

    pub fn wmm_ie_bytes(&self) -> &[u8] {
        self.wmm_ie.bytes()
    }

    pub fn wmm_parameters(&self) -> Option<crate::extensions::wmm::WmmParameterSet> {
        crate::extensions::wmm::parse_wmm_parameter_element(self.wmm_ie_bytes())
    }

    pub fn rsn_ie_bytes(&self) -> &[u8] {
        self.rsn_ie.bytes()
    }

    pub fn rsnxe_bytes(&self) -> &[u8] {
        self.rsnxe.bytes()
    }

    /// Store the SSID `ssid`; an empty one is a hidden SSID.
    pub fn set_ssid(&mut self, ssid: &[u8]) -> Result<(), ScanRecordError> {
        self.ssid.replace(ssid)
    }

    /// Store the Supported Rates element's value.
    pub fn set_supported_rates(&mut self, rates: &[u8]) -> Result<(), ScanRecordError> {
        self.supported_rates.replace(rates)
    }

    /// Store the Extended Supported Rates element's value.
    pub fn set_extended_supported_rates(&mut self, rates: &[u8]) -> Result<(), ScanRecordError> {
        self.extended_supported_rates.replace(rates)
    }

    /// Store the complete HT Capabilities element, or `None` for its absence.
    pub const fn set_ht_capability_ie(&mut self, element: Option<[u8; HT_CAPABILITY_IE_LEN]>) {
        self.ht_capability_ie = element;
    }

    /// Store the complete HT Operation element, or `None` for its absence.
    pub const fn set_ht_operation_ie(&mut self, element: Option<[u8; HT_OPERATION_IE_LEN]>) {
        self.ht_operation_ie = element;
    }

    /// Store the complete HE Capabilities element; empty for its absence.
    pub fn set_he_capability_ie(&mut self, element: &[u8]) -> Result<(), ScanRecordError> {
        self.he_capability_ie.replace(element)
    }

    /// Store the complete HE Operation element; empty for its absence.
    pub fn set_he_operation_ie(&mut self, element: &[u8]) -> Result<(), ScanRecordError> {
        self.he_operation_ie.replace(element)
    }

    /// Store the complete WMM element; empty for its absence.
    pub fn set_wmm_ie(&mut self, element: &[u8]) -> Result<(), ScanRecordError> {
        self.wmm_ie.replace(element)
    }

    /// Store the complete RSN element; empty for its absence.
    pub fn set_rsn_ie(&mut self, element: &[u8]) -> Result<(), ScanRecordError> {
        self.rsn_ie.replace(element)
    }

    /// Store an RSN element with the Information field `said`, which an element that overrides the
    /// frame's own says.
    pub fn override_rsn_ie(&mut self, said: &[u8]) -> Result<(), ScanRecordError> {
        self.rsn_ie.say(ElementId::RSN, said)
    }

    /// Its RSN element, to be put back by [`Self::keep_rsn`].
    pub const fn kept_rsn(&self) -> KeptRsn {
        KeptRsn(self.rsn_ie)
    }

    /// The RSN element is `kept` again.
    pub const fn keep_rsn(&mut self, KeptRsn(kept): KeptRsn) {
        self.rsn_ie = kept;
    }

    /// The same of the RSNXE.
    pub fn override_rsnxe(&mut self, said: &[u8]) -> Result<(), ScanRecordError> {
        self.rsnxe.say(ElementId::RSNX, said)
    }

    /// Store the complete RSN Extension element; empty for its absence.
    pub fn set_rsnxe(&mut self, element: &[u8]) -> Result<(), ScanRecordError> {
        self.rsnxe.replace(element)
    }
}

/// Decode one beacon or probe response, heard in `band`, into an owned bounded record.
pub fn parse_management(frame: &[u8], band: Band) -> Option<ScanRecord> {
    let frame = ScanFrame::parse(frame)?;
    let mut record = ScanRecord::new(frame.bssid(), frame.beacon_interval());
    frame.decode(&mut record, band);
    Some(record)
}

/// A beacon or probe response with its header and fixed fields read, a view of the frame. Its
/// record is decoded where the reader keeps it ([`Self::decode`]).
#[derive(Clone, Copy, Debug)]
pub struct ScanFrame<'a> {
    bssid: Bssid,
    beacon_interval: BeaconInterval,
    capability_info: CapabilityInformation,
    elements: &'a [u8],
}

impl<'a> ScanFrame<'a> {
    /// Read `frame`'s header; `None` for another frame, a malformed header, or a beacon interval of zero,
    /// which no BSS has.
    ///
    /// The fixed fields start where the decoded MAC header ends, so a frame
    /// with the Order bit set carries its HT Control field before them. They
    /// are read as one array before the variable information elements.
    pub fn parse(frame: &'a [u8]) -> Option<Self> {
        let header = crate::frame::DecodedHeader::decode(frame)?;
        let control = header.control();
        if control.is_data()
            || !matches!(
                control.management_subtype(),
                crate::frame::ManagementSubtype::ProbeResponse
                    | crate::frame::ManagementSubtype::Beacon
            )
        {
            return None;
        }
        let mut reader = oer_portable_values_wire::Reader::new(header.body());
        // The first eight are the access point's TSF, which nobody asks of a scan.
        let &[_, _, _, _, _, _, _, _, i0, i1, c0, c1] = reader.array::<12>().ok()?;
        Some(Self {
            bssid: Bssid::new(IndividualAddress::new(header.address3())?)?,
            beacon_interval: BeaconIntervalField::from_bytes([i0, i1]).interval()?,
            capability_info: CapabilityInformation::from_bytes([c0, c1]),
            elements: reader.remaining(),
        })
    }

    /// The BSS it is of.
    pub const fn bssid(&self) -> Bssid {
        self.bssid
    }

    /// How far its beacons are apart.
    pub const fn beacon_interval(&self) -> BeaconInterval {
        self.beacon_interval
    }

    /// Its complete elements, up to one that is cut short.
    pub const fn elements(&self) -> Elements<'a> {
        Elements::new(self.elements)
    }

    /// The frame's ERP elements, checked: a damaged element or an ERP element of another length is
    /// its typed error, and leaves the record valid. The receiver decides what it requires without
    /// one.
    pub fn erp_elements(&self) -> Result<ErpElements<'a>, ErpElementsError> {
        ErpElements::parse(self.elements)
    }

    /// Its set of BSSIDs, where it says one: the BSS that sends the frame has the index zero in it.
    pub fn set(&self) -> Option<BssidSetSize> {
        MultipleBssid::read(self.elements).map(|set| set.size())
    }

    /// The other BSSs that it tells of.
    pub fn profiles(&self) -> impl Iterator<Item = Profile<'a>> + use<'a> {
        let transmitting = self.bssid;
        MultipleBssid::read(self.elements)
            .into_iter()
            .flat_map(move |set| set.profiles(transmitting))
    }

    /// Decode the frame, heard in `band`, into `record`, a new one of its BSS ([`ScanRecord::new`]).
    pub fn decode(&self, record: &mut ScanRecord, band: Band) {
        record.capability_info = self.capability_info;
        if let Some(size) = self.set() {
            record.beacons = Beacons::OfSet(size, self.bssid);
        }
        self.decode_elements(self.elements(), record, band);
    }

    /// The same of `profile`, one of the frame's ([`Self::profiles`]), into a new record of its BSS: by its own elements and
    /// by those that it has of the frame.
    pub fn decode_profile(&self, profile: &Profile<'a>, record: &mut ScanRecord, band: Band) {
        record.capability_info = profile.capability();
        record.beacons = Beacons::OfSet(profile.set().size(), profile.set().transmitting());
        self.decode_elements(profile.elements(), record, band);
    }

    fn decode_elements(
        &self,
        elements: impl Iterator<Item = Element<'a>> + Clone,
        record: &mut ScanRecord,
        band: Band,
    ) {
        for element in elements.clone() {
            record.take(&element, band);
        }
        // What is cut short, or one octet behind the last, is malformed: it does not say that an RSN or a WPA element
        // behind it is not there.
        if !self.elements().is_whole() {
            record.information_elements = ElementList::Truncated;
        }
        let primary = record.ds_channel.and_then(Result::ok);
        record.power = NetworkPower::said(record.capability_info, elements, (band, primary));
    }
}

impl ScanRecord {
    /// Keep what `element`, heard in `band`, says of the BSS.
    fn take(&mut self, element: &Element<'_>, band: Band) {
        let value = element.body;
        match (element.id, value) {
            (ElementId::SSID, _) => {
                // One that is too long is as none.
                if let Some(length) = store_value(&mut self.ssid.octets, value) {
                    self.ssid.length = length;
                }
            }
            (ElementId::SUPPORTED_RATES, _) => {
                // One that is too long is as none.
                if let Some(length) = store_value(&mut self.supported_rates.octets, value) {
                    self.supported_rates.length = length;
                }
            }
            (ElementId::DSSS_PARAMETER_SET, &[number]) => {
                self.ds_channel = Some(Channel::new(band, number, ChannelWidth::Mhz20));
            }
            (ElementId::HT_CAPABILITIES, _) => {
                if let Some(element) = exact_element(element) {
                    self.ht_capability_ie = Some(element);
                }
            }
            (ElementId::RSN, _) => {
                self.rsn_ie_count = self.rsn_ie_count.saturating_add(1);
                match store_value(&mut self.rsn_ie.octets, element.bytes) {
                    Some(length) => self.rsn_ie.length = length,
                    None => self.information_elements = ElementList::Truncated,
                }
            }
            (ElementId::EXTENDED_SUPPORTED_RATES, _) => {
                let copied = self
                    .extended_supported_rates
                    .octets
                    .iter_mut()
                    .zip(value)
                    .map(|(stored, rate)| *stored = *rate)
                    .count();
                self.extended_supported_rates.length =
                    oer_portable_values_bounded::Length::clamped(copied);
                if copied != value.len() {
                    self.information_elements = ElementList::Truncated;
                }
            }
            (ElementId::HT_OPERATION, _) => {
                if let Some(element) = exact_element(element) {
                    self.ht_operation_ie = Some(element);
                }
            }
            (ElementId::RSNX, _) => match store_value(&mut self.rsnxe.octets, element.bytes) {
                Some(length) => self.rsnxe.length = length,
                None => self.information_elements = ElementList::Truncated,
            },
            (ElementId::EXTENSION, &[extension, ..])
                if ElementIdExtension::new(extension) == ElementIdExtension::HE_CAPABILITIES =>
            {
                match store_value(&mut self.he_capability_ie.octets, element.bytes) {
                    Some(length) => self.he_capability_ie.length = length,
                    None => self.information_elements = ElementList::Truncated,
                }
            }
            (ElementId::EXTENSION, &[extension, ..])
                if ElementIdExtension::new(extension) == ElementIdExtension::HE_OPERATION =>
            {
                match store_value(&mut self.he_operation_ie.octets, element.bytes) {
                    Some(length) => self.he_operation_ie.length = length,
                    None => self.information_elements = ElementList::Truncated,
                }
            }
            (ElementId::VENDOR_SPECIFIC, [0x00, 0x50, 0xf2, 0x01, ..]) => {
                self.legacy_wpa = ElementPresence::Present
            }
            (ElementId::VENDOR_SPECIFIC, [0x00, 0x50, 0xf2, 0x02, _, _, ..]) => {
                match store_value(&mut self.wmm_ie.octets, element.bytes) {
                    Some(length) => self.wmm_ie.length = length,
                    None => self.information_elements = ElementList::Truncated,
                }
            }
            _ => {}
        }
    }
}

/// Copy an element's value to the front of `buffer`: its length, or `None`
/// when it does not fit and `buffer` is unchanged.
pub(crate) fn store_value<const N: usize>(
    buffer: &mut [u8; N],
    value: &[u8],
) -> Option<oer_portable_values_bounded::Length<N>> {
    let length = oer_portable_values_bounded::Length::new(value.len()).ok()?;
    oer_portable_values_wire::Writer::new(length.prefix_mut(buffer))
        .write(value)
        .ok()?;
    Some(length)
}

/// Copy a complete element, header and value, to the front of `buffer`: its
/// length, or `None` when it does not fit and `buffer` is unchanged.
fn store_element<const N: usize>(
    buffer: &mut [u8; N],
    header: [u8; 2],
    value: &[u8],
) -> Option<oer_portable_values_bounded::Length<N>> {
    let length = oer_portable_values_bounded::Length::new(value.len().checked_add(2)?).ok()?;
    let (stored_header, stored_value) = length.prefix_mut(buffer).split_first_chunk_mut::<2>()?;
    *stored_header = header;
    oer_portable_values_wire::Writer::new(stored_value)
        .write(value)
        .ok()?;
    Some(length)
}

/// A complete element of exactly `N` bytes, or `None` for another length.
fn exact_element<const N: usize>(element: &Element<'_>) -> Option<[u8; N]> {
    element.bytes.try_into().ok()
}

#[cfg(test)]
mod record_tests {
    use super::*;
    use oer_protocols_ieee802_wire::Eui48;

    fn record() -> ScanRecord {
        ScanRecord::new(
            Bssid::new(IndividualAddress::new(Eui48::new([2, 0, 0, 0, 0, 1])).unwrap()).unwrap(),
            BeaconInterval::new(crate::tsf::TimeUnits::new(100)).unwrap(),
        )
    }

    /// A 40 MHz BSS needs both the HT capability's 40 MHz bit and the HT
    /// operation's, on its own primary channel, and a pair of channels that its band has: 5 GHz has
    /// others than 2.4.
    #[test]
    fn a_wide_channel_needs_40_mhz_on_both_elements_and_a_pair_of_its_band() {
        use ChannelWidth::{Mhz20, Mhz40Above, Mhz40Below};
        let with = |primary: Channel, capability_info: u8, number: u8, operation_info: u8| {
            let mut record = record();
            let mut capability = [0_u8; HT_CAPABILITY_IE_LEN];
            capability[..4].copy_from_slice(&[45, 26, capability_info, 0]);
            let mut operation = [0_u8; HT_OPERATION_IE_LEN];
            operation[..4].copy_from_slice(&[61, 22, number, operation_info]);
            record.ht_capability_ie = Some(capability);
            record.ht_operation_ie = Some(operation);
            record.wide_channel(primary)
        };
        let low = |number| Channel::ghz2_4(number, Mhz20).unwrap();
        let high = |number| Channel::ghz5(number, Mhz20).unwrap();
        // Operation info: secondary offset in bits 0-1, width in bit 2.
        let (above, below) = (0x05, 0x07);
        let on = |channel: Channel, info| with(channel, 0x02, channel.number(), info);
        assert_eq!(on(low(6), above), Channel::ghz2_4(6, Mhz40Above).ok());
        assert_eq!(on(low(6), below), Channel::ghz2_4(6, Mhz40Below).ok());
        assert_eq!(on(low(10), above), None, "14 is no second channel");
        assert_eq!(on(low(4), below), None, "nor is 0");
        for (number, info, width) in [(36, above, Mhz40Above), (40, below, Mhz40Below)] {
            let wide = Channel::ghz5(number, width).unwrap();
            assert_eq!(on(high(number), info), Some(wide));
        }
        assert_eq!(on(high(36), below), None, "36 is the lower one of its pair");
        assert_eq!(on(high(40), above), None);
        assert_eq!(with(low(6), 0x00, 6, above), None, "no 40 MHz capability");
        assert_eq!(on(low(6), 0x01), None, "no 40 MHz operation");
        assert_eq!(
            with(low(6), 0x02, 7, above),
            None,
            "another primary channel"
        );
    }

    #[test]
    fn privacy_is_the_capability_s_bit_and_rsn_an_element_counted() {
        let mut record = record();
        assert!(!record.privacy() && !record.rsn());
        record.capability_info =
            crate::management::CapabilityInformation::from_bytes([0; 2]).with_privacy(true);
        assert!(record.privacy() && !record.rsn());
        record.capability_info = crate::management::CapabilityInformation::from_bytes([0; 2]);
        record.rsn_ie_count = 1;
        assert!(!record.privacy() && record.rsn());
    }

    /// A beacon of `elements`.
    fn scanned(elements: &[u8]) -> ScanRecord {
        let mut frame = std::vec![0_u8; 36];
        frame[0] = 0x80;
        frame[32] = 100;
        frame[4..10].fill(0xff);
        frame[10..16].copy_from_slice(&[2, 0, 0, 0, 0, 1]);
        frame[16..22].copy_from_slice(&[2, 0, 0, 0, 0, 1]);
        frame.extend_from_slice(elements);
        parse_management(&frame, crate::channel::Band::Ghz2_4).unwrap()
    }

    /// A complete element of `id` whose body is `body`.
    fn element(id: u8, body: &[u8]) -> std::vec::Vec<u8> {
        let mut element = std::vec![id, body.len() as u8];
        element.extend_from_slice(body);
        element
    }

    /// Each element is kept in its own place and leaves every other place
    /// empty.
    #[test]
    fn each_element_is_kept_in_its_place_alone() {
        let ht_capability = element(45, &[1; 26]);
        let ht_operation = element(61, &[2; 22]);
        let rsn = element(48, &[1, 0]);
        let rsnxe = element(244, &[0x20]);
        let he_capability = element(255, &[35, 3, 3]);
        let he_operation = element(255, &[36, 4, 4]);
        let wmm = element(221, &[0x00, 0x50, 0xf2, 0x02, 1, 1]);
        let wpa = element(221, &[0x00, 0x50, 0xf2, 0x01, 1, 0]);
        let all: [&[u8]; 13] = [
            &[0, 2, b'a', b'b'],
            &[1, 2, 0x82, 0x84],
            &[3, 1, 11],
            &ht_capability,
            &rsn,
            &[50, 1, 0x6c],
            &ht_operation,
            &rsnxe,
            &he_capability,
            &he_operation,
            &wpa,
            &wmm,
            // Another extension and another vendor are kept nowhere.
            &[255, 2, 37, 1, 221, 6, 0, 0x50, 0xf3, 2, 1, 1],
        ];
        let places = |record: &ScanRecord| {
            [
                record.ssid_bytes() == b"ab",
                record.supported_rates_bytes() == [0x82, 0x84],
                record.ds_channel == Some(Channel::ghz2_4(11, ChannelWidth::Mhz20)),
                record.ht_capability_ie_bytes().map(|ie| &ie[..]) == Some(&ht_capability[..]),
                record.rsn() && record.rsn_ie_bytes() == rsn,
                record.extended_supported_rates_bytes() == [0x6c],
                record.ht_operation_ie_bytes().map(|ie| &ie[..]) == Some(&ht_operation[..]),
                record.rsnxe_bytes() == rsnxe,
                record.he_capability_ie_bytes() == he_capability,
                record.he_operation_ie_bytes() == he_operation,
                record.legacy_wpa == ElementPresence::Present,
                record.wmm_ie_bytes() == wmm,
                false,
            ]
        };
        for (index, one) in all.iter().enumerate() {
            let record = scanned(one);
            assert_eq!(record.information_elements, ElementList::Complete);
            for (place, filled) in places(&record).into_iter().enumerate() {
                assert_eq!(filled, place == index && index != 12, "{index} {place}");
            }
            // And no other place holds anything.
            assert_eq!(
                record.he_capability_ie_bytes().is_empty(),
                index != 8,
                "{index}"
            );
            assert_eq!(
                record.he_operation_ie_bytes().is_empty(),
                index != 9,
                "{index}"
            );
            assert_eq!(record.wmm_ie_bytes().is_empty(), index != 11, "{index}");
        }
    }

    /// The HE Operation helpers read only an HE Operation element.
    #[test]
    fn he_operation_fields_are_read_from_its_element_alone() {
        assert_eq!(
            he_default_packet_extension_duration(&[255, 4, 36, 0b1010_1100, 0, 0]),
            Some(crate::he::DefaultPeDuration::Us16)
        );
        assert_eq!(
            he_default_packet_extension_duration(&[255, 4, 36, 0, 0, 0]),
            Some(crate::he::DefaultPeDuration::Us0)
        );
        for (parameters, disabled) in [(0, false), (1, true)] {
            assert_eq!(
                he_extended_range_single_user_disabled(&[255, 4, 36, 0, 0, parameters]),
                Some(disabled)
            );
        }
        for other in [[255, 4, 35, 4, 0, 1], [254, 4, 36, 4, 0, 1]] {
            assert_eq!(he_default_packet_extension_duration(&other), None);
            assert_eq!(he_extended_range_single_user_disabled(&other), None);
        }
    }
}
