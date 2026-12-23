#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]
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
    /// The frame is whole and the device has no room for it now: give this part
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

/// One frame, by value.
#[derive(Clone, Debug, Eq, PartialEq)]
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

/// Whether the wire took a frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Handed {
    Taken,
    /// There is no room now.
    Full,
}

/// Whether the wire had a frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Came {
    Frame,
    Nothing,
}

/// The device's end of the wire, where whole frames go and come.
pub trait Wire {
    /// Hand a frame of the host's to the network.
    fn give(&mut self, frame: &Frame) -> Handed;

    /// Put the network's next frame in `place`, if there is one.
    fn take(&mut self, place: &mut Frame) -> Came;
}

/// The handler of the frames: it puts the host's parts together and takes the
/// device's frames apart, over `W`. Both frames lie in it.
pub struct Carrier<W> {
    wire: W,
    /// What came of the host's frame.
    coming: Frame,
    /// The device's frame on its way to the host.
    going: Frame,
    told: Told,
}

/// How much of the device's frame the host has.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Told {
    /// All: the next one's turn.
    Whole,
    Octets(usize),
}

impl<W: Wire> Carrier<W> {
    pub const fn new(wire: W) -> Self {
        Self {
            wire,
            coming: Frame::EMPTY,
            going: Frame::EMPTY,
            told: Told::Whole,
        }
    }
}

impl<W: Wire> Observer for Carrier<W> {
    fn give(&mut self, Give(part): Give) -> Given {
        if part.before == 0 {
            self.coming.length = Length::ZERO;
        }
        let before = self.coming.length;
        if before.to_u16() != part.before {
            return Given::Gap {
                before: before.to_u16(),
            };
        }
        if self.coming.extend(&part.octets).is_err() {
            return Given::TooLong;
        }
        if part.rest == Rest::Follows {
            return Given::Taken;
        }
        match self.wire.give(&self.coming) {
            Handed::Taken => {
                self.coming.length = Length::ZERO;
                Given::Taken
            }
            Handed::Full => {
                // The last part comes again.
                self.coming.length = before;
                Given::Full
            }
        }
    }

    fn take(&mut self, Take: Take) -> Taken {
        let before = match self.told {
            Told::Octets(before) => before,
            Told::Whole if self.wire.take(&mut self.going) == Came::Frame => 0,
            Told::Whole => return Taken(None),
        };
        let part = self.going.part(before);
        self.told = match part.rest {
            Rest::Follows => Told::Octets(before.saturating_add(part.octets.len())),
            Rest::None => Told::Whole,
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
