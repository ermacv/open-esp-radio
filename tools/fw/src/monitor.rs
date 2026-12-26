//! What a board says on its console while it comes, for each command that shows it: the lines, by
//! the one reader of the host link, and what a board that is joined is asked.

use oer_board_host_link::{Came, Console, Heard, Naming, REOPENED};
use oer_protocols_host_link_wire::base::{GetHello, SetLevels};
use oer_protocols_host_link_wire::{
    Head, Hello, Level, Message, PLACE, RequestNumber, Sent, write_request,
};

/// What came of some octets.
#[derive(Debug, Default, Eq, PartialEq)]
pub(crate) struct Told {
    pub(crate) lines: Vec<Heard>,
    /// What the board is to be sent, a frame each.
    pub(crate) asks: Vec<Vec<u8>>,
}

pub(crate) struct Monitor {
    console: Console,
    naming: Naming,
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
            console: Console::default(),
            naming: Naming::default(),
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
    pub(crate) fn take(&mut self, octets: &[u8]) -> Told {
        if octets == REOPENED {
            // Nobody knows whether it is the same boot.
            self.boot = Known::Nothing;
        }
        let mut lines = Vec::new();
        let mut frames = Vec::new();
        self.console.take(octets, &mut |came| match came {
            Came::Frame(_, frame) => frames.push(match frame.sent() {
                Ok(Sent::Hello(hello)) => (frame.head.start, Some(hello)),
                Ok(_) | Err(_) => (frame.head.start, None),
            }),
            Came::Noted(noted) => self.naming.take(noted, &mut lines),
            // The lines of text in it come by themselves.
            Came::Broken(..) => {}
        });
        let mut asks = Vec::new();
        for (start, hello) in frames {
            asks.extend(self.heard(start, hello));
        }
        Told { lines, asks }
    }

    /// The lines that waited for their image: nothing came for a while.
    pub(crate) fn quiet(&mut self) -> Vec<Heard> {
        let mut lines = Vec::new();
        self.naming.settle(&mut lines);
        lines
    }

    /// The last lines: nothing comes any more.
    pub(crate) fn end(&mut self) -> Vec<Heard> {
        let mut lines = Vec::new();
        self.console.end(&mut |came| {
            if let Came::Noted(noted) = came {
                self.naming.take(noted, &mut lines);
            }
        });
        self.naming.settle(&mut lines);
        lines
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
