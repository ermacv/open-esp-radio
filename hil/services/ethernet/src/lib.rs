#![no_std]
#![forbid(unsafe_code)]
//! The HIL Ethernet service: a wire between the host and a network of the
//! device. The host gives the device whole frames and takes the device's, each
//! in parts that fit a message, and asks what the network counted.
//!
//! The messages are shared by the image, which serves them through [`Request`]
//! and [`Carrier`], and the host scenario, which is the other end of the wire.

use oer_portable_values_bounded::{Length, copy};
use postcard_schema::Schema;
use serde::{Deserialize, Serialize};

/// The longest frame: an Ethernet header and 1 500 octets, no checksum.
pub const MAX_FRAME: usize = 1514;
/// The octets of one part.
pub const PART: usize = 512;

oer_protocols_hil_protocol::messages! {
    endpoint Give = "ethernet/give" => Given;
    topic Given = "ethernet/given";
    endpoint Take = "ethernet/take" => Taken;
    topic Taken = "ethernet/taken";
    endpoint Work = "ethernet/work" => Worked;
    topic Worked = "ethernet/worked";
}

/// Whether more parts of a frame follow this one.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Rest {
    Follows,
    /// The frame is whole.
    None,
}

/// A part of a frame.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Part {
    /// The octets of the frame before these: 0 begins a frame, whatever was
    /// given of another.
    pub before: u16,
    pub octets: heapless::Vec<u8, PART>,
    pub rest: Rest,
}

/// The host's next part of a frame for the device.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Give(pub Part);

/// The answer to [`Give`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Given {
    Taken,
    /// The device has no place for a frame now: give this part, a frame's first,
    /// again.
    Full,
    /// These are not the frame's next octets: `before` it has.
    Gap {
        before: u16,
    },
    /// Longer than [`MAX_FRAME`].
    TooLong,
}

/// Ask for the next part of the device's oldest frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Take;

/// The answer to [`Take`]: none if the device has no frame that was not taken.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Taken(pub Option<Part>);

/// Ask what the device's network counted since this was asked last.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Work;

/// The answer to [`Work`]: the counts of the network's diagnostics
/// (`protocols/network/runtime`, "Diagnostics").
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Worked {
    pub turns: u32,
    pub walked: u32,
    pub told: u32,
    pub materialised: u32,
    pub cycles: Cycles,
}

/// Cycles of the network's hart in each stage of its turns, and in the wait
/// between them.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Cycles {
    pub intake: u64,
    pub returns: u64,
    pub receive: u64,
    pub notices: u64,
    pub publish: u64,
    pub settle: u64,
    /// What came home while the network waited.
    pub waiting: u64,
}

oer_protocols_hil_agent::service! {
    /// The Ethernet service's requests.
    pub enum Request (sessions = false, observer = Observer, commands = Command, commander = Commander) {
        Give(Give) => observe give,
        Take(Take) => observe take,
        Work(Work) => command work,
    }
}

/// One frame. It stays in its place: whoever writes or reads it is lent that.
#[derive(Debug, Eq, PartialEq)]
pub struct Frame {
    length: Length<MAX_FRAME>,
    octets: [u8; MAX_FRAME],
}

impl Frame {
    pub const EMPTY: Self = Self {
        length: Length::ZERO,
        octets: [0; MAX_FRAME],
    };

    /// The frame's octets.
    #[must_use]
    pub fn octets(&self) -> &[u8] {
        self.length.prefix(&self.octets)
    }

    /// `length` octets of a frame that is to be written whole; `None` past
    /// [`MAX_FRAME`].
    pub fn of(&mut self, length: usize) -> Option<&mut [u8]> {
        self.length = Length::new(length).ok()?;
        Some(self.length.prefix_mut(&mut self.octets))
    }

    /// Hold nothing.
    pub fn clear(&mut self) {
        self.length = Length::ZERO;
    }

    /// Put `more` behind what is there.
    fn extend(&mut self, more: &[u8]) -> Result<(), PastFrame> {
        let before = self.length.get();
        let length = before
            .checked_add(more.len())
            .and_then(|length| Length::new(length).ok())
            .ok_or(PastFrame)?;
        copy(
            self.octets.get_mut(before..length.get()).ok_or(PastFrame)?,
            more,
        );
        self.length = length;
        Ok(())
    }

    /// As many octets as fit a part, from `before` on.
    fn part(&self, before: usize) -> Part {
        part_of(self.octets().get(before..).unwrap_or_default(), before)
    }
}

/// More octets than a frame has.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct PastFrame;

/// The device's end of the wire, where whole frames go and come. A frame is written and read
/// in a place of the wire's own.
pub trait Wire {
    /// The place of the host's next frame, the same until it is given; none while the
    /// network has them all. A place that was given before is empty.
    fn coming(&mut self) -> Option<&mut Frame>;

    /// Hand the frame in [`Self::coming`] to the network.
    fn give(&mut self);

    /// The network's oldest frame, the same until it is taken.
    fn going(&mut self) -> Option<&Frame>;

    /// The host has all of [`Self::going`].
    fn taken(&mut self);
}

/// The handler of the frames: it puts the host's parts together and takes the
/// device's frames apart, in the places of `W`.
pub struct Carrier<W> {
    wire: W,
    /// How many octets of the device's oldest frame the host has.
    told: Length<MAX_FRAME>,
}

impl<W: Wire> Carrier<W> {
    pub const fn new(wire: W) -> Self {
        Self {
            wire,
            told: Length::ZERO,
        }
    }
}

impl<W: Wire> Observer for Carrier<W> {
    fn give(&mut self, Give(part): Give) -> Given {
        let Some(coming) = self.wire.coming() else {
            return match part.before {
                0 => Given::Full,
                // Nothing of a frame came, as none has a place.
                _ => Given::Gap { before: 0 },
            };
        };
        if part.before == 0 {
            coming.clear();
        }
        if coming.length.to_u16() != part.before {
            return Given::Gap {
                before: coming.length.to_u16(),
            };
        }
        if coming.extend(&part.octets).is_err() {
            return Given::TooLong;
        }
        if part.rest == Rest::None {
            self.wire.give();
        }
        Given::Taken
    }

    fn take(&mut self, Take: Take) -> Taken {
        let Some(going) = self.wire.going() else {
            return Taken(None);
        };
        let part = going.part(self.told.get());
        self.told = match part.rest {
            Rest::Follows => Length::new(self.told.get().saturating_add(part.octets.len()))
                .unwrap_or(Length::ZERO),
            Rest::None => {
                self.wire.taken();
                Length::ZERO
            }
        };
        Taken(Some(part))
    }
}

/// `frame` in the parts a host gives it in: one at least.
pub fn parts(frame: &[u8]) -> impl Iterator<Item = Part> {
    let mut next = Some(0_usize);
    core::iter::from_fn(move || {
        let before = next?;
        let left = frame.get(before..).unwrap_or_default();
        let part = part_of(left, before);
        next = match part.rest {
            Rest::Follows => Some(before.saturating_add(part.octets.len())),
            Rest::None => None,
        };
        Some(part)
    })
}

/// As many of the octets `left` as fit a part, which lies behind `before`.
fn part_of(left: &[u8], before: usize) -> Part {
    let (now, rest) = match left.split_at_checked(PART) {
        Some((now, behind)) if !behind.is_empty() => (now, Rest::Follows),
        _ => (left, Rest::None),
    };
    Part {
        before: u16::try_from(before).unwrap_or(u16::MAX),
        octets: heapless::Vec::from_slice(now).unwrap_or_default(),
        rest,
    }
}

#[cfg(test)]
mod tests;
