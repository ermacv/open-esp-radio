//! `RAD_CONFIG` with a window and the policy's narrowings.

#[expect(
    dead_code,
    unused_imports,
    clippy::upper_case_acronyms,
    reason = "a synthetic chip's rendering, of which a test uses a part"
)]
mod pac {
    include!(concat!(env!("OUT_DIR"), "/window_and_narrowings.rs"));
}
use oer_build_registers_model_rendered::{print, printed, println};
use pac::*;

/// The variant's rendering.
const RENDERED: &str = include_str!(concat!(env!("OUT_DIR"), "/window_and_narrowings.rs"));

fn narrow() {
    let mut memory = [0_u32; 128];
    {
        let (mut task, _) = radio::radio0_host(&mut memory).expect("host block");
        task.modify_config(|w| {
            w.set_window_window(0xffff_ffff_0000_f400)
                .set_trim_of_byte(0xfa);
        });
    }
    println!("{:x}", memory[0] & 0xf00e);
    for trim in [-1_i8, 3, 4, -4, i8::MIN, i8::MAX] {
        {
            let (mut task, _) = radio::radio0_host(&mut memory).expect("host block");
            task.modify_config(|w| {
                w.set_trim_saturated(trim);
            });
        }
        print!("{:x} ", (memory[0] >> 1) & 7);
    }
}

#[test]
fn a_window_and_the_policy_s_narrowings_are_setters_of_their_field_alone() {
    let rust = RENDERED;
    assert!(
        rust.contains("pub fn set_window_window(&mut self, value: u64) -> &mut Self {"),
        "{rust}"
    );
    assert!(
        rust.contains("pub fn set_trim_of_byte(&mut self, value: u8) -> &mut Self {"),
        "{rust}"
    );
    assert!(
        rust.contains("pub fn set_trim_saturated(&mut self, value: i8) -> &mut Self {"),
        "{rust}"
    );
    assert!(rust.contains("/// SOURCE: SRC_DRIVER."), "{rust}");
    // A field with neither has none.
    assert!(!rust.contains("set_trim_window"), "{rust}");
    narrow();
    // Bits 13:10 of the quantity (0xd) and bits 3:1 of the byte (0b101);
    // then the trim clamped to ±3 in three bits: -1, 3, 3, -3, -3, 3.
    assert_eq!(printed().trim(), "d00a\n7 3 3 5 5 3");
}
