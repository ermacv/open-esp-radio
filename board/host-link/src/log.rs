//! What a device said, as lines of text: those of a log each under its lane's name, by the table
//! of the image that said it. Without that table a line is the number of its text and its values,
//! with whose it is and where a table was looked for, and never the text of another image.

use std::fmt::Write;

use oer_portable_values_address_space::{Address, Offset};
use oer_protocols_host_link_line::{Bare, NoTexts, Texts, Unreadable, Value, texts_of};
use oer_protocols_host_link_wire::{
    Arrival, BodyError, Hello, Image, Lane, LaneSaid, Level, Lost, Sent, Speaker, Speaking, Stamp,
    Text,
};

use crate::chain::{Kept, Trapped, calls};
use crate::functions::{Functions, holder};

/// What is known of the program whose lines are read.
#[derive(Default)]
pub(crate) struct Program {
    speaking: Speaking,
    /// The program's lanes in their order; none until its Hello came.
    lanes: Vec<LaneSaid>,
}

impl Program {
    /// What the frame says that carries `sent` and stands to the one before it as `arrival` says.
    /// Of an answer it is nothing.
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
            Sent::CrashStack(stack) => What::CrashStack {
                trapped: Trapped {
                    mepc: Address::new(stack.mepc),
                    ra: Address::new(stack.ra),
                    sp: Address::new(stack.sp),
                },
                kept: stack
                    .found()
                    .map(|(words, address)| Kept {
                        above: Offset::new(u32::from(words).saturating_mul(4)),
                        address: Address::new(address),
                    })
                    .collect(),
            },
            Sent::Stage(_) | Sent::Answer(_) | Sent::Refusal(_) | Sent::Event(_) => return None,
        };
        Some(self.heard(what))
    }

    /// `what` as said by the image that speaks now.
    pub(crate) fn heard(&self, what: What) -> Heard {
        Heard {
            whose: match self.speaking {
                Speaking::Unknown => Whose::Unsaid,
                Speaking::Image(image) => Whose::Image(image),
            },
            what,
        }
    }

    fn lane(&self, lane: Lane) -> Named {
        let name = name_of(lane, &self.lanes);
        Named { lane, name }
    }
}

/// A lane: its number, and its name's where a Hello named it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Named {
    lane: Lane,
    name: Option<Text>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum What {
    /// Text beside the frames, as it came.
    Text(String),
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
    /// What an exception left on its stack.
    CrashStack {
        trapped: Trapped,
        kept: Vec<Kept>,
    },
    /// So many frames did not come.
    Missed(u16),
    /// A whole frame that says nothing: a defect of its sender.
    Empty(BodyError),
}

/// Whose a line is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Whose {
    /// Nobody said it: the frame that would have is lost, or did not come yet.
    Unsaid,
    /// Of this image of the start, whose table nobody named.
    Unnamed(Speaker),
    Image(Image),
}

/// The tables at hand, and where they were looked for, as a person would look there.
#[derive(Clone, Copy, Debug)]
pub struct Held<'t, 'a> {
    pub texts: &'t [Texts<'a>],
    pub looked: &'t str,
    /// The functions of the images at hand, by which an address of code in a line is named; none
    /// where no ELF is.
    pub functions: &'t [Functions],
}

/// Whose word a line is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Voice {
    /// Text as it came, whoever printed it.
    Text,
    /// A line of an image, which its description begins: what it repeats of a start before
    /// stands behind that.
    Line,
    /// The reader's own word of what it heard.
    Reader,
}

/// A line as it was shown, for who judges by it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LineShown {
    pub shown: String,
    /// What it says without its text's words; none of what is no line of an image, or has no
    /// table at hand.
    pub said: Option<Said>,
}

/// A line's description and its values.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Said {
    /// The format as it stands in the source.
    pub format: String,
    pub values: Vec<SaidValue>,
}

/// A value of a line.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SaidValue {
    /// A number that is not below zero, however it is shown.
    Number(u64),
    /// Text of a start before.
    Octets(Vec<u8>),
    /// Of another kind, which nobody judges by yet.
    Other,
}

