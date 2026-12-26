#![no_std]
#![forbid(unsafe_code)]
//! The HIL Ethernet service: a wire between the host and a network of the
//! device. The host gives the device whole frames and is told the device's by a stream, each
//! in parts that fit a message, and asks what the network counted.
//!
//! The messages are shared by the image, which serves them through [`Request`]
//! and [`Carrier`], and the host scenario, which is the other end of the wire.

use core::task::{Context, Poll};

use oer_portable_values_bounded::{Length, copy};
use oer_protocols_host_link_device::serve;
use postcard_schema::Schema;
use serde::{Deserialize, Serialize};

/// The longest frame: an Ethernet header and 1 500 octets, no checksum.
pub const MAX_FRAME: usize = 1514;
/// The octets of one part.
pub const PART: usize = 512;

oer_protocols_host_link_wire::messages! {
    endpoint Give<'p> = "ethernet/give" => Given;
    topic Given = "ethernet/given";
    stream Frames = "ethernet/frames" => Opened, Part<'a>;
    topic Opened = "ethernet/opened";
    topic Part<'p> = "ethernet/part";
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

/// A part of a frame. Its octets lie where the frame does, or in the link's frame it came in.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Part<'p> {
    /// The octets of the frame before these: 0 begins a frame, whatever was
    /// given of another.
    pub before: u16,
    /// [`PART`] at the most.
    pub octets: &'p [u8],
    pub rest: Rest,
}

/// The host's next part of a frame for the device.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Give<'p>(#[serde(borrow)] pub Part<'p>);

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

/// Open the stream of the device's frames: each event is a [`Part`], a frame's behind one another
/// and the frames in their order. A frame that was not told whole is told again from its first.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Frames;

/// The answer to [`Frames`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Opened;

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
    pub publish: u64,
    pub settle: u64,
    /// What came home while the network waited.
    pub waiting: u64,
}

oer_protocols_host_link_device::service! {
    /// The Ethernet service's requests.
    pub enum Request (observer = Observer, commands = Command, commander = Commander) {
        Give(Give<'_>) => observe give,
        Frames(Frames) => stream frames (poll_part, next_part),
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

    /// Room for the longest frame, whose octets [`Self::holds`] counts once they are written.
    pub const fn room(&mut self) -> &mut [u8] {
        &mut self.octets
    }

    /// Hold the first `length` octets of the [`Self::room`], [`MAX_FRAME`] at the most.
    pub fn holds(&mut self, length: usize) {
        self.length = Length::clamped(length);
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
    fn part(&self, before: usize) -> Part<'_> {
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

    /// Ready if [`Self::going`] has a frame; if not, `cx` hears of one.
    fn poll_going(&mut self, cx: &mut Context<'_>) -> Poll<()>;

    /// All of [`Self::going`] was told.
    fn taken(&mut self);
}

/// The handler of the frames: it puts the host's parts together and takes the
/// device's frames apart, in the places of `W`.
pub struct Carrier<W> {
    wire: W,
    told: Told,
}

/// What the stream told of the device's oldest frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Told {
    /// So many of its octets.
    Part(Length<MAX_FRAME>),
    /// All of it. Its place goes home at the next look, since the last part is told from where
    /// the frame lies.
    Whole,
}

impl<W: Wire> Carrier<W> {
    pub const fn new(wire: W) -> Self {
        Self {
            wire,
            told: Told::Part(Length::ZERO),
        }
    }
}

impl<W: Wire> Carrier<W> {
    /// Let the frame go that was told whole.
    fn let_go(&mut self) {
        if self.told == Told::Whole {
            self.wire.taken();
            self.told = Told::Part(Length::ZERO);
        }
    }
}

impl<W: Wire> Observer for Carrier<W> {
    fn give(&mut self, Give(part): Give<'_>) -> Given {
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
        if coming.extend(part.octets).is_err() {
            return Given::TooLong;
        }
        if part.rest == Rest::None {
            self.wire.give();
        }
        Given::Taken
    }

    fn frames(&mut self, Frames: Frames) -> serve::Opened<Opened> {
        self.let_go();
        self.told = Told::Part(Length::ZERO);
        serve::Opened::Stream(Opened)
    }

    fn poll_part(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        self.let_go();
        self.wire.poll_going(cx)
    }

    fn next_part(&mut self) -> Option<Part<'_>> {
        self.let_go();
        let Told::Part(told) = self.told else {
            return None;
        };
        let part = self.wire.going()?.part(told.get());
        self.told = match part.rest {
            Rest::Follows => Told::Part(
                Length::new(told.get().saturating_add(part.octets.len())).unwrap_or(Length::ZERO),
            ),
            Rest::None => Told::Whole,
        };
        Some(part)
    }
}

/// `frame` in the parts a host gives it in: one at least.
pub fn parts(frame: &[u8]) -> impl Iterator<Item = Part<'_>> {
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
fn part_of(left: &[u8], before: usize) -> Part<'_> {
    let (now, rest) = match left.split_at_checked(PART) {
        Some((now, behind)) if !behind.is_empty() => (now, Rest::Follows),
        _ => (left, Rest::None),
    };
    Part {
        before: u16::try_from(before).unwrap_or(u16::MAX),
        octets: now,
        rest,
    }
}

#[cfg(test)]
mod tests;
