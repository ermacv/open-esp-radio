//! Channel switch announcements (IEEE Std 802.11-2024 9.4.2.17, 9.4.2.51,
//! 9.4.2.18, 9.6.2.6 and 9.6.7.7).
//!
//! An access point that moves its BSS announces the move in its beacons and
//! in an action frame: the Channel Switch Announcement element (37), or the
//! Extended Channel Switch Announcement (60) that also names the new
//! operating class, with a Secondary Channel Offset element (62) for a
//! 40 MHz channel. [`ChannelSwitch`] is one such announcement and its
//! target channel; this module parses and encodes them and owns no timing:
//! the switch happens `count` target beacon transmission times later, which
//! the caller schedules.
//!
//! Received bytes reach this module; nothing here panics on them.

use oer_portable_values_bounded::Length;

use crate::action::{ActionCategory, PublicAction, SpectrumManagementAction};
use crate::channel::{Band, Channel, ChannelError, ChannelWidth};
use crate::element::ElementId;
use crate::ht::{HT_CAPABILITY_IE_LEN, HtCapabilityInfo};

crate::closed_code::closed_code! {
    /// Whether the BSS's stations may transmit until the switch: the
    /// Channel Switch Mode field (IEEE Std 802.11-2024, 9.4.2.17).
    #[derive(Hash)]
    pub enum ChannelSwitchMode: 8, ChannelSwitchError::Malformed => ChannelSwitchError {
        /// Stations go on transmitting until the switch.
        Continue = 0,
        /// Stations transmit nothing more on the current channel.
        StopTransmitting = 1,
    }
}

crate::closed_code::closed_code! {
    /// Where a 40 MHz channel's secondary 20 MHz lies: the Secondary
    /// Channel Offset field (IEEE Std 802.11-2024, 9.4.2.18).
    #[derive(Hash)]
    pub enum SecondaryChannelOffset: 8, ChannelSwitchError::Malformed => ChannelSwitchError {
        /// No secondary channel: 20 MHz.
        None = 0,
        Above = 1,
        Below = 3,
    }
}

oer_portable_values_wire::octet_code! { "oer_protocols_ieee80211_wire::channel_switch";
    /// A global operating class: any octet, the 20 and 40 MHz classes of
    /// 2.4 and 5 GHz named.
    ///
    /// SOURCE: IEEE Std 802.11-2024, Annex E, Table E-4 (Global operating
    /// classes).
    OperatingClass {
        /// None that is known: a 20/40 BSS Intolerant Channel Report has it for a BSS that names none
        /// (9.4.2.56).
        UNKNOWN = 0,
        /// 2.4 GHz, 20 MHz, channels 1 to 13.
        GHZ2_4_MHZ20 = 81,
        /// 2.4 GHz, 20 MHz, channel 14.
        GHZ2_4_MHZ20_CHANNEL_14 = 82,
        /// 2.4 GHz, 40 MHz, the secondary above.
        GHZ2_4_MHZ40_ABOVE = 83,
        /// 2.4 GHz, 40 MHz, the secondary below.
        GHZ2_4_MHZ40_BELOW = 84,
        /// 5 GHz, 20 MHz, channels 36 to 48.
        GHZ5_36_MHZ20 = 115,
        /// 5 GHz, 40 MHz above, channels 36 and 44.
        GHZ5_36_MHZ40_ABOVE = 116,
        /// 5 GHz, 40 MHz below, channels 40 and 48.
        GHZ5_36_MHZ40_BELOW = 117,
        /// 5 GHz, 20 MHz, channels 52 to 64.
        GHZ5_52_MHZ20 = 118,
        /// 5 GHz, 40 MHz above, channels 52 and 60.
        GHZ5_52_MHZ40_ABOVE = 119,
        /// 5 GHz, 40 MHz below, channels 56 and 64.
        GHZ5_52_MHZ40_BELOW = 120,
        /// 5 GHz, 20 MHz, channels 100 to 144.
        GHZ5_100_MHZ20 = 121,
        /// 5 GHz, 40 MHz above, channels 100 to 140.
        GHZ5_100_MHZ40_ABOVE = 122,
        /// 5 GHz, 40 MHz below, channels 104 to 144.
        GHZ5_100_MHZ40_BELOW = 123,
        /// 5 GHz, 20 MHz, channels 149 to 161.
        GHZ5_149_MHZ20 = 124,
        /// 5 GHz, 20 MHz, channels 149 to 177.
        GHZ5_149_177_MHZ20 = 125,
        /// 5 GHz, 40 MHz above, channels 149 to 173.
        GHZ5_149_MHZ40_ABOVE = 126,
        /// 5 GHz, 40 MHz below, channels 153 to 177.
        GHZ5_149_MHZ40_BELOW = 127,
    }
}

