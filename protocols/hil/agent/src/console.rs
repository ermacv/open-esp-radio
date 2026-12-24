//! The target's one HIL console, held by its one task.
//!
//! Every chip and image uses this console. The chip supplies its byte
//! stream ([`Transport`]) and the early writer
//! of its USB FIFO for the time before the transport owns the peripheral;
//! the image supplies its [`crate::base::Platform`] and its handlers: what
//! observes and what commands ([`crate::serve`]), two values split once at
//! its composition. The console's state is a [`Writer`] the image places once
//! and lends to [`run`]: the encoder, the sequence it numbers messages with as
//! it writes them and the counts the link's health reports.
//!
//! [`run`] writes Hello first. It answers each base-module request, and each
//! observation of the image, in the step that decoded it. A command of the
//! image is run on the commanding value: the console awaits it beside its
//! read of the endpoint and writes its answer when it comes, still answering
//! the base module and the observations meanwhile; a second command meanwhile
//! is refused `Rejected(Busy)`. Every answer is serialized once, from a
//! reference, into the encoder's buffer. A command that gave no answer, or an
//! answer that cannot be encoded, is refused to the host as
//! `Rejected(Internal)` and counted. What follows a command's write
//! ([`After`]) is done here, after the write: a trap ends the run. A note is a
//! typed [`oer_portable_records_diagnostics::Note`]; the console writes one only for
//! the early writer's losses. The console formats no text. A run ends by a trap a
//! command asked for, or never.

use core::{future::Future, pin::pin};

use embassy_futures::select::{Either, select};
use oer_portable_records_diagnostics::{MAX_NOTE_LINE, Note, emit_note};
use oer_protocols_hil_protocol::base::{ImageKeySet, RejectReason, Rejected};
use oer_protocols_hil_protocol::{
    FrameDecoder, FrameEncoder, MAX_WIRE_FRAME_BYTES, RequestIdentity,
};

use crate::base::{Answer, Intake, Platform, Request, Sent};
use crate::serve::{After, Frame, Ran, Run, Serve, Served, Unanswered, Written};

/// The console's octets both ways, as its chip carries them. Neither call refuses: a
/// host that is not there is waited for.
pub trait Transport {
    /// What the host sent next, as the part of `place` it fills, one octet at the
    /// least. A call dropped before its end has taken nothing.
    fn receive<'p>(&mut self, place: &'p mut [u8]) -> impl Future<Output = &'p [u8]>;

    /// Send all of `bytes`.
    fn send(&mut self, bytes: &[u8]) -> impl Future<Output = ()>;
}

/// Bytes read from the endpoint at once.
const RX_CHUNK: usize = 128;

/// How a chip writes a note before its transport owns the USB peripheral:
/// the early writer, which drops what the FIFO has no room for and counts it.
/// A type, not a pointer, so that the call is a direct one.
pub trait Immediate {
    /// The bytes the early writer dropped since the last call.
    fn take_lost() -> u32;
}

/// The encoder and the sequence it numbers messages with.
struct Frames {
    encoder: FrameEncoder,
    sequence: u32,
}

impl Frames {
    fn frame(&mut self, boot: u64, request: RequestIdentity) -> Frame<'_> {
        Frame::new(&mut self.encoder, &mut self.sequence, boot, request)
    }
}

/// What the link's health reports of the console's writes.
struct Counts {
    sent_frames: u32,
    /// Messages lost: not encoded, or commands that gave no answer.
    dropped: u32,
    /// The console's notes that did not fit their line.
    notes_dropped: u32,
}

impl Counts {
    const fn sent(&self) -> Sent {
        Sent {
            frames: self.sent_frames,
            dropped: self.dropped,
            notes_dropped: self.notes_dropped,
        }
    }

    fn count(&mut self, delivery: &Delivery) {
        match delivery {
            Delivery::Whole => self.sent_frames = self.sent_frames.wrapping_add(1),
            Delivery::Unencoded => self.lose(),
        }
    }

