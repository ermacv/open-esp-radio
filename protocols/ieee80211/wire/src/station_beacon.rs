//! Bounded infrastructure-beacon observation for a connected station.
//!
//! This parser owns IEEE 802.11 fields only. It has no clock, executor,
//! hardware or sleep policy; the connected runtime decides how a received
//! observation changes its beacon-loss deadline and power state.
//!
//! Received bytes reach this module; nothing here panics on them.

use crate::element::{Element, ElementId, ElementIdExtension, Elements};
use crate::frame::FrameControlFields;
use crate::management::AidField;
use crate::multiple_bssid::{BssidSetSize, MultipleBssid, NamedBss, Profile, ProfileDtim};
use oer_protocols_ieee802_wire::Eui48;

use crate::beacon::BEACON_FRAME_CONTROL;
pub(crate) const FIXED_BEACON_LENGTH: usize = 36;

use crate::channel::{Band, Channel, ChannelError, ChannelWidth};
use crate::channel_switch::{OperatingClass, OperatingClassSaid};
use crate::color_change::ColorChange;
use crate::he::{BssColorInformation, HeOperationFields, TxopRtsSaid};
use crate::ht::HtOperationInfo;
use crate::network_power::NetworkPower;
use crate::protection::{ErpElements, ErpElementsError, HtProtectionInformation, HtProtectionMode};
use crate::quiet::Quiet;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StaBeaconError {
    Truncated,
    NotBeacon,
    ForeignBssid,
    /// It comes from the BSSID that sends the network's beacons, and for a set that has not the network in the place that we
    /// know: one of another size, or one that says all its networks and not ours, or for no set.
    OtherSet,
    ZeroInterval,
    MalformedInformationElement,
    MalformedTim,
}

/// Whether the access point buffers traffic, as a TIM element indicates it
/// (IEEE Std 802.11-2024, 9.4.2.5).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BufferedTraffic {
    Buffered,
    Clear,
}

/// Traffic indication decoded for the connected station's Association ID.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StaTimObservation {
    /// When the network's group is served; `None` where the beacon of a set does not say it of this network.
    pub dtim: Option<ProfileDtim>,
    /// The partial virtual bitmap's bit of the station's AID.
    pub unicast: BufferedTraffic,
    /// Group traffic buffered, indicated in a DTIM beacon.
    pub group: BufferedTraffic,
}

/// The body of a TIM element.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Tim<'a> {
    count: u8,
    period: u8,
    control: crate::beacon::TimBitmapControl,
    bitmap: &'a [u8],
}

impl<'a> Tim<'a> {
    /// The one of the element's `body`; `None` for one without a map, or with a period of zero.
    pub const fn read(body: &'a [u8]) -> Option<Self> {
        let &[count, period, control, ref bitmap @ ..] = body else {
            return None;
        };
        if bitmap.is_empty() || period == 0 {
            return None;
        }
        Some(Self {
            count,
            period,
            control: crate::beacon::TimBitmapControl::from_bytes([control]),
            bitmap,
        })
    }

    /// Whether the map of a network that stands in `among` indicates traffic at `bit`: a station's association
    /// identifier, or in a set the index of one of its networks.
    ///
    /// The map leaves octets out that are all zero (IEEE Std 802.11-2024, 9.4.2.5.1). A network alone leaves out the
    /// first ones, and the map begins at the offset, in units of two octets. In a set the first octets, which hold the
    /// bits of its groups, are always there, and what is left out lies behind them: by an offset of zero nothing is.
    /// So the same octets say another thing of a set.
    pub fn says(&self, bit: u16, among: Among) -> BufferedTraffic {
        let left_out = usize::from(self.control.offset().get()).saturating_mul(2);
        let octet = usize::from(bit / 8);
        let always = match among {
            Among::Nobody => 0,
            Among::Set(size) => size.group_octets(),
        };
        let at = if octet < always {
            Some(octet)
        } else {
            octet.checked_sub(left_out).filter(|at| *at >= always)
        };
        // The bit within its octet is below eight.
        let mask = 1_u8.wrapping_shl(u32::from(bit & 7));
        match at.and_then(|at| self.bitmap.get(at)) {
            Some(octet) if octet & mask != 0 => BufferedTraffic::Buffered,
            Some(_) | None => BufferedTraffic::Clear,
        }
    }

    /// Whether group traffic of the network that sent the beacon follows it: said in its DTIM beacons alone.
    pub const fn group(&self) -> BufferedTraffic {
        if self.count == 0 && self.control.group() {
            BufferedTraffic::Buffered
        } else {
            BufferedTraffic::Clear
        }
    }
}

