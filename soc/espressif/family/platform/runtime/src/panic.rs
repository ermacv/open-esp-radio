//! Panic metadata and numeric runtime faults in the common retained format.
mod fault;
#[cfg(all(target_arch = "riscv32", chip_vectors))]
use crate::retained_fault::Claim;
use crate::{retained_fault, starts::Start};
pub use fault::FaultReason;
const INVALID_HART: u32 = 2;
#[cfg(any(test, target_arch = "riscv32"))]
use oer_portable_records_diagnostics::fault::{Class, Head};
use oer_portable_records_diagnostics::fault::{Domain, Record, View};
/// Bytes of the location's file path kept: its end, which names the file.
pub const FILE_BYTES: usize = 48;
/// Bytes of a static panic message kept: its start.
pub const MESSAGE_BYTES: usize = 64;

/// Metadata safe for the image's panic hook to read. Task context keeps the
/// caller's metadata; interrupt context leaves it empty, because compiler
/// location and format constants may be in unavailable cached memory. The
/// hook's code and every state object it reads must themselves be in SRAM or
/// retained memory, and it must not acquire a lock.
pub struct PanicDetails<'a> {
    pub file: &'a str,
    pub line: u32,
    pub column: u32,
    pub message: Option<&'a str>,
}

/// One panic, as the next boot reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PanicRecord {
    /// The start it ended; none where its number was not known.
    pub start: Option<Start>,
    pub hart: u8,
    /// The panic ran on the hart's interrupt stack.
    pub in_interrupt: bool,
    /// `mepc` when [`Self::in_interrupt`]: the interrupted instruction.
    pub interrupted_pc: Option<u32>,
    pub line: u32,
    pub column: u32,
    file: [u8; FILE_BYTES],
    file_length: u8,
    message: Message,
}

/// A panic's message as recorded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Message {
    /// The start of a static message.
    Static([u8; MESSAGE_BYTES], u8),
    /// A message with arguments, which the entry does not format.
    Formatted,
}

impl PanicRecord {
    /// The end of the location's file path, as recorded.
    pub fn file(&self) -> &str {
        let bytes = self
            .file
            .get(..usize::from(self.file_length))
            .unwrap_or_default();
        // The kept suffix may start inside a UTF-8 sequence; skip to the
        // first boundary.
        let start = (0..bytes.len())
            .find(|&i| {
                bytes
                    .get(i..)
                    .is_some_and(|tail| core::str::from_utf8(tail).is_ok())
            })
            .unwrap_or(bytes.len());
        bytes
            .get(start..)
            .and_then(|tail| core::str::from_utf8(tail).ok())
            .unwrap_or("")
    }

    /// The start of the panic's message when it was a static string; `None`
    /// for a formatted one.
    pub fn message(&self) -> Option<&str> {
        let Message::Static(bytes, length) = &self.message else {
            return None;
        };
        let bytes = bytes.get(..usize::from(*length)).unwrap_or_default();
        // The kept prefix may end inside a UTF-8 sequence; drop that part.
        let kept = (0..=bytes.len())
            .rev()
            .find_map(|i| {
                bytes
                    .get(..i)
                    .and_then(|head| core::str::from_utf8(head).ok())
            })
            .unwrap_or("");
        Some(kept)
    }
}

#[derive(Clone, Copy, bytemuck::AnyBitPattern)]
#[repr(C)]
struct Payload {
    hart: u32,
    in_interrupt: u32,
    interrupted_pc: u32,
    line: u32,
    column: u32,
    file_length: u32,
    message_length: u32,
    file: [u8; FILE_BYTES],
    message: [u8; MESSAGE_BYTES],
}
oer_soc_espressif_family_contracts_layout::retained_static! { pub(crate) static SLOT: Record; }

/// Let go every record: they name starts of a count that is gone.
pub(crate) fn forget() {
    if let Some(mut slot) = retained_fault::peek(&SLOT) {
        *slot = Record::EMPTY;
    }
}

/// The panic a record holds; none for any other record.
pub(crate) fn previous_panic(view: &View<'_>) -> Option<PanicRecord> {
    decode_panic(Start::new(view.start), view.decode(Domain::Panic).ok()?)
}

