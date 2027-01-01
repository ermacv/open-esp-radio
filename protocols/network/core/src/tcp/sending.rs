//! Our half of a connection from its handshake to its FIN's
//! acknowledgement: what goes next, when it goes again, and when nobody
//! answers any more.
//!
//! SOURCE: RFC 9293, 3.7.4 (Nagle Algorithm), 3.8.1 (Retransmission
//! Timeout), 3.8.3 (Connection Failures), 3.8.6 (Managing the Window) and
//! 3.10.7.4 (the fifth step); RFC 6298, 5; RFC 5681, 3.1 and 3.2.
//!
//! How a loss is found is the peer's to choose. One with selective
//! acknowledgements has [`super::rack`]; for one without, three copies of an
//! acknowledgement tell of a loss (RFC 5681, 3.2, with RFC 6582). What goes
//! again, and how much at a time, is the same for both.

use oer_portable_time_values::{Duration, Instant};
use oer_protocols_network_wire::tcp::{
    OptionsLength, SackBlock, SegmentSize, SequenceNumber, Span, Then, Way, Window,
};

use crate::tcp::flight::{FlightView, How, Needs, Range, Times, Told, Went};
use crate::tcp::noted::Has;
use crate::tcp::rack::{Answer, COPIES, Carried, Found, Mended, Mood, Rack};
use crate::tcp::reno::{Again, Ended, Going, Losing, Recovery, Reno, SynWent};
use crate::tcp::rto::Rto;
use crate::tcp::send::Stream;
use crate::tcp::{ClosedWindow, Coalesce, ConnectionOptions, Ending, earlier, span};

/// SOURCE: RFC 9293, 3.8.6.2.1: "the override timeout should be in the range
/// 0.1 - 1.0 seconds".
const OVERRIDE: Duration = Duration::from_millis(500);
/// SOURCE: RFC 9293, 3.8.3 (SHLD-10): R1, in repeats of one segment.
pub(crate) const R1: u8 = 3;
/// After so many timeouts of a segment larger than any that arrived the way is
/// taken for one that drops large packets and does not say so: 1, 2 and 4
/// seconds at least. SOURCE: RFC
/// 2923, 2.1 (Black Hole Detection) leaves the number open; Linux 6.12 has it
/// (`tcp_retries1`), where its search is switched on.
const SILENT: u8 = 3;
/// A segment every host takes, and every way we know of: 576 octets with its
/// headers (RFC 1122, 3.3.2 and 3.3.3).
const SURE: SegmentSize = SegmentSize::DEFAULT_IPV4;

/// The state of our half.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct Sending {
    fin: Fin,
    /// SND.WND.
    window: Window,
    /// The largest window the peer ever gave: Max(SND.WND).
    widest: Window,
    /// SND.WL1 and SND.WL2: the segment that gave `window`.
    from: Said,
    /// SMSS: the largest text in a segment.
    segment: SegmentSize,
    /// The most numbers a segment had that reached the peer.
    proven: Span,
    reach: Reach,
    rto: Rto,
    reno: Reno,
    /// The next round trip is measured of a segment that ends past this, one
    /// at a time (RFC 6298, 3).
    timed: SequenceNumber,
    timer: Timer,
    awaits: Awaits,
    /// How often the segment at SND.UNA was sent again.
    repeats: u8,
    /// When a text last went.
    last: Instant,
}

/// Whether somebody on the way said that the peer is not reached, since it was
/// heard last.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Reach {
    Unsaid,
    Denied,
}

