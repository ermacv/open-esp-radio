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
    /// A level task's waker was woken on hart `current`, not on its own, hart 0.
    WakerCrossedHarts {
        current: usize,
    },
}

impl Fault {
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
            // The first word named an executor, and `u8::MAX` a level's task.
            Self::WakerCrossedHarts { current } => (
                FaultReason::WakerCrossedHarts,
                [u8::MAX.into(), 0, low_word(current), 0],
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