impl OperatingClass {
    /// How wide the class lets a BSS of the 2.4 GHz band be: 40 MHz of the two global classes that are
    /// of that width there, 20 of every other. A number of a country's own table is read as none of
    /// 40 MHz, since it means another class in the next country's (IEEE Std 802.11-2024, Annex E).
    pub const fn is_40_mhz(self) -> bool {
        matches!(self, Self::GHZ2_4_MHZ40_ABOVE | Self::GHZ2_4_MHZ40_BELOW)
    }
}

/// The operating class that a BSS is in, as a frame of its access point names it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum OperatingClassSaid {
    /// The frame has no Supported Operating Classes element.
    #[default]
    Nothing,
    Operates(OperatingClass),
}

/// The longest elements of one announcement ([`ChannelSwitch::elements`]).
pub const CHANNEL_SWITCH_ELEMENTS_CAPACITY: usize = 8;

/// One channel switch announcement.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChannelSwitch {
    pub mode: ChannelSwitchMode,
    /// The new primary channel's number.
    pub channel_number: u8,
    /// Target beacon transmission times until the switch; 0 is any time
    /// from now.
    pub count: u8,
    /// The new operating class, which an extended announcement names.
    pub operating_class: Option<OperatingClass>,
    /// The new channel's secondary offset, which a Secondary Channel Offset
    /// element beside a Channel Switch Announcement names.
    pub secondary: SecondaryChannelOffset,
}

/// Why an announcement names no channel this crate represents.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChannelSwitchError {
    /// An element's length or a reserved value is wrong.
    Malformed,
    /// An operating class of a width other than 20 or 40 MHz, or unknown.
    UnsupportedOperatingClass(OperatingClass),
    /// The channel number and width are no valid channel.
    Channel(ChannelError),
}

impl ChannelSwitch {
    /// The channel the BSS moves to; `current` is the band an announcement
    /// without an operating class stays in. Without a secondary offset the
    /// new channel is 20 MHz wide (9.4.2.18).
    pub fn target(self, current: Band) -> Result<Channel, ChannelSwitchError> {
        let (band, width) = match self.operating_class {
            Some(class) => operating_class(class)?,
            None => (
                current,
                match self.secondary {
                    SecondaryChannelOffset::None => ChannelWidth::Mhz20,
                    SecondaryChannelOffset::Above => ChannelWidth::Mhz40Above,
                    SecondaryChannelOffset::Below => ChannelWidth::Mhz40Below,
                },
            ),
        };
        Channel::new(band, self.channel_number, width).map_err(ChannelSwitchError::Channel)
    }

    /// The announcement of a move to `channel` in `count` target beacon
    /// transmission times.
    pub fn to(channel: Channel, mode: ChannelSwitchMode, count: u8) -> Self {
        Self {
            mode,
            channel_number: channel.number(),
            count,
            operating_class: None,
            secondary: match channel.width() {
                ChannelWidth::Mhz20 => SecondaryChannelOffset::None,
                ChannelWidth::Mhz40Above => SecondaryChannelOffset::Above,
                ChannelWidth::Mhz40Below => SecondaryChannelOffset::Below,
            },
        }
    }

