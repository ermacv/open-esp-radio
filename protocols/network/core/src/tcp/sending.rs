//! Our half of a connection from its handshake to its FIN's
//! acknowledgement: what goes next, when it goes again, and when nobody
//! answers any more.
//!
//! SOURCE: RFC 9293, 3.7.4 (Nagle Algorithm), 3.8.1 (Retransmission
//! Timeout), 3.8.3 (Connection Failures), 3.8.6 (Managing the Window) and
//! 3.10.7.4 (the fifth step); RFC 6298, 5; RFC 5681, 3.1.

use oer_portable_time::{Duration, Instant};
use oer_protocols_network_wire::tcp::{SequenceNumber, Span, Then, Way, Window};

use crate::block::Pool;
use crate::tcp::reno::{Again, Reno, SynWent};
use crate::tcp::rto::Rto;
use crate::tcp::{ClosedWindow, Coalesce, ConnectionOptions, Ending, SendStore, earlier, span};

/// SOURCE: RFC 9293, 3.8.6.2.1: "the override timeout should be in the range
/// 0.1 - 1.0 seconds".
const OVERRIDE: Duration = Duration::from_millis(500);
/// SOURCE: RFC 9293, 3.8.3 (SHLD-10): R1, in repeats of one segment.
pub(crate) const R1: u8 = 3;

/// The state of our half.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Sending {
    fin: Fin,
    /// The next number to send, first time or again. The timer moves it back
    /// to the first one not acknowledged.
    next: SequenceNumber,
    /// SND.NXT: past every number sent.
    high: SequenceNumber,
    /// SND.WND.
    window: Window,
    /// The largest window the peer ever gave: Max(SND.WND).
    widest: Window,
    /// SND.WL1 and SND.WL2: the segment that gave `window`.
    from: Said,
    /// SMSS: the largest text in a segment.
    segment: u16,
    rto: Rto,
    reno: Reno,
    timed: Timed,
    timer: Timer,
    awaits: Awaits,
    /// How often the segment at SND.UNA was sent again.
    repeats: u8,
    /// When a text last went.
    last: Instant,
}

/// Whether the application has more to send.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Fin {
    /// It may.
    NotAsked,
    /// It closed its half: a FIN goes behind what it gave.
    Asked(Closed),
}

/// Who closed first, which decides who waits in TIME-WAIT.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Closed {
    /// We did: FIN-WAIT-1, then maybe CLOSING.
    First,
    /// The peer did: LAST-ACK.
    Answering,
}

/// The segment that last told the peer's window.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Said {
    pub(crate) sequence: SequenceNumber,
    pub(crate) acknowledgement: SequenceNumber,
}

/// The one segment a round trip is measured of: one sent once (RFC 6298, 3).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Timed {
    Nothing,
    Until {
        number: SequenceNumber,
        sent: Instant,
    },
}

/// What the one timer of our half is for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Timer {
    Off,
    /// An acknowledgement is awaited until then (RFC 6298, 5).
    Answer(Instant),
    /// Something waits, nothing of it may go, and no answer is awaited: a
    /// closed window is asked then, and a small one is used (3.8.6.1,
    /// 3.8.6.2.1).
    Held(Instant),
    /// It ran out: one segment goes from `next` on, whatever the windows say.
    RanOut,
}

/// How long the peer may still keep us waiting.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Awaits {
    /// All we have is acknowledged.
    Nothing,
    /// The peer's acknowledgement of something new, since then.
    Answer(Instant),
    /// The opening of its window, closed since then.
    Window { since: Instant, asked: Asked },
}

/// Whether a probe of a closed window has had its answer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Asked {
    Answered,
    Since(Instant),
}

/// A piece of the stream to send now.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Piece {
    pub(crate) at: SequenceNumber,
    pub(crate) length: u16,
    pub(crate) then: Then,
}

/// What an acknowledgement did.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Acknowledged {
    /// So many octets of text for the first time.
    pub(crate) text: Span,
    pub(crate) rest: Rest,
}

