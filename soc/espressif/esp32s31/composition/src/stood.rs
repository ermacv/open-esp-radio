//! Where each hart stood when it was reset into this start.
//!
//! The mask ROM keeps each hart's program counter at every start, and the bus monitor the two
//! exceptions of its last lock-up. That record outlives every reset but the RTC's, so a start
//! may find a lock-up of long ago: it is this end's where the hart's counter is the later
//! exception's address, on which a locked hart stands. A program that came back to that very
//! instruction and ended there by another reset is told as locked again; nothing the chip
//! keeps tells the two apart.
//!
//! SOURCE: the register evidence `HW_S31_LOCKUP_RECORD_20261224` and
//! `HW_S31_SAVED_PC_OUTLIVES_A_SYSTEM_RESET_20261224`.

use oer_portable_records_diagnostics::Note;
pub use oer_soc_espressif_esp32s31_hal::peripherals::bus_monitor::{Exception, Lockup};
use oer_soc_espressif_esp32s31_hal::system::platform::{HARTS, Hart};

/// Where a hart stood.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stood {
    /// This image runs nothing on the hart, so no program of it stood anywhere: a counter the
    /// ROM found is of the ROM's own code.
    Held,
    /// Nothing says: the supply was lost, or the RTC's domain was reset, or the last start had
    /// not released this hart, and what is kept of it is of an older one.
    Untold,
    /// At this address.
    At(u32),
    /// On the later exception of its lock-up.
    Locked(Lockup),
}

impl Stood {
    /// Where a hart that the image runs stood, from its `counter` and the last lock-up the
    /// monitor keeps of it.
    pub const fn of(counter: u32, last: Lockup) -> Self {
        if counter == 0 {
            Self::Untold
        } else if counter == last.later.address {
            Self::Locked(last)
        } else {
            Self::At(counter)
        }
    }
}

/// Say each lock-up of `stood` through `whole`, note by note, until one does not go out whole:
/// the program is told by [`Stood`] all the same. Where the harts stood else the bootstrap has
/// printed.
pub fn say(stood: &[Stood; HARTS], mut whole: impl FnMut(&Note<'_>) -> bool) {
    for (number, hart) in (0..).zip(Hart::ALL) {
        if let Stood::Locked(Lockup { first, later }) = hart.at(stood) {
            for (order, one) in [(1, first), (2, later)] {
                if !whole(&Note::lockup(
                    number,
                    order,
                    one.cause,
                    one.address,
                    one.value,
                )) {
                    return;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The stand's lock-up: an illegal instruction, and a load past the PSRAM in its handler.
    const LAST: Lockup = Lockup {
        first: Exception {
            cause: 2,
            value: 0,
            address: 0x2f00_31b2,
        },
        later: Exception {
            cause: 5,
            value: 0x53ff_f5a8,
            address: 0x2f00_2880,
        },
    };
    const NONE: Lockup = {
        const ZERO: Exception = Exception {
            cause: 0,
            value: 0,
            address: 0,
        };
        Lockup {
            first: ZERO,
            later: ZERO,
        }
    };

    #[test]
    fn a_lock_up_is_told_where_the_hart_stands_on_its_later_exception_and_nowhere_else() {
        assert_eq!(Stood::of(LAST.later.address, LAST), Stood::Locked(LAST));
        // The record outlived a later reset; or the hart came to the first one's place.
        for counter in [0x2f00_338e, LAST.first.address] {
            assert_eq!(Stood::of(counter, LAST), Stood::At(counter));
        }
        // No counter is the address of no lock-up.
        assert_eq!(Stood::of(0, NONE), Stood::Untold);
        assert_eq!(Stood::of(0, LAST), Stood::Untold);
    }

    #[test]
    fn the_console_names_both_exceptions_of_the_hart_that_locked() {
        let say = |stood: &[Stood; HARTS], room: usize| {
            let mut said = Vec::new();
            say(stood, |note| {
                said.push(format!("{note:?}"));
                said.len() < room
            });
            said
        };
        let note = |order, trapped: Exception| {
            format!(
                "{:?}",
                Note::lockup(1, order, trapped.cause, trapped.address, trapped.value)
            )
        };
        let locked = [Stood::At(7), Stood::Locked(LAST)];
        assert_eq!(say(&locked, 9), [note(1, LAST.first), note(2, LAST.later)]);
        assert_eq!(say(&locked, 1), [note(1, LAST.first)], "a full console");
        assert!(say(&[Stood::Held, Stood::At(7)], 9).is_empty());
    }
}
