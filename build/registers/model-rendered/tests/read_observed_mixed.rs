//! `RAD_VAGUE` read-observed beside a plain field.

#[expect(
    dead_code,
    unused_imports,
    clippy::upper_case_acronyms,
    reason = "a synthetic chip's rendering, of which a test uses a part"
)]
mod pac {
    include!(concat!(env!("OUT_DIR"), "/read_observed_mixed.rs"));
}
use oer_build_registers_model_rendered::{printed, println};
use pac::*;

fn observe() {
    for fill in [0, 0x55555555, u32::MAX] {
        let mut memory = [fill; 128];
        {
            let (task, _) = radio::radio0_host(&mut memory).expect("host");
            assert_eq!(task.read_vague().vague().get(), fill & 15);
        }
        assert_eq!(memory, [fill; 128]);
    }
    println!("observed");
}

#[test]
fn an_observed_word_is_read_and_left_as_it_was() {
    observe();
    assert_eq!(printed().trim(), "observed");
}