/// What is left of our half.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Rest {
    Open,
    /// Our FIN is acknowledged.
    Nothing,
}

/// What the handshake settled for our half.
pub(crate) struct Settled {
    /// The first number of our text.
    pub(crate) first: SequenceNumber,
    pub(crate) window: Window,
    pub(crate) from: Said,
    pub(crate) segment: u16,
    pub(crate) rto: Rto,
    pub(crate) syn: SynWent,
}

impl Sending {
    pub(crate) const fn new(now: Instant, settled: &Settled) -> Self {
        Self {
            fin: Fin::NotAsked,
            next: settled.first,
            high: settled.first,
            window: settled.window,
            widest: settled.window,
            from: settled.from,
            segment: settled.segment,
            rto: settled.rto,
            reno: Reno::new(settled.segment, settled.syn),
            timed: Timed::Nothing,
            timer: Timer::Off,
            awaits: Awaits::Nothing,
            repeats: 0,
            last: now,
        }
    }

    /// SND.NXT.
    pub(crate) const fn high(&self) -> SequenceNumber {
        self.high
    }

    pub(crate) const fn widest(&self) -> Window {
        self.widest
    }

    pub(crate) const fn repeats(&self) -> u8 {
        self.repeats
    }

    pub(crate) const fn fin(&self) -> Fin {
        self.fin
    }

    /// The application closes its half.
    pub(crate) const fn finish(&mut self, closed: Closed) {
        self.fin = Fin::Asked(closed);
    }

    /// Past the last number there is to send: the FIN's is behind the text.
    fn last<B, const SIZE: usize, const BLOCKS: usize>(
        &self,
        store: &SendStore<'_, B, SIZE, BLOCKS>,
    ) -> SequenceNumber {
        match self.fin {
            Fin::NotAsked => store.end(),
            Fin::Asked(_) => store.end().plus(Span::ONE),
        }
    }

    /// What may go now, if anything.
    pub(crate) fn piece<B, const SIZE: usize, const BLOCKS: usize>(
        &self,
        store: &SendStore<'_, B, SIZE, BLOCKS>,
        coalesce: Coalesce,
    ) -> Option<Piece> {
        let first = store.start();
        let last = self.last(store);
        let left = span(self.next, last);
        let text = span(self.next, store.end());
        // U = SND.UNA + SND.WND - SND.NXT, never below none (MUST-34).
        let usable = span(self.next, first.plus(self.window.span()));
        // A FIN goes with the text before it: it takes a number, no octet.
        let segment = Span::up_to(usize::from(self.segment));
        let whole = if text <= segment { left } else { segment };
        let numbers = if self.timer == Timer::RanOut {
            whole.min(usable.max(Span::ONE))
        } else {
            let numbers = whole.min(usable);
            let under_way = span(self.next, first.plus(self.reno.window()));
            if numbers.min(text) > under_way || !self.worth(numbers, left, first, coalesce) {
                return None;
            }
            numbers
        };
        if numbers == Span::ZERO {
            return None;
        }
        let length = numbers.min(text);
        let then = if numbers > length {
            Then::End
        } else if length == text {
            Then::Push
        } else {
            Then::More
        };
        Some(Piece {
            at: self.next,
            length: u16::try_from(length.get()).ok()?,
            then,
        })
    }

    /// Whether a segment of `numbers` may go rather than wait for more: RFC
    /// 9293, 3.8.6.2.1, rules (1) to (3), with Nagle's condition where it is
    /// asked for. What goes again waits for nothing.
    fn worth(&self, numbers: Span, left: Span, first: SequenceNumber, coalesce: Coalesce) -> bool {
        let quiet = first == self.high || coalesce == Coalesce::Never;
        let again = self.next != self.high;
        let full = numbers.get() >= u32::from(self.segment);
        let all = numbers == left;
        let closing = matches!(self.fin, Fin::Asked(_));
        let half = numbers.get() >= self.widest.octets() >> 1;
        full || again || (all && (quiet || closing)) || (half && quiet)
    }

