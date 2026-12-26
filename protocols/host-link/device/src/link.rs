//! The device's half of the link, held by its one task.
//!
//! The program supplies its stream ([`Transport`]), who it is ([`Identity`]), what hears of its
//! answers ([`Program`]) and its handlers: what observes and what commands ([`crate::serve`]),
//! two values split once at its composition. The link's state is a [`Writer`] the program places
//! once and lends to [`run`]: the place of the host's frames, the place of its own, their number
//! and what the link's health reports.
//!
//! [`run`] says Hello first. It answers what every program is asked
//! ([`base`](oer_protocols_host_link_wire::base)), and each observation, in the step that heard
//! the request, which lies in the place of the host's frame until then. A command is run on the
//! commanding value: the link awaits it beside its read of the stream and writes its answer when
//! it comes, still answering the observations meanwhile; a second command meanwhile is refused
//! busy. A command that gave no answer, or an answer that fits no frame, is refused to the host
//! as internal and counted. What follows a command's write ([`After`]) is done here, after the
//! write: a trap ends the run.
//!
//! The device says nothing unasked but its Hello and the lines that its lanes let through
//! ([`Lanes`]): each behind what the host asks, and none in the middle of a frame. The link formats
//! no text, and writes one note, of what its carrier's early writer lost. A run ends by a trap a command asked for, or never.

use core::{convert::Infallible, future::Future};
use oer_portable_memory_placement::pinned;

use embassy_futures::select::{Either, Either3, select, select3};
use oer_portable_records_diagnostics::{Console, MAX_NOTE_LINE, Note, Tally};
use oer_portable_values_bounded::Length;
use oer_protocols_host_link_wire::base::{
    GetHello, GetImageKeys, GetLinkHealth, ImageKeySet, LevelsSet, LinkHealth, SetLevels,
};
use oer_protocols_host_link_wire::{
    Asked, Broken, Hello, Log, Lost, Message, PLACE, Piece, Receiver, RejectReason, Request,
    RequestNumber, Sent, Table, Undecoded, read,
};

use crate::lanes::{Due, Lanes};
use crate::serve::{After, Frame, Frames, Ran, Run, Serve, Served, Unanswered, Written};

/// The link's octets both ways, as its carrier brings them, in order. Neither call refuses: a
/// host that is not there is waited for.
pub trait Transport {
    /// What the host sent next, as the part of `place` it fills, one octet at the
    /// least. A call dropped before its end has taken nothing.
    fn receive<'p>(&mut self, place: &'p mut [u8]) -> impl Future<Output = &'p [u8]>;

    /// Send all of `bytes`.
    fn send(&mut self, bytes: &[u8]) -> impl Future<Output = ()>;

    /// What was lost on the carrier before this stream, and the number of the next note.
    /// Given once: the link tells it first.
    fn take_before(&mut self) -> Tally;
}

/// Who the program is that the link speaks for.
#[derive(Clone, Copy, Debug)]
pub struct Identity<'a> {
    /// The boot's identity, never zero, which a request names.
    pub boot: u64,
    /// The low octet of the number of the start.
    pub start: u8,
    /// The CRC of the program's loaded image.
    pub image: u32,
    /// The name of its table of texts.
    pub table: Table,
    /// What it answers.
    pub keys: ImageKeySet<'a>,
}

impl Identity<'_> {
    fn hello<const N: usize, const L: usize>(&self, lanes: &Lanes<'_, N, L>) -> Hello {
        Hello {
            boot: self.boot,
            image: self.image,
            table: self.table,
            keys: self.keys.said(),
            lanes: lanes.said(),
        }
    }
}

/// What hears that the program answers its host.
pub trait Program {
    /// A request was answered and not refused: the whole frame is written.
    fn answered(&self);
}

/// Bytes read from the endpoint at once.
const RX_CHUNK: usize = 128;

/// The link's state: the place of the host's frames, that of its own with their number, and its
/// counts. Only [`run`] touches it; the program places it once and lends it.
pub struct Writer {
    receiver: Receiver<PLACE>,
    frames: Frames,
    counts: LinkHealth,
}

impl Default for Writer {
    fn default() -> Self {
        Self::new()
    }
}

impl Writer {
    pub const fn new() -> Self {
        Self {
            receiver: Receiver::new(),
            frames: Frames::new(),
            counts: LinkHealth {
                rx_frames: 0,
                rx_torn: 0,
                rx_corrupt: 0,
                rx_overlong: 0,
                rx_undecoded: 0,
                tx_frames: 0,
                tx_dropped: 0,
            },
        }
    }
}

