//! Current-boot terminal election and retained fault access. A claim never
//! releases before reset; reading on a later boot does not claim a terminal.
//!
//! A boot has one terminal, so the number of its start ([`crate::starts`]) names it:
//! every record it commits carries that number, and one left by an earlier start, whose
//! registers may be the same, an earlier one.
use core::sync::atomic::{AtomicBool, Ordering};
use oer_portable_memory_placement::retained::{RetainedCell, RetainedGuard};
use oer_portable_records_diagnostics::fault::{Error, Record};

use crate::starts::Start;

pub(crate) struct Election {
    claimed: AtomicBool,
    reset_started: AtomicBool,
}
impl Default for Election {
    fn default() -> Self {
        Self::new()
    }
}
impl Election {
    pub const fn new() -> Self {
        Self {
            claimed: AtomicBool::new(false),
            reset_started: AtomicBool::new(false),
        }
    }
    fn begin_reset(&self) -> bool {
        self.reset_started
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }
    /// Claim this boot's terminal, which is start `start`'s.
    pub fn claim(&self, start: Option<Start>) -> Result<Claim<'_>, Reentered> {
        self.claimed
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| Reentered)?;
        Ok(Claim {
            _election: self,
            start,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Reentered;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CommitError {
    Held,
    Record(Error),
}
pub struct Claim<'a> {
    _election: &'a Election,
    start: Option<Start>,
}

impl Claim<'_> {
    /// The number of the start this terminal ends; none where the bootstrap left none.
    pub fn start(&self) -> Option<Start> {
        self.start
    }

    /// Several observation slots may belong to one terminal (panic plus its
    /// image hook). Each uses this same format and names the start, and each stays held
    /// until reset.
    pub fn commit(&self, cell: &RetainedCell<Record>, record: Record) -> Result<(), CommitError> {
        let mut slot = cell.try_lock().ok_or(CommitError::Held)?;
        slot.commit(record.of_start(self.start.map_or(0, Start::get)))
            .map_err(CommitError::Record)?;
        #[expect(
            clippy::mem_forget,
            reason = "the record keeps the cell's claim, so that no later commit of this boot overwrites it; the CPU exception path as one module"
        )]
        core::mem::forget(slot);
        Ok(())
    }
}

pub fn peek(cell: &RetainedCell<Record>) -> Option<RetainedGuard<'_, Record>> {
    cell.try_lock()
}

crate::placed_static! {
    static ELECTION: Election = Election::new(), in critical_data "terminal_election";
}
pub(crate) fn claim() -> Result<Claim<'static>, Reentered> {
    ELECTION.claim(crate::starts::this())
}

pub(crate) fn begin_reset() -> bool {
    ELECTION.begin_reset()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reset_attempt_is_held_even_when_reset_faults_or_returns() {
        let boot = Election::new();
        assert!(boot.begin_reset());
        assert!(!boot.begin_reset());
        assert!(!boot.begin_reset());
        assert!(Election::new().begin_reset());
    }
    #[test]
    fn reentry_is_visible_and_dropping_claim_does_not_release_it() {
        let boot = Election::new();
        {
            let _first = boot.claim(None).unwrap();
            assert!(matches!(boot.claim(None), Err(Reentered)));
        }
        assert!(matches!(boot.claim(None), Err(Reentered)));
        assert!(Election::new().claim(None).is_ok());
    }
    #[test]
    fn every_record_of_a_terminal_names_its_start() {
        use oer_portable_records_diagnostics::fault::{Class, Domain};
        oer_soc_espressif_family_contracts_layout::retained_static! {
            static FIRST: Record;
        }
        oer_soc_espressif_family_contracts_layout::retained_static! {
            static SECOND: Record;
        }
        let record = Record::new(Class::RustPanic, Domain::Panic, 1, 0, 0, &[]).unwrap();
        let boot = Election::new();
        let claim = boot.claim(Start::new(41)).unwrap();
        for cell in [&FIRST, &SECOND] {
            claim.commit(cell, record).unwrap();
            assert!(peek(cell).is_none(), "it stays held until the reset");
        }
        assert_eq!(claim.start(), Start::new(41));
    }
}
