//! An unsampled write-one-to-clear discard of the startup status.

#[expect(
    dead_code,
    unused_imports,
    clippy::upper_case_acronyms,
    reason = "a synthetic chip's rendering, of which a test uses a part"
)]
mod pac {
    include!(concat!(env!("OUT_DIR"), "/unsampled_discard.rs"));
}
use oer_build_registers_model_rendered::{printed, println};
use pac::*;

fn discard() {
    for fill in [0, u32::MAX] {
        let mut memory = [fill; 128];
        {
            let (mut task, _) = radio::radio0_host(&mut memory).expect("host block");
            task.discard_startup();
            let status = task.read_status();
            assert!(status.done() && status.error());
        }
        let changed: Vec<_> = memory.into_iter().filter(|value| *value != fill).collect();
        if fill == 0 {
            assert_eq!(changed, [3]);
        } else {
            assert!(changed.is_empty(), "undeclared bits must survive");
        }
    }
    println!("discarded");
}

#[test]
fn unsampled_w1c_discard_uses_its_owner_and_preserves_undeclared_bits() {
    discard();
    assert_eq!(printed().trim(), "discarded");
}
