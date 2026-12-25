//! The lines of a program's log as text: each under its lane's name, by the table of the image
//! that speaks. Without that table a line is the number of its text and its values, never the
//! text of another image.

use std::num::NonZeroU16;

use oer_protocols_host_link_line::{Bare, NoTexts, Texts, Unreadable, texts_of};
use oer_protocols_host_link_wire::{
    Arrival, BodyError, Frame, Hello, Lane, LaneSaid, Level, Lost, Order, Sent, Speaker, Speaking,
    Stage, Stamp, Text,
};

/// What is known of the program whose lines are read.
#[derive(Default)]
pub(crate) struct Program {
    speaking: Speaking,
    /// The program's lanes in their order; none until its Hello came.
    lanes: Vec<LaneSaid>,
}

impl Program {
    /// What the frame that says `sent` says of the log, which stands to the frame before it as
    /// `arrival` says. Of an answer it is nothing.
    pub(crate) fn read(&mut self, arrival: Arrival, sent: &Sent<'_>) -> Option<Heard> {
        self.speaking.take(arrival, sent);
        if let Arrival::Started { .. } = arrival {
            self.lanes.clear();
        }
        let what = match sent {
            Sent::Hello(hello) => {
                self.lanes = hello.lanes.iter().collect();
                What::Hello(*hello)
            }
            Sent::Log(log) => What::Line {
                lane: self.lane(log.lane),
                at: log.at,
                text: log.text,
                values: log.values.to_vec(),
            },
            Sent::Lost(Lost { lane, lines }) => What::Lost {
                lane: self.lane(*lane),
                lines: *lines,
            },
            Sent::Stage(_) | Sent::Answer(_) | Sent::Refusal(_) | Sent::Event(_) => return None,
        };
        Some(Heard {
            speaking: self.speaking,
            what,
        })
    }

    fn lane(&self, lane: Lane) -> Named {
        let name = usize::from(lane.0)
            .checked_sub(1)
            .and_then(|at| self.lanes.get(at))
            .map(|lane| lane.name);
        Named { lane, name }
    }
}

/// The frames of one stream as what they say of a log, by the numbers of the frames.
#[derive(Default)]
pub struct LogReader {
    order: Order,
    program: Program,
}

impl LogReader {
    /// What `frame` says of the log, and before it what did not come. Of an answer it is nothing.
    pub fn read(&mut self, frame: &Frame<'_>) -> Vec<Heard> {
        let sent = match frame.sent() {
            Ok(sent) => sent,
            Err(error) => return vec![self.of(What::Empty(error))],
        };
        let arrival = self.order.take(frame.head);
        if arrival == Arrival::Again {
            return Vec::new();
        }
        let missed = match arrival {
            Arrival::After(missed) => Some(self.of(What::Missed(missed))),
            Arrival::First | Arrival::Next | Arrival::Again | Arrival::Started { .. } => None,
        };
        let said = self.program.read(arrival, &sent);
        missed.into_iter().chain(said).collect()
    }

    fn of(&self, what: What) -> Heard {
        Heard {
            speaking: self.program.speaking,
            what,
        }
    }
}

/// A lane: its number, and its name's where a Hello named it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Named {
    lane: Lane,
    name: Option<Text>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum What {
    Hello(Hello),
    Line {
        lane: Named,
        at: Stamp,
        text: Text,
        values: Vec<u8>,
    },
    Lost {
        lane: Named,
        lines: u32,
    },
    /// Frames that did not come.
    Missed(NonZeroU16),
    /// A whole frame that says nothing: a defect of its sender.
    Empty(BodyError),
}

/// One thing that a device said of its log, and which image said it: it is shown by the table of
/// that image and by no other.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Heard {
    speaking: Speaking,
    what: What,
}

