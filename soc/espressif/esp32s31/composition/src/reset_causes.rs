//! Boot-time raw reset-cause reporting alongside retained diagnostics.
pub use oer_soc_espressif_esp32s31_hal::peripherals::reset_cause::{HpcoreResetCause, ResetCause};
use oer_soc_espressif_esp32s31_hal::{
    peripherals::reset_cause::{ResetCauseRegisters, ResetCauses},
    system::platform::Hart,
};

/// Consume the root's reset-cause owner once, report every hart, and retain the
/// value snapshot for HIL evidence. Output refusal is best effort.
pub fn read(registers: ResetCauseRegisters) -> ResetCauses {
    let causes = ResetCauses::read(registers);
    say(causes);
    causes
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