    fn lose(&mut self) {
        self.dropped = self.dropped.wrapping_add(1);
    }

    fn lose_note(&mut self) {
        self.notes_dropped = self.notes_dropped.wrapping_add(1);
    }
}

/// The console's state: the decoder of the host's frames, the encoder, the
/// sequence it numbers with and its counts. Only [`run`] touches it; the
/// image places it once and lends it.
pub struct Writer {
    decoder: FrameDecoder,
    frames: Frames,
    counts: Counts,
}

impl Default for Writer {
    fn default() -> Self {
        Self::new()
    }
}

/// How an answer's frame ended.
enum Delivery {
    Whole,
    /// It could not be encoded: nothing was written.
    Unencoded,
}

impl Writer {
    pub const fn new() -> Self {
        Self {
            decoder: FrameDecoder::new(),
            frames: Frames {
                encoder: FrameEncoder::new(),
                sequence: 0,
            },
            counts: Counts {
                sent_frames: 0,
                dropped: 0,
                notes_dropped: 0,
            },
        }
    }
}

/// Writes an encoded frame whole.
async fn deliver(tx: &mut impl Transport, written: Written<'_>) -> Delivery {
    let Ok(frame) = written.0 else {
        return Delivery::Unencoded;
    };
    tx.send(frame).await;
    tx.send(b"\r\n").await;
    Delivery::Whole
}

/// Writes an encoded frame whole, counting it or its loss, and answers which.
async fn send(counts: &mut Counts, tx: &mut impl Transport, written: Written<'_>) -> Delivery {
    let delivery = deliver(tx, written).await;
    counts.count(&delivery);
    delivery
}

/// As [`send`], for a frame whose loss is answered by the count alone.
async fn tell(counts: &mut Counts, tx: &mut impl Transport, written: Written<'_>) {
    counts.count(&deliver(tx, written).await);
}

/// Writes `Rejected(reason)` as the answer to `request`.
async fn reject(
    writer: &mut Writer,
    tx: &mut impl Transport,
    boot: u64,
    request: RequestIdentity,
    reason: RejectReason,
) {
    let written = writer.frames.frame(boot, request).write(&Rejected(reason));
    tell(&mut writer.counts, tx, written).await;
}

/// The base module's answer to `request` for an image serving `image_keys`
/// on `platform`, serialized from its reference. A function of its own, so
/// that the dispatch on the answer is not a state of the console's future.
fn base_frame<'f>(
    frame: Frame<'f>,
    answer: &Answer,
    image_keys: ImageKeySet<'_>,
    platform: &impl Platform,
) -> Written<'f> {
    match answer {
        Answer::Hello(hello) => frame.write(hello),
        Answer::ImageKeys(first) => frame.write(&image_keys.page(*first)),
        Answer::Boot => frame.write(&platform.boot_evidence()),
        Answer::Link(link) => frame.write(link),
        Answer::Rejected(reason) => frame.write(&Rejected(*reason)),
    }
}

/// What the console's step knows besides its state: this boot, the image's
/// keys and its platform.
struct Base<'a, P> {
    boot: u64,
    image_keys: ImageKeySet<'a>,
    platform: &'a P,
}

/// What the bytes taken so far came to.
enum Taken<'f, C> {
    /// Every byte was taken.
    All,
    /// An answer's frame, encoded, and what its write is followed by.
    Answered(Written<'f>, Then),
    /// A command of the image, decoded.
    Command(RequestIdentity, C),
}

/// What follows an answer's write.
enum Then {
    /// Nothing: a loss is answered by the count alone.
    Nothing,
    /// The boot's evidence reached the host once its frame is written whole.
    BootEvidenceWritten,
    /// An answer that could not be encoded is refused to the host.
    RefusedIfUnencoded(RequestIdentity),
}