    /// The extended announcement of a move to `channel`, which names its
    /// operating class: the form a move to another band needs, as a plain
    /// announcement names a channel of the current band.
    pub fn extended_to(channel: Channel, mode: ChannelSwitchMode, count: u8) -> Self {
        Self {
            operating_class: Some(operating_class_of(channel)),
            ..Self::to(channel, mode, count)
        }
    }

    /// The announcement's elements and how many octets they are. An extended
    /// announcement is the Extended Channel Switch Announcement, whose
    /// operating class names the width; a plain one is the Channel Switch
    /// Announcement and, for a 40 MHz channel, the Secondary Channel Offset
    /// after it.
    pub fn elements(
        self,
    ) -> (
        [u8; CHANNEL_SWITCH_ELEMENTS_CAPACITY],
        Length<CHANNEL_SWITCH_ELEMENTS_CAPACITY>,
    ) {
        let mode = self.mode.wire().get();
        if let Some(class) = self.operating_class {
            return (
                [
                    ElementId::EXTENDED_CHANNEL_SWITCH_ANNOUNCEMENT.value(),
                    4,
                    mode,
                    class.value(),
                    self.channel_number,
                    self.count,
                    0,
                    0,
                ],
                Length::constant::<6>(),
            );
        }
        let id = ElementId::CHANNEL_SWITCH_ANNOUNCEMENT.value();
        let (channel, count) = (self.channel_number, self.count);
        match self.secondary {
            SecondaryChannelOffset::None => (
                [id, 3, mode, channel, count, 0, 0, 0],
                Length::constant::<5>(),
            ),
            offset => (
                [
                    id,
                    3,
                    mode,
                    channel,
                    count,
                    ElementId::SECONDARY_CHANNEL_OFFSET.value(),
                    1,
                    offset.wire().get(),
                ],
                Length::constant::<8>(),
            ),
        }
    }

    /// The Channel Switch Announcement action frame body: category, action
    /// and the elements, in the front of `out`; `None` when that is too short.
    pub fn encode_action(self, out: &mut [u8]) -> Option<&mut [u8]> {
        let (elements, length) = self.elements();
        let elements = length.prefix(&elements);
        let body = out.get_mut(..elements.len().checked_add(2)?)?;
        let (head, rest) = body.split_first_chunk_mut::<2>()?;
        *head = [
            ActionCategory::SPECTRUM_MANAGEMENT.value(),
            SpectrumManagementAction::CHANNEL_SWITCH_ANNOUNCEMENT.value(),
        ];
        oer_portable_values_wire::Writer::new(rest)
            .write(elements)
            .ok()?;
        Some(body)
    }
}

/// The announcement in the information elements `elements` of a beacon,
/// Probe Response or Channel Switch Announcement action: `None` without one.
/// An extended announcement takes precedence over a plain one.
pub fn parse_channel_switch(elements: &[u8]) -> Result<Option<ChannelSwitch>, ChannelSwitchError> {
    let mut plain = None;
    let mut extended = None;
    let mut secondary = SecondaryChannelOffset::None;
    let mut remaining = elements;
    while !remaining.is_empty() {
        let mut reader = oer_portable_values_wire::Reader::new(remaining);
        let &[id, length] = reader
            .array::<2>()
            .map_err(|_| ChannelSwitchError::Malformed)?;
        let body = reader
            .take(usize::from(length))
            .map_err(|_| ChannelSwitchError::Malformed)?;
        remaining = reader.remaining();
        match (ElementId::new(id), body) {
            (ElementId::CHANNEL_SWITCH_ANNOUNCEMENT, &[mode, channel, count]) => {
                plain = Some((ChannelSwitchMode::from_wire(mode)?, channel, count));
            }
            (ElementId::EXTENDED_CHANNEL_SWITCH_ANNOUNCEMENT, &[mode, class, channel, count]) => {
                extended = Some((
                    ChannelSwitchMode::from_wire(mode)?,
                    OperatingClass::new(class),
                    channel,
                    count,
                ));
            }
            (ElementId::SECONDARY_CHANNEL_OFFSET, &[value]) => {
                secondary = SecondaryChannelOffset::from_wire(value)?
            }
            (
                ElementId::CHANNEL_SWITCH_ANNOUNCEMENT
                | ElementId::EXTENDED_CHANNEL_SWITCH_ANNOUNCEMENT,
                _,
            )
            | (ElementId::SECONDARY_CHANNEL_OFFSET, _) => {
                return Err(ChannelSwitchError::Malformed);
            }
            _ => {}
        }
    }
    Ok(match (extended, plain) {
        (Some((mode, class, channel_number, count)), _) => Some(ChannelSwitch {
            mode,
            channel_number,
            count,
            operating_class: Some(class),
            secondary,
        }),
        (None, Some((mode, channel_number, count))) => Some(ChannelSwitch {
            mode,
            channel_number,
            count,
            operating_class: None,
            secondary,
        }),
        (None, None) => None,
    })
}

