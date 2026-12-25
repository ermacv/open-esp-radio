//! What a board says on its console, as text while it comes: the ROM's lines and those of the
//! early writer, and of a program that speaks the host link its frames, by the texts of its
//! image.

use oer_board_host_link::{LogReader, Notes};
use oer_protocols_host_link_line::Texts;
use oer_protocols_host_link_wire::base::{GetHello, SetLevels};
use oer_protocols_host_link_wire::{
    Head, Hello, Level, Message, PLACE, Piece, Receiver, RequestNumber, Sent, write_request,
};

use crate::{console::REOPENED, diagnostics::Decoder};

/// Who speaks on the console.
enum Speaks {
    /// Nobody was heard to speak in frames: everything is lines of text.
    Text { decoder: Decoder, line: Vec<u8> },
    /// The host link: what lies beside the frames is text only where it is a whole line.
    Frames(Notes),
}

impl Speaks {
    fn text() -> Self {
        Self::Text {
            decoder: Decoder::default(),
            line: Vec::new(),
        }
    }
}

/// What came of some octets.
#[derive(Debug, Default, Eq, PartialEq)]
pub(crate) struct Told {
    pub(crate) lines: Vec<String>,
    /// What the board is to be sent, a frame each.
    pub(crate) asks: Vec<Vec<u8>>,
}

pub(crate) struct Monitor {
    receiver: Receiver<PLACE>,
    speaks: Speaks,
    log: LogReader,
    /// What each boot is asked to let through; nothing is asked without it.
    least: Option<Level>,
    /// The number of the next request.
    request: u16,
    /// The boot that was heard of last, by its Hello; before one, a boot is asked who it is.
    boot: Known,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Known {
    Nothing,
    Asked,
    Boot { boot: u64, start: u8 },
}

impl Monitor {
    pub(crate) fn new(least: Option<Level>) -> Self {
        Self {
            receiver: Receiver::new(),
            speaks: Speaks::text(),
            log: LogReader::default(),
            least,
            request: 0,
            boot: Known::Nothing,
        }
    }

    /// Asks the program who it is, which says nothing by itself where its log waits to be asked.
    pub(crate) fn join(&mut self) -> Vec<u8> {
        self.boot = Known::Asked;
        self.ask(0, &GetHello)
    }

    fn ask(&mut self, boot: u64, body: &impl Message) -> Vec<u8> {
        self.request = self.request.wrapping_add(1);
        let head = Head {
            start: 0,
            number: self.request,
        };
        let mut place = [0; PLACE];
        // The two messages that are asked here fit any frame.
        write_request(&mut place, head, boot, RequestNumber(self.request), body)
            .map(<[u8]>::to_vec)
            .unwrap_or_default()
    }

    /// Takes `octets` as they came.
    pub(crate) fn take(&mut self, octets: &[u8], held: &[Texts<'_>]) -> Told {
        let mut told = Told::default();
        if octets == REOPENED.as_bytes() {
            // Nobody heard what the board said meanwhile, nor whether it is the same boot.
            self.receiver = Receiver::new();
            self.log = LogReader::default();
            self.boot = Known::Nothing;
            if let Speaks::Frames(notes) = &mut self.speaks {
                *notes = Notes::new();
            }
            told.lines.push(REOPENED.to_owned());
            return told;
        }
        let mut said = Vec::new();
        let mut hellos = Vec::new();
        let mut rest = octets;
        let mut framed = false;
        while let Some(piece) = self.receiver.next(&mut rest) {
            let Piece::Frame(frame) = piece else { continue };
            framed = true;
            said.extend(self.log.read(&frame).iter().map(|heard| heard.show(held)));
            let start = frame.head.start;
            match frame.sent() {
                Ok(Sent::Hello(hello)) => hellos.push((start, Some(hello))),
                Ok(_) | Err(_) => hellos.push((start, None)),
            }
        }
        self.beside(octets, framed, &mut told.lines);
        told.lines.append(&mut said);
        for (start, hello) in hellos {
            told.asks.extend(self.heard(start, hello));
        }
        told
    }

    /// What the text in `octets` says, which hold a whole frame if `framed`.
    fn beside(&mut self, octets: &[u8], framed: bool, lines: &mut Vec<String>) {
        if let Speaks::Text { decoder, line } = &mut self.speaks {
            // A frame begins with a zero, which no text has.
            let text = octets.split(|octet| framed && *octet == 0).next();
            for octet in text.unwrap_or_default() {
                if *octet != b'\n' {
                    line.push(*octet);
                    continue;
                }
                let whole = std::mem::take(line);
                let whole = whole.strip_suffix(b"\r").unwrap_or(&whole);
                if whole.contains(&0) {
                    continue;
                }
                match decoder.line(whole) {
                    Ok(Some(text)) => lines.push(text.into_owned()),
                    Ok(None) => {}
                    Err(error) => lines.push(format!("fw: {error}")),
                }
            }
            if !framed {
                return;
            }
            self.speaks = Speaks::Frames(Notes::new());
            let behind = octets.iter().position(|octet| *octet == 0).unwrap_or(0);
            self.beside(octets.get(behind..).unwrap_or_default(), false, lines);
        } else if let Speaks::Frames(notes) = &mut self.speaks {
            notes.feed(octets, lines);
        }
    }

    /// What a frame of the start `start`, a Hello if it is `hello`, gives to ask.
    fn heard(&mut self, start: u8, hello: Option<Hello>) -> Option<Vec<u8>> {
        if let Some(Hello { boot, .. }) = hello {
            let new = !matches!(self.boot, Known::Boot { boot: known, .. } if known == boot);
            self.boot = Known::Boot { boot, start };
            let least = self.least.filter(|_| new)?;
            let levels = SetLevels {
                lanes: u16::MAX,
                least: Some(least),
            };
            return Some(self.ask(boot, &levels));
        }
        match self.boot {
            Known::Boot { start: known, .. } if known == start => None,
            Known::Asked => None,
            Known::Boot { .. } | Known::Nothing => Some(self.join()),
        }
    }
}

#[cfg(test)]
mod tests;