/// Takes `rest`'s bytes one by one until one of them completes a request that is to be
/// answered or a command. No wait: a request ends here, and only its encoded frame is
/// left of it for the wait that sends it.
fn take<'f, P: Platform, R: Serve<O>, O>(
    decoder: &mut FrameDecoder,
    frames: &'f mut Frames,
    sent: Sent,
    observer: &mut O,
    intake: &Intake<'_>,
    base: &Base<'_, P>,
    rest: &mut &[u8],
) -> Taken<'f, R::Command> {
    while let Some((&byte, after)) = rest.split_first() {
        *rest = after;
        match intake.receive_byte::<R>(decoder, byte, sent) {
            None => {}
            Some(Request::Answer(identity, answer)) => {
                let frame = frames.frame(base.boot, identity);
                let then = match answer {
                    Answer::Boot => Then::BootEvidenceWritten,
                    _ => Then::Nothing,
                };
                return Taken::Answered(
                    base_frame(frame, &answer, base.image_keys, base.platform),
                    then,
                );
            }
            Some(Request::Serve(identity, own)) => {
                return match own.serve(observer, frames.frame(base.boot, identity)) {
                    Served::Observed(written) => {
                        Taken::Answered(written, Then::RefusedIfUnencoded(identity))
                    }
                    Served::Command(command) => Taken::Command(identity, command),
                };
            }
        }
    }
    Taken::All
}

/// Feeds `rest`, answering the base module and the image's observations as they are
/// decoded; the first command decoded ends it, and `rest` is what follows it.
async fn feed<P: Platform, R: Serve<O>, O, E: Transport>(
    writer: &mut Writer,
    observer: &mut O,
    tx: &mut E,
    intake: &Intake<'_>,
    base: &Base<'_, P>,
    rest: &mut &[u8],
) -> Option<(RequestIdentity, R::Command)> {
    loop {
        let sent = writer.counts.sent();
        let (written, then) = match take::<_, R, O>(
            &mut writer.decoder,
            &mut writer.frames,
            sent,
            observer,
            intake,
            base,
            rest,
        ) {
            Taken::All => return None,
            Taken::Command(identity, command) => return Some((identity, command)),
            Taken::Answered(written, then) => (written, then),
        };
        let delivery = send(&mut writer.counts, tx, written).await;
        match (delivery, then) {
            (Delivery::Whole, Then::BootEvidenceWritten) => base.platform.boot_evidence_written(),
            (Delivery::Unencoded, Then::RefusedIfUnencoded(identity)) => {
                reject(writer, tx, base.boot, identity, RejectReason::Internal).await;
            }
            _ => {}
        }
    }
}

/// Feeds `rest` whole while a command is in work: another is refused busy.
async fn feed_busy<P: Platform, R: Serve<O>, O, E: Transport>(
    writer: &mut Writer,
    observer: &mut O,
    tx: &mut E,
    intake: &Intake<'_>,
    base: &Base<'_, P>,
    mut rest: &[u8],
) {
    loop {
        // Of a command that is refused its identity is enough.
        let refused = feed::<_, R, O, E>(writer, observer, tx, intake, base, &mut rest)
            .await
            .map(|(identity, _)| identity);
        let Some(identity) = refused else { return };
        reject(writer, tx, base.boot, identity, RejectReason::Busy).await;
    }
}

/// What a command came to, encoded: its answer's frame and what follows the frame's
/// write. A command that gave no answer is counted, and has no frame.
fn encoded<'f, A: crate::serve::Answer, T>(
    ran: Ran<A, T>,
    frames: &'f mut Frames,
    counts: &mut Counts,
    boot: u64,
    request: RequestIdentity,
) -> Option<(Written<'f>, After<T>)> {
    match ran {
        Ok((answer, after)) => Some((answer.write(frames.frame(boot, request)), after)),
        Err(Unanswered) => {
            counts.lose();
            None
        }
    }
}

