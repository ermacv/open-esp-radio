//! What the numbers of a sender's frames say of those that did not come.

use core::num::NonZeroU16;

use crate::body::{Image, Sent, Speaker};
use crate::frame::Head;

/// How a frame stands to the one before it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Arrival {
    /// The first that is heard: what came before it is not known.
    First,
    /// The next one.
    Next,
    /// So many frames before it did not come. A loss of exactly 65 536 is not seen.
    After(NonZeroU16),
    /// The frame before it once more: it says nothing new, and is not to be taken.
    Again,
    /// The first of another start. `missed` of that start did not come before it.
    Started { missed: u16 },
}

/// The place in one sender's sequence.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Order {
    /// Nothing was heard yet.
    #[default]
    Unheard,
    /// The head of the last frame that was.
    Last(Head),
    /// The device was reset since: the next frame is one of another start, whatever its head
    /// says. A chip that lost its supply counts its starts anew.
    Reset,
}

impl Order {
    /// The device was seen to be reset, as by its ROM's text.
    pub fn reset(&mut self) {
        *self = Self::Reset;
    }

    /// Take the frame of `head`, whole as it was heard, and say how it stands.
    pub fn take(&mut self, head: Head) -> Arrival {
        let last = match core::mem::replace(self, Self::Last(head)) {
            Self::Unheard => return Arrival::First,
            Self::Reset => {
                return Arrival::Started {
                    missed: head.number,
                };
            }
            Self::Last(last) => last,
        };
        if last.start != head.start {
            return Arrival::Started {
                missed: head.number,
            };
        }
        if last.number == head.number {
            return Arrival::Again;
        }
        let next = last.number.wrapping_add(1);
        NonZeroU16::new(head.number.wrapping_sub(next)).map_or(Arrival::Next, Arrival::After)
    }
}

/// Which image of the device is speaking, by which the host knows the table of a text's number.
///
/// A gap in the bootstrap's frames may hide the program's [`Stage`](crate::Stage), so nobody is known to speak
/// after it until one is heard. After the program only another start speaks, which its head
/// says.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Speaking {
    #[default]
    Unknown,
    Image(Image),
}

impl Speaking {
    /// Take what the device `sent`, which stands to the frame before it as `arrival` says. The
    /// image that is known then is that of this frame.
    pub fn take(&mut self, arrival: Arrival, sent: &Sent<'_>) {
        match arrival {
            Arrival::First | Arrival::Started { .. } => *self = Self::Unknown,
            // The number went back: the chip lost its supply, and its starts are counted anew.
            Arrival::After(missed) if missed.get() > u16::MAX / 2 => *self = Self::Unknown,
            Arrival::After(_) => match self {
                Self::Image(Image {
                    speaker: Speaker::Program,
                    ..
                }) => {}
                Self::Image(_) | Self::Unknown => *self = Self::Unknown,
            },
            Arrival::Next | Arrival::Again => {}
        }
        match sent {
            Sent::Stage(stage) => *self = Self::Image(stage.image()),
            Sent::Hello(hello) => {
                *self = Self::Image(Image {
                    speaker: Speaker::Program,
                    table: hello.table,
                });
            }
            Sent::Answer(_)
            | Sent::Refusal(_)
            | Sent::Log(_)
            | Sent::Lost(_)
            | Sent::Event(_)
            | Sent::CrashStack(_) => {}
        }
    }
}