/// The announcement an action frame body carries: a Spectrum Management
/// Channel Switch Announcement, or a Public Extended Channel Switch
/// Announcement or its protected dual (IEEE Std 802.11-2024, 9.6.2.6, 9.6.7.7 and 9.6.10); `None` for
/// any other action. Whether the frame was protected is its caller's to know.
pub fn parse_channel_switch_action(
    body: &[u8],
) -> Result<Option<ChannelSwitch>, ChannelSwitchError> {
    let [category, action, fields @ ..] = body else {
        return Ok(None);
    };
    match (ActionCategory::new(*category), fields) {
        (ActionCategory::SPECTRUM_MANAGEMENT, elements)
            if SpectrumManagementAction::new(*action)
                == SpectrumManagementAction::CHANNEL_SWITCH_ANNOUNCEMENT =>
        {
            parse_channel_switch(elements)
        }
        (
            ActionCategory::PUBLIC | ActionCategory::PROTECTED_DUAL_OF_PUBLIC_ACTION,
            [mode, class, channel, count, elements @ ..],
        ) if PublicAction::new(*action) == PublicAction::EXTENDED_CHANNEL_SWITCH_ANNOUNCEMENT => {
            let secondary = parse_channel_switch(elements)?
                .map_or(SecondaryChannelOffset::None, |announcement| {
                    announcement.secondary
                });
            Ok(Some(ChannelSwitch {
                mode: ChannelSwitchMode::from_wire(*mode)?,
                channel_number: *channel,
                count: *count,
                operating_class: Some(OperatingClass::new(*class)),
                secondary,
            }))
        }
        _ => Ok(None),
    }
}

oer_portable_values_wire::bitfield! {
    /// The first octet of the Extended Capabilities field.
    ///
    /// SOURCE: IEEE Std 802.11-2024, 9.4.2.25, Table 9-192 (Extended Capabilities field).
    pub(crate) struct ExtendedCapabilities[3] (little) {
        /// 20/40 BSS Coexistence Management Support.
        pub coexistence_management, with_coexistence_management: bool = 0..1;
        pub extended_channel_switching, with_extended_channel_switching: bool = 2..3;
        /// BSS Transition.
        pub bss_transition, with_bss_transition: bool = 19..20;
        pub multiple_bssid, with_multiple_bssid: bool = 22..23;
    }
}

/// The Extended Capabilities element of an access point, which announces an extended channel switch and says
/// nothing else in it: the octets behind the last bit that is set are left out.
///
/// Who sets the bit says too that it is enabled for more than one regulatory domain
/// (IEEE Std 802.11-2024, 11.9.1), and such a station listens before it transmits when it enters a
/// domain (10.22.2). Ours enters none: its domain is its composition's, for its whole life.
pub(crate) const EXTENDED_CHANNEL_SWITCHING: [u8; 3] = [
    ElementId::EXTENDED_CAPABILITIES.value(),
    1,
    ExtendedCapabilities::from_bytes([0; 3])
        .with_extended_channel_switching(true)
        .to_bytes()[0],
];

/// The Extended Capabilities element of a station's request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum StationExtendedCapabilities {
    /// The octets behind the last bit that is set are left out.
    OfOneOctet([u8; 3]),
    OfThreeOctets([u8; 5]),
}

