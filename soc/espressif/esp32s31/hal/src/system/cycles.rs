//! The settle counter: the CPU's cycle counter (`mcycle`) at the harts' rate,
//! which the image's bootstrap brought them to.
#![forbid(unsafe_code)]

use oer_portable_machine_riscv::HartCycles;
use oer_portable_time_contracts_settle::{SettleCounter, SettleLimit};
use oer_portable_time_values::CounterRate;
use oer_portable_values_counter::{Hertz, Reading, Ticks};

// A settle's longest limit counted at the fastest rate fits the counter's
// width: the product in `cycles` is exact.
const _: () = {
    let Some(fastest) = Hertz::new(u32::MAX) else {
        panic!("the fastest rate is a rate");
    };
    let micro = CounterRate::<HartCycles>::new(fastest).micro_up();
    if micro
        .wide()
        .saturating_mul(SettleLimit::MAX.as_micros())
        .narrow()
        .is_none()
    {
        panic!("a settle's cycles fit a u32 at any rate");
    }
};

/// The CPU's cycle counter at the harts' rate: a copy for each driver
/// that settles. It holds the rate the image runs at, and a copy does not
/// learn of a change: were the rate lowered, a settle would wait longer
/// than its limit, never shorter.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CycleCounter {
    /// One microsecond, rounded up, so that a settle is never shorter than
    /// its limit.
    micro: Ticks<HartCycles>,
}

impl CycleCounter {
    /// The counter at `rate`.
    pub const fn new(rate: CounterRate<HartCycles>) -> Self {
        Self {
            micro: rate.micro_up(),
        }
    }
}

impl SettleCounter for CycleCounter {
    type Counter = HartCycles;

    #[optimize(speed)] fn cycles(&self, limit: SettleLimit) -> Ticks<HartCycles> {
        self.micro.wrapping_mul(limit.micros())
    }

    #[optimize(speed)] fn sample(&self) -> Reading<HartCycles> {
        #[cfg(target_arch = "riscv32")]
        {
            oer_portable_machine_riscv::cycle32()
        }
        // No counter is made on the host, which has no hart. The
        // arm only lets host builds type-check the drivers over it.
        #[cfg(not(target_arch = "riscv32"))]
        {
            Reading::new(0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_limit_s_cycles_round_up_and_fit_at_every_rate() {
        let limit = |micros| {
            SettleLimit::new(oer_portable_time_values::Duration::from_micros(micros))
                .expect("a test limit")
        };
        let cycles = |hz, micros| {
            CycleCounter::new(CounterRate::new(Hertz::new(hz).expect("a test rate")))
                .cycles(limit(micros))
                .count()
        };
        assert_eq!(cycles(320_000_000, 20), 6_400);
        assert_eq!(cycles(320_300_000, 1), 321);
        assert_eq!(cycles(40_000_000, 2), 80);
        assert_eq!(cycles(1, 20), 20);
        assert_eq!(cycles(u32::MAX, 20), 4_295 * 20);
    }
}
