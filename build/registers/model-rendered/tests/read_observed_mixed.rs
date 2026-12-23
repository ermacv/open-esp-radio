//! `RAD_VAGUE` read-observed beside a plain field, published by an exact zero.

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
            let (mut task, _) = radio::radio0_host(&mut memory).expect("host");
            assert_eq!(task.read_vague().vague().get(), fill & 15);
            task.publish_observed_zero();
            assert_eq!(task.read_vague().vague().get(), 0);
        }
        for (index, word) in memory.into_iter().enumerate() {
            assert_eq!(
                word,
                if index == radio::vague::OFFSET / 4 {
                    0
                } else {
                    fill
                }
            );
        }
    }
    println!("observed");
}

#[test]
fn observed_reads_and_exact_zero_publication_have_no_generic_writer() {
    observe();
    assert_eq!(printed().trim(), "observed");
}