/// How an answer's frame ended.
enum Delivery {
    Whole,
    /// It could not be made: nothing was written.
    Unmade,
}

fn count(of: &mut u32) {
    *of = of.wrapping_add(1);
}

/// Writes a frame whole.
async fn deliver(tx: &mut impl Transport, written: Written<'_>) -> Delivery {
    let Ok(frame) = written.0 else {
        return Delivery::Unmade;
    };
    tx.send(frame).await;
    // The lines of text that the chip writes beside the frames begin behind an end of line.
    tx.send(b"\r\n").await;
    Delivery::Whole
}

fn count_delivery(counts: &mut LinkHealth, delivery: &Delivery) {
    count(match delivery {
        Delivery::Whole => &mut counts.tx_frames,
        Delivery::Unmade => &mut counts.tx_dropped,
    });
}

/// Writes a frame whole, counting it or its loss, and answers which.
async fn send(counts: &mut LinkHealth, tx: &mut impl Transport, written: Written<'_>) -> Delivery {
    let delivery = deliver(tx, written).await;
    count_delivery(counts, &delivery);
    delivery
}

/// Refuses `request` for `reason`.
async fn refuse(
    writer: &mut Writer,
    tx: &mut impl Transport,
    start: u8,
    request: RequestNumber,
    reason: RejectReason,
) {
    let written = writer.frames.answering(start, request).refuse(reason);
    // A refusal that is lost is answered by the count alone.
    match send(&mut writer.counts, tx, written).await {
        Delivery::Whole | Delivery::Unmade => {}
    }
}

/// What the octets taken so far came to.
enum Taken<'f, C> {
    /// Every octet was taken.
    All,
    /// An answer's frame, made, and what its write is followed by.
    Answered(Written<'f>, Then),
    /// A command, which owns its request.
    Command(RequestNumber, C),
}

/// What follows an answer's write.
enum Then {
    /// Nothing: a refusal is no answer.
    Nothing,
    /// The program is told of an answer that is written whole; one that could not be made is
    /// refused to the host.
    Answered(RequestNumber),
}

/// What the link answers by itself, in `frame`; the frame again where another serves the
/// request.
fn base<'f, const N: usize, const L: usize>(
    asked: &Request<'_>,
    identity: &Identity<'_>,
    lanes: &mut Lanes<'_, N, L>,
    counts: &LinkHealth,
    frame: Frame<'f>,
) -> Served<'f, Infallible> {
    let written = if asked.key == GetHello::KEY {
        match read(asked.payload) {
            Ok(GetHello) => frame.hello(identity.hello(lanes)),
            Err(Undecoded) => return Served::Undecoded(frame),
        }
    } else if asked.key == GetImageKeys::KEY {
        match read(asked.payload) {
            Ok(GetImageKeys { first }) => frame.write(&identity.keys.page(first)),
            Err(Undecoded) => return Served::Undecoded(frame),
        }
    } else if asked.key == GetLinkHealth::KEY {
        match read(asked.payload) {
            Ok(GetLinkHealth) => frame.write(counts),
            Err(Undecoded) => return Served::Undecoded(frame),
        }
    } else if asked.key == SetLevels::KEY {
        match read(asked.payload) {
            Ok(SetLevels {
                lanes: which,
                least,
            }) => frame.write(&LevelsSet {
                lanes: lanes.set(which, least),
            }),
            Err(Undecoded) => return Served::Undecoded(frame),
        }
    } else {
        return Served::Unserved(frame);
    };
    Served::Observed(written)
}