impl Reach {
    /// What a silence that lasted too long is called (RFC 9293, 3.9.2.2,
    /// SHLD-25).
    pub(crate) const fn silence(self) -> Ending {
        match self {
            Self::Unsaid => Ending::TimedOut,
            Self::Denied => Ending::Unreachable,
        }
    }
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

/// How a loss is found. It is the whole of what the handshake agreed on: a
/// peer that permits selective acknowledgements is told of them too, for the
/// connection's life.
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Finds {
    /// The peer says what it keeps.
    Selective(Rack),
    /// The copies of its acknowledgement are counted.
    Copies(Copies),
}

/// Acknowledgements of one number (RFC 5681, 3.2; RFC 6582, 3.2).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Copies {
    /// Since SND.UNA moved last.
    count: u16,
    /// Octets they say have left the network: a segment each.
    left: Span,
    guard: Guard,
}

/// Whether three copies tell of a new loss: RFC 6582's "recover".
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Guard {
    Open,
    /// Not before SND.UNA is past this number: until then they may be answers
    /// to what went again for nothing.
    Until(SequenceNumber),
}

/// What the one timer of our half is for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Timer {
    Off,
    /// An acknowledgement is awaited until then (RFC 6298, 5).
    Answer(Instant),
    /// It is asked for at `at`, by a probe behind what went (RFC 8985, 7), and
    /// awaited until `answer`.
    Probe {
        at: Instant,
        answer: Instant,
    },
    /// What went before something that arrived is lost at `at` (RFC 8985,
    /// 6.2, step 5).
    Settles {
        at: Instant,
        answer: Instant,
    },
    /// Something waits, nothing of it may go, and no answer is awaited: a
    /// closed window is asked then, and a small one is used (3.8.6.1,
    /// 3.8.6.2.1).
    Held(Instant),
    /// It ran out: one segment goes, whatever the windows say.
    RanOut,
    /// A probe goes, past the congestion window.
    Probes,
}

/// Whether an acknowledgement moved SND.UNA.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Una {
    Moved,
    Stays,
}

/// Whether anything is under way, for Nagle's condition.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Network {
    Empty,
    Busy,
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

/// Whether our half has something that the peer did not take yet.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Waits {
    ForNothing,
    ForPeer,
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
    pub(crate) length: Span,
    pub(crate) then: Then,
}

/// An acknowledgement, of a number the peer may name.
pub(crate) struct Acknowledgement<'a> {
    pub(crate) now: Instant,
    /// SEG.ACK, between SND.UNA and SND.NXT.
    pub(crate) number: SequenceNumber,
    pub(crate) blocks: &'a [SackBlock],
    pub(crate) repeat: Repeat,
}

/// Whether an acknowledgement is one more of the last number and says nothing
/// else (RFC 5681, 2: "DUPLICATE ACKNOWLEDGMENT").
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Repeat {
    Yes,
    No,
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
    pub(crate) segment: SegmentSize,
    pub(crate) rto: Rto,
    pub(crate) syn: SynWent,
}

impl Finds {
    /// For a peer that permits selective acknowledgements. The stream begins
    /// at `first`, and the handshake took what `rto` measured.
    pub(crate) const fn selective(now: Instant, first: SequenceNumber, rto: &Rto) -> Self {
        Self::Selective(Rack::new(now, first, rto.smoothed()))
    }

    /// For one that does not.
    pub(crate) const fn copies() -> Self {
        Self::Copies(Copies {
            count: 0,
            left: Span::ZERO,
            guard: Guard::Open,
        })
    }

    /// What is in the network.
    #[optimize(speed)] fn under_way(&self, flight: &FlightView) -> Span {
        match self {
            Self::Selective(_) => flight.under_way(),
            Self::Copies(copies) => flight.under_way().less(copies.left),
        }
    }
}

impl Sending {
    #[inline(always)]
    pub(crate) const fn new(now: Instant, settled: &Settled) -> Self {
        Self {
            fin: Fin::NotAsked,
            window: settled.window,
            widest: settled.window,
            from: settled.from,
            segment: settled.segment,
            proven: Span::ZERO,
            reach: Reach::Unsaid,
            rto: settled.rto,
            reno: Reno::new(settled.segment, settled.syn),
            timed: settled.first,
            timer: Timer::Off,
            awaits: Awaits::Nothing,
            repeats: 0,
            last: now,
        }
    }

