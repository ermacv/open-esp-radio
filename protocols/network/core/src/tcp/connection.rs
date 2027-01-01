//! One connection: its handshake, both halves of its stream, and its end.
//!
//! SOURCE: RFC 9293, 3.10 (Event Processing); RFC 5961, 3 to 5 and 7 for
//! what a stranger may try; RFC 5681, 4.2 for when an acknowledgement goes.
//!
//! The synchronized states of RFC 9293, 3.3.2 are pairs of the two halves:
//!
//! | Ours, theirs | `Open` | `Finished` |
//! |---|---|---|
//! | sending, no FIN asked | ESTABLISHED | CLOSE-WAIT |
//! | sending, closed first | FIN-WAIT-1 | CLOSING |
//! | sending, answering | | LAST-ACK |
//! | acknowledged | FIN-WAIT-2 | it ended |

use oer_portable_time_values::{Duration, Instant};
use oer_protocols_network_wire::checksum::Checksum;
use oer_protocols_network_wire::tcp::{
    Control, Header, OptionsLength, SackBlock, SackBlocks, Segment, SegmentSize, SequenceNumber,
    Span, SynOptions, Then, Way, Window, WindowField, WindowScale,
};

use heapless::deque::DequeView;

use crate::block::{Block, Group, Pool};
use crate::tcp::flight::FlightView;
use crate::tcp::noted::Has;
use crate::tcp::reno::SynWent;
use crate::tcp::rto::Rto;
use crate::tcp::send::Given;
use crate::tcp::sending::{
    Acknowledgement, Closed, Fin, Finds, Piece, R1, Reach, Repeat, Rest, Said, Sending, Settled,
    Waits,
};
use crate::tcp::{
    Asking, BadChecksum, ConnectionOptions, Dropped, Ending, Entered, KeepAlive, Pair,
    ReceiveStore, SendStore, StreamLength, span,
};

/// SOURCE: RFC 9293, 3.8.3 (MUST-23): a SYN is repeated for three minutes at
/// least.
const OPENING: Duration = Duration::from_secs(180);
/// SOURCE: RFC 5961, 7: ten challenges in five seconds.
const CHALLENGE: Duration = Duration::from_millis(500);
/// The least segment a peer may ask for: less would be headers alone. Linux
/// 6.12 has the same (`TCP_MIN_SND_MSS`).
const LEAST_SEGMENT: SegmentSize = SegmentSize::constant::<48>();

/// A connection's state, beside its two stores.
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum State {
    Opening(Opening),
    Open(Open),
}

/// SYN-SENT, and SYN-RECEIVED once the peer's SYN crossed ours.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct Opening {
    began: Instant,
    /// ISS.
    number: SequenceNumber,
    room: Room,
    rto: Rto,
    syn: Syn,
    heard: Heard,
    reach: Reach,
    challenged: Challenged,
}

/// Where our SYN stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Syn {
    /// None went yet.
    New,
    /// It is owed again.
    Again,
    /// It went once, or more than once, the last time at `sent`.
    Went { how: SynWent, sent: Instant },
}

/// What we have of the peer's SYN.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Heard {
    Nothing,
    Syn(PeerSyn),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PeerSyn {
    /// IRS.
    number: SequenceNumber,
    window: WindowField,
    options: SynOptions,
}

/// Every synchronized state but TIME-WAIT.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct Open {
    ours: Ours,
    theirs: Theirs,
    /// What our windows are written under, and the peer's read.
    scale: WindowScale,
    peer_scale: WindowScale,
    owed: Owed,
    /// RCV.NXT as it was last told.
    told: SequenceNumber,
    challenged: Challenged,
    /// How our losses are found, and whether the peer is told of its own.
    finds: Finds,
    /// When the peer was heard last, or asked since whether it lives.
    since: Instant,
    asked: Asked,
}

/// What was asked of the peer since it was heard last (RFC 9293, 3.8.4).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Asked {
    Nothing,
    /// Whether it lives, so many times. The last is owed.
    Owes(u8),
    /// The last went.
    Went(u8),
}

#[derive(Debug, Eq, PartialEq)]
enum Ours {
    Sending(Sending),
    /// The peer has our FIN: SND.NXT is all that is left.
    Acknowledged(SequenceNumber),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Theirs {
    Open,
    /// Its FIN came ahead of text that is still missing: it counts when the
    /// stream reaches this number.
    Ending(SequenceNumber),
    Finished,
}

/// The acknowledgement owed. Whatever segment goes next carries it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Owed {
    Nothing,
    /// Delayed until then (SHLD-18).
    By(Instant),
    /// At once, and so many of the same: a peer without selective
    /// acknowledgements learns of a loss by their number alone.
    Now(Copies),
}

/// How many acknowledgements of one number are owed at once, one to three:
/// the third is what a sender waits for (RFC 5681, 3.2), so a turn that
/// reads many segments past a gap owes no more.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Copies {
    One,
    Two,
    Three,
}

impl Owed {
    const ONCE: Self = Self::Now(Copies::One);

    /// One more segment lies past the gap.
    const fn and_a_copy(self) -> Self {
        match self {
            Self::Nothing | Self::By(_) => Self::ONCE,
            Self::Now(Copies::One) => Self::Now(Copies::Two),
            Self::Now(Copies::Two | Copies::Three) => Self::Now(Copies::Three),
        }
    }

    /// An acknowledgement went, with nothing beside it.
    #[optimize(speed)] const fn less_one(self) -> Self {
        match self {
            Self::Nothing | Self::By(_) | Self::Now(Copies::One) => Self::Nothing,
            Self::Now(Copies::Two) => Self::Now(Copies::One),
            Self::Now(Copies::Three) => Self::Now(Copies::Two),
        }
    }
}

/// Whether the answer to a stranger's segment goes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Challenge {
    Goes,
    Withheld,
}

/// Whether a stranger's segment was answered lately.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Challenged {
    Never,
    At(Instant),
}

