//! The most power that a network lets its stations send at (IEEE Std 802.11-2024, 11.7.5, 11.7.6).
//!
//! An access point says it by a Country element and a Power Constraint element, or by Transmit Power Envelope elements.
//! Each frame that has them says the whole anew, so [`NetworkPower`] is read of one frame and holds until the next.
//!
//! Received bytes reach this module; nothing here panics on them.

use oer_portable_values_power::Dbm;

use crate::channel::{Band, Channel};
use crate::element::{Element, ElementId};
use crate::management::CapabilityInformation;

/// The most that a station of a network may radiate.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum NetworkPower {
    /// The network has no word in it.
    #[default]
    Unlimited,
    /// So much, by its antenna's gain (EIRP).
    AtMost(Dbm),
}

/// The first octet of an Operating Triplet is above this one's, and a channel's number is not (9.4.2.7).
const LAST_CHANNEL: u8 = 200;

oer_portable_values_wire::bitfield! {
    /// The Transmit Power Information field.
    /// SOURCE: IEEE Std 802.11-2024, 9.4.2.160, Figure 9-713.
    struct TransmitPowerInformation[1] (little) {
        count, with_count: u8 = 0..3;
        interpretation, with_interpretation: u8 = 3..6;
    }
}

oer_portable_values_wire::octet_code! { "oer_protocols_ieee80211_wire::network_power";
    /// What a Transmit Power Envelope element says the powers of.
    ///
    /// SOURCE: IEEE Std 802.11-2024, 9.4.2.160, Table 9-318.
    PowerInterpretation {
        LOCAL_EIRP = 0,
        LOCAL_EIRP_DENSITY = 1,
        REGULATORY_CLIENT_EIRP = 2,
        REGULATORY_CLIENT_EIRP_DENSITY = 3,
        ADDITIONAL_REGULATORY_CLIENT_EIRP = 4,
        ADDITIONAL_REGULATORY_CLIENT_EIRP_DENSITY = 5,
    }
}

impl NetworkPower {
    /// What a network of this `capability` and these `elements`, by a beacon or a Probe Response, says of
    /// `band`, where it is on the channel `primary`; `None`: the frame does not name it, and the least of all channels holds.
    ///
    /// A network whose Spectrum Management bit is clear asks nothing of a station that does not manage the spectrum by
    /// itself (11.7.1), whatever its elements say. The least of these holds:
    ///
    /// - the Country element's maximum on the channel, a regulator's;
    /// - that less the Power Constraint, the network's own, unless an envelope has it for 20 and for 40 MHz;
    /// - an envelope's local maximum and its regulator's for a client, each as a radiated power and the lesser of 20 and
    ///   40 MHz: the radio has one table of powers for both widths.
    pub fn said<'a>(
        capability: CapabilityInformation,
        elements: impl Iterator<Item = Element<'a>>,
        (band, primary): (Band, Option<Channel>),
    ) -> Self {
        if !capability.spectrum_management() {
            return Self::Unlimited;
        }
        let mut country = Self::Unlimited;
        let mut constraint = 0;
        let mut envelope = Envelope::Absent;
        let mut enveloped = Self::Unlimited;
        let mut unknown = false;
        for element in elements {
            match (element.id, element.body) {
                (ElementId::COUNTRY, [_, _, _, triplets @ ..]) => {
                    country = country.or_less(on_channel(triplets, band, primary));
                }
                (ElementId::POWER_CONSTRAINT, [decibels]) => constraint = *decibels,
                (ElementId::TRANSMIT_POWER_ENVELOPE, [information, powers @ ..]) if !unknown => {
                    let information = TransmitPowerInformation::from_bytes([*information]);
                    let of = PowerInterpretation::new(information.interpretation());
                    // Behind one that is not known the others are not read (10.22.4).
                    if of.value()
                        > PowerInterpretation::ADDITIONAL_REGULATORY_CLIENT_EIRP_DENSITY.value()
                    {
                        unknown = true;
                        continue;
                    }
                    let local = of == PowerInterpretation::LOCAL_EIRP;
                    if !local && of != PowerInterpretation::REGULATORY_CLIENT_EIRP {
                        continue;
                    }
                    let widths = match (information.count(), powers) {
                        (0, [narrow, ..]) => [Some(*narrow), None],
                        (1..=3, [narrow, wide, ..]) => [Some(*narrow), Some(*wide)],
                        _ => continue,
                    };
                    if let (true, [Some(_), Some(_)]) = (local, widths) {
                        envelope = Envelope::OfBothWidths;
                    }
                    for power in widths.into_iter().flatten() {
                        enveloped = enveloped.or_less(half_steps(power));
                    }
                }
                _ => {}
            }
        }
        let local = match (country, envelope) {
            (Self::AtMost(most), Envelope::Absent) => {
                let less = i16::from(most.get()).saturating_sub(constraint.into());
                Self::AtMost(Dbm::new(i8::try_from(less).unwrap_or(i8::MIN)))
            }
            (country, _) => country,
        };
        local.or_less(enveloped)
    }

    /// The lesser of the two.
    #[must_use]
    pub fn or_less(self, other: Self) -> Self {
        match (self, other) {
            (Self::AtMost(one), Self::AtMost(another)) => Self::AtMost(one.min(another)),
            (limit, Self::Unlimited) | (Self::Unlimited, limit) => limit,
        }
    }
}

/// Whether an envelope has the network's own maximum for 20 and for 40 MHz, in whose place no constraint is read.
#[derive(Clone, Copy)]
enum Envelope {
    Absent,
    OfBothWidths,
}

/// The least maximum of the `triplets` of a Country element that have `primary` among their channels.
fn on_channel(triplets: &[u8], band: Band, primary: Option<Channel>) -> NetworkPower {
    // Of what stands behind the last whole triplet there is an octet of padding at the most.
    let mut reader = oer_portable_values_wire::Reader::new(triplets);
    core::iter::from_fn(|| reader.array::<3>().ok())
        .filter(|&&[first, channels, _]| {
            // In the 2.4 GHz band the numbers of a group are one after another, else as far apart as its channels are wide,
            // 20 MHz at the least.
            let within = |behind: u8| match band {
                Band::Ghz2_4 => behind < channels,
                Band::Ghz5 => behind / 4 < channels && behind % 4 == 0,
            };
            first <= LAST_CHANNEL
                && primary
                    .is_none_or(|primary| primary.number().checked_sub(first).is_some_and(within))
        })
        .map(|&[_, _, most]| NetworkPower::AtMost(Dbm::new(most.cast_signed())))
        .fold(NetworkPower::Unlimited, NetworkPower::or_less)
}

/// A power in half a dBm, as an envelope has it, in whole dBm below it. The largest says that there is no limit.
const fn half_steps(power: u8) -> NetworkPower {
    match power.cast_signed() {
        i8::MAX => NetworkPower::Unlimited,
        halves => NetworkPower::AtMost(Dbm::new(halves >> 1)),
    }
}

#[cfg(test)]
mod tests;