/// One thing that a device said, and which image said it: it is shown by the table of that image
/// and by no other.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Heard {
    pub(crate) whose: Whose,
    pub(crate) what: What,
}

impl Heard {
    /// Whether something did not come, or came damaged. A line that the device itself says it
    /// lost is none: it had no room.
    pub fn is_a_flaw(&self) -> bool {
        matches!(self.what, What::Missed(_) | What::Empty(_))
    }

    /// Whether it says which program runs, and nothing of what that does.
    pub fn is_a_hello(&self) -> bool {
        matches!(self.what, What::Hello(_))
    }

    /// Whether it is shown by a table that nobody named yet.
    pub(crate) fn waits(&self) -> bool {
        matches!(self.what, What::Line { .. } | What::Lost { .. })
            && matches!(self.whose, Whose::Unsaid)
    }

    /// Whether a frame may have been before it that would have said who speaks.
    pub(crate) fn is_a_gap(&self) -> bool {
        matches!(self.what, What::Missed(_) | What::Empty(_))
    }

    /// Whether it came by a lane of the program.
    pub(crate) fn is_of_a_lane(&self) -> bool {
        match &self.what {
            What::Line { lane, .. } | What::Lost { lane, .. } => lane.lane.0 > 0,
            _ => false,
        }
    }

    /// Give its lane the name that it has among `lanes`.
    pub(crate) fn name_lane(&mut self, lanes: &[LaneSaid]) {
        if let What::Line { lane, .. } | What::Lost { lane, .. } = &mut self.what {
            lane.name = name_of(lane.lane, lanes);
        }
    }

    /// Whose word it is, and the words alone, without the time and the lane before them.
    pub fn words(&self, held: &Held<'_, '_>) -> (Voice, String) {
        match &self.what {
            What::Text(text) => (Voice::Text, text.clone()),
            What::Line { text, values, .. } => match self.texts(held) {
                Ok(texts) => match texts.show(*text, values) {
                    Ok(shown) => (Voice::Line, shown.to_string()),
                    Err(_) => (Voice::Reader, self.show(held)),
                },
                Err(_) => (Voice::Reader, self.show(held)),
            },
            What::Hello(_)
            | What::Lost { .. }
            | What::CrashStack { .. }
            | What::Missed(_)
            | What::Empty(_) => (Voice::Reader, self.show(held)),
        }
    }

    /// The line of text that it is, by the tables `held`; of a chain of calls a line each.
    pub fn show(&self, held: &Held<'_, '_>) -> String {
        match &self.what {
            What::Text(text) => text.clone(),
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
            What::CrashStack { trapped, kept } => crash(held, *trapped, kept),
            What::Missed(1) => "1 frame did not come".to_owned(),
            What::Missed(missed) => format!("{missed} frames did not come"),
            What::Empty(error) => format!("a frame that says nothing: {error:?}"),
        }
    }

    /// The line as [`show`](Self::show) shows it, and its values.
    pub fn told(&self, held: &Held<'_, '_>) -> LineShown {
        LineShown {
            shown: self.show(held),
            said: self.said(held),
        }
    }

    fn said(&self, held: &Held<'_, '_>) -> Option<Said> {
        let What::Line { text, values, .. } = &self.what else {
            return None;
        };
        let shown = self.texts(held).ok()?.show(*text, values).ok()?;
        let mut values = Vec::new();
        shown
            .values(&mut |value| {
                values.push(match value {
                    Value::Unsigned(number) => SaidValue::Number(number),
                    Value::Hex(word) => SaidValue::Number(word.into()),
                    Value::Code(code) => SaidValue::Number(code.address().into()),
                    Value::Octets(octets) => SaidValue::Octets(octets.to_vec()),
                    Value::Signed(_)
                    | Value::Flag(_)
                    | Value::Ipv4(_)
                    | Value::Text(_)
                    | Value::Path => SaidValue::Other,
                });
            })
            .ok()?;
        Some(Said {
            format: shown.description.format.to_owned(),
            values,
        })
    }