impl Challenged {
    /// A stranger asks for an answer at `now`: at most one is given each
    /// [`CHALLENGE`].
    fn ask(&mut self, now: Instant) -> Challenge {
        match *self {
            Self::At(at) if now < at.saturating_add(CHALLENGE) => Challenge::Withheld,
            Self::Never | Self::At(_) => {
                *self = Self::At(now);
                Challenge::Goes
            }
        }
    }
}

/// The one segment a connection would send now.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cut {
    /// Our SYN, with an acknowledgement if the peer's was heard.
    Synchronize,
    Piece(Piece),
    Acknowledge,
    /// A question whether the peer lives: a number that it has, and nothing else (RFC 9293,
    /// 3.8.4), which its TCP answers with an acknowledgement, or with a RST if it knows of no
    /// connection.
    Ask,
}

/// A segment for a connection, with what its reader needs of the core.
pub(crate) struct Arrival<'a> {
    pub(crate) now: Instant,
    pub(crate) segment: &'a Segment<'a>,
    /// The sum of the pseudo header and the segment's header.
    pub(crate) sum: Checksum,
    /// The largest text we take in a segment.
    pub(crate) segment_size: SegmentSize,
    pub(crate) delayed_ack: Duration,
}

/// What a message says of a segment that did not arrive (RFC 792).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Trouble {
    /// Its port, or TCP, is not there: a "hard error" (RFC 9293, 3.9.2.2).
    Refused,
    /// It was lost on the way, which may mend: a "soft error".
    Lost,
    /// The way takes less: a text of so much at most.
    Narrow(SegmentSize),
}

/// What became of a [`Trouble`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Heeded {
    /// The connection goes on.
    Stays,
    Ends(Ending),
    /// It is about nothing that waits for an answer: a late word, or a guess.
    Stray,
}

/// What a segment brought, beyond what the connection keeps of it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Reaction {
    /// The connection goes on.
    Stays,
    /// It goes on, and the text was not kept.
    Lost(Dropped),
    /// It goes on, and its sender is told of an acknowledgement that cannot
    /// be: a RST with this number.
    Refuses(SequenceNumber),
    /// It goes on, and its sender is told where it stands, by an
    /// acknowledgement of these numbers.
    Tells {
        sequence: SequenceNumber,
        acknowledgement: SequenceNumber,
    },
    /// It ended.
    Ends(Ending),
    /// It ended, and its pair rests in TIME-WAIT.
    Rests(Resting),
}

/// What TIME-WAIT keeps of a connection.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Resting {
    /// SND.NXT.
    pub(crate) next: SequenceNumber,
    /// RCV.NXT.
    pub(crate) expects: SequenceNumber,
    pub(crate) last: Last,
}

/// Whether the peer was told of its FIN.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Last {
    Owed,
    Told,
}

/// What a segment means before its checksum is known: nothing changed yet.
enum Verdict {
    /// It is dropped without a word.
    Nothing,
    /// An acknowledgement is owed: a sender that repeats must learn more.
    Answer,
    /// The same, at most one each [`CHALLENGE`].
    Challenge,
    /// The peer has reset the connection.
    Reset,
    /// Its text and its acknowledgement count.
    Take(SequenceNumber),
}

/// The memory of one connection's two streams.
#[derive(Debug)]
pub(crate) struct Stores<'t, 'm, B, const SIZE: usize> {
    pub(crate) send: SendStore<'t, 'm, B, SIZE>,
    pub(crate) receive: ReceiveStore<'t, 'm, B, SIZE>,
    /// Octets the peer acknowledged, since the open.
    pub(crate) acknowledged: StreamLength,
}

impl<'t, 'm, B, const SIZE: usize> Stores<'t, 'm, B, SIZE> {
    /// Over the places for the blocks given and for the window's.
    pub(crate) const fn new(
        given: &'t mut DequeView<Given<'m, B, SIZE>>,
        flight: &'t mut FlightView,
        cells: &'t mut DequeView<Block<'m, B, SIZE>>,
    ) -> Self {
        Self {
            send: SendStore::new(given, flight),
            receive: ReceiveStore::new(cells),
            acknowledged: StreamLength::ZERO,
        }
    }
}

/// How large a window an opening's connection may have.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Room {
    /// In octets, for as long as its holder asks for no more.
    pub(crate) most: Span,
    /// What the largest of the table's windows needs: a SYN settles it for the
    /// connection's life.
    pub(crate) scale: WindowScale,
}

/// The window our SYN says of one that may have `most` octets: it is never
/// scaled (RFC 7323, 2.2).
fn syn_window(most: Span) -> Window {
    let most = Window::at_most(most.octets());
    most.field(WindowScale::NONE).window(WindowScale::NONE)
}

impl State {
    /// An active open, whose SYN is owed.
    pub(crate) const fn open(now: Instant, number: SequenceNumber, room: Room) -> Self {
        Self::Opening(Opening::new(now, number, room, Heard::Nothing))
    }