impl Heard {
    /// The line of text that it is, by the tables `held`.
    pub fn show(&self, held: &[Texts<'_>]) -> String {
        match &self.what {
            What::Hello(hello) => self.hello(hello, held),
            What::Line {
                lane,
                at,
                text,
                values,
            } => self.line((lane, *at), (*text, values), held),
            What::Lost { lane, lines } => {
                format!("{:>12} {} {lines} lines lost", "", self.lane(lane, held))
            }
            What::Missed(missed) => format!("{missed} frames did not come"),
            What::Empty(error) => format!("a frame that says nothing: {error:?}"),
        }
    }

    fn texts<'t, 'a>(&self, held: &'t [Texts<'a>]) -> Result<&'t Texts<'a>, NoTexts> {
        texts_of(held, &self.speaking)
    }

    fn hello(&self, hello: &Hello, held: &[Texts<'_>]) -> String {
        let lanes: Vec<String> = hello
            .lanes
            .iter()
            .map(|lane| {
                let least = lane.least.map_or("off", level);
                format!("{} {least}", self.name(lane.name, held))
            })
            .collect();
        let lanes = if lanes.is_empty() {
            "it has no lanes".to_owned()
        } else {
            format!("its lanes: {}", lanes.join(", "))
        };
        let texts = match self.texts(held) {
            Ok(_) => String::new(),
            Err(_) => format!("; its table of texts {:08x} is not at hand", hello.table.0),
        };
        format!(
            "program {:08x}, boot {:016x}; {lanes}{texts}",
            hello.image, hello.boot
        )
    }

    fn line(
        &self,
        (lane, at): (&Named, Stamp),
        (text, values): (Text, &[u8]),
        held: &[Texts<'_>],
    ) -> String {
        let (at, lane) = (since(at), self.lane(lane, held));
        let broken = |error| broken((text, values), &at, &lane, error);
        let bare = |table: &str| match Bare::new(values) {
            Ok(values) => format!("{at} {lane}       text {}{table}  {values}", text.number()),
            Err(error) => broken(error),
        };
        match self.texts(held) {
            Ok(texts) => match texts.show(text, values) {
                Ok(shown) => format!("{at} {lane} {:<5} {shown}", level(shown.description.level)),
                Err(error) => broken(error),
            },
            Err(NoTexts::NotHeld(Stage { table, speaker })) => {
                let of = match speaker {
                    Speaker::Bootstrap => " of the bootstrap",
                    Speaker::Program => "",
                };
                bare(&format!(" (table {:08x}{of})", table.0))
            }
            Err(NoTexts::Unsaid) => bare(" (no table is known)"),
        }
    }

    /// The name of `lane`, or its number where no Hello named it.
    fn lane(&self, lane: &Named, held: &[Texts<'_>]) -> String {
        let name = lane.name.map(|name| self.name(name, held));
        format!(
            "{:<8}",
            name.unwrap_or_else(|| format!("lane {}", lane.lane.0))
        )
    }

    fn name(&self, name: Text, held: &[Texts<'_>]) -> String {
        match self.texts(held).map(|texts| texts.word(name)) {
            Ok(Ok(word)) => word.to_owned(),
            Ok(Err(_)) | Err(_) => format!("text {}", name.number()),
        }
    }
}

/// A line that the right table does not read is a defect of ours: it is shown whole, as octets.
fn broken((text, values): (Text, &[u8]), at: &str, lane: &str, error: Unreadable) -> String {
    format!(
        "{at} {lane} error the line of text {} does not read ({error:?}): {:02x?}",
        text.number(),
        values
    )
}

/// The seconds since the device's start.
fn since(Stamp(micros): Stamp) -> String {
    format!("{:>5}.{:06}", micros / 1_000_000, micros % 1_000_000)
}

const fn level(level: Level) -> &'static str {
    match level {
        Level::Error => "error",
        Level::Warn => "warn",
        Level::Info => "info",
        Level::Debug => "debug",
    }
}

#[cfg(test)]
mod tests;