/// Among whom the network of a traffic map stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Among {
    /// Its map is its own.
    Nobody,
    /// The networks of a set of BSSIDs of this size, which have one map.
    Set(BssidSetSize),
}

/// Fixed connected-beacon fields that may outlive the borrowed MPDU.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StaBeaconObservation {
    /// The beacon's Timestamp field: the access point's TSF.
    pub timestamp: crate::tsf::TsfInstant,
    /// The Beacon Interval field (IEEE Std 802.11-2024 9.4.1.3).
    pub interval: crate::tsf::BeaconInterval,
    /// The network's own; `None` where the beacon of a set does not tell of this network.
    pub capability_information: Option<crate::management::CapabilityInformation>,
    pub tim: Option<StaTimObservation>,
    pub operation: StaBeaconOperation,
    /// The primary channel that the beacon names, at 20 MHz: its HT Operation element's, else its DSSS
    /// Parameter Set's (IEEE Std 802.11-2024, 9.4.2.55, 9.4.2.4). `None` without either
    /// element; a number that the band has not is reported here.
    pub primary: Option<Result<Channel, ChannelError>>,
    /// The EDCA parameters of the beacon's WMM Parameter element, if it
    /// carries one that parses.
    pub edca: Option<crate::extensions::wmm::WmmParameterSet>,
    /// The BSS's announced move to another channel, if the beacon carries
    /// one. A malformed announcement is reported here and leaves the rest of
    /// the beacon valid: the station decides what it does without one.
    pub channel_switch: Option<
        Result<crate::channel_switch::ChannelSwitch, crate::channel_switch::ChannelSwitchError>,
    >,
    /// The other color that the BSS counts down to, if the beacon announces one.
    pub color_change: Option<ColorChange>,
}

/// What a beacon's HT Operation element says of the BSS's operation. What a station goes by is the
/// last element that it received (IEEE Std 802.11-2024, 11.15.4.2), so a beacon without one
/// changes nothing.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum HtOperationSaid {
    /// The beacon has no such element.
    #[default]
    Nothing,
    /// The BSS is so wide, 40 MHz where it names its second channel and lets its stations send on
    /// both, and asks for this protection.
    Operates {
        width: ChannelWidth,
        protection: HtProtectionMode,
    },
}

impl HtOperationSaid {
    /// Of the element's first two octets of information, behind its primary channel.
    pub(crate) const fn of(operation: u8, protection: u8) -> Self {
        Self::Operates {
            width: HtOperationInfo::from_bytes([operation]).width(),
            protection: HtProtectionInformation::from_bytes([protection]).mode(),
        }
    }
}

/// What the HE Operation element of a beacon says of how its BSS operates.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum HeOperationSaid {
    /// Nothing: the beacon has none that is whole.
    #[default]
    Nothing,
    /// The BSS operates so.
    Operates {
        txop_rts: TxopRtsSaid,
        /// The color, whether its use is disabled, and whether it is partial.
        color: BssColorInformation,
    },
}

/// How the BSS of one beacon operates, by its HT and HE Operation elements and its operating class; its ERP elements
/// are [`StaBeaconFrame::erp`]'s, for the station to fold.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct StaBeaconOperation {
    pub ht: HtOperationSaid,
    pub he: HeOperationSaid,
    pub class: OperatingClassSaid,
}

impl StaBeaconOperation {
    /// A beacon with none of these elements.
    pub const SILENT: Self = Self {
        ht: HtOperationSaid::Nothing,
        he: HeOperationSaid::Nothing,
        class: OperatingClassSaid::Nothing,
    };
}

/// What a beacon tells of the station's network beside what is the whole set's.
#[derive(Clone, Debug, Eq, PartialEq)]
enum Tells<'a> {
    /// The frame is the network's own.
    Itself,
    /// The network has this profile in it.
    Of(Profile<'a>),
    /// Nothing: an access point may tell of a part of its networks in each beacon (IEEE Std 802.11-2024, 11.1.3.8.3).
    Nothing,
}

/// The elements of a frame, or those that a network has of it.
#[derive(Clone)]
enum Each<'a, P> {
    OfTheFrame(Elements<'a>),
    OfTheProfile(P),
}

impl<'a, P: Iterator<Item = Element<'a>>> Iterator for Each<'a, P> {
    type Item = Element<'a>;

    fn next(&mut self) -> Option<Element<'a>> {
        match self {
            Self::OfTheFrame(elements) => elements.next(),
            Self::OfTheProfile(elements) => elements.next(),
        }
    }
}