    #[optimize(speed)] pub(crate) const fn widest(&self) -> Window {
        self.widest
    }

    /// The window the peer gave last.
    pub(crate) const fn given(&self) -> Window {
        self.window
    }

    pub(crate) const fn repeats(&self) -> u8 {
        self.repeats
    }

    /// Whether nothing of our half waits for the peer.
    #[optimize(speed)] pub(crate) const fn waits(&self) -> Waits {
        match self.awaits {
            Awaits::Nothing => Waits::ForNothing,
            Awaits::Answer(_) | Awaits::Window { .. } => Waits::ForPeer,
        }
    }

    pub(crate) const fn fin(&self) -> Fin {
        self.fin
    }

    /// The application closes its half.
    pub(crate) const fn finish(&mut self, closed: Closed) {
        self.fin = Fin::Asked(closed);
    }

    /// Past the last number there is to send, for a stream whose text ends at
    /// `end`: the FIN's is behind it.
    #[optimize(speed)] const fn last(&self, end: SequenceNumber) -> SequenceNumber {
        match self.fin {
            Fin::NotAsked => end,
            Fin::Asked(_) => end.plus(Span::ONE),
        }
    }

    /// The numbers to cut the next segment from: what is lost first, else what
    /// never went. A probe takes them the other way about (RFC 8985, 7.3).
    #[optimize(speed)] fn next(&self, stream: Stream<'_>, whole: Span) -> Range {
        let flight = stream.flight;
        let last = self.last(stream.end);
        let new = Range {
            at: flight.high(),
            end: last,
        };
        if self.timer == Timer::Probes {
            let usable = span(new.at, flight.first().plus(self.window.span()));
            let fits = whole.min(span(new.at, last)) <= usable;
            return match flight.last() {
                Some(again) if new.at == new.end || !fits || flight.is_full() => again,
                _ => new,
            };
        }
        match flight.first_lost() {
            // What was never sent goes in the same segment, if it borders.
            Some(lost) if lost.end == new.at => Range {
                at: lost.at,
                end: last,
            },
            Some(lost) => lost,
            None => new,
        }
    }

    /// How many segments of new text could go one behind another now, one at the least: a hint, by
    /// what [`Self::piece`] goes by, and of a repeat no more is said.
    #[optimize(speed)] pub(crate) fn segments(&self, finds: &Finds, stream: Stream<'_>, beside: OptionsLength) -> u8 {
        let flight = stream.flight;
        if self.timer == Timer::Probes || flight.first_lost().is_some() {
            return 1;
        }
        let at = flight.high();
        let usable = span(at, flight.first().plus(self.window.span()));
        let text = span(at, stream.end)
            .min(usable)
            .min(self.reno.room(finds.under_way(flight)));
        let segment = self.segment.beside(beside).span().get();
        // Each begun one is one.
        let whole = text
            .get()
            .saturating_add(segment.saturating_sub(1))
            .checked_div(segment)
            .unwrap_or(1);
        u8::try_from(whole).unwrap_or(u8::MAX).max(1)
    }

    /// Whether [`Self::piece`] may find something: a number that never went, one that is lost, or a timer that sends one
    /// again whatever there is.
    #[optimize(speed)] pub(crate) fn has(&self, stream: Stream<'_>) -> Has {
        let flight = stream.flight;
        if flight.high() == self.last(stream.end)
            && !flight.has_lost()
            && !matches!(self.timer, Timer::RanOut | Timer::Probes)
        {
            Has::Nothing
        } else {
            Has::Something
        }
    }

    /// What may go now, if anything, with `beside` octets of options in its
    /// header (RFC 9293, 3.7.1: they come out of the segment's text).
    #[optimize(speed)] pub(crate) fn piece(
        &self,
        finds: &Finds,
        stream: Stream<'_>,
        coalesce: Coalesce,
        beside: OptionsLength,
    ) -> Option<Piece> {
        let flight = stream.flight;
        let first = flight.first();
        let segment = self.segment.beside(beside).span();
        let Range { at, end } = self.next(stream, segment);
        let left = span(at, end);
        let text = span(at, stream.end).min(left);
        // U = SND.UNA + SND.WND - SND.NXT, never below none (MUST-34).
        let usable = span(at, first.plus(self.window.span()));
        // A FIN goes with the text before it: it takes a number, no octet.
        let whole = if text <= segment { left } else { segment };
        let new = at == flight.high();
        let network = if first == at {
            Network::Empty
        } else {
            Network::Busy
        };
        let numbers = match self.timer {
            Timer::RanOut => whole.min(usable.max(Span::ONE)),
            Timer::Probes => whole,
            Timer::Off
            | Timer::Answer(_)
            | Timer::Probe { .. }
            | Timer::Settles { .. }
            | Timer::Held(_) => {
                let numbers = whole.min(usable);
                let under_way = finds.under_way(flight);
                // One may always be under way, or nothing would end a wait.
                let fits =
                    under_way == Span::ZERO || numbers.min(text) <= self.reno.room(under_way);
                if !fits || (new && !self.worth(numbers, left, segment, network, coalesce)) {
                    return None;
                }
                numbers
            }
        };
        if numbers == Span::ZERO {
            return None;
        }
        // With every record in use a segment waits that needs one, for those
        // before it to be acknowledged. The first has none before it, and a
        // timer's has waited: [`FlightView::goes`] says what becomes of those.
        if flight.is_full() && flight.needs(at, at.plus(numbers)) == Needs::Record {
            let waited = matches!(self.timer, Timer::RanOut | Timer::Probes);
            if new || (at != first && !waited) {
                return None;
            }
        }
        let length = numbers.min(text);
        let then = if numbers > length {
            Then::End
        } else if length == span(at, stream.end) {
            Then::Push
        } else {
            Then::More
        };
        Some(Piece { at, length, then })
    }

    /// Whether a segment of `numbers` of the `left` ones may go rather than
    /// wait for more: RFC 9293, 3.8.6.2.1, rules (1) to (3), with Nagle's
    /// condition where it is asked for: nothing is in the `network`. What
    /// goes again waits for nothing. `segment` is as much as one may have.
    #[optimize(speed)] fn worth(
        &self,
        numbers: Span,
        left: Span,
        segment: Span,
        network: Network,
        coalesce: Coalesce,
    ) -> bool {
        let quiet = network == Network::Empty || coalesce == Coalesce::Never;
        let full = numbers >= segment;
        let all = numbers == left;
        let closing = matches!(self.fin, Fin::Asked(_));
        let half = numbers >= self.widest.span().half();
        full || (all && (quiet || closing)) || (half && quiet)
    }

    /// The port took `piece`.
    #[optimize(speed)] pub(crate) fn went(
        &mut self,
        now: Instant,
        piece: Piece,
        finds: &mut Finds,
        flight: &mut FlightView,
    ) {
        let end = piece.at.plus(piece.length);
        let to = match piece.then {
            Then::End => end.plus(Span::ONE),
            Then::More | Then::Push => end,
        };
        let new = span(flight.high(), to) != Span::ZERO;
        flight.goes(piece.at, to, now);
        self.reno.went(piece.length);
        let answer = now.saturating_add(self.rto.now());
        match self.timer {
            Timer::Probes => {
                if let Finds::Selective(rack) = &mut *finds {
                    let carried = if new { Carried::New } else { Carried::Again };
                    rack.probed(flight.high(), carried);
                }
                self.timer = Timer::Answer(answer);
            }
            Timer::Off | Timer::Held(_) | Timer::RanOut => {
                self.timer = Timer::Answer(answer);
                self.probe_later(now, answer, finds, flight);
            }
            Timer::Answer(answer) | Timer::Probe { answer, .. } if new => {
                self.probe_later(now, answer, finds, flight);
            }
            Timer::Answer(_) | Timer::Probe { .. } | Timer::Settles { .. } => {}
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

    const fn mood(&self) -> Mood {
        match self.reno.recovery() {
            Recovery::None => Mood::Open,
            Recovery::Fast { .. } | Recovery::TimedOut { .. } => Mood::Recovering,
        }
    }

    /// Await an acknowledgement until `answer`, and ask for it before that if
    /// a probe may go (RFC 8985, 7.2).
    #[optimize(speed)] fn probe_later(&mut self, now: Instant, answer: Instant, finds: &Finds, flight: &FlightView) {
        let awaits = match finds {
            Finds::Selective(rack) if self.window != Window::CLOSED => {
                rack.awaits(self.mood(), &self.rto, flight)
            }
            Finds::Selective(_) | Finds::Copies(_) => None,
        };
        self.timer = match awaits {
            Some(awaits) => Timer::Probe {
                at: now.saturating_add(awaits).min(answer),
                answer,
            },
            None => Timer::Answer(answer),
        };
    }

    /// The peer has everything before `heard`'s number, and what its blocks
    /// name. `end` is past our text's last octet.
    #[optimize(speed)] pub(crate) fn acknowledged(
        &mut self,
        heard: &Acknowledgement<'_>,
        end: SequenceNumber,
        finds: &mut Finds,
        flight: &mut FlightView,
    ) -> Acknowledged {
        let now = heard.now;
        if let Awaits::Window { since, .. } = self.awaits {
            self.awaits = Awaits::Window {
                since,
                asked: Asked::Answered,
            };
        }
        let first = flight.first();
        let outstanding = flight.outstanding();
        let timed = self.timed;
        let mut sample: Option<Instant> = None;
        let mut proven = self.proven;
        self.reach = Reach::Unsaid;
        let told = match &mut *finds {
            Finds::Selective(rack) => flight.acknowledge(heard.number, heard.blocks, |segment| {
                if sample.is_none() && measures(segment.times, segment.how, timed, segment.end) {
                    sample = Some(segment.sent);
                }
                if segment.went == Went::Whole {
                    proven = proven.max(segment.octets);
                }
                rack.delivered(now, segment);
            }),
            Finds::Copies(_) => flight.acknowledge(heard.number, &[], |segment| {
                if sample.is_none() && measures(segment.times, segment.how, timed, segment.end) {
                    sample = Some(segment.sent);
                }
                if segment.went == Went::Whole {
                    proven = proven.max(segment.octets);
                }
            }),
        };
        self.proven = proven;
        if let Some(sent) = sample {
            self.rto.measured(now.saturating_duration_since(sent));
            self.timed = flight.high();
            if let Finds::Selective(rack) = &mut *finds {
                rack.measured();
            }
        }
        let moved = told.acknowledged != Span::ZERO;
        let before = self.reno.recovery();
        let ended = if moved {
            self.repeats = 0;
            self.reno.acknowledged(flight.first(), told.acknowledged)
        } else {
            Ended::No
        };
        if told.delivered != Span::ZERO
            && let Awaits::Answer(_) = self.awaits
        {
            self.awaits = Awaits::Answer(now);
        }
        let losing = |flight: &FlightView| Losing {
            until: flight.high(),
            outstanding,
            flight: flight
                .outstanding()
                .less(flight.kept_octets())
                .saturating_and(told.acknowledged)
                .saturating_and(told.held),
        };
        let settles = match &mut *finds {
            Finds::Selective(rack) => {
                if ended == Ended::Yes {
                    rack.recovered();
                }
                let answer = Answer {
                    number: heard.number,
                    blocks: heard.blocks,
                    acknowledged: told.acknowledged,
                };
                let mended = rack.answered(&answer, flight.high());
                let mood = match self.reno.recovery() {
                    Recovery::None => Mood::Open,
                    Recovery::Fast { .. } | Recovery::TimedOut { .. } => Mood::Recovering,
                };
                let found = rack.detect(now, mood, &self.rto, flight);
                match found.latest {
                    Some(sent) => {
                        self.reno
                            .lost(now, sent, &losing(flight), flight.under_way());
                    }
                    None if mended == Mended::ByProbe => self.reno.mended(outstanding),
                    None => {}
                }
                let going = if moved && found.latest.is_none() {
                    Going::Well
                } else {
                    Going::Unsure
                };
                self.reno
                    .delivered(told.delivered, flight.under_way(), going);
                found.settles
            }
            Finds::Copies(copies) => {
                let segment = self.segment.span();
                // What answers a probe of a closed window says the same number
                // again, and tells of the window alone.
                let copy = !moved
                    && heard.repeat == Repeat::Yes
                    && flight.outstanding() != Span::ZERO
                    && self.window != Window::CLOSED;
                let delivered = if moved {
                    copies.moved(&told, before, flight)
                } else if copy {
                    copies.one_more(segment, before, flight)
                } else {
                    Span::ZERO
                };
                let third = copy && copies.count == COPIES;
                if third && before == Recovery::None && copies.guard == Guard::Open {
                    flight.lose_first();
                    let under_way = flight.under_way().less(copies.left);
                    // It is a first loss, whenever the segment went.
                    self.reno.lost(now, now, &losing(flight), under_way);
                }
                let under_way = flight.under_way().less(copies.left);
                self.reno.delivered(delivered, under_way, Going::Unsure);
                None
            }
        };
        let una = if moved { Una::Moved } else { Una::Stays };
        self.awaited(now, una, settles, finds, flight);
        Acknowledged {
            text: span(first, earlier(heard.number, end)),
            rest: if span(end, heard.number) == Span::ZERO {
                Rest::Open
            } else {
                Rest::Nothing
            },
        }
    }

    /// Set the timer after an acknowledgement: anew if SND.UNA moved (RFC
    /// 6298, 5.2 and 5.3), and for what is lost if it does not come.
    #[optimize(speed)] fn awaited(
        &mut self,
        now: Instant,
        una: Una,
        settles: Option<Instant>,
        finds: &Finds,
        flight: &FlightView,
    ) {
        if flight.outstanding() == Span::ZERO {
            if una == Una::Moved {
                self.timer = Timer::Off;
            }
            return;
        }
        let answer = match self.timer {
            _ if una == Una::Moved => now.saturating_add(self.rto.now()),
            Timer::Answer(answer) | Timer::Probe { answer, .. } | Timer::Settles { answer, .. } => {
                answer
            }
            // A segment is about to go for them.
            Timer::RanOut | Timer::Probes | Timer::Held(_) | Timer::Off => return,
        };
        match settles {
            Some(at) if at < answer => self.timer = Timer::Settles { at, answer },
            _ if una == Una::Moved => self.probe_later(now, answer, finds, flight),
            _ => {
                let quiet = flight.kept() == 0 && flight.lost() == 0;
                if !quiet || !matches!(self.timer, Timer::Probe { .. }) {
                    self.timer = Timer::Answer(answer);
                }
            }
        }
    }

    /// A segment that acknowledges `said`'s number gives `window`, unless a
    /// later one spoke before it.
    #[optimize(speed)] pub(crate) fn window(&mut self, said: Said, window: Window, flight: &mut FlightView) {
        let current = flight.first().to(said.acknowledgement) != Way::Behind;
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
            flight.lose_all();
            self.timed = flight.high();
        }
    }

    /// Bring the timer and the wait up to what the last change left. Every
    /// change of our half ends here.
    #[optimize(speed)] pub(crate) fn settle(
        &mut self,
        now: Instant,
        finds: &Finds,
        stream: Stream<'_>,
        coalesce: Coalesce,
        beside: OptionsLength,
    ) {
        let last = self.last(stream.end);
        let owes = stream.flight.first() != last;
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
        let more = stream.flight.lost() != 0 || stream.flight.high() != last;
        let waits = more && self.piece(finds, stream, coalesce, beside).is_none();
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
    #[optimize(speed)] pub(crate) fn tick(
        &mut self,
        now: Instant,
        finds: &mut Finds,
        flight: &mut FlightView,
        options: &ConnectionOptions,
    ) -> Result<(), Ending> {
        if let Some((at, ending)) = self.patience(options)
            && now >= at
        {
            return Err(ending);
        }
        // RFC 5681, 4.1.
        let idle = flight.outstanding() == Span::ZERO;
        if idle && now >= self.last.saturating_add(self.rto.now()) {
            self.reno.rested();
        }
        match self.timer {
            Timer::Answer(at) if now >= at => self.ran_out(now, finds, flight),
            Timer::Held(at) if now >= at => self.timer = Timer::RanOut,
            Timer::Probe { at, .. } if now >= at => self.timer = Timer::Probes,
            Timer::Settles { at, answer } if now >= at => {
                self.timer = Timer::Answer(answer);
                self.settled(now, answer, finds, flight);
            }
            _ => {}
        }
        Ok(())
    }

    /// The time that others had to arrive is over.
    fn settled(&mut self, now: Instant, answer: Instant, finds: &Finds, flight: &mut FlightView) {
        let mood = self.mood();
        let Finds::Selective(rack) = finds else {
            return;
        };
        let outstanding = flight.outstanding();
        let Found { latest, settles } = rack.detect(now, mood, &self.rto, flight);
        if let Some(sent) = latest {
            let losing = Losing {
                until: flight.high(),
                outstanding,
                flight: flight.outstanding().less(flight.kept_octets()),
            };
            self.reno.lost(now, sent, &losing, flight.under_way());
        }
        if let Some(at) = settles
            && at < answer
        {
            self.timer = Timer::Settles { at, answer };
        }
    }

    /// The retransmission timer ran out.
    fn ran_out(&mut self, now: Instant, finds: &mut Finds, flight: &mut FlightView) {
        let high = flight.high();
        if self.window == Window::CLOSED {
            // It is the peer's window that is asked, not the path.
            flight.lose_all();
        } else {
            let again = if self.repeats == 0 {
                Again::First
            } else {
                Again::Again
            };
            self.reno.ran_out(flight.outstanding(), high, again);
            self.repeats = self.repeats.saturating_add(1);
            // What is larger than all that ever arrived may be too large. A way
            // that took as much and is silent is down, not narrow.
            let asks = flight.begins_at(flight.first()).unwrap_or(Span::ZERO);
            if self.repeats >= SILENT && asks > self.proven && asks > SURE.span() {
                // One of its numbers may have been a FIN's.
                let arrived = self.proven.less(Span::ONE);
                let segment = SegmentSize::nearest(arrived).max(SURE);
                self.narrow(segment.min(self.segment), finds, flight);
            }
            match &mut *finds {
                Finds::Selective(rack) => rack.ran_out(now, &self.rto, flight),
                Finds::Copies(copies) => {
                    *copies = Copies {
                        count: 0,
                        left: Span::ZERO,
                        guard: Guard::Until(high),
                    };
                    flight.lose_all();
                }
            }
        }
        self.rto.ran_out();
        self.timed = high;
        self.timer = Timer::RanOut;
    }

    /// Somebody on the way says that the peer is not reached.
    pub(crate) const fn denied(&mut self) {
        self.reach = Reach::Denied;
    }

    /// The way takes segments of `segment` octets at most, says a message about
    /// one of `octets`. It counts if it says less than we knew, so one is
    /// heeded of a burst of them (RFC 1191, 6.4).
    pub(crate) fn told_narrow(
        &mut self,
        segment: SegmentSize,
        octets: Span,
        finds: &mut Finds,
        flight: &mut FlightView,
    ) {
        if segment < self.segment && segment.span() < octets {
            self.narrow(segment, finds, flight);
        }
    }

    /// No segment is of more than `segment` octets from here on, and those that
    /// went go again.
    fn narrow(&mut self, segment: SegmentSize, finds: &mut Finds, flight: &mut FlightView) {
        let high = flight.high();
        self.segment = segment;
        flight.lose_larger(segment.span());
        self.reno.narrows(segment, high);
        self.timed = high;
        if let Finds::Copies(copies) = finds {
            *copies = Copies {
                count: 0,
                left: Span::ZERO,
                guard: Guard::Until(high),
            };
        }
    }

    /// When this half is given up, and as what.
    #[optimize(speed)] fn patience(&self, options: &ConnectionOptions) -> Option<(Instant, Ending)> {
        let unanswered = |since: Instant| {
            (
                since.saturating_add(options.user_timeout),
                self.reach.silence(),
            )
        };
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
    #[optimize(speed)] pub(crate) fn deadline(&self, options: &ConnectionOptions) -> Option<Instant> {
        let timer = match self.timer {
            Timer::Answer(at)
            | Timer::Held(at)
            | Timer::Probe { at, .. }
            | Timer::Settles { at, .. } => Some(at),
            Timer::Off | Timer::RanOut | Timer::Probes => None,
        };
        let patience = self.patience(options).map(|(at, _)| at);
        timer.into_iter().chain(patience).min()
    }
}