    /// The port took `piece`.
    pub(crate) fn went(&mut self, now: Instant, piece: Piece) {
        let text = Span::up_to(usize::from(piece.length));
        let end = piece.at.plus(text);
        let to = match piece.then {
            Then::End => end.plus(Span::ONE),
            Then::More | Then::Push => end,
        };
        self.next = to;
        if let Way::Ahead(new) = self.high.to(to)
            && new != Span::ZERO
        {
            self.high = to;
            if self.timed == Timed::Nothing {
                self.timed = Timed::Until {
                    number: to,
                    sent: now,
                };
            }
        }
        if !matches!(self.timer, Timer::Answer(_)) {
            self.await_answer(now);
        }
        if let Awaits::Window {
            since,
            asked: Asked::Answered,
        } = self.awaits
        {
            self.awaits = Awaits::Window {
                since,
                asked: Asked::Since(now),
            };
        }
        self.last = now;
    }

    fn await_answer(&mut self, now: Instant) {
        self.timer = Timer::Answer(now.saturating_add(self.rto.now()));
    }

    /// The peer has everything before `to`, which lies between SND.UNA and
    /// SND.NXT: [`Self::high`] is the caller's proof of the second.
    pub(crate) fn acknowledged<'m, B, const SIZE: usize, const BLOCKS: usize, const N: usize>(
        &mut self,
        now: Instant,
        to: SequenceNumber,
        store: &mut SendStore<'m, B, SIZE, BLOCKS>,
        pool: &mut Pool<'m, B, SIZE, N>,
    ) -> Acknowledged {
        if let Awaits::Window { since, .. } = self.awaits {
            self.awaits = Awaits::Window {
                since,
                asked: Asked::Answered,
            };
        }
        let first = store.start();
        let new = span(first, to);
        let none = Acknowledged {
            text: Span::ZERO,
            rest: Rest::Open,
        };
        if new == Span::ZERO {
            return none;
        }
        let text = span(first, earlier(to, store.end()));
        if store.acknowledge(first.plus(text), pool).is_err() {
            return none;
        }
        if let Timed::Until { number, sent } = self.timed
            && matches!(number.to(to), Way::Ahead(_))
        {
            self.rto.measured(now.saturating_duration_since(sent));
            self.timed = Timed::Nothing;
        }
        self.reno.acknowledged(new);
        self.repeats = 0;
        if self.next.to(to) != Way::Behind {
            self.next = to;
        }
        if to == self.high {
            // RFC 6298, 5.2: all is acknowledged.
            self.timer = Timer::Off;
        } else {
            // 5.3.
            self.await_answer(now);
        }
        if let Awaits::Answer(_) = self.awaits {
            self.awaits = Awaits::Answer(now);
        }
        Acknowledged {
            text,
            rest: if new > text {
                Rest::Nothing
            } else {
                Rest::Open
            },
        }
    }

    /// A segment that acknowledges `said`'s number gives `window`, unless a
    /// later one spoke before it.
    pub(crate) fn window<B, const SIZE: usize, const BLOCKS: usize>(
        &mut self,
        said: Said,
        window: Window,
        store: &SendStore<'_, B, SIZE, BLOCKS>,
    ) {
        let current = store.start().to(said.acknowledgement) != Way::Behind;
        let newer = self.from.sequence.to(said.sequence) != Way::Behind
            && (self.from.sequence != said.sequence
                || self.from.acknowledgement.to(said.acknowledgement) != Way::Behind);
        if !current || !newer {
            return;
        }
        let opened = self.window == Window::CLOSED && window != Window::CLOSED;
        self.window = window;
        self.widest = self.widest.max(window);
        self.from = said;
        if opened {
            // The probes were answered, so their spacing says nothing of the
            // path. What they carried was not taken: it goes again at once.
            self.rto.answered();
            self.timer = Timer::Off;
            self.next = store.start();
            self.timed = Timed::Nothing;
        }
    }

    /// Bring the timer and the wait up to what the last change left. Every
    /// change of our half ends here.
    pub(crate) fn settle<B, const SIZE: usize, const BLOCKS: usize>(
        &mut self,
        now: Instant,
        store: &SendStore<'_, B, SIZE, BLOCKS>,
        coalesce: Coalesce,
    ) {
        let last = self.last(store);
        let owes = store.start() != last;
        let closed = self.window == Window::CLOSED;
        self.awaits = match self.awaits {
            _ if !owes => Awaits::Nothing,
            Awaits::Window { .. } if closed => self.awaits,
            _ if closed => Awaits::Window {
                since: now,
                asked: Asked::Answered,
            },
            Awaits::Answer(_) => self.awaits,
            Awaits::Nothing | Awaits::Window { .. } => Awaits::Answer(now),
        };
        let waits = self.next != last && self.piece(store, coalesce).is_none();
        match self.timer {
            Timer::Off if waits => {
                let hold = if closed { self.rto.now() } else { OVERRIDE };
                self.timer = Timer::Held(now.saturating_add(hold));
            }
            Timer::Held(_) if !waits => self.timer = Timer::Off,
            _ => {}
        }
    }

    /// Take what time brings at `now`.
    ///
    /// # Errors
    /// The peer kept us waiting for longer than `options` allow.
    pub(crate) fn tick<B, const SIZE: usize, const BLOCKS: usize>(
        &mut self,
        now: Instant,
        store: &SendStore<'_, B, SIZE, BLOCKS>,
        options: &ConnectionOptions,
    ) -> Result<(), Ending> {
        if let Some((at, ending)) = self.patience(options)
            && now >= at
        {
            return Err(ending);
        }
        // RFC 5681, 4.1.
        let idle = store.start() == self.high;
        if idle && now >= self.last.saturating_add(self.rto.now()) {
            self.reno.rested();
        }
        match self.timer {
            Timer::Answer(at) if now >= at => {
                if self.window != Window::CLOSED {
                    let again = if self.repeats == 0 {
                        Again::First
                    } else {
                        Again::Again
                    };
                    self.reno.ran_out(span(store.start(), self.high), again);
                    self.repeats = self.repeats.saturating_add(1);
                }
                self.rto.ran_out();
                self.timed = Timed::Nothing;
                self.next = store.start();
                self.timer = Timer::RanOut;
            }
            Timer::Held(at) if now >= at => self.timer = Timer::RanOut,
            _ => {}
        }
        Ok(())
    }

    /// When this half is given up, and as what.
    fn patience(&self, options: &ConnectionOptions) -> Option<(Instant, Ending)> {
        let unanswered =
            |since: Instant| (since.saturating_add(options.user_timeout), Ending::TimedOut);
        match self.awaits {
            Awaits::Nothing => None,
            Awaits::Answer(since) => Some(unanswered(since)),
            Awaits::Window { since, asked } => {
                let answer = match asked {
                    Asked::Answered => None,
                    Asked::Since(asked) => Some(unanswered(asked)),
                };
                let stall = match options.closed_window {
                    ClosedWindow::Forever => None,
                    ClosedWindow::For(time) => Some((since.saturating_add(time), Ending::Stalled)),
                };
                match (answer, stall) {
                    (Some(answer), Some(stall)) if stall.0 < answer.0 => Some(stall),
                    (Some(answer), _) => Some(answer),
                    (None, stall) => stall,
                }
            }
        }
    }

    /// When [`Self::tick`] has something.
    pub(crate) fn deadline(&self, options: &ConnectionOptions) -> Option<Instant> {
        let timer = match self.timer {
            Timer::Answer(at) | Timer::Held(at) => Some(at),
            Timer::Off | Timer::RanOut => None,
        };
        let patience = self.patience(options).map(|(at, _)| at);
        timer.into_iter().chain(patience).min()
    }
}
