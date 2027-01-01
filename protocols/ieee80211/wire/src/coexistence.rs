//! What is said of 40 MHz between neighbours in the 2.4 GHz band: which networks stand against it, how an
//! access point has its stations look for them, and their report (IEEE Std 802.11-2024, 9.4.2.56 to
//! 9.4.2.58, 9.6.7.2, 11.15.12 and 11.16).
//!
//! [`BssCoexistence`] reads a frame that names a BSS, its own access point's as a neighbour's.
//! [`Coexistence`] is the 20/40 BSS Coexistence Management frame, a Public Action frame. Who looks, when and
//! for how long is its caller's.
//!
//! Received bytes reach this module; nothing here panics on them.

use oer_portable_time_values::Duration;
use oer_portable_values_bounded::{Length, Set};

use crate::action::{ActionCategory, PublicAction};
use crate::channel::Ghz2_4Primary;
use crate::channel_switch::{ExtendedCapabilities, OperatingClass, OperatingClassSaid};
use crate::element::{Element, ElementId};
use crate::ht::{HT_CAPABILITY_IE_LEN, HtCapabilityInfo};
use crate::station_beacon::FIXED_BEACON_LENGTH;
use crate::tsf::TimeUnits;

oer_portable_values_wire::bitfield! {
    /// The octets of an Overlapping BSS Scan Parameters element.
    ///
    /// SOURCE: IEEE Std 802.11-2024, 9.4.2.57, Figure 9-465.
    struct ParametersField[14] (little) {
        passive_dwell, with_passive_dwell: u16 = 0..16;
        active_dwell, with_active_dwell: u16 = 16..32;
        interval_seconds, with_interval_seconds: u16 = 32..48;
        passive_total, with_passive_total: u16 = 48..64;
        active_total, with_active_total: u16 = 64..80;
        delay_factor, with_delay_factor: u16 = 80..96;
        activity_threshold, with_activity_threshold: u16 = 96..112;
    }
}

/// For how long a channel is scanned at the least.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScanTimes {
    /// At a stretch.
    pub dwell: TimeUnits,
    /// In all, within one scan.
    pub total: TimeUnits,
}

/// How an access point has its stations look for overlapping networks. Each value is within the range of
/// its MIB attribute.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OverlapScanParameters {
    passive: ScanTimes,
    active: ScanTimes,
    interval_seconds: u16,
}

impl OverlapScanParameters {
    /// Those of who was told none.
    ///
    /// SOURCE: IEEE Std 802.11-2024, C.3 (the DEFVAL of dot11OBSSScanPassiveDwell,
    /// dot11OBSSScanPassiveTotalPerChannel, dot11OBSSScanActiveDwell, dot11OBSSScanActiveTotalPerChannel
    /// and dot11BSSWidthTriggerScanInterval).
    pub const DEFAULT: Self = Self {
        passive: ScanTimes {
            dwell: TimeUnits::new(20),
            total: TimeUnits::new(200),
        },
        active: ScanTimes {
            dwell: TimeUnits::new(10),
            total: TimeUnits::new(20),
        },
        interval_seconds: 300,
    };

    /// Those of the body of an Overlapping BSS Scan Parameters element; `None` of one with another
    /// length or with a value that its attribute cannot have.
    ///
    /// SOURCE: IEEE Std 802.11-2024, C.3 (the SYNTAX of the same attributes, of
    /// dot11BSSWidthChannelTransitionDelayFactor and of dot11OBSSScanActivityThreshold).
    fn read(body: &[u8]) -> Option<Self> {
        let field = ParametersField::from_bytes(*<&[u8; 14]>::try_from(body).ok()?);
        let held = matches!(field.passive_dwell(), 5..=1_000)
            && matches!(field.active_dwell(), 10..=1_000)
            && matches!(field.interval_seconds(), 10..=900)
            && matches!(field.passive_total(), 200..=10_000)
            && matches!(field.active_total(), 20..=10_000)
            && matches!(field.delay_factor(), 5..=100)
            && matches!(field.activity_threshold(), 0..=100);
        held.then(|| Self {
            passive: ScanTimes {
                dwell: TimeUnits::new(field.passive_dwell()),
                total: TimeUnits::new(field.passive_total()),
            },
            active: ScanTimes {
                dwell: TimeUnits::new(field.active_dwell()),
                total: TimeUnits::new(field.active_total()),
            },
            interval_seconds: field.interval_seconds(),
        })
    }

