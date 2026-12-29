//! The console before its driver: the one early writer, in the bootstrap and in a program's start,
//! and how long its record waits at the rates that a boot gives the CPU.

use oer_portable_machine_riscv::HartCycles;
use oer_portable_time_values::{CounterRate, Duration};
use oer_portable_values_counter::{Hertz, Reading, Ticks};
use oer_soc_espressif_family_drivers_usb_serial_jtag::early::{self, Patience, Waits};

use super::clock::{FASTEST_CPU, SLOWEST_CPU};
use crate::peripherals::usb_serial_jtag::{UsbClocks, UsbSerialJtagPlacement};

/// What an early record may wait for room in the FIFO, at the CPU's
/// fastest rate ([`FASTEST_CPU`]): the host takes a packet in about a millisecond, so ten
/// leave it time for some packets. At a slower CPU the same cycles last
/// longer, up to [`EARLY_RECORD_LONGEST`]; at the fastest the wait is this.
const EARLY_WAIT: Duration = Duration::from_millis(10);

/// The early writer's patience: [`EARLY_WAIT`] in cycles of the fastest
/// CPU, rounded up.
pub const EARLY_PATIENCE: Patience<HartCycles> = const {
    let Some(cycles) = CounterRate::new(FASTEST_CPU).ticks_up(EARLY_WAIT).narrow() else {
        panic!("the early wait's cycles fit the 32-bit counter");
    };
    // The span is read modulo 2^32: the wait must stay well below one wrap at
    // the fastest rate.
    if cycles.reaches(Ticks::new(u32::MAX / 2)) {
        panic!("the early wait lies within half the counter's wrap");
    }
    Patience::cycles(cycles)
};

/// The longest an early record waits for room: [`EARLY_PATIENCE`]'s cycles
/// at the slowest rate the CPU runs at ([`SLOWEST_CPU`]), rounded up. A faster
/// CPU waits shorter. The bootstrap's watchdog counts it after the boot's
/// deadline.
pub const EARLY_RECORD_LONGEST: Duration = early_record_at(SLOWEST_CPU);

/// The longest an early record waits for room while the CPU runs at `cpu`, rounded up.
pub const fn early_record_at(cpu: Hertz) -> Duration {
    CounterRate::new(cpu).time_up(EARLY_PATIENCE.get().wide())
}

/// The wait of an early record: [`EARLY_PATIENCE`] on the CPU's cycle counter.
pub struct EarlyWaits;

impl Waits for EarlyWaits {
    type Counter = HartCycles;
    const PATIENCE: Patience<HartCycles> = EARLY_PATIENCE;

    fn cycles() -> Reading<HartCycles> {
        #[cfg(target_arch = "riscv32")]
        {
            oer_portable_machine_riscv::cycle32()
        }
        // The host writes no early record on the chip's block. The arm lets
        // host builds type-check the writer.
        #[cfg(not(target_arch = "riscv32"))]
        {
            Reading::new(0)
        }
    }
}

/// The console before its driver: the one early writer, in the bootstrap and in a program's
/// start.
pub type EarlyConsole = early::Early<UsbSerialJtagPlacement, UsbClocks, EarlyWaits>;

// The writer goes from hand to hand: its parts are places fixed at build and
// take no room.
const _: () = {
    if size_of::<EarlyConsole>() > 2 * size_of::<usize>() {
        panic!("the early writer goes from hand to hand in two words");
    }
};

#[cfg(test)]
mod tests {
    #[test]
    fn an_early_record_waits_ten_milliseconds_at_the_fastest_cpu_and_eight_times_that_at_the_crystal()
     {
        // The patience is ten milliseconds of the 320 MHz CPU.
        assert_eq!(
            u64::from(super::EARLY_PATIENCE.get().count()),
            320_000_000 / 1_000 * 10
        );
        // On the 40 MHz crystal the same cycles last eight times longer.
        assert_eq!(super::EARLY_RECORD_LONGEST.as_micros(), 80_000);
    }
}
