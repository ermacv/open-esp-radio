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
use oer_protocols_hil_protocol::{FrameDecoder, FrameEncoder, RequestIdentity};

use crate::base::{Answer, Intake, Platform, Request, Sent};
use crate::serve::{After, Answer as _, Frame, Run, Serve, Served, Written};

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

/// What feeding bytes came to.
enum Fed<'b, C> {
    /// Every byte was taken.
    Done,
    /// A command was decoded while none was in work, and these bytes follow it.
    Command(RequestIdentity, C, &'b [u8]),
}

/// Feeds one byte to the intake, answering the base module and the image's
/// observations as they are decoded; a command of the image is given back.
async fn feed_byte<P: Platform, R: Serve<O>, O, E: Transport>(
    writer: &mut Writer,
    observer: &mut O,
    tx: &mut E,
    intake: &Intake<'_>,
    base: &Base<'_, P>,
    byte: u8,
) -> Option<(RequestIdentity, R::Command)> {
    let sent = writer.counts.sent();
    match intake.receive_byte::<R>(&mut writer.decoder, byte, sent)? {
        Request::Answer(identity, answer) => {
            let frame = writer.frames.frame(base.boot, identity);
            let written = base_frame(frame, &answer, base.image_keys, base.platform);
            let sent = send(&mut writer.counts, tx, written).await;
            match (sent, &answer) {
                (Delivery::Unencoded, _) | (Delivery::Whole, Answer::Rejected(_)) => {}
                (Delivery::Whole, _) => base.platform.answered(),
            }
            None
        }
        Request::Serve(identity, own) => {
            match own.serve(observer, writer.frames.frame(base.boot, identity)) {
                Served::Observed(written) => {
                    match send(&mut writer.counts, tx, written).await {
                        Delivery::Whole => base.platform.answered(),
                        Delivery::Unencoded => {
                            reject(writer, tx, base.boot, identity, RejectReason::Internal).await;
                        }
                    }
                    None
                }
                Served::Command(command) => Some((identity, command)),
            }
        }
    }
}

/// Feeds `bytes` while no command is in work: the first one decoded ends it.
async fn feed<'b, P: Platform, R: Serve<O>, O, E: Transport>(
    writer: &mut Writer,
    observer: &mut O,
    tx: &mut E,
    intake: &Intake<'_>,
    base: &Base<'_, P>,
    bytes: &'b [u8],
) -> Fed<'b, R::Command> {
    let mut rest = bytes;
    while let Some((&byte, after)) = rest.split_first() {
        rest = after;
        if let Some((identity, command)) =
            feed_byte::<_, R, O, E>(writer, observer, tx, intake, base, byte).await
        {
            return Fed::Command(identity, command, rest);
        }
    }
    Fed::Done
}

/// Feeds `bytes` while a command is in work: another is refused busy.
async fn feed_busy<P: Platform, R: Serve<O>, O, E: Transport>(
    writer: &mut Writer,
    observer: &mut O,
    tx: &mut E,
    intake: &Intake<'_>,
    base: &Base<'_, P>,
    bytes: &[u8],
) {
    for &byte in bytes {
        if let Some((identity, _)) =
            feed_byte::<_, R, O, E>(writer, observer, tx, intake, base, byte).await
        {
            reject(writer, tx, base.boot, identity, RejectReason::Busy).await;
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
        write_note(&mut writer.counts, endpoint, &Note::diag_lost(lost)).await;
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
            match feed::<_, R, O, E>(writer, observer, endpoint, intake, &base, unfed).await {
                Fed::Done => unfed = &[],
                Fed::Command(identity, command, rest) => {
                    unfed = rest;
                    break (identity, command);
                }
            }
        };
        // A command in work: it borrows the commanding value alone, while the
        // observations and the base module are answered beside it.
        let mut work = pin!(command.run(commander));
        let ran = loop {
            feed_busy::<_, R, O, E>(writer, observer, endpoint, intake, &base, unfed).await;
            unfed = &[];
            match select(work.as_mut(), endpoint.receive(&mut chunk)).await {
                Either::First(ran) => break ran,
                Either::Second(bytes) => unfed = bytes,
            }
        };
        match ran {
            Ok((answer, after)) => {
                let written = answer.write(writer.frames.frame(boot, identity));
                match send(&mut writer.counts, endpoint, written).await {
                    Delivery::Whole => {
                        platform.answered();
                        if let After::Trap(trap) = after {
                            return trap;
                        }
                    }
                    Delivery::Unencoded => {
                        reject(writer, endpoint, boot, identity, RejectReason::Internal).await;
                    }
                }
            }
            Err(_unanswered) => {
                writer.counts.lose();
                reject(writer, endpoint, boot, identity, RejectReason::Internal).await;
            }
        }
    }
}

/// Writes one note as a whole line, or counts it where its line does not fit.
async fn write_note(counts: &mut Counts, tx: &mut impl Transport, note: &Note<'_>) {
    let mut line = NoteLine::new();
    match line.encode(note) {
        Ok(line) => tx.send(line).await,
        Err(TooLong) => counts.notes_dropped = counts.notes_dropped.wrapping_add(1),
    }
}

/// A note outgrew its line: nothing of it is written.
#[derive(Debug, Eq, PartialEq)]
struct TooLong;

/// One note as the `OER-DIAG:01` line the host decodes.
struct NoteLine {
    /// The line with its framing: `\r\n` before and after, then a NUL.
    bytes: [u8; MAX_NOTE_LINE + 1],
    length: usize,
}

impl NoteLine {
    const fn new() -> Self {
        Self {
            bytes: [0; MAX_NOTE_LINE + 1],
            length: 0,
        }
    }

    /// Numbers `note` from the boot's shared note sequence: the whole line with its
    /// framing.
    fn encode(&mut self, note: &Note<'_>) -> Result<&[u8], TooLong> {
        emit_note(note, |bytes: &[u8]| {
            let end = self.length.checked_add(bytes.len()).ok_or(TooLong)?;
            let slot = if end <= MAX_NOTE_LINE {
                self.bytes.get_mut(self.length..end)
            } else {
                None
            };
            let slot = slot.ok_or(TooLong)?;
            slot.iter_mut()
                .zip(bytes)
                .for_each(|(to, from)| *to = *from);
            self.length = end;
            Ok(())
        })?;
        self.bytes.get(..self.length).ok_or(TooLong)
    }
}

#[cfg(test)]
mod tests;
