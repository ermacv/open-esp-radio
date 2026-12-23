//! A fixed image of a hardware-updated configuration word with a trigger.

#[expect(
    dead_code,
    unused_imports,
    clippy::upper_case_acronyms,
    reason = "a synthetic chip's rendering, of which a test uses a part"
)]
mod pac {
    include!(concat!(env!("OUT_DIR"), "/fixed_hardware_updated.rs"));
}
use oer_build_registers_model_rendered::{printed, println};
use pac::*;

fn configure() {
    for fill in [0, u32::MAX] {
        let mut memory = [fill; 128];
        {
            let (mut task, _) = radio::radio0_host(&mut memory).expect("host block");
            task.configure_hw();
            let value = task.read_hw();
            assert!(value.cfg());
            assert!(!value.stat());
        }
        // The synthetic trigger is asserted even from a zero image;
        // hardware-updated STAT is replaced and other bits survive.
        assert_eq!(memory[radio::hw::OFFSET / 4], (fill & !2) | 5);
    }
    println!("configured");
}

#[test]
fn a_fixed_hardware_updated_configuration_preserves_undeclared_bits_and_pulses_its_trigger() {
    configure();
    assert_eq!(printed().trim(), "configured");
}
