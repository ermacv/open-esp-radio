//! What the chip reads of its interrupt blocks after a CPU exception
//! ([`Port::observe`](super::Port)): the hart's pending sources and its trap vector registers,
//! which the trap's frame does not hold. They are read after the trap, never at its instant: a
//! source may have become pending in between.
//!
//! Every step is a register read or a bounded copy, without a wait or a panic, since the fatal
//! path makes it.

use oer_portable_machine_mmio::SourceNumber;

use super::Hart;
use super::interrupt_controller::{SOURCE_WORDS, is_pending};

const _: () = if SOURCE_WORDS * 32 > u16::MAX as usize + 1 {
    panic!("every source number the words hold fits a u16");
};

/// [`Words::flags`]: [`Observed::stop_confirmed`].
const STOP_CONFIRMED: u32 = 1 << 0;

/// What was read of the interrupt blocks after a trap.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Observed {
    /// Whether the other hart confirmed its stop before the reads. One that waited in `wfi` does not,
    /// and stands all the same. SOURCE: `HW_S31_STALL_OF_A_HART_IN_WFI_20261229`.
    pub stop_confirmed: bool,
    /// `mtvec` and `mtvt` as read.
    pub mtvec: u32,
    pub mtvt: u32,
    /// The sources pending on this hart, one bit each.
    pub pending: [u32; SOURCE_WORDS],
}

pub use words::Words;

/// The retained words, in a module of their own: the derive's expansion is
/// the one place its lint attribute covers.
#[expect(
    clippy::disallowed_macros,
    reason = "bytemuck's derive asserts the layout at build time"
)]
mod words {
    use super::SOURCE_WORDS;

    /// [`Observed`](super::Observed) as retained memory holds it.
    #[derive(Clone, Copy, bytemuck::AnyBitPattern, bytemuck::NoUninit)]
    #[repr(C)]
    pub struct Words {
        pub(super) flags: u32,
        pub(super) mtvec: u32,
        pub(super) mtvt: u32,
        pub(super) pending: [u32; SOURCE_WORDS],
    }
}

impl From<Observed> for Words {
    #[inline(always)]
    fn from(observed: Observed) -> Self {
        Self {
            flags: if observed.stop_confirmed {
                STOP_CONFIRMED
            } else {
                0
            },
            mtvec: observed.mtvec,
            mtvt: observed.mtvt,
            pending: observed.pending,
        }
    }
}

impl Observed {
    /// The observations that `octets` hold; `None` for others' or with unknown flags.
    pub fn of(octets: &[u8]) -> Option<Self> {
        let words: Words = bytemuck::try_pod_read_unaligned(octets).ok()?;
        (words.flags & !STOP_CONFIRMED == 0).then_some(Self {
            stop_confirmed: words.flags & STOP_CONFIRMED != 0,
            mtvec: words.mtvec,
            mtvt: words.mtvt,
            pending: words.pending,
        })
    }

    /// Read them on the hart that the code runs on, whose peer `stop` stopped or did not. A hart
    /// outside the chip's geometry has no bank to read.
    #[cfg(target_arch = "riscv32")]
    #[inline(always)]
    pub(super) fn read<Stop, Refused>(stop: &Result<Stop, Refused>) -> Self {
        Self {
            stop_confirmed: stop.is_ok(),
            mtvec: super::word(oer_portable_machine_riscv::read_mtvec()),
            mtvt: super::word(oer_portable_machine_riscv::read_mtvt()),
            pending: Hart::new(super::word(oer_portable_machine_riscv::hart_id()))
                .map_or([0; SOURCE_WORDS], |hart| {
                    pending(|source| is_pending(hart, source))
                }),
        }
    }

    /// A host has no such registers.
    #[cfg(not(target_arch = "riscv32"))]
    pub(super) fn read<Stop, Refused>(stop: &Result<Stop, Refused>) -> Self {
        Self {
            stop_confirmed: stop.is_ok(),
            mtvec: 0,
            mtvt: 0,
            pending: pending(|source| is_pending(Hart::H0, source)),
        }
    }
}

/// A bit for each source that `is_pending`: source `32 * n + k` is bit `k` of word `n`.
#[inline(always)]
fn pending(is_pending: impl Fn(SourceNumber) -> bool) -> [u32; SOURCE_WORDS] {
    let mut words = [0; SOURCE_WORDS];
    for (word, number) in words.iter_mut().zip(0_u16..) {
        for bit in 0..32 {
            if is_pending(SourceNumber::new(number << 5 | bit)) {
                *word |= 1 << bit;
            }
        }
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    const OBSERVED: Observed = Observed {
        stop_confirmed: true,
        mtvec: 0x4000_0003,
        mtvt: 0x4000_0400,
        pending: [1, 0, 1 << 7, 0, 0, 1 << 31],
    };

    #[test]
    fn the_observations_survive_their_octets_unchanged() {
        for stop_confirmed in [true, false] {
            let observed = Observed {
                stop_confirmed,
                ..OBSERVED
            };
            let words = Words::from(observed);
            assert_eq!(Observed::of(bytemuck::bytes_of(&words)), Some(observed));
        }
    }

    #[test]
    fn octets_of_another_length_or_with_unknown_flags_are_no_observations() {
        assert_eq!(Observed::of(&0x1234_u32.to_le_bytes()), None);
        let mut words = Words::from(OBSERVED);
        words.flags |= 1 << 1;
        assert_eq!(Observed::of(bytemuck::bytes_of(&words)), None);
    }

    #[test]
    fn a_source_is_the_bit_of_its_number() {
        let set = [0, 71, 191];
        assert_eq!(
            pending(|source| set.contains(&source.get())),
            OBSERVED.pending
        );
    }
}
