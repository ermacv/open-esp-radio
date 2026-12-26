//! Boot-time raw reset-cause reporting alongside retained diagnostics.
#[cfg(any(test, target_arch = "riscv32"))]
use oer_protocols_host_link_line::EarlyLine;
use oer_soc_espressif_esp32s31_drivers_watchdog::HangReset;
pub use oer_soc_espressif_esp32s31_hal::peripherals::reset_cause::{HpcoreResetCause, ResetCause};
#[cfg(any(test, target_arch = "riscv32"))]
use oer_soc_espressif_esp32s31_hal::system::platform::Hart;
use oer_soc_espressif_esp32s31_hal::{
    peripherals::reset_cause::ResetCauses, system::platform::BOOT_HART,
};
#[cfg(any(test, target_arch = "riscv32"))]
use oer_soc_espressif_family_platform_runtime::diagnostics;
use oer_soc_espressif_family_platform_runtime::last::Before;

/// What a hang of this start is ended by, from the `causes` of its reset and what came
/// `before` it.
///
/// A start asks for the narrow reset first, but one whose last start failed: by a hang, which
/// that reset ended, or by a fault that its record tells, where it had not called itself well.
/// That one has the wide reset alone. A failure that comes of the PMU's or the modem's state
/// outlives every narrower reset and comes again, and each start arms the watchdog anew long
/// before its second stage. Of a hang after a failure the place is lost. A start that came of
/// the wide reset or of the supply begins clean, whatever ended the last one, so its hang is
/// told by its place.
pub fn hang_reset(causes: ResetCauses, before: Before) -> HangReset {
    match (causes.of(BOOT_HART), before) {
        // The narrow reset came of a hang: nothing else asks for it.
        (ResetCause::Named(HpcoreResetCause::CoreRwdt), _) => HangReset::Rtc,
        (ResetCause::Named(HpcoreResetCause::SysRwdt | HpcoreResetCause::ChipPowerOn), _)
        | (_, Before::Other) => HangReset::SystemThenRtc,
        (_, Before::Failed) => HangReset::Rtc,
    }
}

/// Say every hart's cause by `early`, the program's first lines, best effort: a line that does
/// not go out is counted, and told by the next.
#[cfg(target_arch = "riscv32")]
pub(crate) fn say(causes: ResetCauses, early: &mut crate::early::Booting<'_>) {
    use oer_soc_espressif_family_contracts_platform::EarlyLog as _;
    let first = early.first(&line(causes, Hart::H0));
    let _reported = [first, early.line(&line(causes, Hart::H1))];
}

/// The line of `hart`'s cause among `causes`.
#[cfg(any(test, target_arch = "riscv32"))]
pub(crate) fn line(causes: ResetCauses, hart: Hart) -> EarlyLine {
    let number = if hart == Hart::H1 { 1 } else { 0 };
    diagnostics::reset_cause(number, causes.of(hart).code().get())
}

#[cfg(test)]
mod tests {
    use super::{Before, HangReset, Hart, ResetCauses, hang_reset};
    use oer_protocols_host_link_line::Bare;

    /// Both harts' causes as `code`, which lies above each word's lowest bit.
    fn causes(code: u32) -> ResetCauses {
        use oer_soc_espressif_esp32s31_hal::peripherals::reset_cause::ResetCauseRegisters;
        let mut words = vec![code << 1; 1024];
        ResetCauses::read(ResetCauseRegisters::host(&mut words).unwrap())
    }

    #[test]
    fn a_hang_after_a_hang_or_a_recorded_failure_has_the_wide_reset_unless_the_chip_is_clean() {
        // As a start after a hang's narrow reset reads it, after the watchdog's wide one, after
        // a power-on and after the software's.
        const HUNG: u32 = 0x09;
        const WIDE: u32 = 0x10;
        const POWER_ON: u32 = 0x01;
        const SOFTWARE: u32 = 0x03;
        let of = |code, before| hang_reset(causes(code), before);
        let wide = (0..0x40)
            .filter(|code| of(*code, Before::Other) == HangReset::Rtc)
            .collect::<Vec<_>>();
        assert_eq!(wide, [HUNG]);
        for code in [SOFTWARE, HUNG] {
            assert_eq!(of(code, Before::Failed), HangReset::Rtc);
        }
        // Whatever ended the last start, the chip is clean.
        for code in [WIDE, POWER_ON] {
            assert_eq!(of(code, Before::Failed), HangReset::SystemThenRtc);
        }
    }

    #[test]
    fn every_hart_s_cause_is_told_an_unknown_one_too() {
        for hart in Hart::ALL {
            let line = super::line(causes(0x3f), hart);
            let said = Bare::new(line.values()).unwrap().to_string();
            assert_eq!(said, format!("{} 0x3f", hart as u8));
        }
    }
}
