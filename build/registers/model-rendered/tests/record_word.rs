//! `RADIO1.RAD_EVENTS` a record word.

#[expect(
    dead_code,
    unused_imports,
    clippy::upper_case_acronyms,
    reason = "a synthetic chip's rendering, of which a test uses a part"
)]
mod pac {
    include!(concat!(env!("OUT_DIR"), "/record_word.rs"));
}
use oer_build_registers_model_rendered::{printed, println};
use pac::*;

fn record() {
    let mut memory = [0_u32; 0x40];
    memory[0x0c / 4] = 0xfedc_ba98;
    let before = memory;
    {
        let owner = radio::SecondEvents::host(&mut memory).expect("memory holds the block");
        let copy = owner;
        let whole: u32 = owner.read_events().record_word();
        println!("{whole:08x} {:08x}", copy.read_events().record_word());
    }
    assert_eq!(memory, before);
}

#[test]
fn a_record_word_is_the_read_value_whole_with_its_unknown_bits() {
    record();
    assert_eq!(printed().trim(), "fedcba98 fedcba98");
}
