//! Panic metadata and numeric runtime faults in the common retained format.
mod fault;
#[cfg(all(target_arch = "riscv32", chip_vectors))]
use crate::retained_fault::Claim;
use crate::{retained_fault, starts::Start};
pub use fault::FaultReason;
use oer_portable_values_bounded::Length;
use oer_protocols_host_link_line::{EarlyLine, Hex, Octets, early_line};
use oer_soc_espressif_family_contracts_platform::{EndLog, Written};
const INVALID_HART: u32 = 2;
#[cfg(any(test, target_arch = "riscv32"))]
use crate::fault_record::{Class, Head};
use crate::fault_record::{Domain, Record, ReportError, View};
use crate::{
    adoption::Refused,
    trap::{PreviousException, previous_exception},
};
use oer_portable_machine_riscv::HartId;
/// Bytes of the location's file path kept: its end, which names the file.
pub const FILE_BYTES: usize = 48;
/// Bytes of a static panic message kept: its start.
pub const MESSAGE_BYTES: usize = 64;

/// What a panic says of itself. Task context keeps the caller's metadata; interrupt context
/// leaves it empty, because compiler location and format constants may be in unavailable cached
/// memory.
pub(crate) struct PanicDetails<'a> {
    pub(crate) file: &'a str,
    pub(crate) line: u32,
    pub(crate) column: u32,
    pub(crate) message: Option<&'a str>,
}

/// One panic, as the next boot reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PanicRecord {
    /// The start it ended; none where its number was not known.
    pub start: Option<Start>,
    pub hart: HartId,
    /// The panic ran on the hart's interrupt stack.
    pub in_interrupt: bool,
    /// `mepc` when [`Self::in_interrupt`]: the interrupted instruction.
    pub interrupted_pc: Option<u32>,
    pub line: u32,
    pub column: u32,
    file: Text<FILE_BYTES>,
    message: Message,
}

/// A text that a record kept, no longer than there was room: of a path the end, of a message the
/// start, so either may be cut inside a character.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Text<const MOST: usize> {
    octets: [u8; MOST],
    length: Length<MOST>,
}

impl<const MOST: usize> Text<MOST> {
    /// The first `length` of `octets`; none for a length that no text here has.
    fn of(octets: [u8; MOST], length: u32) -> Option<Self> {
        let length = Length::new(usize::try_from(length).ok()?).ok()?;
        Some(Self { octets, length })
    }

    /// Its characters, without the part of one at a cut.
    fn as_str(&self) -> &str {
        let octets = self.length.prefix(&self.octets);
        // The rest of a character that the cut of a path halved.
        let halved = octets.iter().take_while(|octet| **octet & 0xc0 == 0x80);
        let whole = octets.get(halved.count()..).unwrap_or(&[]);
        match core::str::from_utf8(whole) {
            Ok(text) => text,
            // The first part of one that the cut of a message halved.
            Err(cut) => whole
                .get(..cut.valid_up_to())
                .and_then(|kept| core::str::from_utf8(kept).ok())
                .unwrap_or(""),
        }
    }
}

/// A panic's message as recorded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Message {
    /// The start of a static message.
    Static(Text<MESSAGE_BYTES>),
    /// A message with arguments, which the entry does not format.
    Formatted,
}

impl PanicRecord {
    /// The end of the location's file path, as recorded.
    pub fn file(&self) -> &str {
        self.file.as_str()
    }

    /// The start of the panic's message when it was a static string; `None`
    /// for a formatted one.
    pub fn message(&self) -> Option<&str> {
        match &self.message {
            Message::Static(text) => Some(text.as_str()),
            Message::Formatted => None,
        }
    }
}

use payload::Payload;

/// The words and texts of a panic's record, in a module of their own: the derive's expansion
/// is the one place its lint attribute covers.
#[expect(
    clippy::disallowed_macros,
    reason = "bytemuck's derive asserts the layout at build time"
)]
mod payload {
    use super::{FILE_BYTES, MESSAGE_BYTES};