    /// Whether [`Self::cut`] may find something.
    #[optimize(speed)] pub(crate) fn has<B, const SIZE: usize>(&self, stores: &Stores<'_, '_, B, SIZE>) -> Has {
        let open = match self {
            Self::Opening(opening) => {
                return match opening.owes() {
                    Owes::Syn => Has::Something,
                    Owes::Nothing => Has::Nothing,
                };
            }
            Self::Open(open) => open,
        };
        if matches!(open.owed, Owed::Now(_)) || matches!(open.asked, Asked::Owes(_)) {
            return Has::Something;
        }
        match &open.ours {
            Ours::Sending(sending) => sending.has(stores.send.stream()),
            Ours::Acknowledged(_) => Has::Nothing,
        }
    }

    /// What goes now.
    #[optimize(speed)] pub(crate) fn cut<B, const SIZE: usize>(
        &self,
        stores: &Stores<'_, '_, B, SIZE>,
        options: &ConnectionOptions,
    ) -> Option<Cut> {
        match self {
            Self::Opening(opening) => match opening.owes() {
                Owes::Syn => Some(Cut::Synchronize),
                Owes::Nothing => None,
            },
            Self::Open(open) => {
                let piece = match &open.ours {
                    Ours::Sending(sending) => sending.piece(
                        &open.finds,
                        stores.send.stream(),
                        options.coalesce,
                        open.beside(&stores.receive),
                    ),
                    Ours::Acknowledged(_) => None,
                };
                let acknowledge = matches!(open.owed, Owed::Now(_)).then_some(Cut::Acknowledge);
                let ask = matches!(open.asked, Asked::Owes(_)) && open.asks(options).is_some();
                piece
                    .map(Cut::Piece)
                    .or(acknowledge)
                    .or(ask.then_some(Cut::Ask))
            }
        }
    }

    /// How many segments it could send one behind another now, one at the least ([`Sending::segments`]).
    #[optimize(speed)] pub(crate) fn segments<B, const SIZE: usize>(&self, stores: &Stores<'_, '_, B, SIZE>) -> u8 {
        match self {
            Self::Open(
                open @ Open {
                    ours: Ours::Sending(sending),
                    ..
                },
            ) => sending.segments(
                &open.finds,
                stores.send.stream(),
                open.beside(&stores.receive),
            ),
            Self::Opening(_) | Self::Open(_) => 1,
        }
    }

    /// The header of `cut`, which [`Self::cut`] gave.
    #[optimize(speed)] pub(crate) fn header<B, const SIZE: usize>(
        &self,
        cut: Cut,
        pair: &Pair,
        segment_size: SegmentSize,
        stores: &Stores<'_, '_, B, SIZE>,
    ) -> Header {
        let ports = pair.ports();
        match self {
            Self::Opening(opening) => opening.header(pair, segment_size),
            Self::Open(open) => {
                let (sequence, then) = match cut {
                    Cut::Piece(piece) => (piece.at, piece.then),
                    Cut::Synchronize | Cut::Acknowledge => (open.next(&stores.send), Then::More),
                    Cut::Ask => (open.next(&stores.send).before(), Then::More),
                };
                let window = Window::at_most(stores.receive.window().octets());
                Header {
                    ports,
                    sequence,
                    acknowledgement: Some(open.expects(&stores.receive)),
                    window: window.field(open.scale),
                    control: Control::Stream {
                        then,
                        sacks: open.keeps(&stores.receive),
                    },
                }
            }
        }
    }

    /// The port took `cut`.
    #[optimize(speed)] pub(crate) fn went<B, const SIZE: usize>(
        &mut self,
        now: Instant,
        cut: Cut,
        stores: &mut Stores<'_, '_, B, SIZE>,
        options: &ConnectionOptions,
    ) {
        match self {
            Self::Opening(opening) => opening.went(now),
            Self::Open(open) => {
                // Its peer reads no acknowledgement in it: what is owed stays owed.
                if cut == Cut::Ask {
                    if let Asked::Owes(times) = open.asked {
                        open.asked = Asked::Went(times);
                    }
                    return;
                }
                let beside = open.beside(&stores.receive);
                if let (Cut::Piece(piece), Ours::Sending(sending)) = (cut, &mut open.ours) {
                    sending.went(now, piece, &mut open.finds, stores.send.parts().1);
                    sending.settle(
                        now,
                        &open.finds,
                        stores.send.stream(),
                        options.coalesce,
                        beside,
                    );
                }
                open.owed = match cut {
                    Cut::Acknowledge => open.owed.less_one(),
                    Cut::Synchronize | Cut::Piece(_) | Cut::Ask => Owed::Nothing,
                };
                open.told = open.expects(&stores.receive);
            }
        }
    }

    /// Take a segment of this connection's pair.
    ///
    /// # Errors
    /// [`BadChecksum`]: nothing changed.
    #[optimize(speed)] pub(crate) fn arrives<'t, 'm, B, const SIZE: usize>(
        &mut self,
        arrival: &Arrival<'_>,
        stores: &mut Stores<'t, 'm, B, SIZE>,
        options: &ConnectionOptions,
        pool: &mut Pool<'m, B, SIZE>,
    ) -> Result<Reaction, BadChecksum> {
        if let Self::Opening(opening) = self {
            // The whole is summed first: an opening keeps no text.
            if !arrival.sum.with(arrival.segment.text).verifies() {
                return Err(BadChecksum);
            }
            let syn = match opening.arrives(arrival) {
                Ok(syn) => syn,
                Err(reaction) => return Ok(reaction),
            };
            let settled = opening.settles(arrival, syn, stores, pool);
            *self = Self::Open(Open::of(settled));
            // A SYN's own text is not taken: its sender repeats it.
            if matches!(arrival.segment.fields.control, Control::Synchronize(_)) {
                return Ok(Reaction::Stays);
            }
        }
        match self {
            Self::Open(open) => open.arrives(arrival, stores, options, pool),
            Self::Opening(_) => Ok(Reaction::Stays),
        }
    }

    /// Take what time brings at `now`.
    ///
    /// # Errors
    /// The connection ended.
    #[optimize(speed)] pub(crate) fn tick<B, const SIZE: usize>(
        &mut self,
        now: Instant,
        stores: &mut Stores<'_, '_, B, SIZE>,
        options: &ConnectionOptions,
        segment_size: SegmentSize,
        free: usize,
    ) -> Result<(), Ending> {
        match self {
            Self::Opening(opening) => opening.tick(now, OPENING),
            Self::Open(open) => {
                if let Owed::By(at) = open.owed
                    && now >= at
                {
                    open.owed = Owed::ONCE;
                }
                open.widen(stores, segment_size, free);
                let beside = open.beside(&stores.receive);
                if let Ours::Sending(sending) = &mut open.ours {
                    sending.tick(now, &mut open.finds, stores.send.parts().1, options)?;
                    sending.settle(
                        now,
                        &open.finds,
                        stores.send.stream(),
                        options.coalesce,
                        beside,
                    );
                }
                open.asks_again(now, options)
            }
        }
    }

    /// A message tells of `trouble` with the segment that began at `at`. It
    /// counts only if one does, and is not acknowledged: whoever does not see
    /// our segments guesses one of a few numbers of all there are (RFC 5927,
    /// 4.1).
    pub(crate) fn troubled<B, const SIZE: usize>(
        &mut self,
        now: Instant,
        trouble: Trouble,
        at: SequenceNumber,
        stores: &mut Stores<'_, '_, B, SIZE>,
        options: &ConnectionOptions,
    ) -> Heeded {
        match self {
            Self::Opening(opening) => opening.troubled(trouble, at),
            Self::Open(open) => {
                let beside = open.beside(&stores.receive);
                let flight = stores.send.parts().1;
                let (Ours::Sending(sending), Some(octets)) = (&mut open.ours, flight.begins_at(at))
                else {
                    return Heeded::Stray;
                };
                match trouble {
                    // DEPARTURE: RFC 9293, 3.9.2.2 (SHLD-26) ends a connection by the
                    // first. A synchronized one goes on here, as RFC 5927, 5.2 has
                    // it: a forged message costs nothing.
                    Trouble::Refused | Trouble::Lost => sending.denied(),
                    Trouble::Narrow(size) => {
                        sending.told_narrow(
                            size.max(LEAST_SEGMENT),
                            octets,
                            &mut open.finds,
                            flight,
                        );
                    }
                }
                sending.settle(
                    now,
                    &open.finds,
                    stores.send.stream(),
                    options.coalesce,
                    beside,
                );
                Heeded::Stays
            }
        }
    }

    /// When [`Self::tick`] has something.
    #[optimize(speed)] pub(crate) fn deadline(&self, options: &ConnectionOptions) -> Option<Instant> {
        match self {
            Self::Opening(opening) => Some(opening.deadline(OPENING)),
            Self::Open(open) => {
                let owed = match open.owed {
                    Owed::By(at) => Some(at),
                    Owed::Nothing | Owed::Now(_) => None,
                };
                let sending = match &open.ours {
                    Ours::Sending(sending) => sending.deadline(options),
                    Ours::Acknowledged(_) => None,
                };
                let asks = open.asks(options).map(|asking| open.asks_at(asking));
                owed.into_iter().chain(sending).chain(asks).min()
            }
        }
    }

    /// Whether anything of ours is still to be acknowledged or to go: what
    /// needs its next hop.
    #[optimize(speed)] pub(crate) fn works<B, const SIZE: usize>(
        &self,
        stores: &Stores<'_, '_, B, SIZE>,
        options: &ConnectionOptions,
    ) -> Works {
        let under_way = match self {
            Self::Opening(_) => true,
            Self::Open(Open {
                ours: Ours::Sending(_),
                ..
            }) => stores.send.stream().flight.outstanding() != Span::ZERO,
            Self::Open(_) => false,
        };
        if under_way || self.cut(stores, options).is_some() {
            Works::Now
        } else {
            Works::Rests
        }
    }
}

