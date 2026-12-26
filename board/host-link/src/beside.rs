//! What stands beside the frames of a device: the text of its ROM and of a program that has no
//! link yet, and the records of an early writer that speaks in lines (`OER-DIAG:01…`). A record
//! that is lost or garbled becomes a line that says so, with what came of it: nothing is dropped
//! silently.

use oer_board_identity::rom::is_reset_line;
use oer_portable_records_diagnostics::render::{Gap, Next, Stream};
use oer_portable_records_diagnostics::{MAX_PAYLOAD, PreviousPanic, Record};
use oer_protocols_host_link_wire::may_be_a_frame;

const MARKER: &[u8] = b"OER-DIAG:";
/// The longest line kept while it is incomplete: that of the longest record, twice over.
const MAX_LINE: usize = 2 * (MAX_PAYLOAD + 64);
/// The shortest text shown of what may be the rest of a frame: shorter runs of letters come of
/// binary octets by chance.
const MIN_TEXT: usize = 12;

/// The octets that stand for a console that closed and was opened again: what the board wrote
/// meanwhile is lost, and nobody knows whether it is the same boot. The zero ends the frame that
/// the loss tore.
pub const REOPENED: &[u8] = b"\0fw: the console closed and was opened again\n";

/// A line beside the frames.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Beside {
    /// Text as it came.
    Text(String),
    /// The ROM's line of a reset, as it came: another start begins.
    Reset(String),
    /// The console was opened again.
    Reopened(String),
    /// A record of the early writer.
    Record(String),
    /// What a record's loss or damage is told by.
    Flaw(String),
}

/// What the octets since the last zero are.
#[derive(Debug)]
enum Piece {
    /// The console was opened here, maybe in the middle of a frame: its first line is text only
    /// where every octet of it is.
    Opened,
    /// None of a frame: every line is text.
    Text,
    /// The zero, and at the most one octet behind it.
    Began(Option<u8>),
    /// A frame, or one that was torn and has text behind it: its lines wait for the zero.
    Maybe(Vec<Vec<u8>>),
}

pub(crate) struct Lines {
    piece: Piece,
    /// The line that is coming.
    line: Vec<u8>,
    records: Stream,
}

impl Default for Lines {
    fn default() -> Self {
        Self {
            piece: Piece::Opened,
            line: Vec::new(),
            records: Stream::unanchored(),
        }
    }
}

impl Lines {
    /// The records are counted from the next one: another start speaks, whose first may be lost.
    pub(crate) fn unanchor(&mut self) {
        self.records = Stream::unanchored();
    }

    /// Take `octets`, which hold no zero.
    pub(crate) fn feed(&mut self, octets: &[u8], out: &mut Vec<Beside>) {
        for octet in octets {
            match self.piece {
                Piece::Began(None) => self.piece = Piece::Began(Some(*octet)),
                Piece::Began(Some(first)) => {
                    self.piece = if may_be_a_frame(&[first, *octet]) {
                        Piece::Maybe(Vec::new())
                    } else {
                        Piece::Text
                    };
                }
                Piece::Opened | Piece::Text | Piece::Maybe(_) => {}
            }
            let ends = matches!(octet, b'\r' | b'\n');
            if !ends {
                self.line.push(*octet);
            }
            if ends || self.line.len() >= MAX_LINE {
                let line = std::mem::take(&mut self.line);
                match &mut self.piece {
                    Piece::Maybe(waiting) => waiting.push(line),
                    Piece::Opened => {
                        self.piece = Piece::Text;
                        if std::str::from_utf8(&line).is_ok() {
                            self.line(&line, 1, out);
                        }
                    }
                    Piece::Text | Piece::Began(_) => self.line(&line, 1, out),
                }
            }
        }
    }

    /// The zero came behind a piece that is a frame if `framed`.
    pub(crate) fn zero(&mut self, framed: bool, out: &mut Vec<Beside>) {
        if framed {
            self.line.clear();
        } else {
            self.settle(out);
            let line = std::mem::take(&mut self.line);
            self.line(&line, MIN_TEXT, out);
        }
        self.piece = Piece::Began(None);
    }