/// The panic that lies in the retained slot, of whatever start, without writing or
/// clearing anything: what is printed of it, and then cleared
/// ([`diagnostics`](crate::diagnostics)). How the last start ended says
/// [`last::end`](crate::last::end).
pub fn peek_previous() -> Option<PanicRecord> {
    previous_panic(&retained_fault::peek(&SLOT)?.peek().ok()?)
}

/// A named runtime fault the previous boot retained.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PreviousFault {
    pub reason: FaultReason,
    /// The hart that recorded it.
    pub hart: u32,
    /// Its four observation words.
    pub observations: [u32; 4],
}

/// Read the previous boot's named runtime fault, if the retained slot holds
/// one, without writing or clearing anything: the runtime still reports it
/// once the console exists (`adoption::run`).
pub fn peek_previous_fault() -> Option<PreviousFault> {
    previous_fault(&retained_fault::peek(&SLOT)?.peek().ok()?)
}

/// The named fault a record holds; none for any other record.
pub(crate) fn previous_fault(view: &View<'_>) -> Option<PreviousFault> {
    let observations = view.decode::<[u32; 4]>(Domain::Runtime).ok()?;
    Some(PreviousFault {
        reason: FaultReason::from_code(view.reason)?,
        hart: view.hart,
        observations,
    })
}

fn decode_panic(start: Option<Start>, p: Payload) -> Option<PanicRecord> {
    if p.in_interrupt > 1
        || p.file_length > FILE_BYTES as u32
        || p.message_length > MESSAGE_BYTES as u32 + 1
    {
        return None;
    }
    Some(PanicRecord {
        start,
        hart: u8::try_from(p.hart).ok()?,
        in_interrupt: p.in_interrupt != 0,
        interrupted_pc: (p.in_interrupt != 0).then_some(p.interrupted_pc),
        line: p.line,
        column: p.column,
        file: p.file,
        file_length: p.file_length as u8,
        message: match p.message_length {
            0 => Message::Formatted,
            n => Message::Static(p.message, n.wrapping_sub(1) as u8),
        },
    })
}

/// Called only after successful output of this exact snapshot.
pub fn clear_previous(record: &PanicRecord) {
    if let Some(mut slot) = retained_fault::peek(&SLOT) {
        let _reported = slot.report(|view| {
            (previous_panic(&view).as_ref() == Some(record))
                .then_some(())
                .ok_or(())
        });
    }
}

#[cfg(target_arch = "riscv32")]
pub(crate) fn report_previous_fault<P: oer_soc_espressif_family_contracts_platform::EarlyText>() {
    if let Some(mut slot) = retained_fault::peek(&SLOT) {
        report_fault_early::<P>(&mut slot);
    }
}
fn report_fault_early<P: oer_soc_espressif_family_contracts_platform::EarlyText>(
    slot: &mut Record,
) {
    let whole = |bytes: &[u8]| P::text(bytes).then_some(()).ok_or(());
    let _reported = slot.report(|view| {
        report_end(view, whole)?;
        // Which start it ended: one that is not the last is of an older one, whose
        // record was never printed whole.
        oer_portable_records_diagnostics::emit_note(
            &oer_portable_records_diagnostics::Note::fatal_start(view.hart, view.start),
            whole,
        )
    });
}

/// Print what a record holds, but its start. A panic is not printed here: its frame is
/// the image's to number ([`diagnostics`](crate::diagnostics)).
fn report_end(view: View<'_>, whole: impl Fn(&[u8]) -> Result<(), ()>) -> Result<(), ()> {
    let is = |domain: Domain| view.domain == domain as u32;
    if is(Domain::InvalidHart) {
        if view.reason != INVALID_HART || !view.payload.is_empty() {
            return Err(());
        }
        return oer_portable_records_diagnostics::emit_note(
            &oer_portable_records_diagnostics::Note::fatal_fail(
                view.hart,
                oer_portable_records_diagnostics::name!("InvalidHart"),
            ),
            whole,
        );
    }
    if is(Domain::CpuException) {
        return crate::trap::report_exception(view, whole);
    }
    let said: Option<&[u8]> = if is(Domain::Boot) {
        Some(b"previous boot failure: ")
    } else if is(Domain::Program) {
        Some(b"previous program fault: ")
    } else if is(Domain::Restart) {
        Some(b"previous restart, asked by the program")
    } else {
        None
    };
    if let Some(said) = said {
        whole(said)?;
        whole(view.payload)?;
        return whole(b"\n");
    }
    let observations = view.decode::<[u32; 4]>(Domain::Runtime).map_err(|_| ())?;
    let reason = FaultReason::from_code(view.reason).ok_or(())?;
    write_named_fault(reason.name(), observations, whole)
}

