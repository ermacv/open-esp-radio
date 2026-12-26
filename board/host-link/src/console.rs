//! The one reader of what a device says on its console, from its first octet: the ROM's text, the
//! early records in lines and the frames of both images, in the order they came. `cargo fw run`,
//! `cargo fw monitor`, the replay of a kept console and the stand's link all read by it.

use oer_protocols_host_link_wire::{
    Arrival, Broken, Frame, Order, PLACE, Piece, Receiver, Sent, Stage,
};

use crate::beside::{Beside, Lines};
use crate::log::{Heard, Program, What};

/// What came of some octets.
#[derive(Debug)]
pub enum Came<'f> {
    /// A whole frame, and how it stands to the one before it.
    Frame(Arrival, &'f Frame<'f>),
    /// What stood between two zeros and is no frame.
    Broken(Broken, &'f [u8]),
    /// What a person is shown of it. A frame comes first, then what it says.
    Noted(Noted),
}

/// A step of what is shown of a device. [`Naming`](crate::Naming) makes the lines of it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Noted {
    /// Another start begins, or the console is heard anew: nothing before is of who speaks now.
    Began,
    /// Which image speaks from here on.
    Stage(Stage),
    Said(Heard),
}

/// Reads a console.
#[derive(Default)]
pub struct Console {
    receiver: Receiver<PLACE>,
    beside: Lines,
    order: Order,
    program: Program,
}

impl Console {
    /// Take `octets` as they came, in pieces of any length, and give `each` what they are.
    pub fn take(&mut self, octets: &[u8], each: &mut impl FnMut(Came<'_>)) {
        let mut beside = Vec::new();
        for part in octets.split_inclusive(|octet| *octet == 0) {
            let text = part.strip_suffix(&[0]);
            self.beside.feed(text.unwrap_or(part), &mut beside);
            self.said(&mut beside, each);
            let mut rest = part;
            let mut framed = false;
            while let Some(piece) = self.receiver.next(&mut rest) {
                match piece {
                    Piece::Frame(frame) => {
                        framed = true;
                        let reset = self.order == Order::Reset;
                        let arrival = self.order.take(frame.head);
                        if matches!(arrival, Arrival::Started { .. }) && !reset {
                            self.beside.unanchor();
                        }
                        each(Came::Frame(arrival, &frame));
                        self.program.frame(arrival, &frame, &mut |noted| {
                            each(Came::Noted(noted));
                        });
                    }
                    Piece::Other(broken, octets) => each(Came::Broken(broken, octets)),
                }
            }
            if text.is_some() {
                self.beside.zero(framed, &mut beside);
                self.said(&mut beside, each);
            }
        }
        self.beside.settle(&mut beside);
        self.said(&mut beside, each);
    }

    /// Nothing comes any more: what a console's end cut short is told too.
    pub fn end(&mut self, each: &mut impl FnMut(Came<'_>)) {
        let mut beside = Vec::new();
        self.beside.end(&mut beside);
        self.said(&mut beside, each);
    }

    fn said(&mut self, beside: &mut Vec<Beside>, each: &mut impl FnMut(Came<'_>)) {
        for line in beside.drain(..) {
            let what = match line {
                Beside::Text(text) => What::Text(text),
                Beside::Record(text) => What::Record(text),
                Beside::Flaw(text) => What::Flaw(text),
                Beside::Reset(text) => {
                    self.order.reset();
                    self.program = Program::default();
                    each(Came::Noted(Noted::Began));
                    What::Text(text)
                }
                Beside::Reopened(text) => {
                    self.order = Order::Unheard;
                    self.program = Program::default();
                    each(Came::Noted(Noted::Began));
                    What::Text(text)
                }
            };
            each(Came::Noted(Noted::Said(self.program.heard(what))));
        }
    }
}

impl Program {
    /// What `frame` says to a person, which stands to the one before it as `arrival` says.
    fn frame(&mut self, arrival: Arrival, frame: &Frame<'_>, each: &mut impl FnMut(Noted)) {
        let missed = match arrival {
            // It says nothing new.
            Arrival::Again => return,
            Arrival::Next => 0,
            Arrival::First => {
                each(Noted::Began);
                0
            }
            Arrival::Started { missed } => {
                each(Noted::Began);
                missed
            }
            // The number went back, as after the supply was off.
            Arrival::After(missed) if missed.get() > u16::MAX / 2 => {
                each(Noted::Began);
                frame.head.number
            }
            Arrival::After(missed) => missed.get(),
        };
        if missed > 0 {
            each(Noted::Said(self.heard(What::Missed(missed))));
        }
        match frame.sent() {
            Err(error) => each(Noted::Said(self.heard(What::Empty(error)))),
            Ok(sent) => {
                let said = self.read(arrival, &sent);
                if let Sent::Stage(stage) = sent {
                    each(Noted::Stage(stage));
                }
                if let Some(said) = said {
                    each(Noted::Said(said));
                }
            }
        }
    }
}