    fn texts<'t, 'a>(&self, held: &Held<'t, 'a>) -> Result<&'t Texts<'a>, NoTexts> {
        let speaking = match self.whose {
            Whose::Unsaid | Whose::Unnamed(_) => Speaking::Unknown,
            Whose::Image(image) => Speaking::Image(image),
        };
        texts_of(held.texts, &speaking)
    }

    /// Why no table shows it: whose it is, and where one was looked for.
    fn no_table(&self, held: &Held<'_, '_>) -> String {
        let of = |speaker| match speaker {
            Speaker::Bootstrap => "the bootstrap",
            Speaker::Program => "the program",
        };
        match self.whose {
            Whose::Image(Image { speaker, table }) => format!(
                "no table {:08x} of {}, looked in {}",
                table.0,
                of(speaker),
                held.looked
            ),
            Whose::Unnamed(speaker) => format!("no table, {} did not name its own", of(speaker)),
            Whose::Unsaid if self.is_of_a_lane() => {
                format!("no table, {} did not name its own", of(Speaker::Program))
            }
            Whose::Unsaid => "no table, no image said its name".to_owned(),
        }
    }

    fn hello(&self, hello: &Hello, held: &Held<'_, '_>) -> String {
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
            Err(_) => format!("; {}", self.no_table(held)),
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
        held: &Held<'_, '_>,
    ) -> String {
        let (at, lane) = (since(at), self.lane(lane, held));
        let broken = |error| broken((text, values), &at, &lane, error);
        match self.texts(held) {
            Ok(texts) => match texts.show(text, values) {
                Ok(shown) => {
                    let mut line = format!("{at} {lane} {:<5} ", level(shown.description.level));
                    // A `String` refuses nothing.
                    let _whole = shown.write_with(&mut line, &mut |code, line| {
                        holder(held.functions, code)
                            .map_or(Ok(()), |holder| write!(line, " ({holder})"))
                    });
                    line
                }
                Err(error) => broken(error),
            },
            Err(_) => match Bare::new(values) {
                Ok(values) => {
                    let text = format!("text {}  {values}", text.number());
                    let text = text.trim_end();
                    format!("{at} {lane}       {text}  ({})", self.no_table(held))
                }
                Err(error) => broken(error),
            },
        }
    }

    /// The name of `lane`, or its number where no Hello named it. By the lane 0 an image speaks
    /// before it has lanes.
    fn lane(&self, lane: &Named, held: &Held<'_, '_>) -> String {
        let name = lane.name.map(|name| self.name(name, held));
        format!(
            "{:<8}",
            match (name, lane.lane) {
                (Some(name), _) => name,
                (None, Lane(0)) => "start".to_owned(),
                (None, Lane(lane)) => format!("lane {lane}"),
            }
        )
    }

    fn name(&self, name: Text, held: &Held<'_, '_>) -> String {
        match self.texts(held).map(|texts| texts.word(name)) {
            Ok(Ok(word)) => word.to_owned(),
            Ok(Err(_)) | Err(_) => format!("text {}", name.number()),
        }
    }
}

/// The chain of calls that ended in `trapped`, a line each under the exception's own; the addresses
/// alone where no image at hand tells it.
fn crash(held: &Held<'_, '_>, trapped: Trapped, kept: &[Kept]) -> String {
    let lines = calls(held.functions, trapped, kept).map_or_else(
        || {
            let addresses: Vec<String> = kept
                .iter()
                .map(|Kept { above, address }| format!("sp+{:#x} {address:#010x}", above.get()))
                .collect();
            vec![format!(
                "{} addresses of code on its stack: {}",
                kept.len(),
                addresses.join(", ")
            )]
        },
        |(_, lines)| lines,
    );
    let lines: Vec<String> = lines
        .iter()
        .map(|line| format!("{:>12} {:<14} {line}", "", "start"))
        .collect();
    lines.join("\n")
}

/// The name of `lane` among `lanes`, the program's in their order.
fn name_of(Lane(lane): Lane, lanes: &[LaneSaid]) -> Option<Text> {
    let at = usize::from(lane).checked_sub(1)?;
    lanes.get(at).map(|lane| lane.name)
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