/// Takes `rest`'s octets until they end a request that is to be answered or a command. No wait:
/// a request ends here, and only its answer's frame is left of it for the wait that sends it.
fn take<'f, R: Serve<O>, O, const N: usize, const L: usize>(
    writer: &'f mut Writer,
    observer: &mut O,
    identity: &Identity<'_>,
    lanes: &mut Lanes<'_, N, L>,
    rest: &mut &[u8],
) -> Taken<'f, R::Command> {
    let Writer {
        receiver,
        frames,
        counts,
    } = writer;
    while let Some(piece) = receiver.next(rest) {
        let frame = match piece {
            Piece::Frame(frame) => frame,
            Piece::Other(broken, _) => {
                count(match broken {
                    Broken::Torn => &mut counts.rx_torn,
                    Broken::Corrupt => &mut counts.rx_corrupt,
                    Broken::Overlong => &mut counts.rx_overlong,
                    Broken::Version(_) | Broken::Kind(_) => &mut counts.rx_undecoded,
                });
                continue;
            }
        };
        count(&mut counts.rx_frames);
        let Ok(Asked::Request(asked)) = frame.asked() else {
            // Nobody subscribed to anything, so a credit is for nothing.
            count(&mut counts.rx_undecoded);
            continue;
        };
        let number = asked.request;
        let answer = frames.answering(identity.start, number);
        let discovery = asked.boot == 0 && asked.key == GetHello::KEY;
        if asked.boot != identity.boot && !discovery {
            return Taken::Answered(answer.refuse(RejectReason::BootId), Then::Nothing);
        }
        let answer = match base(&asked, identity, lanes, counts, answer) {
            Served::Observed(written) => {
                return Taken::Answered(written, Then::Answered(number));
            }
            Served::Undecoded(answer) => (answer, RejectReason::InvalidConfiguration),
            Served::Command(never) => match never {},
            Served::Unserved(answer) => match R::serve(&asked, observer, answer) {
                Served::Observed(written) => {
                    return Taken::Answered(written, Then::Answered(number));
                }
                Served::Command(command) => return Taken::Command(number, command),
                Served::Undecoded(answer) => (answer, RejectReason::InvalidConfiguration),
                Served::Unserved(answer) => (answer, RejectReason::Unsupported),
            },
        };
        let (answer, reason) = answer;
        if reason == RejectReason::InvalidConfiguration {
            count(&mut counts.rx_undecoded);
        }
        return Taken::Answered(answer.refuse(reason), Then::Nothing);
    }
    Taken::All
}

/// Feeds `rest`, answering what the link and the observing value answer as it is heard; the
/// first command ends it, and `rest` is what follows it.
async fn feed<R: Serve<O>, O, E: Transport, const N: usize, const L: usize>(
    writer: &mut Writer,
    observer: &mut O,
    tx: &mut E,
    identity: &Identity<'_>,
    program: &impl Program,
    lanes: &mut Lanes<'_, N, L>,
    rest: &mut &[u8],
) -> Option<(RequestNumber, R::Command)> {
    loop {
        let (delivery, then) = match take::<R, O, N, L>(writer, observer, identity, lanes, rest) {
            Taken::All => return None,
            Taken::Command(request, command) => return Some((request, command)),
            Taken::Answered(written, then) => {
                // The frame lies in the state's place, and the counts beside it: the wait has
                // the frame, and its end is counted behind it.
                let delivery = deliver(tx, written).await;
                (delivery, then)
            }
        };
        count_delivery(&mut writer.counts, &delivery);
        match (delivery, then) {
            (Delivery::Whole, Then::Answered(_)) => program.answered(),
            (Delivery::Unmade, Then::Answered(request)) => {
                refuse(writer, tx, identity.start, request, RejectReason::Internal).await;
            }
            (_, Then::Nothing) => {}
        }
    }
}

/// Feeds `rest` whole while a command is in work: another is refused busy.
async fn feed_busy<R: Serve<O>, O, E: Transport, const N: usize, const L: usize>(
    writer: &mut Writer,
    observer: &mut O,
    tx: &mut E,
    identity: &Identity<'_>,
    program: &impl Program,
    lanes: &mut Lanes<'_, N, L>,
    mut rest: &[u8],
) {
    loop {
        // Of a command that is refused its number is enough.
        let refused =
            feed::<R, O, E, N, L>(writer, observer, tx, identity, program, lanes, &mut rest)
                .await
                .map(|(request, _)| request);
        let Some(request) = refused else { return };
        refuse(writer, tx, identity.start, request, RejectReason::Busy).await;
    }
}

/// Says what one lane has: the lines that it lost, and the line behind them.
async fn tell<const N: usize, const L: usize>(
    writer: &mut Writer,
    tx: &mut impl Transport,
    start: u8,
    lanes: &mut Lanes<'_, N, L>,
) {
    let Some(Due { lane, lost, line }) = lanes.next() else {
        return;
    };
    if lost != 0 {
        let lost = Sent::Lost(Lost { lane, lines: lost });
        let written = writer.frames.saying(start, &lost);
        // One that could not be made is counted there, and nobody waits for it.
        let (Delivery::Whole | Delivery::Unmade) = send(&mut writer.counts, tx, written).await;
    }
    if let Some((at, line)) = line {
        let log = Sent::Log(Log {
            lane,
            at,
            text: line.text(),
            values: line.values(),
        });
        let written = writer.frames.saying(start, &log);
        let (Delivery::Whole | Delivery::Unmade) = send(&mut writer.counts, tx, written).await;
    }
}