/// Whether a connection has something for its next hop.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Works {
    Now,
    Rests,
}

/// Whether an opening has its SYN to send.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Owes {
    Syn,
    Nothing,
}

impl PeerSyn {
    /// The SYN in `fields`, with its `options`.
    pub(crate) const fn of(fields: &Header, options: SynOptions) -> Self {
        Self {
            number: fields.sequence,
            window: fields.window,
            options,
        }
    }
}

impl Opening {
    const fn new(now: Instant, number: SequenceNumber, room: Room, heard: Heard) -> Self {
        Self {
            began: now,
            number,
            room,
            rto: Rto::new(),
            syn: Syn::New,
            heard,
            reach: Reach::Unsaid,
            challenged: Challenged::Never,
        }
    }

    /// A passive open: a SYN reached a listener, and its answer is owed.
    pub(crate) const fn answering(
        now: Instant,
        number: SequenceNumber,
        room: Room,
        syn: PeerSyn,
    ) -> Self {
        Self::new(now, number, room, Heard::Syn(syn))
    }

    /// Whether a segment with `fields` is this handshake's to read: its peer's
    /// SYN again, a RST, or an acknowledgement of our SYN.
    pub(crate) fn concerns(&self, fields: &Header) -> bool {
        let Heard::Syn(syn) = self.heard else {
            return true;
        };
        match (fields.control, fields.acknowledgement) {
            // It ends what has its exact number, and the rest hears none.
            (Control::Reset, _) => true,
            (Control::Synchronize(_), None) => fields.sequence == syn.number,
            (_, acknowledgement) => acknowledgement == Some(self.first()),
        }
    }

    /// Whether `other` is the SYN this answers.
    pub(crate) fn answers(&self, other: SequenceNumber) -> bool {
        matches!(self.heard, Heard::Syn(syn) if syn.number == other)
    }

    /// SND.NXT once the SYN went: the first number of our text.
    pub(crate) const fn first(&self) -> SequenceNumber {
        self.number.plus(Span::ONE)
    }

    pub(crate) const fn owes(&self) -> Owes {
        match self.syn {
            Syn::New | Syn::Again => Owes::Syn,
            Syn::Went { .. } => Owes::Nothing,
        }
    }

    pub(crate) fn header(&self, pair: &Pair, segment_size: SegmentSize) -> Header {
        let (acknowledgement, scales, sack) = match self.heard {
            Heard::Nothing => (None, true, true),
            Heard::Syn(syn) => (
                Some(syn.number.plus(Span::ONE)),
                syn.options.scale.is_some(),
                syn.options.sack,
            ),
        };
        Header {
            ports: pair.ports(),
            sequence: self.number,
            acknowledgement,
            window: syn_window(self.room.most).field(WindowScale::NONE),
            // DEPARTURE: RFC 9293, 3.8.2 and 3.6.1, asks for ECN (SHLD-8)
            // and for timestamps (SHLD-4, by RFC 6191). Neither is offered.
            // Timestamps would take 12 octets of each segment,
            // and what they guard against, numbers that wrap within
            // an old segment's life, takes 275 s at 125 Mbit/s. ECN
            // is left for a change of its own: both halves and the IP
            // header take part in it.
            control: Control::Synchronize(SynOptions {
                segment: Some(segment_size),
                scale: scales.then_some(self.room.scale),
                sack,
            }),
        }
    }