#[cfg(all(target_arch = "riscv32", chip_vectors))]
pub(crate) fn with_invalid_hart_record<R>(
    claim: &Claim<'_>,
    raw: u32,
    reset: impl FnOnce() -> R,
) -> R {
    claim.record(&SLOT, invalid_hart(raw), &[]);
    reset()
}

/// The head of an invalid hart's record, which has no words.
#[cfg(any(test, target_arch = "riscv32"))]
const fn invalid_hart(raw: u32) -> Head {
    Head {
        class: Class::HardwareImpossible,
        domain: Domain::InvalidHart,
        reason: INVALID_HART,
        hart: raw,
        context: 0,
        start: 0,
    }
}

/// The head of a named fault's record.
#[cfg(any(test, target_arch = "riscv32"))]
const fn named(reason: FaultReason, hart: u32) -> Head {
    Head {
        class: reason.class(),
        domain: Domain::Runtime,
        reason: reason as u32,
        hart,
        context: 0,
        start: 0,
    }
}

#[cfg(all(target_arch = "riscv32", chip_vectors))]
pub fn reset_fault<P: oer_soc_espressif_family_contracts_platform::Platform>(
    reason: FaultReason,
    observations: [u32; 4],
) -> ! {
    crate::fatal::reset_recording::<P>(|claim, _| {
        let head = named(reason, oer_portable_machine_riscv::hart_id() as u32);
        claim.record(&SLOT, head, &[bytemuck::cast_slice(&observations)]);
    })
}

fn write_named_fault<E>(
    name: &str,
    observations: [u32; 4],
    mut emit: impl FnMut(&[u8]) -> Result<(), E>,
) -> Result<(), E> {
    emit(b"previous fault ")?;
    emit(name.as_bytes())?;
    emit(b":")?;
    for mut word in observations {
        let mut digits = [0; 8];
        for digit in digits.iter_mut().rev() {
            let nibble = (word & 0xf) as u8;
            *digit = if nibble < 10 {
                b'0'.wrapping_add(nibble)
            } else {
                b'a'.wrapping_add(nibble.wrapping_sub(10))
            };
            word >>= 4;
        }
        emit(b" ")?;
        emit(&digits)?;
    }
    emit(b"\n")
}

/// Give `write` the head and the parts of a panic's record, laid as [`Payload`] reads them.
/// `interrupted` is the instruction an interrupt's handler that panicked had interrupted.
#[cfg(any(test, target_arch = "riscv32"))]
fn with_panic_record<R>(
    hart: u32,
    interrupted: Option<u32>,
    details: &PanicDetails<'_>,
    write: impl FnOnce(Head, &[&[u8]]) -> R,
) -> R {
    /// What stands past a text shorter than its place.
    const PAST: [u8; MAX_TEXT] = [0; MAX_TEXT];
    const MAX_TEXT: usize = if FILE_BYTES > MESSAGE_BYTES {
        FILE_BYTES
    } else {
        MESSAGE_BYTES
    };
    let past = |text: &[u8], bytes: usize| {
        PAST.get(..bytes.saturating_sub(text.len()))
            .unwrap_or(&PAST)
    };
    let file = file_tail(details.file);
    let message = details.message.map(message_head);
    let words = [
        hart,
        u32::from(interrupted.is_some()),
        interrupted.unwrap_or(0),
        details.line,
        details.column,
        file.len() as u32,
        // None for a message with arguments, else one more than its length.
        message.map_or(0, |message| (message.len() as u32).wrapping_add(1)),
    ];
    let head = Head {
        class: Class::RustPanic,
        domain: Domain::Panic,
        reason: 1,
        hart,
        context: u32::from(interrupted.is_some()),
        start: 0,
    };
    let message = message.unwrap_or(&[]);
    write(
        head,
        &[
            bytemuck::cast_slice(&words),
            file,
            past(file, FILE_BYTES),
            message,
            past(message, MESSAGE_BYTES),
        ],
    )
}