/// Serves the endpoint for the boot `boot` until the chip resets: writes
/// Hello, answers the base module's requests and the image's observations
/// (on `observer`) as they are decoded, runs the image's commands (on
/// `commander`) one at a time and writes their answers. Ends with the trap a
/// command's answer asked for, once it is written, and for nothing else.
pub async fn run<P: Immediate, R, O, C, E: Transport>(
    writer: &mut Writer,
    observer: &mut O,
    commander: &mut C,
    boot: u64,
    endpoint: &mut E,
    intake: &Intake<'_>,
    platform: &impl Platform,
) -> <R::Command as Run<C>>::Trap
where
    R: Serve<O>,
    R::Command: Run<C>,
{
    let base = Base {
        boot,
        image_keys: intake.image_keys(),
        platform,
    };
    let hello = intake.hello();
    let written = writer
        .frames
        .frame(
            boot,
            RequestIdentity {
                boot_id: boot,
                session_id: 0,
                request_id: 0,
            },
        )
        .write(&hello);
    tell(&mut writer.counts, endpoint, written).await;
    // What the early writer dropped before it gave up the peripheral: a
    // loss is never silent.
    let lost = P::take_lost();
    if lost != 0 {
        let line = note_line(&mut writer.frames.encoder, &Note::diag_lost(lost));
        match line {
            Ok(line) => endpoint.send(line).await,
            Err(TooLong) => writer.counts.lose_note(),
        }
    }
    let mut chunk = [0_u8; RX_CHUNK];
    // The bytes of the last read not yet fed.
    let mut unfed: &[u8] = &[];
    loop {
        // Idle: feed what is left of the last read, then read again.
        let (identity, command) = loop {
            if unfed.is_empty() {
                unfed = endpoint.receive(&mut chunk).await;
            }
            if let Some(decoded) =
                feed::<_, R, O, E>(writer, observer, endpoint, intake, &base, &mut unfed).await
            {
                break decoded;
            }
        };
        // A command in work: it borrows the commanding value alone, while the
        // observations and the base module are answered beside it. It ends with this
        // block, and its answer in it: what is sent below is the encoded frame.
        let encoded = {
            let mut work = pin!(command.run(commander));
            loop {
                feed_busy::<_, R, O, E>(writer, observer, endpoint, intake, &base, unfed).await;
                unfed = &[];
                match select(work.as_mut(), endpoint.receive(&mut chunk)).await {
                    Either::First(ran) => {
                        break encoded(ran, &mut writer.frames, &mut writer.counts, boot, identity);
                    }
                    Either::Second(bytes) => unfed = bytes,
                }
            }
        };
        let trap = match encoded {
            Some((written, after)) => match send(&mut writer.counts, endpoint, written).await {
                Delivery::Whole => Some(after),
                Delivery::Unencoded => None,
            },
            None => None,
        };
        match trap {
            Some(After::Trap(trap)) => return trap,
            Some(After::Nothing) => {}
            None => reject(writer, endpoint, boot, identity, RejectReason::Internal).await,
        }
    }
}

/// A note outgrew its line: nothing of it is written.
#[derive(Debug, Eq, PartialEq)]
struct TooLong;

const _: () = {
    if MAX_WIRE_FRAME_BYTES < MAX_NOTE_LINE {
        panic!("the encoder's place holds a note's line");
    }
};

/// `note` as the `OER-DIAG:01` line the host decodes, numbered from the boot's shared note
/// sequence: the whole line with its framing, `\r\n` before and after, in the place that
/// `encoder` has for a frame. No frame is in work while a note is written.
fn note_line<'l>(encoder: &'l mut FrameEncoder, note: &Note<'_>) -> Result<&'l [u8], TooLong> {
    let place = encoder.place();
    let mut length = 0_usize;
    emit_note(note, |bytes: &[u8]| {
        let end = length.checked_add(bytes.len()).ok_or(TooLong)?;
        let slot = if end <= MAX_NOTE_LINE {
            place.get_mut(length..end)
        } else {
            None
        };
        slot.ok_or(TooLong)?
            .iter_mut()
            .zip(bytes)
            .for_each(|(to, from)| *to = *from);
        length = end;
        Ok(())
    })?;
    place.get(..length).ok_or(TooLong)
}

#[cfg(test)]
mod tests;