    /// Of a scan by listening.
    pub const fn passive(self) -> ScanTimes {
        self.passive
    }

    /// Of a scan by Probe Requests.
    pub const fn active(self) -> ScanTimes {
        self.active
    }

    /// Within which time every channel is scanned once: 10 s at the least, 900 s at the most.
    pub const fn interval(self) -> Duration {
        Duration::from_secs(self.interval_seconds as u32)
    }
}

/// What a BSS says of 40 MHz in its HT Capabilities.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HtSaid {
    /// It has no HT Capabilities: it is no HT BSS.
    Nothing,
    Has {
        /// What it is able of, whatever width it runs at.
        able: HtWidth,
        /// What it has to say of a BSS of 40 MHz around it.
        around: FortyMhzAround,
    },
}

/// The Supported Channel Width Set of an HT BSS (9.4.2.54.2).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HtWidth {
    Mhz20,
    /// 40 MHz as well as 20.
    Mhz40,
}

/// Whether one may be around the sender (11.15.11).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FortyMhzAround {
    Allowed,
    Intolerant,
}

/// What a Beacon, a Probe Response or an Association Response says of its BSS and 40 MHz.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BssCoexistence {
    pub ht: HtSaid,
    /// The primary channel that its DSSS Parameter Set names, if it is one of the band's.
    pub channel: Option<Ghz2_4Primary>,
    pub class: OperatingClassSaid,
    /// It takes 20/40 BSS Coexistence Management frames: nobody sends one to who does not (11.16).
    pub takes_reports: bool,
    /// How its stations are to look for others, where it says so with values that hold.
    pub parameters: Option<OverlapScanParameters>,
}

impl BssCoexistence {
    /// Of the MPDU of a Beacon or a Probe Response without HT Control; `None` as [`Self::read`] says.
    pub fn of_beacon(mpdu: &[u8]) -> Option<Self> {
        Self::read(mpdu.get(FIXED_BEACON_LENGTH..)?)
    }

    /// Of the information elements `elements`; `None` where they are cut short, or where the HT
    /// Capabilities are of another length: a BSS is not known then to have none.
    pub fn read(elements: &[u8]) -> Option<Self> {
        let (mut channel, mut parameters) = (None, None);
        let mut ht = HtSaid::Nothing;
        let mut class = OperatingClassSaid::Nothing;
        let mut takes_reports = false;
        let mut remaining = elements;
        while !remaining.is_empty() {
            let (element, rest) = Element::split(remaining)?;
            remaining = rest;
            match (element.id, element.body) {
                (ElementId::HT_CAPABILITIES, [first, second, ..])
                    if element.bytes.len() == HT_CAPABILITY_IE_LEN =>
                {
                    let info = HtCapabilityInfo::from_bytes([*first, *second]);
                    ht = HtSaid::Has {
                        able: match info.width40() {
                            true => HtWidth::Mhz40,
                            false => HtWidth::Mhz20,
                        },
                        around: match info.forty_mhz_intolerant() {
                            true => FortyMhzAround::Intolerant,
                            false => FortyMhzAround::Allowed,
                        },
                    };
                }
                // One of another length says that there is HT, and not what.
                (ElementId::HT_CAPABILITIES, _) => return None,
                (ElementId::DSSS_PARAMETER_SET, [number]) => {
                    channel = Ghz2_4Primary::new(*number);
                }
                (ElementId::SUPPORTED_OPERATING_CLASSES, [current, ..]) => {
                    class = OperatingClassSaid::Operates(OperatingClass::new(*current));
                }
                (ElementId::EXTENDED_CAPABILITIES, [first, ..]) => {
                    takes_reports =
                        ExtendedCapabilities::from_bytes([*first, 0, 0]).coexistence_management();
                }
                (ElementId::OVERLAPPING_BSS_SCAN_PARAMETERS, body) => {
                    parameters = OverlapScanParameters::read(body);
                }
                _ => {}
            }
        }
        Some(Self {
            ht,
            channel,
            class,
            takes_reports,
            parameters,
        })
    }
}

