//! The software interrupt lines as the root gives them to a program.

use oer_portable_memory_placement::Right;
use oer_soc_espressif_esp32s31_pac::ownership::{
    SoftwareInterrupt0Peripherals, SoftwareInterrupt2Peripherals, SoftwareInterrupt3Peripherals,
};
use oer_soc_espressif_family_contracts_platform::HartLine;

use oer_soc_espressif_esp32s31_platform::rights::Cpu0Line;
use oer_soc_espressif_esp32s31_platform::software_interrupt::{
    FromCpu0, FromCpu0Irq, FromCpu2, FromCpu2Irq, FromCpu3, FromCpu3Irq, WakeLine,
};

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
                line: WakeLine::new(line0),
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