#[doc(hidden)]
#[cfg(all(target_arch = "riscv32", chip_vectors))]
pub fn handle<'i, P: oer_soc_espressif_family_contracts_platform::Platform>(
    info: &'i core::panic::PanicInfo<'_>,
    hook: impl for<'a, 'b> FnOnce(&Claim<'_>, &PanicDetails<'i>, Result<&'b P::Stop<'a>, P::StopError>),
) -> ! {
    let recorded = with_panic_mask(
        || {
            let _ = oer_portable_machine_riscv::mask_interrupt_threshold();
        },
        oer_portable_machine_riscv::disable_interrupts,
        || {
            let claim = retained_fault::claim(retained_fault::Ends::Reset)?;
            let hart = oer_portable_machine_riscv::hart_id();
            if oer_soc_espressif_family_contracts_platform::Hart::new(hart as u32).is_err() {
                return Ok((
                    claim,
                    PanicDetails {
                        file: "",
                        line: 0,
                        column: 0,
                        message: Some("InvalidHart"),
                    },
                ));
            }
            let in_interrupt = crate::stacks::on_interrupt_stack(
                hart,
                oer_portable_machine_riscv::stack_pointer(),
            );
            let details = if in_interrupt {
                PanicDetails {
                    file: "",
                    line: 0,
                    column: 0,
                    message: None,
                }
            } else {
                let (file, line, column) = info
                    .location()
                    .map_or(("", 0, 0), |l| (l.file(), l.line(), l.column()));
                PanicDetails {
                    file,
                    line,
                    column,
                    message: info.message().as_str(),
                }
            };
            with_panic_record(
                hart as u32,
                in_interrupt.then(|| oer_portable_machine_riscv::read_mepc() as u32),
                &details,
                |head, parts| {
                    claim.record(&SLOT, head, parts);
                },
            );
            Ok((claim, details))
        },
    );
    match recorded {
        Ok((claim, details)) => {
            crate::fatal::reset_claimed::<P>(&claim, |claim, stop| hook(claim, &details, stop))
        }
        Err(taken) => P::fatal(|fatal| crate::fatal::reset_unclaimed::<P>(fatal, taken)),
    }
}
fn with_panic_mask<T>(
    mask_threshold: impl FnOnce(),
    disable_interrupts: impl FnOnce(),
    record: impl FnOnce() -> T,
) -> T {
    mask_threshold();
    disable_interrupts();
    core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
    record()
}
/// The last [`FILE_BYTES`] of a file's path, which name the file.
fn file_tail(file: &str) -> &[u8] {
    let bytes = file.as_bytes();
    bytes
        .get(bytes.len().saturating_sub(FILE_BYTES)..)
        .unwrap_or(bytes)
}

