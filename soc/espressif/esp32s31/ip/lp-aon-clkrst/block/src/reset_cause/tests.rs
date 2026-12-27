//! The reset-cause words over host memory.

use std::{vec, vec::Vec};

use oer_soc_espressif_esp32s31_pac::instances;

use oer_portable_values_bounded::bits::U32;

use super::{HpcoreResetCause, ResetCause, ResetCauseRegisters, ResetCauses};
use oer_soc_espressif_esp32s31_pac::{BOOT_HART, Hart};

/// Host memory of `bytes` bytes, each word `fill`.
fn memory(bytes: usize, fill: u32) -> Vec<u32> {
    vec![fill; bytes.div_ceil(4)]
}

#[test]
fn reset_causes_decode_each_core_with_the_field_s_dictionary() {
    let mut words = memory(instances::lp_aon_clkrst::SIZE, 0b111);
    let causes = ResetCauses::read(
        ResetCauseRegisters::host(&mut words).expect("host memory holds the block"),
    );
    assert_eq!(
        causes.of(BOOT_HART),
        ResetCause::Named(HpcoreResetCause::CoreSw)
    );
    assert_eq!(
        causes.of(Hart::SECONDARIES[0].hart()),
        ResetCause::Named(HpcoreResetCause::CoreSw)
    );
    let mut words = memory(instances::lp_aon_clkrst::SIZE, u32::MAX);
    let causes = ResetCauses::read(
        ResetCauseRegisters::host(&mut words).expect("host memory holds the block"),
    );
    assert_eq!(
        causes.of(BOOT_HART),
        ResetCause::Other(U32::constant::<0x3f>())
    );
}

#[test]
fn every_code_round_trips_and_the_dictionary_names_nineteen() {
    let mut named = 0;
    for code in 0..=0x3f_u32 {
        let code = U32::<6>::new(code).expect("a six-bit code");
        let cause = ResetCause::of_code(code);
        assert_eq!(cause.code(), code);
        if let ResetCause::Named(_) = cause {
            named += 1;
        }
    }
    assert_eq!(named, 19);
}

#[test]
fn the_usb_uart_code_is_the_s31_s_not_the_c5_s() {
    // The ESP32-C5 gives the USB Serial/JTAG UART reset 0x15; the S31 0x17.
    assert_eq!(
        ResetCause::of_code(U32::constant::<0x15>()),
        ResetCause::Other(U32::constant::<0x15>())
    );
    assert_eq!(
        ResetCause::of_code(U32::constant::<0x17>()),
        ResetCause::Named(HpcoreResetCause::CoreUsbUart)
    );
}
