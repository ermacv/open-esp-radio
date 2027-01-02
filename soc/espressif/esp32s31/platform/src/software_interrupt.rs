//! The software interrupt lines (`ip/hp-sys`) as a program is given them: each hart's own as
//! the line its executor is woken by, the others as they are.

use oer_portable_machine_mmio::Placement;
use oer_soc_espressif_family_contracts_platform::SoftwareLine;

pub use oer_soc_espressif_esp32s31_ip_hp_sys_block::software_interrupt::{
    FromCpu0, FromCpu0Irq, FromCpu1, FromCpu1Irq, FromCpu2, FromCpu2Irq, FromCpu3, FromCpu3Irq,
};

/// A line as the platform's contract has it: what a raise announces is in memory before it,
/// and what follows a lower is read behind it.
pub struct WakeLine<L>(L);

impl<L> WakeLine<L> {
    /// The line as the root splits it.
    pub const fn new(line: L) -> Self {
        Self(line)
    }
}

macro_rules! wakes {
    ($($line:ident),+) => {$(
        impl<P: Placement> SoftwareLine for WakeLine<$line<P>> {
            #[inline(always)]
            fn raise(&self) {
                self.0.raise_behind_memory();
            }

            #[inline(always)]
            fn lower(&self) {
                self.0.lower_before_memory();
            }
        }
    )+};
}

wakes!(FromCpu0, FromCpu1);