/// One parsed beacon: its fixed observation, and its ERP elements over the
/// borrowed MPDU. A damaged ERP element is reported here and leaves the rest
/// of the beacon valid: the station decides what it requires without one.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StaBeaconFrame<'a> {
    pub observation: StaBeaconObservation,
    elements: &'a [u8],
    tells: Tells<'a>,
    pub erp: Result<ErpElements<'a>, ErpElementsError>,
}

impl<'a> StaBeaconFrame<'a> {
    /// The network's elements: the set's, where the beacon does not tell of the network.
    fn network_elements(&self) -> impl Iterator<Item = Element<'a>> + Clone + use<'a> {
        match &self.tells {
            Tells::Of(profile) => Each::OfTheProfile(profile.elements()),
            Tells::Itself | Tells::Nothing => Each::OfTheFrame(Elements::new(self.elements)),
        }
    }

    /// The most power that the network lets a station on `channel`, its own primary, send at; `None` where the beacon does
    /// not tell of the network.
    pub fn power(&self, channel: Channel) -> Option<NetworkPower> {
        let capability = self.observation.capability_information?;
        Some(NetworkPower::said(
            capability,
            self.network_elements(),
            (channel.band(), Some(channel)),
        ))
    }

    /// The intervals in which the network is silent. They are the whole set's: no network of a set has the
    /// element in its profile (IEEE Std 802.11-2024, 9.4.2.44), and one there says nothing.
    pub fn quiets(&self) -> impl Iterator<Item = Quiet> + use<'a> {
        Elements::new(self.elements)
            .filter(|element| element.id == ElementId::QUIET)
            .filter_map(|element| Quiet::of(element.body))
    }

    /// The octets of the network's SSID element; `None` where the beacon has none of it.
    pub fn ssid(&self) -> Option<&'a [u8]> {
        match &self.tells {
            Tells::Of(profile) => Some(profile.ssid()),
            Tells::Nothing => None,
            Tells::Itself => Elements::new(self.elements)
                .find(|element| element.id == ElementId::SSID)
                .map(|element| element.body),
        }
    }
}

/// What the beacon with `elements` tells of `network`, and among whom its traffic map has the network.
fn told(elements: &[u8], network: NamedBss) -> Result<(Tells<'_>, Among), StaBeaconError> {
    let set = MultipleBssid::read(elements);
    let among = set.map_or(Among::Nobody, |set| Among::Set(set.size()));
    let NamedBss::OfSet(place) = network else {
        return Ok((Tells::Itself, among));
    };
    if place.index() == 0 {
        // One without a set is the transmitting network's own all the same.
        return match set {
            Some(set) if set.size() != place.size() => Err(StaBeaconError::OtherSet),
            Some(_) | None => Ok((Tells::Itself, among)),
        };
    }
    let Some(set) = set.filter(|set| set.size() == place.size()) else {
        return Err(StaBeaconError::OtherSet);
    };
    let ours = set
        .profiles(place.transmitting())
        .find(|profile| profile.set() == place);
    let tells = match ours {
        Some(profile) => Tells::Of(profile),
        // The set has no such network any more.
        None if set.tells_of_all() => return Err(StaBeaconError::OtherSet),
        None => Tells::Nothing,
    };
    Ok((tells, among))
}

