//! What an access point says of its country: where its network may be, and at what power.
//!
//! The Country element of a station that has operating classes names, for each class that its
//! network may be in, the class's channels and the most power that the country allows on each
//! (IEEE Std 802.11-2024, 9.4.2.7). The classes are the global ones, and the country's string says
//! so, so that a peer reads them without the country's own table (Annex E, Table E-4).

use oer_portable_values_bounded::Length;

use crate::channel::{Band, Channel, ChannelWidth};
use crate::channel_switch::{OperatingClass, operating_class_of};
use crate::element::ElementId;
use oer_portable_values_power::Dbm;

/// The Country String's third octet of a station that names global operating classes, those of
/// Table E-4 (IEEE Std 802.11-2024, Annex C, `dot11CountryString`).
const GLOBAL_CLASSES: u8 = 4;

/// The first octet of an Operating Triplet, which says that it is one: any above 200
/// (IEEE Std 802.11-2024, 9.4.2.7).
const OPERATING_TRIPLET: u8 = 201;

/// The octets of a Triplet field.
const TRIPLET: usize = 3;

/// The most triplets of one band's channels: one of each class and one of each channel, 5 GHz having
/// the more of both.
const TRIPLETS: usize = 3 * 4 + 2 * (8 + 12 + 8);

/// The element's identifier, its length and the country's string.
const HEAD: usize = 2 + 3;

/// The longest Country element: its triplets, and the octet that makes its length even.
pub const COUNTRY_ELEMENT_CAPACITY: usize = HEAD + TRIPLETS * TRIPLET + 1;

/// The country of an access point and the channels that its network may be on there, as its Country
/// element says them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BssCountry {
    element: [u8; COUNTRY_ELEMENT_CAPACITY],
    length: Length<COUNTRY_ELEMENT_CAPACITY>,
}

/// Channels of one class with one power, each the next one of the class behind the last.
#[derive(Clone, Copy)]
struct Run {
    first: u8,
    last: u8,
    channels: u8,
    power: Dbm,
}

impl BssCountry {
    /// Of the country whose code is `letters`, for a network of `band`: `ceilings` has the most power
    /// that the country allows on each channel that the network may be on.
    pub const fn new(
        letters: [u8; 2],
        band: Band,
        ceilings: &[Option<Dbm>; Channel::COUNT],
    ) -> Self {
        let mut element = [0; COUNTRY_ELEMENT_CAPACITY];
        let mut octets = HEAD;
        {
            let [id, _, first, second, table, triplets @ ..] = &mut element;
            *id = ElementId::COUNTRY.value();
            [*first, *second] = letters;
            *table = GLOBAL_CLASSES;
            let mut free = triplets.as_mut_slice();
            let mut class: Option<OperatingClass> = None;
            let mut run: Option<Run> = None;
            let mut widths: &[ChannelWidth] = &[
                ChannelWidth::Mhz20,
                ChannelWidth::Mhz40Above,
                ChannelWidth::Mhz40Below,
            ];
            // Of one width the channels of a class stand together in the table, the lowest first.
            while let [width, wider @ ..] = widths {
                widths = wider;
                let (mut channels, mut ceilings) = (Channel::ALL.as_slice(), ceilings.as_slice());
                while let ([channel, others @ ..], [ceiling, rest @ ..]) = (channels, ceilings) {
                    (channels, ceilings) = (others, rest);
                    let Some(power) = *ceiling else {
                        continue;
                    };
                    if channel.width() as u8 != *width as u8 || channel.band() as u8 != band as u8 {
                        continue;
                    }
                    let next = operating_class_of(*channel);
                    let within = matches!(class, Some(class) if class.value() == next.value());
                    run = match run {
                        Some(run) if within && run.goes_on(*channel, power) => Some(Run {
                            last: channel.number(),
                            channels: run.channels.saturating_add(1),
                            ..run
                        }),
                        ended => {
                            if let Some(run) = ended {
                                free = put(free, run.triplet());
                                octets = octets.saturating_add(TRIPLET);
                            }
                            if !within {
                                free = put(free, [OPERATING_TRIPLET, next.value(), 0]);
                                octets = octets.saturating_add(TRIPLET);
                                class = Some(next);
                            }
                            Some(Run {
                                first: channel.number(),
                                last: channel.number(),
                                channels: 1,
                                power,
                            })
                        }
                    };
                }
            }
            if let Some(run) = run {
                put(free, run.triplet());
                octets = octets.saturating_add(TRIPLET);
            }
        }
        // The padding: the element is of an even length, and so is what its Length field counts.
        let length = Length::clamped(octets.saturating_add(octets & 1));
        let [_, body, ..] = &mut element;
        *body = length.less(Length::<2>::constant::<2>()).to_u8();
        Self { element, length }
    }

    /// The element.
    pub fn as_bytes(&self) -> &[u8] {
        self.length.prefix(&self.element)
    }

    /// The operating classes that the network may be in.
    pub(crate) fn classes(&self) -> impl Iterator<Item = OperatingClass> {
        let triplets = self.as_bytes().get(HEAD..).unwrap_or(&[]);
        let mut triplets = oer_portable_values_wire::Reader::new(triplets);
        core::iter::from_fn(move || triplets.array::<TRIPLET>().ok()).filter_map(
            |&[first, class, _]| (first == OPERATING_TRIPLET).then_some(OperatingClass::new(class)),
        )
    }
}

impl Run {
    /// Whether `channel`, of the run's class, is the next one behind it with the same `power`.
    const fn goes_on(self, channel: Channel, power: Dbm) -> bool {
        // In the 2.4 GHz band the numbers of a group are one after another whatever its width, and in
        // the 5 GHz band as far apart as its channels are wide (IEEE Std 802.11-2024, 9.4.2.7).
        let step = match (channel.band(), channel.width()) {
            (Band::Ghz2_4, _) => 1,
            (Band::Ghz5, ChannelWidth::Mhz20) => 4,
            (Band::Ghz5, ChannelWidth::Mhz40Above | ChannelWidth::Mhz40Below) => 8,
        };
        self.power.get() == power.get() && channel.number().saturating_sub(self.last) == step
    }

    const fn triplet(self) -> [u8; TRIPLET] {
        [self.first, self.channels, self.power.get().cast_unsigned()]
    }
}

/// Put `triplet` at the front of `free`: what is free behind it. The capacity has a place for each.
const fn put(free: &mut [u8], triplet: [u8; TRIPLET]) -> &mut [u8] {
    match free {
        [first, second, third, rest @ ..] => {
            [*first, *second, *third] = triplet;
            rest
        }
        full => full,
    }
}

#[cfg(test)]
pub(crate) mod tests;
