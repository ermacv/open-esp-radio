//! The voltage's loop, stopped for the time of the sleeps: it would walk its code while the sleep's
//! own word supplies the harts.

use oer_soc_espressif_esp32s31_composition::start::Timer;
use oer_soc_espressif_esp32s31_drivers_automatic_voltage::{
    self as automatic_voltage, AutomaticVoltage, Devices, LoopDistance,
};
use oer_soc_espressif_esp32s31_hal::system::{boot::BOOT_BUDGET, root::CoreVoltageParts};
use oer_soc_espressif_family_boot::wait::BootDeadline;

use crate::image::VoltageShare;

/// The loop's parts and its share of the clocks.
pub struct Voltage {
    pub parts: CoreVoltageParts,
    pub share: VoltageShare,
}

impl Voltage {
    /// The loop stopped, where one runs.
    pub fn stop(&mut self) {
        let CoreVoltageParts {
            supply,
            monitor,
            clock,
            ..
        } = &mut self.parts;
        drop(AutomaticVoltage::handed_over(
            Devices {
                supply,
                monitor,
                clock,
            },
            &mut self.share,
        ));
    }

    /// It is started again, on a chip that carries its calibration. One that does not start stays
    /// stopped: the harts have the fixed code then.
    pub fn start(&mut self, timer: &Timer<'_>) {
        let deadline = BootDeadline::start(timer, BOOT_BUDGET);
        let CoreVoltageParts {
            supply,
            monitor,
            clock,
            fuses,
        } = &mut self.parts;
        let Some(distance) = fuses.code_distance() else {
            return;
        };
        let started = automatic_voltage::start(
            Devices {
                supply,
                monitor,
                clock,
            },
            &mut self.share,
            LoopDistance::of(distance),
            automatic_voltage::WAITS,
            &deadline,
        );
        if let Ok(running) = started {
            running.hand_off();
        }
    }
}
