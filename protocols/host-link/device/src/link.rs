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
//! The device says nothing unasked but its Hello, the lines that its lanes let through
//! ([`Lanes`](crate::lanes::Lanes)), and the events of the streams that the host opened and gave
//! credit for ([`Stream`]). An answer goes first, then a line, then an event, one frame at a
//! time, so an answer waits for one of them at the most; the streams speak in turn. The link formats
//! no text. It goes on in the sequence of its carrier's early writer, and tells what that one
//! lost. A run ends by a trap a command asked for, or never.

use core::{
    convert::Infallible,
    future::{Future, poll_fn},
    task::{Context, Poll},
};
use embassy_futures::select::{Either, Either3, select, select3};
use oer_portable_memory_placement::pinned;
use oer_protocols_host_link_wire::base::{
    GetHello, GetImageKeys, GetLinkHealth, ImageKeySet, LevelsSet, LinkHealth, SetLevels,
};
use oer_protocols_host_link_wire::{
    Asked, Before, Broken, Hello, Lane, Log, Lost, Message, PLACE, Piece, Receiver, RejectReason,
    Request, RequestNumber, Sent, Table, Undecoded, read,
};

use crate::lanes::{Due, LogLanes};
#[cfg(doc)]
use crate::serve::Stream;
use crate::serve::{After, Frame, Frames, Ran, Run, Serve, Served, Unanswered, Written};