impl Copies {
    /// SND.UNA moved: what arrived beyond what the copies told of already. In
    /// a recovery that goes on, the next segment is lost too (RFC 6582, 3.2,
    /// step 3, "partial acknowledgments").
    fn moved(&mut self, told: &Told, before: Recovery, flight: &mut FlightView) -> Span {
        self.count = 0;
        if let Guard::Until(number) = self.guard
            && number.to(flight.first()) != Way::Behind
            && number != flight.first()
        {
            self.guard = Guard::Open;
        }
        let known = self.left.min(told.acknowledged);
        self.left = self.left.less(known);
        match before {
            Recovery::Fast { until, .. } if until.to(flight.first()) == Way::Behind => {
                flight.lose_first();
            }
            Recovery::Fast { until, .. } => {
                self.left = Span::ZERO;
                if until == flight.first() {
                    self.guard = Guard::Until(until);
                }
            }
            Recovery::None | Recovery::TimedOut { .. } => self.left = Span::ZERO,
        }
        told.acknowledged.less(known)
    }

    /// One more copy: another `segment` has left the network. A peer may send
    /// copies without end, so there is a bound in each state: two let new text
    /// go (RFC 3042, 2) and the third tells of a loss, and a recovery believes
    /// no more than was under way at its beginning (RFC 9937, 6.2).
    fn one_more(&mut self, segment: Span, before: Recovery, flight: &FlightView) -> Span {
        self.count = self.count.saturating_add(1);
        let told = match before {
            Recovery::None if self.count >= COPIES && self.guard != Guard::Open => Span::ZERO,
            Recovery::None => segment,
            Recovery::Fast { rate, .. } => segment.min(rate.still()),
            Recovery::TimedOut { .. } => Span::ZERO,
        };
        let left = self.left.saturating_and(told).min(flight.under_way());
        let on = left.less(self.left);
        self.left = left;
        on
    }
}

/// Whether a round trip is measured of a segment: one that went once (Karn's
/// algorithm, RFC 6298, 3), and is told of by the number itself.
#[optimize(speed)] fn measures(times: Times, how: How, timed: SequenceNumber, end: SequenceNumber) -> bool {
    times == Times::Once && how == How::Acknowledged && span(timed, end) != Span::ZERO
}
