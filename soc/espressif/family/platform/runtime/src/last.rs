//! How the start before this one ended.
//!
//! A record names the start it was made in ([`crate::starts`]). It stays until it was
//! printed whole, so an older one may lie there still: only one of the start just
//! before tells how that one ended.

use crate::fault_record::{Domain, View};
#[cfg(any(test, target_arch = "riscv32"))]
use crate::{
    Name,
    fault_record::{Class, Head},
    name,
};
#[cfg(any(test, target_arch = "riscv32"))]
use oer_portable_machine_riscv::HartId;
use oer_soc_espressif_family_starts::stage::BootStage;
pub use oer_soc_espressif_family_starts::words::Refused;

use crate::{
    diagnostics::REASON,
    panic::{self, PanicRecord, PreviousFault},
    retained_fault,
    starts::{self, Start},
    trap::{self, PreviousException},
};

/// How a start ended. `E` is what is kept of a CPU exception.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum End<E = PreviousException> {
    /// Before the runtime: in the bootstrap.
    Bootstrap {
        /// The last stage that it reached.
        stage: BootStage,
        /// The step that refused and why; none where something else ended it, a watchdog or the
        /// supply.
        refused: Option<Refused>,
    },
    /// By a panic.
    Panic(PanicRecord),
    /// By a CPU exception.
    Exception(E),
    /// On a hart the chip does not have.
    InvalidHart { raw: u32 },
    /// By a named fault of the runtime's.
    Fault(PreviousFault),
    /// A step of its start refused, for this reason.
    Refused(Reason),
    /// The running program ended by a fault of its own, for this reason.
    Program(Reason),
    /// The program restarted the chip by its own word.
    Restart,
    /// Nothing says: a watchdog, the supply, a lock-up before any record was whole.
    Unrecorded,
}

impl<E> End<E> {
    /// The same end, with `more` of its exception.
    pub fn with<F>(self, more: impl FnOnce(E) -> F) -> End<F> {
        match self {
            Self::Exception(exception) => End::Exception(more(exception)),
            Self::Bootstrap { stage, refused } => End::Bootstrap { stage, refused },
            Self::Panic(panic) => End::Panic(panic),
            Self::InvalidHart { raw } => End::InvalidHart { raw },
            Self::Fault(fault) => End::Fault(fault),
            Self::Refused(reason) => End::Refused(reason),
            Self::Program(reason) => End::Program(reason),
            Self::Restart => End::Restart,
            Self::Unrecorded => End::Unrecorded,
        }
    }
}

/// What the start before this one means for the reset that ends this one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Before {
    /// It failed by its record (a panic, an exception, an invalid hart, a fault, a refused
    /// start, the program's own fault) and had not called itself well. What fails may lie in
    /// what the narrow reset leaves.
    Failed,
    /// It ended otherwise, or was well before it failed.
    Other,
}

impl Before {
    /// By how the last start ended and by the count of this one, `starts` in a row: it is the
    /// first of a row where the last one was well.
    pub const fn of<E>(end: &End<E>, starts: u32) -> Self {
        match end {
            End::Panic(_)
            | End::Exception(_)
            | End::InvalidHart { .. }
            | End::Fault(_)
            | End::Refused(_)
            | End::Program(_)
                if starts > 1 =>
            {
                Self::Failed
            }
            End::Panic(_)
            | End::Exception(_)
            | End::InvalidHart { .. }
            | End::Fault(_)
            | End::Refused(_)
            | End::Program(_)
            | End::Bootstrap { .. }
            | End::Restart
            | End::Unrecorded => Self::Other,
        }
    }
}

/// Why a start or a program ended, as its record holds it.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Reason {
    text: [u8; REASON],
    length: u8,
}

impl Reason {
    fn of(payload: &[u8]) -> Option<Self> {
        let mut text = [0; REASON];
        let kept = text.get_mut(..payload.len())?;
        for (to, from) in kept.iter_mut().zip(payload) {
            *to = *from;
        }
        Some(Self {
            text,
            length: u8::try_from(payload.len()).ok()?,
        })
    }

