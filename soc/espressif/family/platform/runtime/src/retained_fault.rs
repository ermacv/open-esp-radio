//! Current-boot terminal election and retained fault access. A claim never
//! releases before reset; reading on a later boot does not claim a terminal.
//!
//! **One hart records.** The election holds the hart that came first. The other, whose path
//! finds that claim, masks its interrupts and waits: the claimant stops it or resets the
//! chip, and what the claimant writes is not torn by a second reset. The RTC watchdog is
//! the last resort. A claimant whose path does not end in a reset ([`Ends::Halt`]) is not
//! waited for. A path that finds its own hart's claim is a fault inside that hart's fatal
//! path, and resets at once.
//!
//! A boot has one terminal, so the number of its start ([`crate::starts`]) names it:
//! every record it commits carries that number, and one left by an earlier start, whose
//! registers may be the same, an earlier one.
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use oer_portable_memory_placement::retained::{RetainedCell, RetainedGuard};
use oer_portable_records_diagnostics::fault::{Head, Record, Whole};

use crate::starts::Start;

/// How the path of a claim ends.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Ends {
    /// The chip is reset.
    Reset,
    /// Its hart stops, and the other goes on.
    Halt,
}

/// Why a path did not get this boot's terminal.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Taken {
    /// By the other hart, whose path resets the chip: this one waits for it.
    Awaited,
    /// By this hart, whose path this one interrupted, or by the other's, which halted: no
    /// reset but this path's comes.
    Unawaited,
}

/// Nobody has claimed the terminal.
const FREE: u32 = 0;

/// The election's word of `hart`'s claim: one more than its number and how it ends, so
/// that hart 0's is not [`FREE`].
const fn claimed(hart: u32, ends: Ends) -> u32 {
    let ends = match ends {
        Ends::Reset => 0,
        Ends::Halt => 1,
    };
    (hart << 1 | ends).wrapping_add(1)
}

pub(crate) struct Election {
    /// [`FREE`], or [`claimed`] of the hart that came first.
    holder: AtomicU32,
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
            holder: AtomicU32::new(FREE),
            reset_started: AtomicBool::new(false),
        }
    }
    fn begin_reset(&self) -> bool {
        self.reset_started
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }
    /// Claim this boot's terminal, which is start `start`'s, for a path of `hart` that
    /// `ends` so.
    pub fn claim(&self, hart: u32, ends: Ends, start: Option<Start>) -> Result<Claim<'_>, Taken> {
        self.holder
            .compare_exchange(
                FREE,
                claimed(hart, ends),
                Ordering::SeqCst,
                Ordering::SeqCst,
            )
            .map_err(|holder| {
                let own = [claimed(hart, Ends::Reset), claimed(hart, Ends::Halt)].contains(&holder);
                let halted = holder.wrapping_sub(1) & 1 != 0;
                if own || halted {
                    Taken::Unawaited
                } else {
                    Taken::Awaited
                }
            })?;
        Ok(Claim {
            _election: self,
            start,
        })
    }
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

    /// Write a record of `words` into `cell`, in place: `head`, whose start this names. The
    /// path that records goes on to its end either way, and holds what this gives until then.
    pub fn record<'c, const WORDS: usize>(
        &self,
        cell: &'c RetainedCell<Record>,
        head: Head,
        words: &[u32; WORDS],
    ) -> Recorded<'c, WORDS> {
        Recorded {
            place: match cell.try_lock() {
                Some(slot) => Place::Written(Whole::write(slot, self.numbered(head), words)),
                None => Place::Read,
            },
        }
    }

    /// As [`Self::record`], of whatever `write` writes for the head it is given: a panic's
    /// texts, or the name of an end.
    #[cfg(any(test, target_arch = "riscv32"))]
    pub(crate) fn record_by<'c>(
        &self,
        cell: &'c RetainedCell<Record>,
        head: Head,
        write: impl FnOnce(&mut Record, Head),
    ) -> Held<'c> {
        Held {
            _slot: cell.try_lock().map(|mut slot| {
                write(&mut slot, self.numbered(head));
                slot
            }),
        }
    }

    fn numbered(&self, head: Head) -> Head {
        Head {
            start: self.start.map_or(0, Start::get),
            ..head
        }
    }
}

/// A record of `WORDS` words, held where it lies, or nothing where a reader held its cell.
#[must_use = "a record let go may be written over or cleared before the reset"]
pub struct Recorded<'c, const WORDS: usize> {
    place: Place<Whole<RetainedGuard<'c, Record>, WORDS>>,
}

