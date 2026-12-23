//! Executor failures, each with its observations.

use crate::words::low_word;
use oer_soc_espressif_family_platform_runtime::panic::FaultReason;

/// Source observations of an executor or time-driver invariant failure.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Fault {
    ExecutorClaimed {
        executor: u8,
        core: usize,
    },
    LinePublished {
        executor: u8,
    },
    CounterPublished,
    CounterLatchStuck,
    TimerInstalled {
        writer: u8,
    },
    TimerBinding {
        executor: u8,
        comparator: u8,
        previous: u8,
    },
    TimerBankUnavailable {
        comparator: u8,
    },
    MissingComparator {
        executor: u8,
        comparator: u8,
    },
    /// A task's waker was woken on another hart than its executor's.
    WakerCrossedHarts {
        executor: u8,
        owner: usize,
        current: usize,
    },
}

impl Fault {
    /// The fault of a wake of a task of `executor`, whose executor runs on
    /// hart `owner` (none before it started), on hart `current`: a waker
    /// stays on its executor's hart.
    pub(crate) fn crossed_wake(executor: u8, owner: Option<usize>, current: usize) -> Option<Self> {
        owner
            .filter(|&owner| owner != current)
            .map(|owner| Self::WakerCrossedHarts {
                executor,
                owner,
                current,
            })
    }

    /// A bounded diagnostic, without formatting or loss of source words.
    pub fn diagnostic(self) -> (FaultReason, [u32; 4]) {
        match self {
            Self::ExecutorClaimed { executor, core } => (
                FaultReason::ExecutorClaimed,
                [executor.into(), low_word(core), 0, 0],
            ),
            Self::LinePublished { executor } => {
                (FaultReason::LinePublished, [executor.into(), 0, 0, 0])
            }
            Self::CounterPublished => (FaultReason::CounterPublished, [0; 4]),
            Self::CounterLatchStuck => (FaultReason::CounterLatchStuck, [0; 4]),
            Self::TimerInstalled { writer } => {
                (FaultReason::TimerInstalled, [writer.into(), 0, 0, 0])
            }
            Self::TimerBinding {
                executor,
                comparator,
                previous,
            } => (
                FaultReason::TimerBinding,
                [executor.into(), comparator.into(), previous.into(), 0],
            ),
            Self::TimerBankUnavailable { comparator } => (
                FaultReason::TimerBankUnavailable,
                [comparator.into(), 0, 0, 0],
            ),
            Self::WakerCrossedHarts {
                executor,
                owner,
                current,
            } => (
                FaultReason::WakerCrossedHarts,
                [executor.into(), low_word(owner), low_word(current), 0],
            ),
            Self::MissingComparator {
                executor,
                comparator,
            } => (
                FaultReason::MissingComparator,
                [executor.into(), comparator.into(), 0, 0],
            ),
        }
    }

    /// Mask execution, keep all interrupted/static owners quarantined, retain
    /// this reason and reset through platform `P`'s fatal path. The next
    /// staged boot reports the same words.
    #[cfg(feature = "chip")]
    pub fn reset<P: oer_soc_espressif_family_contracts_platform::Platform>(self) -> ! {
        #[cfg(target_arch = "riscv32")]
        {
            let (reason, observations) = self.diagnostic();
            oer_soc_espressif_family_platform_runtime::panic::reset_fault::<P>(reason, observations)
        }
        // Host type checks have no reset hardware or retained boot record.
        #[cfg(not(target_arch = "riscv32"))]
        P::fatal(|_| ())
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;

    #[test]
    fn a_wake_on_another_hart_than_its_executors_is_a_fault() {
        assert_eq!(Fault::crossed_wake(1, Some(1), 1), None);
        assert_eq!(Fault::crossed_wake(1, None, 0), None, "not started");
        let fault = Fault::crossed_wake(1, Some(1), 0).unwrap();
        assert_eq!(
            fault.diagnostic(),
            (FaultReason::WakerCrossedHarts, [1, 1, 0, 0])
        );
    }

    #[test]
    fn a_fault_keeps_every_source_observation() {
        let fault = Fault::ExecutorClaimed {
            executor: 2,
            core: 1,
        };
        assert_eq!(
            fault.diagnostic(),
            (FaultReason::ExecutorClaimed, [2, 1, 0, 0])
        );
    }
}