    /// The port took our SYN.
    pub(crate) const fn went(&mut self, now: Instant) {
        let how = match self.syn {
            Syn::New => SynWent::Once,
            Syn::Again | Syn::Went { .. } => SynWent::Repeated,
        };
        self.syn = Syn::Went { how, sent: now };
    }

    /// Take what time brings at `now`: the SYN goes again, doubled, and
    /// `patience` after the first it is given up.
    pub(crate) fn tick(&mut self, now: Instant, patience: Duration) -> Result<(), Ending> {
        if now >= self.began.saturating_add(patience) {
            return Err(self.reach.silence());
        }
        if let Syn::Went { sent, .. } = self.syn
            && now >= sent.saturating_add(self.rto.now())
        {
            self.rto.ran_out();
            self.syn = Syn::Again;
        }
        Ok(())
    }

    /// See [`State::troubled`]: the one segment there is is our SYN.
    fn troubled(&mut self, trouble: Trouble, at: SequenceNumber) -> Heeded {
        if at != self.number || !matches!(self.syn, Syn::Went { .. } | Syn::Again) {
            return Heeded::Stray;
        }
        match trouble {
            Trouble::Refused => return Heeded::Ends(Ending::Refused),
            // MUST-56: it may mend.
            Trouble::Lost => self.reach = Reach::Denied,
            // No way is too narrow for a SYN.
            Trouble::Narrow(_) => {}
        }
        Heeded::Stays
    }

    /// When [`Self::tick`] has something.
    pub(crate) fn deadline(&self, patience: Duration) -> Instant {
        let end = self.began.saturating_add(patience);
        match self.syn {
            Syn::Went { sent, .. } => end.min(sent.saturating_add(self.rto.now())),
            Syn::New | Syn::Again => end,
        }
    }

    /// RFC 9293, 3.10.7.3, and 3.10.7.4 for SYN-RECEIVED: the peer's SYN when
    /// this segment ends the handshake, or what else it did.
    pub(crate) fn arrives(&mut self, arrival: &Arrival<'_>) -> Result<PeerSyn, Reaction> {
        let fields = &arrival.segment.fields;
        let ours = self.number.plus(Span::ONE);
        // An acknowledgement of a SYN that did not go is of nothing sent.
        let acknowledges = fields.acknowledgement == Some(ours) && self.syn != Syn::New;
        let wrong = match fields.acknowledgement {
            Some(number) if !acknowledges => Err(Reaction::Refuses(number)),
            _ => Ok(()),
        };
        match (fields.control, self.heard) {
            (Control::Reset, Heard::Nothing) if acknowledges => {
                Err(Reaction::Ends(Ending::Refused))
            }
            (Control::Reset, Heard::Syn(syn)) if fields.sequence == syn.number.plus(Span::ONE) => {
                Err(Reaction::Ends(Ending::Refused))
            }
            // RFC 5961, 3.2: elsewhere in the window it may be a guess, and
            // its sender is told where the window is.
            (Control::Reset, Heard::Syn(syn))
                if within(
                    syn.number.plus(Span::ONE),
                    fields.sequence,
                    syn_window(self.room.most).span(),
                ) =>
            {
                Err(match self.challenged.ask(arrival.now) {
                    Challenge::Goes => Reaction::Tells {
                        sequence: ours,
                        acknowledgement: syn.number.plus(Span::ONE),
                    },
                    Challenge::Withheld => Reaction::Stays,
                })
            }
            (Control::Reset, _) => Err(Reaction::Stays),
            (Control::Synchronize(options), heard) => {
                wrong?;
                let syn = PeerSyn::of(fields, options);
                if acknowledges {
                    return Ok(syn);
                }
                // Both opened at once (MUST-10): ours goes again with the
                // acknowledgement, and again for a repeat of theirs.
                match heard {
                    Heard::Nothing => {
                        self.heard = Heard::Syn(syn);
                        self.syn = self.syn.owed_again();
                    }
                    Heard::Syn(known) if known.number == syn.number => {
                        self.syn = self.syn.owed_again();
                    }
                    Heard::Syn(_) => {}
                }
                Err(Reaction::Stays)
            }
            (Control::Stream { .. }, Heard::Syn(syn)) => {
                wrong?;
                if acknowledges {
                    Ok(syn)
                } else {
                    Err(Reaction::Stays)
                }
            }
            (Control::Stream { .. }, Heard::Nothing) => {
                wrong?;
                Err(Reaction::Stays)
            }
        }
    }

    /// The handshake ended with `syn`: both halves are open.
    pub(crate) fn settles<'t, 'm, B, const SIZE: usize>(
        &self,
        arrival: &Arrival<'_>,
        syn: PeerSyn,
        stores: &mut Stores<'t, 'm, B, SIZE>,
        pool: &mut Pool<'m, B, SIZE>,
    ) -> SettledOpening {
        let now = arrival.now;
        let first = self.number.plus(Span::ONE);
        let mut rto = Rto::new();
        let went = match self.syn {
            Syn::Went {
                how: SynWent::Once,
                sent,
            } => {
                rto.measured(now.saturating_duration_since(sent));
                SynWent::Once
            }
            Syn::New | Syn::Again | Syn::Went { .. } => {
                rto.after_lost_syn();
                SynWent::Repeated
            }
        };
        // MUST-15 and MUST-16.
        let segment = syn
            .options
            .segment
            .unwrap_or(SegmentSize::DEFAULT_IPV4)
            .max(LEAST_SEGMENT)
            .min(arrival.segment_size);
        // RFC 7323, 2.3: both or neither.
        let (scale, peer_scale) = match syn.options.scale {
            Some(peer) => (self.room.scale, peer),
            None => (WindowScale::NONE, WindowScale::NONE),
        };
        // RFC 2018, 2: a peer that permits them is told, and tells. Ours said
        // so already.
        let finds = if syn.options.sack {
            Finds::selective(now, first, &rto)
        } else {
            Finds::copies()
        };
        let expects = syn.number.plus(Span::ONE);
        // A SYN that ends it is acknowledged at once. An acknowledgement ends
        // it only of a SYN of ours that told all this already.
        let (owed, told) = match arrival.segment.fields.control {
            Control::Synchronize(_) => (Owed::ONCE, syn.number),
            Control::Reset | Control::Stream { .. } => (Owed::Nothing, expects),
        };
        stores.receive.begin(expects, self.room.most, pool);
        let promised = syn_window(self.room.most).span();
        let room = stores.receive.room(pool.free_for(Group::streams()));
        stores.receive.open(promised.max(room));
        SettledOpening {
            now,
            sending: Settled {
                first,
                window: syn.window.window(WindowScale::NONE),
                from: Said {
                    sequence: syn.number,
                    acknowledgement: first,
                },
                segment,
                rto,
                syn: went,
            },
            scale,
            peer_scale,
            owed,
            told,
            finds,
        }
    }
}