    #[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
    #[repr(C)]
    pub(super) struct Payload {
        pub(super) hart: u32,
        pub(super) in_interrupt: u32,
        /// The instruction the interrupt interrupted; zero outside one.
        pub(super) interrupted: u32,
        pub(super) line: u32,
        pub(super) column: u32,
        pub(super) file_length: u32,
        pub(super) message_length: u32,
        pub(super) file: [u8; FILE_BYTES],
        pub(super) message: [u8; MESSAGE_BYTES],
    }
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
    pub hart: HartId,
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
    if p.in_interrupt > 1 {
        return None;
    }
    Some(PanicRecord {
        start,
        hart: HartId::new(p.hart),
        in_interrupt: p.in_interrupt != 0,
        interrupted_pc: (p.in_interrupt != 0).then_some(p.interrupted),
        line: p.line,
        column: p.column,
        file: Text::of(p.file, p.file_length)?,
        // Zero for a message with values, else one more than its length.
        message: match p.message_length.checked_sub(1) {
            None => Message::Formatted,
            Some(length) => Message::Static(Text::of(p.message, length)?),
        },
    })
}

/// Why a record stays in its slot, for the next start to say.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kept {
    /// A fatal path of this start has the slot.
    Taken,
    /// What lies there is not what was said: another end, or octets that are no record.
    Other,
    /// The console did not take each line of it whole.
    Refused,
}