/// What became of a record.
enum Place<W> {
    Written(W),
    /// A reader held its cell.
    Read,
}

impl<const WORDS: usize> Recorded<'_, WORDS> {
    /// Write what was read after the record beside it; without the record it has no place.
    /// That it fits there is checked as the program is built.
    pub fn supplement<T: bytemuck::NoUninit>(&mut self, read: &T) {
        match &mut self.place {
            Place::Written(place) => place.supplement(read),
            Place::Read => {}
        }
    }
}

/// A record that takes nothing beside it, held where it lies.
#[cfg(any(test, target_arch = "riscv32"))]
#[must_use = "a record let go may be written over or cleared before the reset"]
pub(crate) struct Held<'c> {
    _slot: Option<RetainedGuard<'c, Record>>,
}

/// Go to the path's `end` with `record` held: nothing of this boot writes over it, and no
/// hook clears it.
#[cfg(any(test, target_arch = "riscv32"))]
pub(crate) fn holding<G, R>(record: G, end: impl FnOnce() -> R) -> R {
    let out = end();
    drop(record);
    out
}

pub fn peek(cell: &RetainedCell<Record>) -> Option<RetainedGuard<'_, Record>> {
    cell.try_lock()
}

crate::placed_static! {
    static ELECTION: Election = Election::new(), in critical_data "terminal_election";
}
#[cfg(target_arch = "riscv32")]
pub(crate) fn claim(ends: Ends) -> Result<Claim<'static>, Taken> {
    ELECTION.claim(
        oer_portable_machine_riscv::hart_id() as u32,
        ends,
        crate::starts::this(),
    )
}

#[cfg(target_arch = "riscv32")]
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
    /// Both harts, each way a claim ends: who waits and who resets.
    #[test]
    fn only_the_other_hart_s_claim_that_ends_in_a_reset_is_waited_for() {
        for hart in [0, 1] {
            let other = 1 - hart;
            let boot = Election::new();
            {
                let _first = boot.claim(hart, Ends::Reset, None).unwrap();
            }
            // Dropped or not, the claim stands until the reset.
            assert_eq!(
                boot.claim(other, Ends::Reset, None).err(),
                Some(Taken::Awaited)
            );
            assert_eq!(
                boot.claim(hart, Ends::Reset, None).err(),
                Some(Taken::Unawaited)
            );
            let boot = Election::new();
            let _halted = boot.claim(hart, Ends::Halt, None).unwrap();
            assert_eq!(
                boot.claim(other, Ends::Reset, None).err(),
                Some(Taken::Unawaited)
            );
            assert_eq!(
                boot.claim(hart, Ends::Reset, None).err(),
                Some(Taken::Unawaited)
            );
        }
    }

    #[test]
    fn every_record_of_a_terminal_names_its_start_and_takes_its_supplement() {
        use oer_portable_records_diagnostics::fault::{Class, Domain};
        oer_soc_espressif_family_contracts_layout::retained_static! {
            static FIRST: Record;
        }
        oer_soc_espressif_family_contracts_layout::retained_static! {
            static SECOND: Record;
        }
        let head = Head {
            class: Class::RustPanic,
            domain: Domain::Panic,
            reason: 1,
            hart: 0,
            context: 0,
            start: 0,
        };
        let boot = Election::new();
        let claim = boot.claim(0, Ends::Reset, Start::new(41)).unwrap();
        for cell in [&FIRST, &SECOND] {
            let mut recorded = claim.record(cell, head, &[1]);
            assert!(
                peek(cell).is_none(),
                "what is written after it goes beside it"
            );
            recorded.supplement(&2_u8);
            holding(recorded, || {
                assert!(peek(cell).is_none(), "nothing clears it before the end");
            });
            let slot = peek(cell).unwrap();
            let view = slot.peek().unwrap();
            assert_eq!((view.start, view.payload), (41, &[1, 0, 0, 0][..]));
            assert_eq!(view.supplement, Some(&[2][..]));
        }
        assert_eq!(claim.start(), Start::new(41));
        // A reader holds the cell: the record is not written, and what lay there stays.
        let reader = peek(&FIRST).unwrap();
        claim.record(&FIRST, head, &[]).supplement(&3_u8);
        assert_eq!(reader.peek().unwrap().payload, &[1, 0, 0, 0]);
    }
}
