//! The counter's `STEP` one field a hart, on 3 harts.

#[expect(
    dead_code,
    unused_imports,
    clippy::upper_case_acronyms,
    reason = "a synthetic chip's rendering, of which a test uses a part"
)]
mod pac {
    include!(concat!(env!("OUT_DIR"), "/symbolic_harts_3.rs"));
}
use pac::*;

fn preserve() {
    let mut words = [u32::MAX; 4];
    let mut mode = counter::Mode::host(&mut words).unwrap();
    for hart in Hart::ALL {
        mode.modify_mode(|w| {
            w.set_step(
                hart.index(),
                oer_portable_values_bounded::bits::U32::constant::<0>(),
            );
        });
        let r = mode.read_mode();
        for peer in Hart::ALL {
            assert_eq!(
                r.step(peer.index()).get(),
                if peer.get() <= hart.get() { 0 } else { 15 }
            );
        }
    }
    drop(mode);
    assert_eq!(
        words[2] >> (4 * HARTS),
        u32::MAX >> (4 * HARTS),
        "unassigned bits kept"
    );
}

#[test]
fn symbolic_hart_fields_preserve_every_other_lane_for_n_one_and_three() {
    preserve();
}