/// What a command came to: its answer's frame and what follows the frame's write; none of a
/// command that gave no answer.
fn made<'f, A: crate::serve::Answer, T>(
    ran: Ran<A, T>,
    frames: &'f mut Frames,
    start: u8,
    request: RequestNumber,
) -> Option<(Written<'f>, After<T>)> {
    match ran {
        Ok((answer, after)) => Some((answer.write(frames.answering(start, request)), after)),
        Err(Unanswered) => None,
    }
}

/// Serves the host over `endpoint` until the chip resets: says Hello and what was lost before
/// it, answers what every program is asked and the program's observations (on `observer`) as
/// they are heard, runs its commands (on `commander`) one at a time and writes their answers.
/// Ends with the trap a command's answer asked for, once it is written, and for nothing else.
pub async fn run<R, O, C, E: Transport, const N: usize, const L: usize>(
    writer: &mut Writer,
    observer: &mut O,
    commander: &mut C,
    endpoint: &mut E,
    identity: &Identity<'_>,
    program: &impl Program,
    lanes: &mut Lanes<'_, N, L>,
) -> <R::Command as Run<C>>::Trap
where
    R: Serve<O>,
    R::Command: Run<C>,
{
    let start = identity.start;
    let hello = writer.frames.hello(start, identity.hello(lanes));
    match send(&mut writer.counts, endpoint, hello).await {
        Delivery::Whole | Delivery::Unmade => {}
    }
    // What the early writer dropped before it gave up the carrier: a loss is never silent.
    let mut before = endpoint.take_before();
    let lost = before.lost();
    if lost != 0 {
        let line = note_line(
            &mut writer.frames.place,
            &Note::diag_lost(lost),
            before.number(),
        );
        endpoint.send(line).await;
    }
    let mut chunk = [0_u8; RX_CHUNK];
    // The bytes of the last read not yet fed.
    let mut unfed: &[u8] = &[];
    loop {
        // Idle: feed what is left of the last read, then read again.
        let (request, command) = loop {
            if unfed.is_empty() {
                unfed = loop {
                    // The host's octets first: no answer waits behind more than one line.
                    match select(endpoint.receive(&mut chunk), lanes.ready()).await {
                        Either::First(bytes) => break bytes,
                        Either::Second(()) => tell(writer, endpoint, start, lanes).await,
                    }
                };
            }
            if let Some(command) = feed::<R, O, E, N, L>(
                writer, observer, endpoint, identity, program, lanes, &mut unfed,
            )
            .await
            {
                break command;
            }
        };
        // A command in work: it borrows the commanding value alone, while the
        // observations are answered beside it. It ends with this
        // block, and its answer in it: what is sent below is the frame.
        let made = {
            pinned!(mut work = command.run(commander));
            loop {
                feed_busy::<R, O, E, N, L>(
                    writer, observer, endpoint, identity, program, lanes, unfed,
                )
                .await;
                unfed = &[];
                match select3(work.as_mut(), endpoint.receive(&mut chunk), lanes.ready()).await {
                    Either3::First(ran) => break made(ran, &mut writer.frames, start, request),
                    Either3::Second(bytes) => unfed = bytes,
                    Either3::Third(()) => tell(writer, endpoint, start, lanes).await,
                }
            }
        };
        let after = match made {
            Some((written, after)) => match send(&mut writer.counts, endpoint, written).await {
                Delivery::Whole => {
                    program.answered();
                    Some(after)
                }
                Delivery::Unmade => None,
            },
            None => {
                count(&mut writer.counts.tx_dropped);
                None
            }
        };
        match after {
            Some(After::Trap(trap)) => return trap,
            Some(After::Nothing) => {}
            None => refuse(writer, endpoint, start, request, RejectReason::Internal).await,
        }
    }
}

const _: () = {
    if PLACE < MAX_NOTE_LINE {
        panic!("the place of a frame holds the longest line of a note");
    }
};

/// `note` as the `OER-DIAG:01` line the host decodes, with the number that the early writer left
/// for the next: the whole line with its framing, `\r\n` before and after, in the `place` of a
/// frame. No frame is in work while a note is written. One emission has at most
/// [`MAX_NOTE_LINE`] octets, which the place holds by the check above.
fn note_line<'l>(place: &'l mut [u8; PLACE], note: &Note<'_>, number: u32) -> &'l [u8] {
    let mut free = place.iter_mut();
    let Ok(()) = Console::starting_at(
        |bytes: &[u8]| {
            for (from, to) in bytes.iter().zip(free.by_ref()) {
                *to = *from;
            }
            Ok::<(), Infallible>(())
        },
        number,
    )
    .note(note);
    let left = free.len();
    Length::clamped(PLACE.wrapping_sub(left)).prefix(place)
}

#[cfg(test)]
mod tests;
