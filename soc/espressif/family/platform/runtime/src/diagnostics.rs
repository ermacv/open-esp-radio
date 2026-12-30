//! What a program's start says of itself and of how the start before it ended: each a line of
//! its own, whose values are numbers and, of a record, what it kept as text. Its text is the
//! program's that says it.
use oer_protocols_host_link_line::{Code, EarlyLine, Hex, Octets, early_line};
use oer_soc_espressif_family_contracts_platform::{EarlyLog, Written};

use crate::panic::{FILE_BYTES, Kept, MESSAGE_BYTES, PanicRecord};
use crate::starts::Start;
use oer_portable_machine_riscv::HartId;

/// The octets of a reason, the most a name of an end has.
pub(crate) const REASON: usize = 32;

/// Say the retained panic with the start it ended by `early`, and clear the record once all of
/// it was taken whole.
///
/// # Errors
///
/// The record stays for the next start, for the reason that [`Kept`] names.
pub fn say_previous_panic(early: &mut impl EarlyLog, record: &PanicRecord) -> Result<(), Kept> {
    if panicked(early, record).is_whole() {
        crate::panic::clear_previous(record)
    } else {
        Err(Kept::Refused)
    }
}

fn panicked(early: &mut impl EarlyLog, record: &PanicRecord) -> Written {
    // Which start it ended: one that is not the last is of an older one.
    let start = record.start.map_or(0, Start::get);
    let file = Octets::<FILE_BYTES>::of(record.file().as_bytes());
    let line = match record.message() {
        Some(message) => early_line!(
            Error,
            "start {} ended by a panic on hart {} at {}:{}:{}: {}",
            start,
            record.hart.octet(),
            file,
            record.line,
            record.column,
            Octets::<MESSAGE_BYTES>::of(message.as_bytes()),
        ),
        None => early_line!(
            Error,
            "start {} ended by a panic on hart {} at {}:{}:{}, whose message had values and was not kept",
            start,
            record.hart.octet(),
            file,
            record.line,
            record.column,
        ),
    };
    let said = early.line(&line);
    if !said.is_whole() || !record.in_interrupt {
        return said;
    }
    // Zero: the record has no place that was interrupted.
    let interrupted = Code::At(record.interrupted_pc.unwrap_or(0));
    early.line(&early_line!(
        Error,
        "that panic was in an interrupt of {}",
        interrupted
    ))
}

/// Why hart `hart` left reset, as its raw code. What a retained record tells may be of an older
/// start and is no proof of it.
pub fn reset_cause(hart: HartId, raw: u32) -> EarlyLine {
    early_line!(
        Info,
        "hart {} left reset by cause {}",
        hart.octet(),
        Hex(raw)
    )
}

#[cfg(test)]
pub(crate) mod tests;