/// Parse one beacon that tells of the associated network and locate the station's TIM bit.
///
/// What is always the transmitting network's (IEEE Std 802.11-2024, 9.4.2.44) is read of the frame, and the rest of the
/// network's profile.
pub fn parse_sta_beacon(
    mpdu: &[u8],
    network: NamedBss,
    association_id: AidField,
    band: Band,
) -> Result<StaBeaconFrame<'_>, StaBeaconError> {
    let mut reader = oer_portable_values_wire::Reader::new(mpdu);
    let header = reader
        .array::<FIXED_BEACON_LENGTH>()
        .map_err(|_| StaBeaconError::Truncated)?;
    let elements = reader.remaining();
    let [
        fc0,
        fc1,
        _duration0,
        _duration1,
        // Receiver address.
        _,
        _,
        _,
        _,
        _,
        _,
        a0,
        a1,
        a2,
        a3,
        a4,
        a5,
        b0,
        b1,
        b2,
        b3,
        b4,
        b5,
        _sequence0,
        _sequence1,
        t0,
        t1,
        t2,
        t3,
        t4,
        t5,
        t6,
        t7,
        i0,
        i1,
        c0,
        c1,
    ] = *header;
    let frame_control = FrameControlFields::from_bytes([fc0, fc1]);
    if frame_control.type_and_subtype() != BEACON_FRAME_CONTROL.type_and_subtype() {
        return Err(StaBeaconError::NotBeacon);
    }
    let told_by = network.told_by().get();
    if Eui48::new([a0, a1, a2, a3, a4, a5]) != told_by
        || Eui48::new([b0, b1, b2, b3, b4, b5]) != told_by
    {
        return Err(StaBeaconError::ForeignBssid);
    }
    let interval = crate::management::BeaconIntervalField::from_bytes([i0, i1])
        .interval()
        .ok_or(StaBeaconError::ZeroInterval)?;

    if !Elements::new(elements).is_whole() {
        return Err(StaBeaconError::MalformedInformationElement);
    }
    let (tells, among) = told(elements, network)?;
    let mut beacon = StaBeaconFrame {
        observation: StaBeaconObservation {
            timestamp: crate::tsf::TimestampField::from_bytes([t0, t1, t2, t3, t4, t5, t6, t7])
                .instant(),
            interval,
            capability_information: match &tells {
                Tells::Itself => Some(crate::management::CapabilityInformation::from_bytes([
                    c0, c1,
                ])),
                Tells::Of(profile) => Some(profile.capability()),
                Tells::Nothing => None,
            },
            tim: None,
            operation: StaBeaconOperation::SILENT,
            primary: None,
            edca: None,
            channel_switch: crate::channel_switch::parse_channel_switch(elements).transpose(),
            color_change: None,
        },
        elements,
        tells,
        erp: ErpElements::parse(elements),
    };
    let mut tim = None;
    let of_the_network = beacon.network_elements();
    let tells_wmm = !matches!(beacon.tells, Tells::Nothing);
    let StaBeaconObservation {
        operation,
        primary,
        edca,
        color_change,
        ..
    } = &mut beacon.observation;
    for element in of_the_network {
        match (element.id, element.body) {
            (ElementId::VENDOR_SPECIFIC, _) if tells_wmm => {
                let said = crate::extensions::wmm::parse_wmm_parameter_element(element.bytes);
                *edca = said.or(*edca);
            }
            (ElementId::TIM, body) => match Tim::read(body) {
                Some(read) if tim.is_none() => tim = Some(read),
                _ => return Err(StaBeaconError::MalformedTim),
            },
            (ElementId::HT_OPERATION, [number, first, second, ..]) if element.body.len() == 22 => {
                operation.ht = HtOperationSaid::of(*first, *second);
                *primary = Some(Channel::new(band, *number, ChannelWidth::Mhz20));
            }
            (ElementId::DSSS_PARAMETER_SET, [number]) if primary.is_none() => {
                *primary = Some(Channel::new(band, *number, ChannelWidth::Mhz20));
            }
            (ElementId::SUPPORTED_OPERATING_CLASSES, [current, ..]) => {
                operation.class = OperatingClassSaid::Operates(OperatingClass::new(*current));
            }
            // What stands behind these six octets is optional.
            (ElementId::EXTENSION, [extension, a, b, c, d, e, f, ..])
                if ElementIdExtension::new(*extension) == ElementIdExtension::HE_OPERATION =>
            {
                let fields = HeOperationFields::from_bytes([*a, *b, *c, *d, *e, *f]);
                operation.he = HeOperationSaid::Operates {
                    txop_rts: TxopRtsSaid::from_field(fields.rts_threshold()),
                    color: fields.color_information(),
                };
            }
            (ElementId::EXTENSION, body) => *color_change = color_change.or(ColorChange::of(body)),
            _ => {}
        }
    }

    // The station's association ID, as the Association Response's AID field gave it
    // ([`crate::station::AssociationResponse`]).
    beacon.observation.tim = tim.map(|tim| {
        let own = ProfileDtim {
            period: tim.period,
            count: tim.count,
        };
        let (dtim, group) = match &beacon.tells {
            Tells::Itself => (Some(own), tim.group()),
            // The bit of a network in a set is its index's, and is said in the network's own DTIM beacons (11.1.3.8.5).
            Tells::Of(profile) => match profile.dtim() {
                Some(dtim) if dtim.count == 0 => (
                    Some(dtim),
                    tim.says(u16::from(profile.set().index()), among),
                ),
                dtim => (dtim, BufferedTraffic::Clear),
            },
            Tells::Nothing => (None, BufferedTraffic::Clear),
        };
        StaTimObservation {
            dtim,
            unicast: tim.says(association_id.aid().get(), among),
            group,
        }
    });
    Ok(beacon)
}

#[cfg(test)]
mod tests;
