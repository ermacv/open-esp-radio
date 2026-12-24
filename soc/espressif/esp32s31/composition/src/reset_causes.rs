//! Boot-time raw reset-cause reporting alongside retained diagnostics.
use oer_soc_espressif_esp32s31_drivers_watchdog::HangReset;
pub use oer_soc_espressif_esp32s31_hal::peripherals::reset_cause::{HpcoreResetCause, ResetCause};
use oer_soc_espressif_esp32s31_hal::{
    peripherals::reset_cause::{ResetCauseRegisters, ResetCauses},
    system::platform::{BOOT_HART, Hart},
};
use oer_soc_espressif_family_platform_runtime::last::Before;

/// Consume the root's reset-cause owner once, report every hart, and retain the
/// value snapshot for HIL evidence. Output refusal is best effort.
pub fn read(registers: ResetCauseRegisters) -> ResetCauses {
    let causes = ResetCauses::read(registers);
    say(causes);
    causes
}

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

/// Report every hart's cause on the early console, best effort.
pub(crate) fn say(causes: ResetCauses) {
    let _reported = report(causes, |bytes| {
        oer_soc_espressif_esp32s31_hal::peripherals::usb_serial_jtag::early_text(bytes)
            .is_whole()
            .then_some(())
            .ok_or(())
    });
}
fn report<E>(causes: ResetCauses, mut emit: impl FnMut(&[u8]) -> Result<(), E>) -> Result<(), E> {
    for hart in Hart::ALL {
        oer_soc_espressif_family_platform_runtime::diagnostics::reset_cause(
            hart.get() as u32,
            causes.of(hart).code().get(),
            &mut emit,
        )?;
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::{Before, HangReset, ResetCauses, hang_reset};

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
    fn fake_reset_registers_report_every_hart_including_unknown_causes() {
        use oer_soc_espressif_esp32s31_hal::peripherals::reset_cause::{
            ResetCauseRegisters, ResetCauses,
        };
        // Fill the owned test bank: 0x7f keeps all six raw cause bits set.
        let mut words = vec![0x7f; 1024];
        let causes = ResetCauses::read(ResetCauseRegisters::host(&mut words).unwrap());
        let mut bytes = Vec::new();
        super::report(causes, |part| {
            bytes.extend_from_slice(part);
            Ok::<_, ()>(())
        })
        .unwrap();
        let output = String::from_utf8(bytes).unwrap();
        assert_eq!(
            output.lines().count(),
            oer_soc_espressif_esp32s31_hal::system::platform::Hart::ALL.len()
        );
        assert!(output.contains("hart=00000000 raw=0000003f"));
        assert!(output.contains("hart=00000001 raw=0000003f"));
        assert_eq!(super::report(causes, |_| Err(9)), Err(9));
    }
}