    /// Give the lines that wait for a zero which did not come yet: a torn frame may have none
    /// behind it for long, and what stands there may be why the board is silent. Behind a line
    /// of a reset everything is text.
    pub(crate) fn settle(&mut self, out: &mut Vec<Beside>) {
        if let Piece::Maybe(waiting) = &mut self.piece {
            let mut least = MIN_TEXT;
            for line in std::mem::take(waiting) {
                let before = out.len();
                self.line(&line, least, out);
                if matches!(out.get(before..), Some([Beside::Reset(_), ..])) {
                    self.piece = Piece::Text;
                    least = 1;
                }
            }
        }
    }

    /// Nothing comes any more.
    pub(crate) fn end(&mut self, out: &mut Vec<Beside>) {
        self.settle(out);
        let line = std::mem::take(&mut self.line);
        self.line(&line, 1, out);
    }

    /// One line without its end; text is what has `least` octets and no control among them.
    fn line(&mut self, line: &[u8], least: usize, out: &mut Vec<Beside>) {
        let marker = line
            .windows(MARKER.len())
            .position(|window| window == MARKER);
        let (text, record) = line.split_at(marker.unwrap_or(line.len()));
        let control = |octet: &u8| octet.is_ascii_control() && !matches!(octet, b'\t' | 0x1b);
        if text.len() >= least && !text.trim_ascii().is_empty() && !text.iter().any(control) {
            out.push(self.text(text));
        }
        if !record.is_empty() {
            self.record(record, out);
        }
    }

    fn text(&mut self, text: &[u8]) -> Beside {
        let line = String::from_utf8_lossy(text).into_owned();
        if is_reset_line(&line) {
            self.records.restart();
            Beside::Reset(line)
        } else if REOPENED.trim_ascii_end().strip_prefix(b"\0") == Some(text) {
            self.unanchor();
            self.piece = Piece::Opened;
            Beside::Reopened(line)
        } else {
            Beside::Text(line)
        }
    }

    fn record(&mut self, line: &[u8], out: &mut Vec<Beside>) {
        let raw = String::from_utf8_lossy(line);
        let mut scratch = [0; MAX_PAYLOAD + 7];
        let flaw = |what: String| Beside::Flaw(format!("a record {what}: {raw}"));
        match self.records.line(line, &mut scratch) {
            Ok(Some(Next { gap, record })) => {
                if let Some(Gap { expected, received }) = gap {
                    out.push(Beside::Flaw(format!(
                        "a loss or another order: record {received} came where {expected} was due"
                    )));
                }
                out.push(match record {
                    Record::PreviousPanic(panic) => Beside::Record(previous(&panic)),
                    Record::Note(note) => {
                        let mut text = String::new();
                        match oer_portable_records_diagnostics::render::note(&note, &mut text) {
                            Ok(()) => Beside::Record(text),
                            Err(_) => flaw(format!("does not render ({:?})", note.topic)),
                        }
                    }
                });
            }
            Ok(None) => out.push(flaw("is none".to_owned())),
            Err(error) => out.push(flaw(format!("does not read ({error:?})"))),
        }
    }
}

/// The panic of the start before.
fn previous(panic: &PreviousPanic<'_>) -> String {
    let mut text = format!(
        "OER-PANIC previous {}:{}:{} on hart {}",
        panic.file, panic.line, panic.column, panic.hart
    );
    match panic.interrupted_pc {
        Some(pc) => text.push_str(&format!(" in an interrupt of {pc:#010x}")),
        // The flag shows even in a record without a PC.
        None if panic.in_interrupt => text.push_str(" in an interrupt"),
        None => {}
    }
    match panic.message {
        Some(message) => text.push_str(&format!(": {message}")),
        None => text.push_str(" (formatted message not kept)"),
    }
    text
}

#[cfg(test)]
mod tests;
