//! What stands beside the frames of a device: the text of its ROM, of the loader, and of a
//! program that speaks no link.

use oer_board_identity::rom::is_reset_line;
use oer_protocols_host_link_wire::may_be_a_frame;

/// The longest line kept while it is incomplete: what is longer is shown in parts.
const MAX_LINE: usize = 512;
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
}

impl Default for Lines {
    fn default() -> Self {
        Self {
            piece: Piece::Opened,
            line: Vec::new(),
        }
    }
}

impl Lines {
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
    fn line(&mut self, text: &[u8], least: usize, out: &mut Vec<Beside>) {
        let control = |octet: &u8| octet.is_ascii_control() && !matches!(octet, b'\t' | 0x1b);
        if text.len() < least || text.trim_ascii().is_empty() || text.iter().any(control) {
            return;
        }
        let line = String::from_utf8_lossy(text).into_owned();
        out.push(if is_reset_line(&line) {
            Beside::Reset(line)
        } else if REOPENED.trim_ascii_end().strip_prefix(b"\0") == Some(text) {
            self.piece = Piece::Opened;
            Beside::Reopened(line)
        } else {
            Beside::Text(line)
        });
    }
}

#[cfg(test)]
mod tests;