/// The link's octets both ways, as its carrier brings them, in order. Neither call refuses: a
/// host that is not there is waited for.
pub trait Transport {
    /// What the host sent next, as the part of `place` it fills, one octet at the
    /// least. A call dropped before its end has taken nothing.
    fn receive<'p>(&mut self, place: &'p mut [u8]) -> impl Future<Output = &'p [u8]>;

    /// Send all of `bytes`.
    fn send(&mut self, bytes: &[u8]) -> impl Future<Output = ()>;

    /// What the start's earlier writer left: the number of the next frame, and the lines that it
    /// lost. Given once: the link goes on from the one and tells the other.
    fn take_before(&mut self) -> Before;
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
    fn hello(&self, lanes: &impl LogLanes) -> Hello {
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
fn base<'f>(
    asked: &Request<'_>,
    identity: &Identity<'_>,
    lanes: &mut impl LogLanes,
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
fn take<'f, R: Serve<O>, O>(
    writer: &'f mut Writer,
    observer: &mut O,
    streams: &mut R::Streams,
    identity: &Identity<'_>,
    lanes: &mut impl LogLanes,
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
        let asked = match frame.asked() {
            Ok(Asked::Request(asked)) => asked,
            Ok(Asked::Credit(credit)) => {
                R::credit(streams, credit);
                continue;
            }
            Err(_) => {
                count(&mut counts.rx_undecoded);
                continue;
            }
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
            Served::Unserved(answer) => match R::serve(&asked, observer, streams, answer) {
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
async fn feed<R: Serve<O>, O>(
    writer: &mut Writer,
    observer: &mut O,
    streams: &mut R::Streams,
    tx: &mut impl Transport,
    identity: &Identity<'_>,
    program: &impl Program,
    lanes: &mut impl LogLanes,
    rest: &mut &[u8],
) -> Option<(RequestNumber, R::Command)> {
    loop {
        let (delivery, then) = match take::<R, O>(writer, observer, streams, identity, lanes, rest)
        {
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
async fn feed_busy<R: Serve<O>, O>(
    writer: &mut Writer,
    observer: &mut O,
    streams: &mut R::Streams,
    tx: &mut impl Transport,
    identity: &Identity<'_>,
    program: &impl Program,
    lanes: &mut impl LogLanes,
    mut rest: &[u8],
) {
    loop {
        // Of a command that is refused its number is enough.
        let refused = feed::<R, O>(
            writer, observer, streams, tx, identity, program, lanes, &mut rest,
        )
        .await
        .map(|(request, _)| request);
        let Some(request) = refused else { return };
        refuse(writer, tx, identity.start, request, RejectReason::Busy).await;
    }
}

/// The stream that is looked at first: the one behind the last that said something.
struct Turn(usize);

/// Ready once [`tell`] has something to say.
fn poll_unasked<R: Serve<O>, O>(
    observer: &mut O,
    streams: &mut R::Streams,
    lanes: &mut impl LogLanes,
    cx: &mut Context<'_>,
) -> Poll<()> {
    // Both are polled: each has registrations of its own.
    let (line, event) = (lanes.poll_ready(cx), R::poll_streams(streams, observer, cx));
    if line.is_ready() { line } else { event }
}

/// Says what one lane has, the lines that it lost and the line behind them; where none has any,
/// the next event of one stream.
async fn tell<R: Serve<O>, O>(
    writer: &mut Writer,
    observer: &mut O,
    streams: &mut R::Streams,
    turn: &mut Turn,
    tx: &mut impl Transport,
    start: u8,
    lanes: &mut impl LogLanes,
) {
    let Some(Due { lane, lost, line }) = lanes.next() else {
        let Writer { frames, counts, .. } = writer;
        if let Some(written) = event::<R, O>(frames, observer, streams, turn, start) {
            // One that could not be made is counted there, and its stream is closed.
            let (Delivery::Whole | Delivery::Unmade) = send(counts, tx, written).await;
        }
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

/// The frame of the next event, of one stream after the other.
fn event<'f, R: Serve<O>, O>(
    frames: &'f mut Frames,
    observer: &mut O,
    streams: &mut R::Streams,
    turn: &mut Turn,
    start: u8,
) -> Option<Written<'f>> {
    let mut place = frames.place(start);
    let Turn(first) = *turn;
    for at in (first..R::STREAMS).chain(0..first) {
        match R::say(at, streams, observer, place) {
            Ok(written) => {
                *turn = Turn(at.saturating_add(1));
                return Some(written);
            }
            Err(again) => place = again,
        }
    }
    None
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
pub async fn run<R, O, C>(
    writer: &mut Writer,
    observer: &mut O,
    commander: &mut C,
    endpoint: &mut impl Transport,
    identity: &Identity<'_>,
    program: &impl Program,
    lanes: &mut impl LogLanes,
) -> <R::Command as Run<C>>::Trap
where
    R: Serve<O>,
    R::Command: Run<C>,
{
    let start = identity.start;
    // The early writer's frames came before, by the same sequence.
    let before = endpoint.take_before();
    writer.frames.follow(before.next);
    let hello = writer.frames.hello(start, identity.hello(lanes));
    match send(&mut writer.counts, endpoint, hello).await {
        Delivery::Whole | Delivery::Unmade => {}
    }
    // What it lost before it gave up the carrier: a loss is never silent.
    if before.lost != 0 {
        let lost = Sent::Lost(Lost {
            lane: Lane(0),
            lines: before.lost,
        });
        let lost = writer.frames.saying(start, &lost);
        match send(&mut writer.counts, endpoint, lost).await {
            Delivery::Whole | Delivery::Unmade => {}
        }
    }
    let mut streams = R::Streams::default();
    let mut turn = Turn(0);
    let mut chunk = [0_u8; RX_CHUNK];
    // The bytes of the last read not yet fed.
    let mut unfed: &[u8] = &[];
    loop {
        // Idle: feed what is left of the last read, then read again.
        let (request, command) = loop {
            if unfed.is_empty() {
                unfed = loop {
                    // The host's octets first: no answer waits behind more than one line or
                    // event.
                    let unasked =
                        poll_fn(|cx| poll_unasked::<R, O>(observer, &mut streams, lanes, cx));
                    match select(endpoint.receive(&mut chunk), unasked).await {
                        Either::First(bytes) => break bytes,
                        Either::Second(()) => {
                            tell::<R, O>(
                                writer,
                                observer,
                                &mut streams,
                                &mut turn,
                                endpoint,
                                start,
                                lanes,
                            )
                            .await;
                        }
                    }
                };
            }
            if let Some(command) = feed::<R, O>(
                writer,
                observer,
                &mut streams,
                endpoint,
                identity,
                program,
                lanes,
                &mut unfed,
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
                feed_busy::<R, O>(
                    writer,
                    observer,
                    &mut streams,
                    endpoint,
                    identity,
                    program,
                    lanes,
                    unfed,
                )
                .await;
                unfed = &[];
                let unasked = poll_fn(|cx| poll_unasked::<R, O>(observer, &mut streams, lanes, cx));
                match select3(work.as_mut(), endpoint.receive(&mut chunk), unasked).await {
                    Either3::First(ran) => break made(ran, &mut writer.frames, start, request),
                    Either3::Second(bytes) => unfed = bytes,
                    Either3::Third(()) => {
                        tell::<R, O>(
                            writer,
                            observer,
                            &mut streams,
                            &mut turn,
                            endpoint,
                            start,
                            lanes,
                        )
                        .await;
                    }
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

#[cfg(test)]
mod tests;
