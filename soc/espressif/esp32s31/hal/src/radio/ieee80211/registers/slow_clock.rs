//! The MAC timer's update by the slow clock.

use super::{MacPlacement, WifiRadioRegisters};

/// The OS interface's slow-clock calibration, whole: the field's vendor
/// cut publishes its low eighteen bits, as `hal_timer_update_by_rtc` does.
/// It carries only a register value, not evidence that a clock was measured.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacRtcCalibration(u32);

impl MacRtcCalibration {
    pub const ZERO: Self = Self(0);

    /// The OS interface's number, which the field cuts.
    pub const fn from_osi_value(value: u32) -> Self {
        Self(value)
    }

    /// The OS interface's number.
    pub const fn value(self) -> u32 {
        self.0
    }
}

impl<M: MacPlacement, S> WifiRadioRegisters<M, S> {
    /// Start the MAC timer's update by the slow clock, of `calibration`: the last
    /// two edges of `hal_init`'s direct tail.
    ///
    /// SOURCE: complete pinned `libpp.a[hal_tsf.o]::hal_timer_update_by_rtc`.
    pub fn start_timer_update_by_slow_clock(&mut self, calibration: MacRtcCalibration) {
        let rtc = &mut self.power.rtc_timer_update;
        rtc.modify_rtc_timer_update_control(|w| {
            w.set_lp_clock_sync_enable();
        });
        rtc.modify_slow_clock_calibration(|w| {
            w.set_slow_clock_calibration_low_bits(calibration.value());
        });
    }
}

#[cfg(test)]
mod tests {
    use super::MacRtcCalibration;
    use crate::radio::ieee80211::registers::HostWords;

    #[test]
    fn the_calibration_s_low_eighteen_bits_are_published_and_its_word_s_others_kept() {
        for (fill, calibration, value) in [
            (0, 0x0001_2345, 0x1_2345),
            // The OS interface's bits above eighteen are the field's cut.
            (0, 0xfffc_0005, 0x5),
            (u32::MAX, 0x0004_0000, 0),
        ] {
            let mut memory = HostWords::filled(fill);
            let mut owners = memory.owners();
            owners
                .registers
                .start_timer_update_by_slow_clock(MacRtcCalibration::from_osi_value(calibration));
            let word = owners
                .registers
                .power
                .rtc_timer_update
                .read_slow_clock_calibration();
            assert_eq!(word.value().get(), value, "{calibration:#x}");
            assert_eq!(
                word.bits_18_31_opaque().get(),
                fill >> 18,
                "{calibration:#x}"
            );
        }
    }
}