/// What a handshake came to: all that its connection begins with and no constant says.
pub(crate) struct SettledOpening {
    now: Instant,
    sending: Settled,
    scale: WindowScale,
    peer_scale: WindowScale,
    owed: Owed,
    told: SequenceNumber,
    finds: Finds,
}

impl Syn {
    /// Our SYN goes again: the first time, if none went yet.
    const fn owed_again(self) -> Self {
        match self {
            Self::New => Self::New,
            Self::Again | Self::Went { .. } => Self::Again,
        }
    }
}

impl Open {
    /// The connection that `settled` begins. Inlined where it goes: it is written there and
    /// not made in a frame, which the image's report of copies shows.
    #[inline(always)]
    pub(crate) const fn of(settled: SettledOpening) -> Self {
        let SettledOpening {
            now,
            sending,
            scale,
            peer_scale,
            owed,
            told,
            finds,
        } = settled;
        Self {
            ours: Ours::Sending(Sending::new(now, &sending)),
            theirs: Theirs::Open,
            scale,
            peer_scale,
            owed,
            told,
            challenged: Challenged::Never,
            finds,
            since: now,
            asked: Asked::Nothing,
        }
    }

    /// How the peer is asked whether it lives, if it is now: only while nothing of ours waits for
    /// it (MUST-26). What waits has bounds of its own.
    #[optimize(speed)] const fn asks(&self, options: &ConnectionOptions) -> Option<Asking> {
        let waits = match &self.ours {
            Ours::Sending(sending) => sending.waits(),
            Ours::Acknowledged(_) => Waits::ForNothing,
        };
        match (options.keep_alive, waits) {
            (KeepAlive::Asks(asking), Waits::ForNothing) => Some(asking),
            _ => None,
        }
    }

    /// When the next question is due, or the end.
    #[optimize(speed)] const fn asks_at(&self, asking: Asking) -> Instant {
        self.since.saturating_add(match self.asked {
            Asked::Nothing => asking.after,
            Asked::Owes(_) | Asked::Went(_) => asking.every,
        })
    }

    /// Owe the next question if it is due at `now`. It counts from here on, whether it goes or not:
    /// a peer that no way leads to is as a silent one.
    #[optimize(speed)] fn asks_again(&mut self, now: Instant, options: &ConnectionOptions) -> Result<(), Ending> {
        let Some(asking) = self.asks(options) else {
            return Ok(());
        };
        if now < self.asks_at(asking) {
            return Ok(());
        }
        let times = match self.asked {
            Asked::Nothing => 0,
            Asked::Owes(times) | Asked::Went(times) => times,
        };
        if times >= asking.times {
            return Err(Ending::TimedOut);
        }
        self.since = now;
        self.asked = Asked::Owes(times.saturating_add(1));
        Ok(())
    }

    /// SND.NXT.
    #[optimize(speed)] pub(crate) fn next<B, const SIZE: usize>(
        &self,
        store: &SendStore<'_, '_, B, SIZE>,
    ) -> SequenceNumber {
        match &self.ours {
            Ours::Sending(_) => store.stream().flight.high(),
            Ours::Acknowledged(next) => *next,
        }
    }

    /// What the peer is told that we keep past a gap: every island, the one
    /// that grew last first (RFC 2018, 4). There are never more than a header
    /// holds.
    #[optimize(speed)] fn keeps<B, const SIZE: usize>(&self, store: &ReceiveStore<'_, '_, B, SIZE>) -> SackBlocks {
        let mut blocks = SackBlocks::NONE;
        if matches!(self.finds, Finds::Selective(_)) {
            for island in store.newest_first() {
                let block = SackBlock {
                    left: island.from,
                    right: island.to,
                };
                if blocks.push(block).is_err() {
                    break;
                }
            }
        }
        blocks
    }

    /// The octets of options beside a text: they come out of its segment (RFC
    /// 9293, 3.7.1).
    #[optimize(speed)] pub(crate) fn beside<B, const SIZE: usize>(
        &self,
        store: &ReceiveStore<'_, '_, B, SIZE>,
    ) -> OptionsLength {
        match self.finds {
            Finds::Selective(_) => SackBlocks::length_of(store.held()),
            Finds::Copies(_) => OptionsLength::ZERO,
        }
    }

    /// RCV.NXT, the peer's FIN with it.
    #[optimize(speed)] const fn expects<B, const SIZE: usize>(
        &self,
        store: &ReceiveStore<'_, '_, B, SIZE>,
    ) -> SequenceNumber {
        match self.theirs {
            Theirs::Open | Theirs::Ending(_) => store.next(),
            Theirs::Finished => store.next().plus(Span::ONE),
        }
    }

    /// Whether the peer may send more.
    #[optimize(speed)] pub(crate) const fn hears(&self) -> Hears {
        match self.theirs {
            Theirs::Open | Theirs::Ending(_) => Hears::More,
            Theirs::Finished => Hears::Nothing,
        }
    }

    /// Whether the application may send more.
    #[optimize(speed)] pub(crate) const fn speaks(&self) -> Speaks {
        match &self.ours {
            Ours::Sending(sending) if matches!(sending.fin(), Fin::NotAsked) => Speaks::More,
            Ours::Sending(_) | Ours::Acknowledged(_) => Speaks::Nothing,
        }
    }

    /// Whether what we sent is on its way or was sent again and again.
    #[optimize(speed)] pub(crate) const fn delivery(&self) -> Delivery {
        match &self.ours {
            Ours::Sending(sending) if sending.repeats() >= R1 => Delivery::Delayed,
            Ours::Sending(_) | Ours::Acknowledged(_) => Delivery::Going,
        }
    }

    /// The application gives no more.
    pub(crate) fn finish<B, const SIZE: usize>(
        &mut self,
        now: Instant,
        store: &SendStore<'_, '_, B, SIZE>,
        options: &ConnectionOptions,
        beside: OptionsLength,
    ) {
        let closed = match self.theirs {
            Theirs::Open | Theirs::Ending(_) => Closed::First,
            Theirs::Finished => Closed::Answering,
        };
        if let Ours::Sending(sending) = &mut self.ours
            && sending.fin() == Fin::NotAsked
        {
            sending.finish(closed);
            sending.settle(now, &self.finds, store.stream(), options.coalesce, beside);
        }
    }

    /// The application gave a block.
    #[optimize(speed)] pub(crate) fn gave<B, const SIZE: usize>(
        &mut self,
        now: Instant,
        store: &SendStore<'_, '_, B, SIZE>,
        options: &ConnectionOptions,
        beside: OptionsLength,
    ) {
        if let Ours::Sending(sending) = &mut self.ours {
            sending.settle(now, &self.finds, store.stream(), options.coalesce, beside);
        }
    }

    /// Announce more, once the reader or the pool made room worth telling:
    /// RFC 9293, 3.8.6.2.2 with Fr = 1/2.
    #[optimize(speed)] pub(crate) fn widen<B, const SIZE: usize>(
        &mut self,
        stores: &mut Stores<'_, '_, B, SIZE>,
        segment_size: SegmentSize,
        free: usize,
    ) {
        if self.theirs == Theirs::Finished {
            return;
        }
        let room = stores.receive.room(free);
        let half = stores.receive.largest().half();
        let worth = half.min(segment_size.span());
        if room.less(stores.receive.window()) >= worth.max(Span::ONE) {
            stores.receive.open(room);
            self.owed = Owed::ONCE;
        }
    }

    /// RFC 9293, 3.10.7.4, the first five steps, with RFC 5961: what
    /// `segment` is to this connection. It changes nothing, as its checksum
    /// is not known yet.
    #[optimize(speed)] fn judge<B, const SIZE: usize>(
        &self,
        segment: &Segment<'_>,
        stores: &Stores<'_, '_, B, SIZE>,
    ) -> Verdict {
        let fields = &segment.fields;
        let expects = self.expects(&stores.receive);
        let window = match self.theirs {
            Theirs::Open | Theirs::Ending(_) => stores.receive.window(),
            Theirs::Finished => Span::ZERO,
        };
        let Ok(length) = segment.span() else {
            return Verdict::Nothing;
        };
        // Table 6. Text in a closed window is not acceptable, yet what comes
        // at RCV.NXT is looked at for its acknowledgement: nothing of the
        // text finds room.
        let at = fields.sequence;
        let begins = within(expects, at, window);
        let ends = length > Span::ZERO && within(expects, at.plus(length.less(Span::ONE)), window);
        let acceptable = at == expects || begins || ends;
        match (fields.control, acceptable) {
            (Control::Reset, _) if at == expects => return Verdict::Reset,
            (Control::Reset, true) => return Verdict::Challenge,
            (Control::Reset, false) => return Verdict::Nothing,
            (Control::Synchronize(_), _) => return Verdict::Challenge,
            (Control::Stream { .. }, false) if length > Span::ZERO => return Verdict::Answer,
            (Control::Stream { .. }, false) => return Verdict::Challenge,
            (Control::Stream { .. }, true) => {}
        }
        let Some(number) = fields.acknowledgement else {
            return Verdict::Nothing;
        };
        let next = self.next(&stores.send);
        if next.to(number) != Way::Behind && number != next {
            // Of what was never sent.
            return Verdict::Answer;
        }
        if let Ours::Sending(sending) = &self.ours {
            // RFC 5961, 5.2: SND.UNA - MAX.SND.WND =< SEG.ACK.
            let behind = span(number, stores.send.start());
            if behind > sending.widest().span() {
                return Verdict::Challenge;
            }
        }
        Verdict::Take(number)
    }

    #[optimize(speed)] fn arrives<'t, 'm, B, const SIZE: usize>(
        &mut self,
        arrival: &Arrival<'_>,
        stores: &mut Stores<'t, 'm, B, SIZE>,
        options: &ConnectionOptions,
        pool: &mut Pool<'m, B, SIZE>,
    ) -> Result<Reaction, BadChecksum> {
        let segment = arrival.segment;
        let now = arrival.now;
        let verdict = self.judge(segment, stores);
        let entered = match (&verdict, self.theirs) {
            (Verdict::Take(_), Theirs::Open | Theirs::Ending(_)) => {
                let before = if stores.receive.islands().is_empty() {
                    Before::Whole
                } else {
                    Before::Gap
                };
                let entered = stores.receive.arrive(
                    segment.fields.sequence,
                    segment.text,
                    arrival.sum,
                    pool,
                )?;
                self.owes_for(entered, before, arrival, &stores.receive);
                Some(entered)
            }
            _ => {
                if !arrival.sum.with(segment.text).verifies() {
                    return Err(BadChecksum);
                }
                None
            }
        };
        match verdict {
            Verdict::Nothing => return Ok(Reaction::Stays),
            Verdict::Answer => {
                self.owed = Owed::ONCE;
                return Ok(Reaction::Stays);
            }
            Verdict::Challenge => {
                if self.challenged.ask(now) == Challenge::Goes {
                    self.owed = Owed::ONCE;
                }
                return Ok(Reaction::Stays);
            }
            Verdict::Reset => return Ok(Reaction::Ends(Ending::Reset)),
            Verdict::Take(number) => {
                self.since = now;
                self.asked = Asked::Nothing;
                if let Some(over) = self.acknowledged(number, arrival, stores, options, pool) {
                    return Ok(over);
                }
            }
        }
        if self.theirs == Theirs::Finished {
            if !segment.text.is_empty() {
                self.owed = Owed::ONCE;
            }
            return Ok(Reaction::Stays);
        }
        if let Control::Stream {
            then: Then::End, ..
        } = segment.fields.control
        {
            let fin = segment
                .fields
                .sequence
                .plus(Span::up_to(segment.text.len()));
            self.owed = Owed::ONCE;
            // It takes a number, which the window must have room for.
            if within(stores.receive.next(), fin, stores.receive.window()) {
                self.theirs = Theirs::Ending(fin);
            }
        }
        if self.theirs == Theirs::Ending(stores.receive.next()) {
            self.theirs = Theirs::Finished;
            self.owed = Owed::ONCE;
            if let Ours::Acknowledged(next) = self.ours {
                return Ok(Reaction::Rests(Resting {
                    next,
                    expects: self.expects(&stores.receive),
                    last: Last::Owed,
                }));
            }
        }
        Ok(match entered {
            Some(Entered::Dropped(why)) => Reaction::Lost(why),
            _ => Reaction::Stays,
        })
    }

    /// The acknowledgement and the window of an acceptable segment. What the
    /// connection became, if it ended.
    #[optimize(speed)] fn acknowledged<'t, 'm, B, const SIZE: usize>(
        &mut self,
        number: SequenceNumber,
        arrival: &Arrival<'_>,
        stores: &mut Stores<'t, 'm, B, SIZE>,
        options: &ConnectionOptions,
        pool: &mut Pool<'m, B, SIZE>,
    ) -> Option<Reaction> {
        let expects = self.expects(&stores.receive);
        let beside = self.beside(&stores.receive);
        let Ours::Sending(sending) = &mut self.ours else {
            return None;
        };
        let fields = &arrival.segment.fields;
        let given = fields.window.window(self.peer_scale);
        let blocks = match &fields.control {
            Control::Stream { sacks, .. } => sacks.as_slice(),
            Control::Synchronize(_) | Control::Reset => &[],
        };
        // RFC 5681, 2: no text, no FIN, the last number and the same window.
        let bare = arrival
            .segment
            .span()
            .is_ok_and(|numbers| numbers == Span::ZERO);
        let (end, flight) = stores.send.parts();
        let next = flight.high();
        let repeat = if bare && number == flight.first() && given == sending.given() {
            Repeat::Yes
        } else {
            Repeat::No
        };
        let heard = Acknowledgement {
            now: arrival.now,
            number,
            blocks,
            repeat,
        };
        let done = sending.acknowledged(&heard, end, &mut self.finds, flight);
        stores.send.frees(pool);
        stores.acknowledged = stores.acknowledged.saturating_and(done.text);
        if done.rest == Rest::Nothing {
            return match (self.theirs, sending.fin()) {
                (Theirs::Finished, Fin::Asked(Closed::Answering)) => {
                    Some(Reaction::Ends(Ending::Finished))
                }
                (Theirs::Finished, _) => Some(Reaction::Rests(Resting {
                    next,
                    expects,
                    last: if self.owed == Owed::Nothing {
                        Last::Told
                    } else {
                        Last::Owed
                    },
                })),
                (Theirs::Open | Theirs::Ending(_), _) => {
                    self.ours = Ours::Acknowledged(next);
                    None
                }
            };
        }
        let said = Said {
            sequence: fields.sequence,
            acknowledgement: number,
        };
        sending.window(said, given, stores.send.parts().1);
        sending.settle(
            arrival.now,
            &self.finds,
            stores.send.stream(),
            options.coalesce,
            beside,
        );
        None
    }

    /// When the text that `entered` is acknowledged: at once if it lies past
    /// a gap, filled one, was old or was dropped (RFC 5681, 4.2), or if two
    /// segments of it wait; else within the composition's delay.
    ///
    /// All that one turn reads is one acknowledgement, and up to three past a
    /// gap.
    ///
    /// DEPARTURE: RFC 9293, 3.8.6.3 (SHLD-19), has one for each second segment.
    /// Here one speaks for all that a turn read: MUST-58 and MUST-59 have every
    /// segment that waits read first, and an aggregate of thirty-two would take
    /// the air for sixteen answers.
    #[optimize(speed)] fn owes_for<B, const SIZE: usize>(
        &mut self,
        entered: Entered,
        before: Before,
        arrival: &Arrival<'_>,
        store: &ReceiveStore<'_, '_, B, SIZE>,
    ) {
        if arrival.segment.text.is_empty() {
            return;
        }
        let waiting = span(self.told, store.next());
        let segment = arrival.segment_size.span();
        let two = segment.saturating_and(segment);
        self.owed = match (entered, self.owed) {
            (Entered::Next(_), owed) if before == Before::Whole && waiting < two => match owed {
                Owed::Nothing => Owed::By(arrival.now.saturating_add(arrival.delayed_ack)),
                Owed::By(_) | Owed::Now(_) => owed,
            },
            // Copies count only of one number, which the text left as it was,
            // and only for a peer that is told no more than that.
            (Entered::PastGap, owed)
                if matches!(self.finds, Finds::Copies(_)) && self.told == store.next() =>
            {
                owed.and_a_copy()
            }
            _ => Owed::ONCE,
        };
    }
}

/// Whether `at` lies in the `window` numbers from `first` on.
#[optimize(speed)] fn within(first: SequenceNumber, at: SequenceNumber, window: Span) -> bool {
    match first.to(at) {
        Way::Ahead(past) => past < window,
        Way::Behind => false,
    }
}

/// What a text met in the store.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Before {
    Whole,
    Gap,
}

/// Whether the peer may send more.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Hears {
    More,
    Nothing,
}

/// Whether the application may send more.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Speaks {
    More,
    Nothing,
}

/// How what was sent fares.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Delivery {
    /// As it should.
    Going,
    /// One segment was sent again three times and more, and is not
    /// acknowledged (RFC 9293, 3.8.3, R1).
    Delayed,
}
