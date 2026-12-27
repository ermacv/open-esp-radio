//! The software interrupt lines (`ip/hp-sys`) as a program is given them: each hart's own as
//! the line its executor is woken by, the others as they are.

use oer_portable_machine_mmio::Placement;
use oer_portable_memory_placement::Right;
use oer_soc_espressif_esp32s31_pac::ownership::{
    SoftwareInterrupt0Peripherals, SoftwareInterrupt2Peripherals, SoftwareInterrupt3Peripherals,
};
use oer_soc_espressif_family_contracts_platform::{HartLine, SoftwareLine};

use crate::system::root::Cpu0Line;

pub use oer_soc_espressif_esp32s31_ip_hp_sys_block::software_interrupt::{
    FromCpu0, FromCpu0Irq, FromCpu1, FromCpu1Irq, FromCpu2, FromCpu2Irq, FromCpu3, FromCpu3Irq,
};

/// A line as the platform's contract has it: what a raise announces is in memory before it,
/// and what follows a lower is read behind it.
pub struct WakeLine<L>(pub(crate) L);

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

/// The lines a program is given and their interrupt parts, split from the root: hart 1's own
/// goes with what that hart is brought up with (`Hart1Parts`).
pub struct SoftwareInterrupts {
    pub line0: HartLine<WakeLine<FromCpu0>, Right<Cpu0Line>>,
    pub irq0: FromCpu0Irq,
    pub line2: FromCpu2,
    pub irq2: FromCpu2Irq,
    pub line3: FromCpu3,
    pub irq3: FromCpu3Irq,
}

impl SoftwareInterrupts {
    /// Split the root's software interrupt partitions; hart 1's own line goes with what
    /// that hart is brought up with.
    pub(crate) fn new(
        right: Right<Cpu0Line>,
        zero: SoftwareInterrupt0Peripherals,
        two: SoftwareInterrupt2Peripherals,
        three: SoftwareInterrupt3Peripherals,
    ) -> Self {
        let (line0, irq0) = FromCpu0::new(zero.from_cpu0);
        let (line2, irq2) = FromCpu2::new(two.from_cpu2);
        let (line3, irq3) = FromCpu3::new(three.from_cpu3);
        Self {
            line0: HartLine {
                line: WakeLine(line0),
                right,
            },
            irq0,
            line2,
            irq2,
            line3,
            irq3,
        }
    }
}