    pub fn as_str(&self) -> &str {
        self.text
            .get(..usize::from(self.length))
            .and_then(|text| core::str::from_utf8(text).ok())
            .unwrap_or("")
    }
}

impl core::fmt::Debug for Reason {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        core::fmt::Debug::fmt(self.as_str(), f)
    }
}

#[cfg(any(test, target_arch = "riscv32"))]
/// An end that a program says itself, by a name: what its record is told by.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Said {
    /// A step of the start refused.
    Refused(Name<REASON>),
    /// The running program ended by its own fault.
    Program(Name<REASON>),
    /// The program restarts the chip.
    Restart,
}

#[cfg(any(test, target_arch = "riscv32"))]
/// The one reason number of these domains: the text says it.
const SAID: u32 = 1;

#[cfg(any(test, target_arch = "riscv32"))]
impl Said {
    /// Its record: the head, of `hart`, and the text that says it.
    pub(crate) const fn record(self, hart: HartId) -> (Head, Name<REASON>) {
        let (class, domain, reason) = match self {
            Self::Refused(reason) => (Class::ConfigurationBoot, Domain::Boot, reason),
            Self::Program(reason) => (Class::SoftwareInvariant, Domain::Program, reason),
            Self::Restart => (Class::RequestedReset, Domain::Restart, name!(""; REASON)),
        };
        let head = Head {
            class,
            domain,
            reason: SAID,
            hart,
            context: 0,
            start: 0,
        };
        (head, reason)
    }
}

/// How the start before this one ended. It reads and clears nothing: a program asks
/// before its console prints the record.
pub fn end() -> End {
    let slot = retained_fault::peek(&panic::SLOT);
    let view = slot.as_ref().and_then(|slot| slot.peek().ok());
    told(
        starts::found(),
        starts::last_refused(),
        starts::this(),
        view.as_ref(),
    )
}

/// The end that the found stage, the bootstrap's own words and the record tell, for the start
/// `this`.
fn told(
    found: Option<BootStage>,
    refused: Option<Refused>,
    this: Option<Start>,
    record: Option<&View<'_>>,
) -> End {
    match found {
        // Only a start whose runtime entered can have left a record.
        Some(BootStage::RuntimeEntered) => {}
        Some(stage) => return End::Bootstrap { stage, refused },
        None => return End::Unrecorded,
    }
    let last = this.and_then(Start::before);
    record
        .filter(|record| Start::new(record.start).is_some_and(|made| Some(made) == last))
        .and_then(of_record)
        .unwrap_or(End::Unrecorded)
}