impl StationExtendedCapabilities {
    pub(crate) const LONGEST: usize = 5;

    /// Of a request with the HT Capabilities element `ht` and the HE Capabilities element `he`, where it has them: that the
    /// station follows an extended channel switch; that it takes and sends 20/40 BSS
    /// Coexistence Management frames where it is able of 40 MHz (IEEE Std 802.11-2024, 11.16); and, of an HE station,
    /// that it finds a network by another's beacon and reads the traffic map of a set (11.1.3.8.1), and that it answers a
    /// request to go to another network, which an HE station alone has to (11.21.7.1).
    ///
    /// The access point may shorten its set's map by that ([`crate::station_beacon::Tim::says`]).
    pub(crate) const fn of(ht: Option<&[u8; HT_CAPABILITY_IE_LEN]>, he: Option<&[u8; 24]>) -> Self {
        let wide = match ht {
            Some(&[_, _, first, second, ..]) => {
                HtCapabilityInfo::from_bytes([first, second]).width40()
            }
            None => false,
        };
        let id = ElementId::EXTENDED_CAPABILITIES.value();
        let [first, second, third] = ExtendedCapabilities::from_bytes([0; 3])
            .with_extended_channel_switching(true)
            .with_coexistence_management(wide)
            .with_bss_transition(he.is_some())
            .with_multiple_bssid(he.is_some())
            .to_bytes();
        match he {
            Some(_) => Self::OfThreeOctets([id, 3, first, second, third]),
            None => Self::OfOneOctet([id, 1, first]),
        }
    }

    pub(crate) const fn as_slice(&self) -> &[u8] {
        match self {
            Self::OfOneOctet(element) => element,
            Self::OfThreeOctets(element) => element,
        }
    }
}

/// The global operating classes that [`Channel`]s are of: four of 2.4 GHz, and three of each of the
/// four parts of 5 GHz.
const OPERATING_CLASSES: usize = 4 + 3 * 4;

/// The operating classes of a station: the one it operates in and all that it can, as its
/// Supported Operating Classes element says them. Whoever says that it follows an extended channel
/// switch says them too (IEEE Std 802.11-2024, 11.9.1, 11.9.2).
///
/// They are global classes, whatever country the station is in: its peer reads them without
/// its country's table (Annex E, Table E-4).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SupportedOperatingClasses {
    element: [u8; Self::CAPACITY],
    classes: Length<OPERATING_CLASSES>,
}

impl SupportedOperatingClasses {
    /// The element's octets with every class in it.
    pub(crate) const CAPACITY: usize = 3 + OPERATING_CLASSES;

    /// Of a station that operates on `current` and can on each of `channels`, which come in the order
    /// of its preference.
    pub fn new(current: Channel, channels: impl IntoIterator<Item = Channel>) -> Self {
        Self::of(current, channels.into_iter().map(operating_class_of))
    }

    /// Of a station that operates on `current` and can in each of `every`, which come in the order of
    /// its preference.
    pub(crate) fn of(current: Channel, every: impl Iterator<Item = OperatingClass>) -> Self {
        let mut element = [0; Self::CAPACITY];
        let mut classes = Length::ZERO;
        let [id, length, now, listed @ ..] = &mut element;
        let current = operating_class_of(current).value();
        for class in every.map(OperatingClass::value) {
            let known = classes.get();
            if !listed.iter().take(known).any(|other| *other == class)
                && let Some(next) = listed.get_mut(known)
                && let Ok(more) = Length::new(known.saturating_add(1))
            {
                *next = class;
                classes = more;
            }
        }
        *id = ElementId::SUPPORTED_OPERATING_CLASSES.value();
        *length = classes.to_u8().saturating_add(1);
        *now = current;
        Self { element, classes }
    }

    /// The element.
    pub(crate) fn as_bytes(&self) -> &[u8] {
        let length = self.classes.get().saturating_add(3);
        self.element.get(..length).unwrap_or(&self.element)
    }
}

