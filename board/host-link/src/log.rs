//! The lines of a program's log as text: each under its lane's name, by the table of the image
//! that speaks. Without that table a line is the number of its text and its values, never the
//! text of another image.

use oer_protocols_host_link_line::{Bare, NoTexts, Texts, Unreadable, texts_of};
use oer_protocols_host_link_wire::{
    Arrival, Frame, Hello, Lane, LaneSaid, Level, Log, Lost, Order, Sent, Speaker, Speaking, Stage,
    Stamp, Text,
};

/// What is known of the program whose lines are read.
#[derive(Default)]
pub struct LogReader {
    order: Order,
    speaking: Speaking,
    /// The program's lanes in their order; none until its Hello came.
    lanes: Vec<LaneSaid>,
}

impl LogReader {
    /// The lines that `frame` makes of the log, by the tables `held`: what it says, and before
    /// it what did not come. Of an answer there is none.
    pub fn read(&mut self, frame: &Frame<'_>, held: &[Texts<'_>]) -> Vec<String> {
        let sent = match frame.sent() {
            Ok(sent) => sent,
            Err(error) => return vec![format!("a frame that says nothing: {error:?}")],
        };
        let arrival = self.order.take(frame.head);
        if arrival == Arrival::Again {
            return Vec::new();
        }
        self.speaking.take(arrival, &sent);
        let mut lines = Vec::new();
        match arrival {
            Arrival::Started { .. } => self.lanes.clear(),
            Arrival::After(missed) => lines.push(format!("{missed} frames did not come")),
            Arrival::First | Arrival::Next | Arrival::Again => {}
        }
        let said = match &sent {
            Sent::Hello(hello) => Some(self.hello(hello, held)),
            Sent::Log(log) => Some(self.line(log, held)),
            Sent::Lost(Lost { lane, lines }) => Some(format!(
                "{:>12} {} {lines} lines lost",
                "",
                self.lane(*lane, held)
            )),
            Sent::Stage(_) | Sent::Answer(_) | Sent::Refusal(_) | Sent::Event(_) => None,
        };
        lines.extend(said);
        lines
    }

    fn texts<'t, 'a>(&self, held: &'t [Texts<'a>]) -> Result<&'t Texts<'a>, NoTexts> {
        texts_of(held, &self.speaking)
    }

    fn hello(&mut self, hello: &Hello, held: &[Texts<'_>]) -> String {
        self.lanes = hello.lanes.iter().collect();
        let lanes: Vec<String> = self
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

    fn line(&self, log: &Log<'_>, held: &[Texts<'_>]) -> String {
        let (at, lane) = (since(log.at), self.lane(log.lane, held));
        let bare = |table: &str| match Bare::new(log.values) {
            Ok(values) => {
                format!(
                    "{at} {lane}       text {}{table}  {values}",
                    log.text.number()
                )
            }
            Err(error) => broken(log, &at, &lane, error),
        };
        match self.texts(held) {
            Ok(texts) => match texts.show(log.text, log.values) {
                Ok(shown) => format!("{at} {lane} {:<5} {shown}", level(shown.description.level)),
                Err(error) => broken(log, &at, &lane, error),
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
    fn lane(&self, Lane(number): Lane, held: &[Texts<'_>]) -> String {
        let name = usize::from(number)
            .checked_sub(1)
            .and_then(|at| self.lanes.get(at))
            .map(|lane| self.name(lane.name, held));
        format!("{:<8}", name.unwrap_or_else(|| format!("lane {number}")))
    }

    fn name(&self, name: Text, held: &[Texts<'_>]) -> String {
        match self.texts(held).map(|texts| texts.word(name)) {
            Ok(Ok(word)) => word.to_owned(),
            Ok(Err(_)) | Err(_) => format!("text {}", name.number()),
        }
    }
}

/// A line that the right table does not read is a defect of ours: it is shown whole, as octets.
fn broken(log: &Log<'_>, at: &str, lane: &str, error: Unreadable) -> String {
    format!(
        "{at} {lane} error the line of text {} does not read ({error:?}): {:02x?}",
        log.text.number(),
        log.values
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
