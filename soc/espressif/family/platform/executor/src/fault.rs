//! Executor failures, each with its observations.

use oer_soc_espressif_family_platform_runtime::panic::FaultReason;

/// Source observations of an executor or time-driver invariant failure.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Fault {
    CounterLatchStuck,
}

impl Fault {
    /// A bounded diagnostic, without formatting or loss of source words.
    pub fn diagnostic(self) -> (FaultReason, [u32; 4]) {
        match self {
            Self::CounterLatchStuck => (FaultReason::CounterLatchStuck, [0; 4]),
        }
    }

    /// Mask execution, so that no interrupted or static owner runs again, retain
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
        assert_eq!(
            Fault::CounterLatchStuck.diagnostic(),
            (FaultReason::CounterLatchStuck, [0; 4])
        );
    }
}