/// The global operating class (IEEE Std 802.11-2024 Table E-4) of a 20 or
/// 40 MHz `channel`.
pub(crate) const fn operating_class_of(channel: Channel) -> OperatingClass {
    let number = channel.number();
    match (channel.band(), channel.width()) {
        (Band::Ghz2_4, ChannelWidth::Mhz20) => match number {
            14 => OperatingClass::GHZ2_4_MHZ20_CHANNEL_14,
            _ => OperatingClass::GHZ2_4_MHZ20,
        },
        (Band::Ghz2_4, ChannelWidth::Mhz40Above) => OperatingClass::GHZ2_4_MHZ40_ABOVE,
        (Band::Ghz2_4, ChannelWidth::Mhz40Below) => OperatingClass::GHZ2_4_MHZ40_BELOW,
        (Band::Ghz5, width) => {
            let [twenty, above, below] = match number {
                36..=48 => [
                    OperatingClass::GHZ5_36_MHZ20,
                    OperatingClass::GHZ5_36_MHZ40_ABOVE,
                    OperatingClass::GHZ5_36_MHZ40_BELOW,
                ],
                52..=64 => [
                    OperatingClass::GHZ5_52_MHZ20,
                    OperatingClass::GHZ5_52_MHZ40_ABOVE,
                    OperatingClass::GHZ5_52_MHZ40_BELOW,
                ],
                100..=144 => [
                    OperatingClass::GHZ5_100_MHZ20,
                    OperatingClass::GHZ5_100_MHZ40_ABOVE,
                    OperatingClass::GHZ5_100_MHZ40_BELOW,
                ],
                _ => [
                    OperatingClass::GHZ5_149_177_MHZ20,
                    OperatingClass::GHZ5_149_MHZ40_ABOVE,
                    OperatingClass::GHZ5_149_MHZ40_BELOW,
                ],
            };
            match width {
                ChannelWidth::Mhz20 => twenty,
                ChannelWidth::Mhz40Above => above,
                ChannelWidth::Mhz40Below => below,
            }
        }
    }
}

/// The band and width of a global operating class (IEEE Std 802.11-2024
/// Table E-4) of 20 or 40 MHz.
fn operating_class(class: OperatingClass) -> Result<(Band, ChannelWidth), ChannelSwitchError> {
    Ok(match class {
        OperatingClass::GHZ2_4_MHZ20 | OperatingClass::GHZ2_4_MHZ20_CHANNEL_14 => {
            (Band::Ghz2_4, ChannelWidth::Mhz20)
        }
        OperatingClass::GHZ2_4_MHZ40_ABOVE => (Band::Ghz2_4, ChannelWidth::Mhz40Above),
        OperatingClass::GHZ2_4_MHZ40_BELOW => (Band::Ghz2_4, ChannelWidth::Mhz40Below),
        OperatingClass::GHZ5_36_MHZ20
        | OperatingClass::GHZ5_52_MHZ20
        | OperatingClass::GHZ5_100_MHZ20
        | OperatingClass::GHZ5_149_MHZ20
        | OperatingClass::GHZ5_149_177_MHZ20 => (Band::Ghz5, ChannelWidth::Mhz20),
        OperatingClass::GHZ5_36_MHZ40_ABOVE
        | OperatingClass::GHZ5_52_MHZ40_ABOVE
        | OperatingClass::GHZ5_100_MHZ40_ABOVE
        | OperatingClass::GHZ5_149_MHZ40_ABOVE => (Band::Ghz5, ChannelWidth::Mhz40Above),
        OperatingClass::GHZ5_36_MHZ40_BELOW
        | OperatingClass::GHZ5_52_MHZ40_BELOW
        | OperatingClass::GHZ5_100_MHZ40_BELOW
        | OperatingClass::GHZ5_149_MHZ40_BELOW => (Band::Ghz5, ChannelWidth::Mhz40Below),
        class => return Err(ChannelSwitchError::UnsupportedOperatingClass(class)),
    })
}

#[cfg(test)]
mod tests;