/// The first [`MESSAGE_BYTES`] of `message`.
fn message_head(message: &str) -> &[u8] {
    let bytes = message.as_bytes();
    bytes.get(..MESSAGE_BYTES).unwrap_or(bytes)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The record of a panic of `hart` outside an interrupt, made in start `start`.
    pub(crate) fn record(hart: u32, start: u32, details: &PanicDetails<'_>) -> Record {
        let mut slot = Record::EMPTY;
        with_panic_record(hart, None, details, |head, parts| {
            slot.write(Head { start, ..head }, parts)
        })
        .unwrap();
        slot
    }

    /// An early writer that refuses every record, as before the console's
    /// parts are installed, while another record holds it, or after a
    /// dropped tail.
    struct Refusing;
    impl oer_soc_espressif_family_contracts_platform::EarlyText for Refusing {
        fn text(_: &[u8]) -> bool {
            false
        }
    }

    /// An early writer whose every record went out whole.
    struct Whole;
    impl oer_soc_espressif_family_contracts_platform::EarlyText for Whole {
        fn text(_: &[u8]) -> bool {
            true
        }
    }

    fn committed(reason: FaultReason, observations: [u32; 4]) -> Record {
        let mut slot = Record::EMPTY;
        slot.write_words(named(reason, 0), &observations);
        slot
    }

    fn panicked(interrupted: Option<u32>, details: &PanicDetails<'_>) -> Record {
        let mut slot = Record::EMPTY;
        with_panic_record(0, interrupted, details, |head, parts| {
            slot.write(head, parts)
        })
        .unwrap();
        slot
    }

    #[test]
    fn a_named_fault_survives_a_refused_report_and_clears_after_a_whole_one() {
        let mut slot = committed(FaultReason::SecondaryEarlyFault, [2, 3, 0, 1]);
        report_fault_early::<Refusing>(&mut slot);
        let view = slot.peek().expect("a refused report keeps the record");
        assert_eq!(view.reason, FaultReason::SecondaryEarlyFault as u32);
        report_fault_early::<Whole>(&mut slot);
        assert!(slot.peek().is_err(), "a whole report clears it");
    }

    #[test]
    fn reading_the_previous_panic_never_writes_or_clears_a_named_fault() {
        // The only test of the retained slot itself.
        *retained_fault::peek(&SLOT).expect("the slot is free") =
            committed(FaultReason::SecondaryLaunch, [1, 0, 0, 0]);
        assert!(peek_previous().is_none(), "a named fault is no panic");
        let slot = retained_fault::peek(&SLOT).expect("the read released the slot");
        let view = slot.peek().expect("the read left the record complete");
        assert_eq!(view.reason, FaultReason::SecondaryLaunch as u32);
        drop(slot);
        assert_eq!(
            peek_previous_fault(),
            Some(PreviousFault {
                reason: FaultReason::SecondaryLaunch,
                hart: 0,
                observations: [1, 0, 0, 0],
            })
        );
        let slot = retained_fault::peek(&SLOT).expect("the read released the slot");
        assert!(slot.peek().is_ok(), "the read left the record complete");
    }

    #[test]
    fn invalid_hart_keeps_its_full_raw_observation_and_registered_reason() {
        let mut record = Record::EMPTY;
        record.write(invalid_hart(u32::MAX), &[]).unwrap();
        let view = record.peek().unwrap();
        assert_eq!(view.class, Class::HardwareImpossible);
        assert_eq!(view.domain, Domain::InvalidHart as u32);
        assert_eq!(view.reason, INVALID_HART);
        assert_eq!(view.hart, u32::MAX);
        assert!(record.report(|_| Err(())).is_err());
        assert_eq!(record.peek().unwrap().hart, u32::MAX);
        record.report(|_| Ok::<_, ()>(())).unwrap();
        assert!(record.peek().is_err());
    }
    #[test]
    fn panic_metadata_round_trips_without_consuming_on_output_refusal() {
        let details = PanicDetails {
            file: "src/first.rs",
            line: 17,
            column: 4,
            message: Some("first panic"),
        };
        let mut record = panicked(Some(0x1234), &details);
        let decoded = previous_panic(&record.peek().unwrap()).unwrap();
        assert_eq!(decoded.file(), details.file);
        assert_eq!(decoded.message(), details.message);
        assert_eq!(decoded.interrupted_pc, Some(0x1234));
        assert_eq!((decoded.line, decoded.column), (17, 4));
        assert!(record.report(|_| Err(())).is_err());
        assert!(record.peek().is_ok());
        record.report(|_| Ok::<_, ()>(())).unwrap();
        assert!(record.peek().is_err());
    }
    #[test]
    fn bounded_text_keeps_existing_utf8_policy() {
        let file = "é".repeat(25) + "/lib.rs";
        let message = "a".repeat(MESSAGE_BYTES - 1) + "é";
        let details = PanicDetails {
            file: &file,
            line: 0,
            column: 0,
            message: Some(&message),
        };
        let record = panicked(None, &details);
        let decoded = previous_panic(&record.peek().unwrap()).unwrap();
        assert!(decoded.file().ends_with("/lib.rs"));
        assert_eq!(decoded.message(), message.get(..MESSAGE_BYTES - 1));
    }
    #[test]
    fn every_numeric_fault_preserves_exact_words() {
        let retired = [
            1, 2, 5, 6, 10, 13, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31,
            32, 33, 34, 37, 38, 39, 256, 257, 258, 259, 260,
        ];
        for code in retired {
            assert_eq!(FaultReason::from_code(code), None);
        }
        for code in (1..=40).filter(|code| !retired.contains(code)) {
            let reason = FaultReason::from_code(code).unwrap();
            let words = [u32::MAX, 0x80000000, 17, 42];
            assert_eq!(reason as u32, code);
            let record = committed(reason, words);
            assert_eq!(
                record
                    .peek()
                    .unwrap()
                    .decode::<[u32; 4]>(Domain::Runtime)
                    .unwrap(),
                words
            );
        }
    }
}