/// Clear what lies in `slot` once `emit` said it.
fn clear(slot: &mut Record, emit: impl FnOnce(View<'_>) -> Result<(), Kept>) -> Result<(), Kept> {
    slot.report(emit).map_err(|error| match error {
        ReportError::Record(_) => Kept::Other,
        ReportError::Output(kept) => kept,
    })
}

/// Called only after successful output of this exact snapshot.
///
/// # Errors
///
/// The record stays, for the reason that [`Kept`] names.
pub fn clear_previous(record: &PanicRecord) -> Result<(), Kept> {
    let mut slot = retained_fault::peek(&SLOT).ok_or(Kept::Taken)?;
    clear(&mut slot, |view| {
        (previous_panic(&view).as_ref() == Some(record))
            .then_some(())
            .ok_or(Kept::Other)
    })
}

/// Say the end that the slot holds, but a panic, and clear it.
///
/// # Errors
///
/// The record stays, for the reason that [`Kept`] names. A slot without a record is no error.
#[cfg(target_arch = "riscv32")]
pub(crate) fn report_previous_fault<E: EndLog>(
    early: &mut E,
    beside: impl FnOnce(&mut E, &PreviousException, &[u8]) -> Result<(), Refused>,
) -> Result<(), Kept> {
    let mut slot = retained_fault::peek(&SLOT).ok_or(Kept::Taken)?;
    report_fault_early(&mut slot, early, beside)
}

/// `line`, as a step of a report, which a line that did not go out whole ends.
const fn whole(line: Written) -> Result<(), Kept> {
    if line.is_whole() {
        Ok(())
    } else {
        Err(Kept::Refused)
    }
}

/// Print the record that lies in `slot` by `early`, with what the chip read after
/// it, which `beside` prints, and clear it once every line of both was taken: a line that is
/// refused keeps both.
fn report_fault_early<E: EndLog>(
    slot: &mut Record,
    early: &mut E,
    beside: impl FnOnce(&mut E, &PreviousException, &[u8]) -> Result<(), Refused>,
) -> Result<(), Kept> {
    if slot.is_empty() {
        return Ok(());
    }
    clear(slot, |view| report_end(view, early, beside))
}

/// Say what a record holds, with the start it ended: one that is not the last is of an older
/// one, whose record was never said whole. A panic is not said here: it is read by who says it
/// ([`diagnostics`](crate::diagnostics)).
fn report_end<E: EndLog>(
    view: View<'_>,
    early: &mut E,
    beside: impl FnOnce(&mut E, &PreviousException, &[u8]) -> Result<(), Refused>,
) -> Result<(), Kept> {
    let is = |domain: Domain| view.domain == domain as u32;
    if is(Domain::CpuException) {
        if let (Some(exception), Some(read)) = (previous_exception(&view), view.supplement) {
            beside(early, &exception, read).map_err(|Refused| Kept::Refused)?;
        }
        return crate::trap::report_exception(view, early);
    }
    whole(early.line(&ended(&view).ok_or(Kept::Other)?))
}

/// The line of a record that is no exception's; none for one of another shape.
fn ended(view: &View<'_>) -> Option<EarlyLine> {
    let is = |domain: Domain| view.domain == domain as u32;
    let reason = Octets::<{ crate::diagnostics::REASON }>::of(view.payload);
    Some(if is(Domain::InvalidHart) {
        if view.reason != INVALID_HART || !view.payload.is_empty() {
            return None;
        }
        early_line!(
            Error,
            "start {} ended on hart {}, which the chip does not have",
            view.start,
            view.hart.get()
        )
    } else if is(Domain::Boot) {
        early_line!(Error, "start {} did not come up: {}", view.start, reason)
    } else if is(Domain::Program) {
        early_line!(
            Error,
            "start {} ended by a fault of the program: {}",
            view.start,
            reason
        )
    } else if is(Domain::Restart) {
        early_line!(Info, "start {} ended by the program's own word", view.start)
    } else {
        let [a, b, c, d] = view.decode::<[u32; 4]>(Domain::Runtime).ok()?;
        early_line!(
            Error,
            "start {} ended by the fault {} on hart {}: {} {} {} {}",
            view.start,
            FaultReason::from_code(view.reason)?.text(),
            view.hart.get(),
            Hex(a),
            Hex(b),
            Hex(c),
            Hex(d)
        )
    })
}

#[cfg(all(target_arch = "riscv32", chip_vectors))]
#[optimize(size)]
pub(crate) fn with_invalid_hart_record<R>(
    claim: &Claim<'_>,
    raw: u32,
    reset: impl FnOnce() -> R,
) -> R {
    retained_fault::holding(claim.record(&SLOT, invalid_hart(raw), &[]), reset)
}

/// The head of an invalid hart's record, which has no words.
#[cfg(any(test, target_arch = "riscv32"))]
const fn invalid_hart(raw: u32) -> Head {
    Head {
        class: Class::HardwareImpossible,
        domain: Domain::InvalidHart,
        reason: INVALID_HART,
        hart: HartId::new(raw),
        context: 0,
        start: 0,
    }
}

/// The head of a named fault's record.
#[cfg(any(test, target_arch = "riscv32"))]
const fn named(reason: FaultReason, hart: HartId) -> Head {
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
    crate::fatal::reset_recording::<P, _>(|claim, _| {
        let head = named(reason, HartId::running());
        claim.record(&SLOT, head, &observations)
    })
}

/// The head of a panic's record.
#[cfg(any(test, target_arch = "riscv32"))]
const fn panicked(hart: HartId, interrupted: Option<u32>) -> Head {
    Head {
        class: Class::RustPanic,
        domain: Domain::Panic,
        reason: 1,
        hart,
        context: interrupted.is_some() as u32,
        start: 0,
    }
}

/// Fill a panic's record in place, over zeros. `interrupted` is the instruction an
/// interrupt's handler that panicked had interrupted.
#[cfg(any(test, target_arch = "riscv32"))]
fn lay(payload: &mut Payload, hart: HartId, interrupted: Option<u32>, details: &PanicDetails<'_>) {
    let file = file_tail(details.file);
    let message = details.message.map(message_head);
    payload.hart = hart.get();
    payload.in_interrupt = u32::from(interrupted.is_some());
    payload.interrupted = interrupted.unwrap_or(0);
    payload.line = details.line;
    payload.column = details.column;
    payload.file_length = file.len() as u32;
    // None for a message with arguments, else one more than its length.
    payload.message_length = message.map_or(0, |message| (message.len() as u32).wrapping_add(1));
    for (to, from) in payload.file.iter_mut().zip(file) {
        *to = *from;
    }
    for (to, from) in payload.message.iter_mut().zip(message.unwrap_or(&[])) {
        *to = *from;
    }
}

#[doc(hidden)]
#[cfg(all(target_arch = "riscv32", chip_vectors))]
pub fn handle<P: oer_soc_espressif_family_contracts_platform::Platform>(
    info: &core::panic::PanicInfo<'_>,
) -> ! {
    let recorded = with_panic_mask(
        || {
            let _ = oer_portable_machine_riscv::mask_interrupt_threshold();
        },
        oer_portable_machine_riscv::disable_interrupts,
        || {
            let claim = retained_fault::claim()?;
            let Ok(hart) = oer_soc_espressif_family_contracts_platform::Hart::new(
                oer_portable_machine_riscv::hart_id() as u32,
            ) else {
                // The reset's path records it.
                return Ok((claim, None));
            };
            let in_interrupt = crate::stacks::on_interrupt_stack(
                hart,
                oer_portable_values_address_space::Address::new(
                    oer_portable_machine_riscv::stack_pointer() as u32,
                ),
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
            let interrupted = in_interrupt.then(|| oer_portable_machine_riscv::read_mepc() as u32);
            let hart = HartId::running();
            let recorded = claim.record_by(&SLOT, panicked(hart, interrupted), |slot, head| {
                slot.write_in(head, |payload| lay(payload, hart, interrupted, &details));
            });
            Ok((claim, Some(recorded)))
        },
    );
    match recorded {
        Ok((claim, recorded)) => crate::fatal::reset_claimed::<P, _>(&claim, |_, _| recorded),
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
    use crate::fault_record::Whole;
    use oer_protocols_host_link_wire::CrashStack;
    use oer_soc_espressif_family_contracts_platform::EarlyLog;

    /// The record of a panic of `hart` outside an interrupt, made in start `start`.
    pub(crate) fn record(hart: u32, start: u32, details: &PanicDetails<'_>) -> Record {
        let hart = HartId::new(hart);
        let mut slot = Record::EMPTY;
        let head = Head {
            start,
            ..super::panicked(hart, None)
        };
        slot.write_in(head, |payload| lay(payload, hart, None, details));
        slot
    }

    fn committed(reason: FaultReason, observations: [u32; 4]) -> Record {
        let mut slot = Record::EMPTY;
        let _ = Whole::write(&mut slot, named(reason, HartId::new(0)), &observations);
        slot
    }

    fn panicked(interrupted: Option<u32>, details: &PanicDetails<'_>) -> Record {
        let mut slot = Record::EMPTY;
        slot.write_in(super::panicked(HartId::new(0), interrupted), |payload| {
            lay(payload, HartId::new(0), interrupted, details);
        });
        slot
    }

    /// A console that takes each line as it is told.
    struct Lines<'a>(&'a dyn Fn() -> bool);

    impl EndLog for Lines<'_> {
        fn crash_stack(&mut self, _: &CrashStack<'_>) -> Written {
            panic!("no exception ended a start here")
        }
    }

    impl EarlyLog for Lines<'_> {
        fn line(&mut self, _: &EarlyLine) -> Written {
            match (self.0)() {
                true => Written::Whole,
                false => Written::Cut,
            }
        }
    }

    #[test]
    fn a_named_fault_survives_a_refused_report_and_clears_after_a_whole_one() {
        let mut slot = committed(FaultReason::SecondaryEarlyFault, [2, 3, 0, 1]);
        let none = |_: &mut Lines<'_>, _: &PreviousException, _: &[u8]| panic!("no exception");
        assert_eq!(
            report_fault_early(&mut slot, &mut Lines(&|| false), none),
            Err(Kept::Refused)
        );
        let view = slot.peek().expect("a refused report keeps the record");
        assert_eq!(view.reason, FaultReason::SecondaryEarlyFault as u32);
        assert_eq!(
            report_fault_early(&mut slot, &mut Lines(&|| true), none),
            Ok(())
        );
        assert!(slot.peek().is_err(), "a whole report clears it");
        assert_eq!(
            report_fault_early(&mut slot, &mut Lines(&|| false), none),
            Ok(()),
            "nothing lies there"
        );
    }

    /// A panic is said by who reads it, and octets that are no record are said by nobody: both stay.
    #[test]
    fn what_is_not_said_here_stays_and_is_told_so() {
        let none = |_: &mut Lines<'_>, _: &PreviousException, _: &[u8]| panic!("no exception");
        let details = PanicDetails {
            file: "src/main.rs",
            line: 1,
            column: 1,
            message: None,
        };
        let mut slot = record(0, 3, &details);
        let report = |slot: &mut Record| report_fault_early(slot, &mut Lines(&|| true), none);
        assert_eq!(report(&mut slot), Err(Kept::Other));
        assert!(previous_panic(&slot.peek().unwrap()).is_some());
    }

    /// Whichever line the console refuses, of the record or of what was read after it, both stay
    /// for the next boot, and the report of every line clears both.
    #[test]
    fn a_refused_line_keeps_the_exception_and_what_was_read_after_it() {
        const READ: [u8; 4] = [1, 2, 3, 4];
        const OF_CHIP: usize = 3;
        let mut slot = crate::trap::tests::record(1, 7);
        let mut beside = Whole::write(
            &mut slot,
            crate::trap::tests::head(1, 7),
            &[0; crate::trap::EXCEPTION_WORDS],
        );
        beside.supplement(&READ);
        drop(beside);
        // The report of all lines but one, and whether it cleared the record.
        let mut lines = |refused: usize| {
            let at = core::cell::Cell::new(0);
            let line = || {
                at.set(at.get() + 1);
                at.get() != refused
            };
            let told =
                report_fault_early(&mut slot, &mut Lines(&line), |early, exception, read| {
                    assert_eq!(
                        (exception.hart, exception.start),
                        (HartId::new(1), Start::new(7))
                    );
                    assert_eq!(read, READ);
                    (0..OF_CHIP)
                        .all(|_| early.line(&early_line!(Info, "")).is_whole())
                        .then_some(())
                        .ok_or(Refused)
                });
            let kept = slot.peek().ok().map(|view| view.supplement == Some(&READ));
            assert_eq!(told.is_err(), kept.is_some());
            (at.get(), kept)
        };
        let mut refused = 1;
        loop {
            match lines(refused) {
                (at, Some(whole)) => assert!(whole && at == refused, "line {refused}"),
                (at, None) => {
                    assert_eq!(at + 1, refused, "every line was taken");
                    break;
                }
            }
            refused += 1;
        }
        assert_eq!(
            refused,
            OF_CHIP + 2,
            "the chip's lines and the record's one"
        );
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
                hart: HartId::new(0),
                observations: [1, 0, 0, 0],
            })
        );
        let slot = retained_fault::peek(&SLOT).expect("the read released the slot");
        assert!(slot.peek().is_ok(), "the read left the record complete");
    }

    #[test]
    fn invalid_hart_keeps_its_full_raw_observation_and_registered_reason() {
        let mut record = Record::EMPTY;
        let _ = Whole::write(&mut record, invalid_hart(u32::MAX), &[]);
        let view = record.peek().unwrap();
        assert_eq!(view.class, Class::HardwareImpossible);
        assert_eq!(view.domain, Domain::InvalidHart as u32);
        assert_eq!(view.reason, INVALID_HART);
        assert_eq!(view.hart, HartId::new(u32::MAX));
        assert!(record.report(|_| Err(())).is_err());
        assert_eq!(record.peek().unwrap().hart, HartId::new(u32::MAX));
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

    /// The path keeps its end, and a character that the cut halved is not of it.
    #[test]
    fn a_path_cut_inside_a_character_begins_behind_it() {
        let file = "é".repeat(FILE_BYTES);
        let cut = file.clone() + "a";
        for (file, kept) in [(&file, FILE_BYTES / 2), (&cut, FILE_BYTES / 2 - 1)] {
            let details = PanicDetails {
                file,
                line: 0,
                column: 0,
                message: None,
            };
            let decoded = previous_panic(&panicked(None, &details).peek().unwrap()).unwrap();
            assert_eq!(decoded.file().matches('é').count(), kept);
            assert!(file.ends_with(decoded.file()));
        }
    }

    /// Lengths past their room are no panic's.
    #[test]
    fn a_text_longer_than_its_room_is_no_record() {
        assert!(Text::<4>::of([b'a'; 4], 4).is_some());
        assert_eq!(Text::<4>::of([b'a'; 4], 5), None);
        assert_eq!(Text::<4>::of([0xff; 4], 4).unwrap().as_str(), "");
    }
    #[test]
    fn every_numeric_fault_preserves_exact_words() {
        let retired = [
            1, 2, 3, 4, 5, 6, 7, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25,
            26, 27, 28, 29, 30, 31, 32, 33, 34, 37, 38, 39, 40, 256, 257, 258, 259, 260,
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