/// The end a record tells; none for one of another shape.
fn of_record(view: &View<'_>) -> Option<End> {
    let is = |domain: Domain| view.domain == domain as u32;
    if is(Domain::Panic) {
        panic::previous_panic(view).map(End::Panic)
    } else if is(Domain::CpuException) {
        trap::previous_exception(view).map(End::Exception)
    } else if is(Domain::InvalidHart) {
        Some(End::InvalidHart {
            raw: view.hart.get(),
        })
    } else if is(Domain::Boot) {
        Reason::of(view.payload).map(End::Refused)
    } else if is(Domain::Program) {
        Reason::of(view.payload).map(End::Program)
    } else if is(Domain::Restart) {
        Some(End::Restart)
    } else {
        panic::previous_fault(view).map(End::Fault)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fault_record::Record;

    const ENTERED: Option<BootStage> = Some(BootStage::RuntimeEntered);

    #[test]
    fn a_start_failed_where_its_record_says_so_and_it_was_not_well() {
        let of = |end: End<()>, starts| Before::of(&end, starts);
        let reason = Reason::of(b"asked").unwrap();
        let details = panic::PanicDetails {
            file: "src/first.rs",
            line: 17,
            column: 4,
            message: None,
        };
        let panicked = panic::tests::record(1, 7, &details);
        let panicked = panic::previous_panic(&panicked.peek().unwrap()).unwrap();
        for failed in [
            End::Panic(panicked),
            End::Fault(PreviousFault {
                reason: panic::FaultReason::CounterLatchStuck,
                hart: HartId::new(1),
                observations: [0; 4],
            }),
            End::Exception(()),
            End::InvalidHart { raw: 7 },
            End::Refused(reason),
            End::Program(reason),
        ] {
            assert_eq!(of(failed, 2), Before::Failed);
            assert_eq!(of(failed, 1), Before::Other, "it was well");
        }
        // A program's own word is no failure, and neither is a record of none.
        for other in [
            End::Restart,
            End::Unrecorded,
            End::Bootstrap {
                stage: BootStage::Psram,
                refused: Some(REFUSED),
            },
        ] {
            assert_eq!(of(other, 5), Before::Other);
        }
    }

    /// Why a start refused in its bootstrap, which tells nothing of one that entered its program.
    const REFUSED: Refused = Refused {
        table: 7,
        step: 1,
        reason: 2,
    };

    /// What a start after `number` is told, whose memory holds `said` of `made`.
    fn ends(found: Option<BootStage>, number: u32, said: Said, made: u32) -> End {
        let (head, text) = said.record(HartId::new(0));
        let mut record = Record::EMPTY;
        record.write_text(
            Head {
                start: made,
                ..head
            },
            text,
        );
        told(
            found,
            Some(REFUSED),
            Start::new(number).map(Start::next),
            Some(&record.peek().unwrap()),
        )
    }

    #[test]
    fn a_record_of_the_start_before_tells_its_end() {
        let End::Refused(reason) = ends(ENTERED, 7, Said::Refused(name!("entropy"; REASON)), 7)
        else {
            panic!("a start that refused");
        };
        assert_eq!(reason.as_str(), "entropy");
        let End::Program(reason) = ends(ENTERED, 7, Said::Program(name!("network"; REASON)), 7)
        else {
            panic!("a program that ended");
        };
        assert_eq!(reason.as_str(), "network");
        assert_eq!(ends(ENTERED, 7, Said::Restart, 7), End::Restart);
        // An older image's reason longer than a name of an end: never half of it.
        let (head, _) = Said::Program(name!("network"; REASON)).record(HartId::new(0));
        let mut record = Record::EMPTY;
        record.write_in(
            Head { start: 7, ..head },
            |octets: &mut [u8; REASON + 1]| *octets = [b'x'; REASON + 1],
        );
        assert_eq!(
            told(ENTERED, None, Start::new(8), Some(&record.peek().unwrap())),
            End::Unrecorded
        );
    }

    #[test]
    fn a_panic_and_an_exception_are_told_from_their_own_records() {
        let details = panic::PanicDetails {
            file: "src/first.rs",
            line: 17,
            column: 4,
            message: Some("first panic"),
        };
        let panicked = panic::tests::record(1, 7, &details);
        let frame = trap::tests::frame();
        let trapped = trap::tests::record(0, 7);
        let tells =
            |record: Record| told(ENTERED, None, Start::new(8), Some(&record.peek().unwrap()));
        let End::Panic(record) = tells(panicked) else {
            panic!("a panic");
        };
        assert_eq!(
            (record.start, record.hart, record.line, record.file()),
            (Start::new(7), HartId::new(1), 17, "src/first.rs")
        );
        let End::Exception(trap) = tells(trapped) else {
            panic!("an exception");
        };
        assert_eq!(
            (trap.start, trap.mcause, trap.mepc),
            (Start::new(7), frame.mcause, frame.mepc)
        );
    }

    #[test]
    fn a_record_of_an_older_start_or_of_none_tells_nothing() {
        // Two starts ago: the last one was ended by its watchdog.
        for made in [6, 8, 0] {
            assert_eq!(ends(ENTERED, 7, Said::Restart, made), End::Unrecorded);
        }
        assert_eq!(told(ENTERED, None, Start::new(8), None), End::Unrecorded);
        assert_eq!(told(ENTERED, None, None, None), End::Unrecorded);
    }

    #[test]
    fn a_start_that_ended_in_the_bootstrap_is_told_before_any_record() {
        assert_eq!(
            ends(Some(BootStage::Psram), 7, Said::Restart, 7),
            End::Bootstrap {
                stage: BootStage::Psram,
                refused: Some(REFUSED),
            }
        );
        assert_eq!(ends(None, 7, Said::Restart, 7), End::Unrecorded);
    }
}
