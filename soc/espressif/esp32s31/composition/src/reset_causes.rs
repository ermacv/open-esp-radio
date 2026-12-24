//! Boot-time raw reset-cause reporting alongside retained diagnostics.
use oer_soc_espressif_esp32s31_drivers_watchdog::HangReset;
pub use oer_soc_espressif_esp32s31_hal::peripherals::reset_cause::{HpcoreResetCause, ResetCause};
use oer_soc_espressif_esp32s31_hal::{
    peripherals::reset_cause::{ResetCauseRegisters, ResetCauses},
    system::platform::{BOOT_HART, Hart},
};
use oer_soc_espressif_family_platform_runtime::last::End;

/// Consume the root's reset-cause owner once, report every hart, and retain the
/// value snapshot for HIL evidence. Output refusal is best effort.
pub fn read(registers: ResetCauseRegisters) -> ResetCauses {
    let causes = ResetCauses::read(registers);
    say(causes);
    causes
}

/// What a hang of this start is ended by, from the `causes` of its reset and how the last
/// start ended.
///
/// A start asks for the narrow reset first, but one whose last start failed: by a hang, which
/// that reset ended, or by a fault that its record tells. That one has the wide reset alone. A
/// failure that comes of the PMU's or the modem's state outlives every narrower reset and
/// comes again, and each start arms the watchdog anew long before its second stage. Of a hang
/// after a failure the place is lost.
pub fn hang_reset<T>(causes: ResetCauses, last: &End<T>) -> HangReset {
    let hung = matches!(
        causes.of(BOOT_HART),
        ResetCause::Named(HpcoreResetCause::CoreRwdt)
    );
    match last {
        End::Panic(_)
        | End::Exception(_)
        | End::InvalidHart { .. }
        | End::Fault(_)
        | End::Refused(_)
        | End::Program(_) => HangReset::Rtc,
        // The bootstrap's own watchdog has the wide reset.
        End::Unrecorded | End::Bootstrap(_) | End::Restart => {
            if hung {
                HangReset::Rtc
            } else {
                HangReset::SystemThenRtc
            }
        }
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
    use super::{End, HangReset, ResetCauses, hang_reset};

    /// Both harts' causes as `code`, which lies above each word's lowest bit.
    fn causes(code: u32) -> ResetCauses {
        use oer_soc_espressif_esp32s31_hal::peripherals::reset_cause::ResetCauseRegisters;
        let mut words = vec![code << 1; 1024];
        ResetCauses::read(ResetCauseRegisters::host(&mut words).unwrap())
    }

    #[test]
    fn a_hang_after_a_hang_or_a_recorded_failure_has_the_wide_reset_and_any_other_the_narrow_first()
    {
        // As a start after the narrow reset and one after a power-on read it.
        const HUNG: u32 = 0x09;
        const POWER_ON: u32 = 0x01;
        let of = |code, last: &End<()>| hang_reset(causes(code), last);
        let wide = (0..0x40)
            .filter(|code| of(*code, &End::Unrecorded) == HangReset::Rtc)
            .collect::<Vec<_>>();
        assert_eq!(wide, [HUNG]);
        for failed in [End::Exception(()), End::InvalidHart { raw: 7 }] {
            assert_eq!(of(POWER_ON, &failed), HangReset::Rtc);
        }
        // A restart by the program's word is no failure, and neither is a record of none.
        for clean in [End::Restart, End::Unrecorded] {
            assert_eq!(of(POWER_ON, &clean), HangReset::SystemThenRtc);
        }
        // The program said that it restarts, and hung on the way.
        assert_eq!(of(HUNG, &End::Restart), HangReset::Rtc);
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
