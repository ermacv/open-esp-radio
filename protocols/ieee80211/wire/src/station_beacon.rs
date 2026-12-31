//! Bounded infrastructure-beacon observation for a connected station.
//!
//! This parser owns IEEE 802.11 fields only. It has no clock, executor,
//! hardware or sleep policy; the connected runtime decides how a received
//! observation changes its beacon-loss deadline and power state.
//!
//! Received bytes reach this module; nothing here panics on them.

use crate::element::{ElementId, ElementIdExtension, Elements};
use crate::frame::FrameControlFields;
use crate::management::AidField;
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StaBeaconError {
    Truncated,
    NotBeacon,
    ForeignBssid,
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
    pub dtim_count: u8,
    pub dtim_period: u8,
    /// The partial virtual bitmap's bit of the station's AID.
    pub unicast: BufferedTraffic,
    /// Group traffic buffered, indicated in a DTIM beacon.
    pub group: BufferedTraffic,
}

/// Fixed connected-beacon fields that may outlive the borrowed MPDU.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StaBeaconObservation {
    /// The beacon's Timestamp field: the access point's TSF.
    pub timestamp: crate::tsf::TsfInstant,
    /// The Beacon Interval field (IEEE Std 802.11-2024 9.4.1.3).
    pub interval: crate::tsf::BeaconInterval,
    pub capability_information: crate::management::CapabilityInformation,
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

/// One parsed beacon: its fixed observation, and its ERP elements over the
/// borrowed MPDU. A damaged ERP element is reported here and leaves the rest
/// of the beacon valid: the station decides what it requires without one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StaBeaconFrame<'a> {
    pub observation: StaBeaconObservation,
    elements: &'a [u8],
    pub erp: Result<ErpElements<'a>, ErpElementsError>,
}

impl<'a> StaBeaconFrame<'a> {
    /// The most power that the network lets a station on `channel`, its own primary, send at.
    pub fn power(&self, channel: Channel) -> NetworkPower {
        let capability = self.observation.capability_information;
        NetworkPower::said(capability, self.elements, (channel.band(), Some(channel)))
    }

    /// The octets of its first SSID element.
    pub fn ssid(&self) -> Option<&'a [u8]> {
        Elements::new(self.elements)
            .find(|element| element.id == ElementId::SSID)
            .map(|element| element.body)
    }
}

/// Parse one beacon from the associated BSS and locate the station's TIM bit.
pub fn parse_sta_beacon(
    mpdu: &[u8],
    expected_bssid: Eui48,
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
    if Eui48::new([a0, a1, a2, a3, a4, a5]) != expected_bssid
        || Eui48::new([b0, b1, b2, b3, b4, b5]) != expected_bssid
    {
        return Err(StaBeaconError::ForeignBssid);
    }
    let interval = crate::management::BeaconIntervalField::from_bytes([i0, i1])
        .interval()
        .ok_or(StaBeaconError::ZeroInterval)?;

    let mut tim = None;
    let mut operation = StaBeaconOperation::default();
    let mut primary = None;
    let mut edca = None;
    let mut color_change = None;
    let mut remaining = elements;
    while !remaining.is_empty() {
        let element = remaining;
        let mut reader = oer_portable_values_wire::Reader::new(remaining);
        let &[id, length] = reader
            .array::<2>()
            .map_err(|_| StaBeaconError::MalformedInformationElement)?;
        let body = reader
            .take(usize::from(length))
            .map_err(|_| StaBeaconError::MalformedInformationElement)?;
        remaining = reader.remaining();
        let id = ElementId::new(id);
        if id == ElementId::VENDOR_SPECIFIC
            && let Some(element) = usize::from(length).checked_add(2).and_then(|whole| {
                oer_portable_values_wire::Reader::new(element)
                    .take(whole)
                    .ok()
            })
            && let Some(parameters) = crate::extensions::wmm::parse_wmm_parameter_element(element)
        {
            edca = Some(parameters);
        }
        if id == ElementId::TIM {
            let &[dtim_count, dtim_period, bitmap_control, ref bitmap @ ..] = body else {
                return Err(StaBeaconError::MalformedTim);
            };
            if bitmap.is_empty() || dtim_period == 0 || tim.is_some() {
                return Err(StaBeaconError::MalformedTim);
            }
            // The station's association ID, as the Association Response's
            // AID field gave it ([`crate::station::AssociationResponse`]).
            let aid = association_id.aid().get();
            let aid_byte = usize::from(aid / 8);
            // Bitmap Offset is encoded in units of two octets in bits 7:1;
            // the decoded offset is doubled to obtain N1 in octets.
            let bitmap_offset = usize::from(
                crate::beacon::TimBitmapControl::from_bytes([bitmap_control])
                    .offset()
                    .get(),
            ) * 2;
            // The AID's bit within its octet is below eight.
            let aid_bit = 1_u8.wrapping_shl(u32::from(aid & 7));
            let unicast_buffered = aid_byte
                .checked_sub(bitmap_offset)
                .and_then(|index| bitmap.get(index))
                .is_some_and(|byte| byte & aid_bit != 0);
            tim = Some(StaTimObservation {
                dtim_count,
                dtim_period,
                unicast: if unicast_buffered {
                    BufferedTraffic::Buffered
                } else {
                    BufferedTraffic::Clear
                },
                group: if dtim_count == 0
                    && crate::beacon::TimBitmapControl::from_bytes([bitmap_control]).group()
                {
                    BufferedTraffic::Buffered
                } else {
                    BufferedTraffic::Clear
                },
            });
        }
        match (id, body) {
            (ElementId::HT_OPERATION, [number, first, second, ..]) if body.len() == 22 => {
                operation.ht = HtOperationSaid::of(*first, *second);
                primary = Some(Channel::new(band, *number, ChannelWidth::Mhz20));
            }
            (ElementId::DSSS_PARAMETER_SET, [number]) if primary.is_none() => {
                primary = Some(Channel::new(band, *number, ChannelWidth::Mhz20));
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
            (ElementId::EXTENSION, body) => color_change = color_change.or(ColorChange::of(body)),
            _ => {}
        }
    }

    let channel_switch = crate::channel_switch::parse_channel_switch(elements).transpose();
    Ok(StaBeaconFrame {
        observation: StaBeaconObservation {
            timestamp: crate::tsf::TimestampField::from_bytes([t0, t1, t2, t3, t4, t5, t6, t7])
                .instant(),
            interval,
            capability_information: crate::management::CapabilityInformation::from_bytes([c0, c1]),
            tim,
            operation,
            primary,
            edca,
            channel_switch,
            color_change,
        },
        elements,
        erp: ErpElements::parse(elements),
    })
}

#[cfg(test)]
mod tests;