oer_portable_values_wire::bitfield! {
    /// The 20/40 BSS Coexistence Information field.
    ///
    /// SOURCE: IEEE Std 802.11-2024, 9.4.2.58, Figure 9-467.
    pub struct Coexistence[1] (little) {
        /// The receiver is asked for its own frame.
        pub information_request, with_information_request: bool = 0..1;
        /// The sender wants no 40 MHz BSS around it (11.15.11).
        pub forty_mhz_intolerant, with_forty_mhz_intolerant: bool = 1..2;
        /// The access point is to run its BSS at 20 MHz: its station heard somebody who wants no 40 MHz.
        pub twenty_mhz_request, with_twenty_mhz_request: bool = 2..3;
    }
}

/// The channels of one operating class on which a BSS without HT was heard.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IntolerantChannels {
    /// The class that the BSSs said they are in, or [`OperatingClass::UNKNOWN`].
    pub class: OperatingClass,
    pub channels: Set<Ghz2_4Primary>,
}

/// Octets of a 20/40 BSS Intolerant Channel Report element with every channel of the band.
const LONGEST_REPORT: usize = 3 + Ghz2_4Primary::COUNT;

impl IntolerantChannels {
    /// Its 20/40 BSS Intolerant Channel Report element (9.4.2.56).
    fn element(self) -> ([u8; LONGEST_REPORT], Length<LONGEST_REPORT>) {
        let mut element = [0; LONGEST_REPORT];
        let mut length = Length::constant::<3>();
        let [id, body, class, list @ ..] = &mut element;
        for (place, channel) in list.iter_mut().zip(self.channels.members()) {
            *place = channel.number();
            // One octet a channel, of which there are as many as places.
            if let Ok(more) = Length::new(length.get().saturating_add(1)) {
                length = more;
            }
        }
        *id = ElementId::INTOLERANT_CHANNEL_REPORT.value();
        *body = length.to_u8().saturating_sub(2);
        *class = self.class.value();
        (element, length)
    }
}

impl Coexistence {
    /// The Action field of a frame that says nothing yet.
    pub const NOTHING: Self = Self::from_bytes([0]);

    /// Octets of the Action field with `CLASSES` operating classes and every channel in each.
    pub const fn capacity<const CLASSES: usize>() -> usize {
        const {
            // The category, the action and the 20/40 BSS Coexistence element are in front.
            CLASSES * LONGEST_REPORT + 5
        }
    }

    /// The Action field of a 20/40 BSS Coexistence Management frame, in the front of `out`: this, and a report
    /// of each of `reports` that has a channel. `None` when `out` is too short.
    pub fn encode_action(
        self,
        reports: impl IntoIterator<Item = IntolerantChannels>,
        out: &mut [u8],
    ) -> Option<&mut [u8]> {
        let mut writer = oer_portable_values_wire::Writer::new(&mut *out);
        writer
            .write(&[
                ActionCategory::PUBLIC.value(),
                PublicAction::COEXISTENCE_MANAGEMENT.value(),
                ElementId::BSS_COEXISTENCE.value(),
                1,
            ])
            .ok()?;
        writer.write(&self.to_bytes()).ok()?;
        for report in reports {
            if !report.channels.is_empty() {
                let (element, length) = report.element();
                writer.write(length.prefix(&element)).ok()?;
            }
        }
        let written = writer.written();
        out.get_mut(..written)
    }

    /// Of the Action field `body`; `None` of any other action, and of one without the 20/40 BSS Coexistence
    /// element, which has to be the first.
    pub fn parse_action(body: &[u8]) -> Option<Self> {
        let [category, action, elements @ ..] = body else {
            return None;
        };
        if ActionCategory::new(*category) != ActionCategory::PUBLIC
            || PublicAction::new(*action) != PublicAction::COEXISTENCE_MANAGEMENT
        {
            return None;
        }
        let (element, _) = Element::split(elements)?;
        match (element.id, element.body) {
            (ElementId::BSS_COEXISTENCE, [information]) => Some(Self::from_bytes([*information])),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests;
