//! The four software interrupt lines (`FROM_CPU_INTR0..3`): each line's
//! owner raises and lowers it from any context, and its interrupt part
//! names the line's source for the interrupt table's entry.
//!
//! A line is a shared part: its one word is stored whole and read without
//! a side effect, so every context reaches it through `&self`. The
//! interrupt part holds no register: the handler lowers the line through
//! the line's owner, which the executor or the doorbell publishes.

use oer_portable_machine_mmio::{At, Fence, InterruptSource, Placement, SourceNumber};
use oer_soc_espressif_esp32s31_pac::{hp_system, instances};

#[cfg(test)]
mod tests;

macro_rules! software_interrupt {
    (
        $(#[$doc:meta])*
        $line:ident, $irq:ident, $read:ident, $raise:ident, $lower:ident, $field:ident
    ) => {
        $(#[$doc])*
        #[must_use = "dropping a register owner permanently loses its register authority"]
        pub struct $line<P: Placement = At<instances::HpSys>>(hp_system::$line<P>);

        /// The line's interrupt part: it names the line's source and holds
        /// no register. The table's entry moves it into the handler.
        #[must_use = "the interrupt table binds the line through its part"]
        pub struct $irq(());

        impl InterruptSource for $irq {
            const SOURCE: SourceNumber = <hp_system::$line as InterruptSource>::SOURCE;
        }

        impl<P: Placement> $line<P> {
            /// The line over its part, and its interrupt part.
            pub const fn new(part: hp_system::$line<P>) -> (Self, $irq) {
                (Self(part), $irq(()))
            }

            /// Raise the line, then read it back, so the raise has reached
            /// the interrupt matrix when this returns.
            ///
            /// SOURCE: esp-hal 1f646c5 `interrupt/software.rs` (`raise`: the
            /// store and its read back).
            #[inline(always)]
            pub fn raise(&self) {
                self.0.$raise();
                let _ = self.0.$read().$field();
            }

            /// Lower the line.
            #[inline(always)]
            pub fn lower(&self) {
                self.0.$lower();
            }

            /// Raise the line behind every memory write before this: who finds it raised
            /// finds what was written.
            #[inline(always)]
            pub fn raise_behind_memory(&self) {
                self.0.order(Fence::MemoryThenDevice);
                self.raise();
            }

            /// Lower the line before every memory access after this: what its raisers
            /// wrote is read behind it.
            #[inline(always)]
            pub fn lower_before_memory(&self) {
                self.lower();
                self.0.order(Fence::DeviceThenMemory);
            }

            /// Whether the line is raised.
            #[inline(always)]
            pub fn raised(&self) -> bool {
                self.0.$read().$field()
            }
        }
    };
}

software_interrupt!(
    /// Software interrupt line 0.
    FromCpu0,
    FromCpu0Irq,
    read_hp_cpu_int_from_cpu_0,
    store_set_hp_cpu_int_from_cpu_0,
    store_clear_hp_cpu_int_from_cpu_0,
    hp_cpu_int_from_cpu_0
);
software_interrupt!(
    /// Software interrupt line 1.
    FromCpu1,
    FromCpu1Irq,
    read_hp_cpu_int_from_cpu_1,
    store_set_hp_cpu_int_from_cpu_1,
    store_clear_hp_cpu_int_from_cpu_1,
    hp_cpu_int_from_cpu_1
);
software_interrupt!(
    /// Software interrupt line 2.
    FromCpu2,
    FromCpu2Irq,
    read_hp_cpu_int_from_cpu_2,
    store_set_hp_cpu_int_from_cpu_2,
    store_clear_hp_cpu_int_from_cpu_2,
    hp_cpu_int_from_cpu_2
);
software_interrupt!(
    /// Software interrupt line 3.
    FromCpu3,
    FromCpu3Irq,
    read_hp_cpu_int_from_cpu_3,
    store_set_hp_cpu_int_from_cpu_3,
    store_clear_hp_cpu_int_from_cpu_3,
    hp_cpu_int_from_cpu_3
);
