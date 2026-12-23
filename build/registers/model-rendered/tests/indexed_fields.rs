//! `RAD_ENABLE` an indexed field of two harts.

#[expect(
    dead_code,
    unused_imports,
    clippy::upper_case_acronyms,
    reason = "a synthetic chip's rendering, of which a test uses a part"
)]
mod pac {
    include!(concat!(env!("OUT_DIR"), "/indexed_fields.rs"));
}
use pac::*;

fn indexed() {
    let mut memory = [0_u32; 0x40];
    let (mut task, _) = radio::radio0_host(&mut memory).unwrap();
    task.modify_config(|w| {
        w.set_hart_enable(oer_portable_values_bounded::Index::constant::<1>());
    });
    assert!(
        task.read_config()
            .hart_enable(oer_portable_values_bounded::Index::constant::<1>())
    );
    assert!(
        !task
            .read_config()
            .hart_enable(oer_portable_values_bounded::Index::constant::<0>())
    );
}

#[test]
fn indexed_fields_follow_the_block_prefix_rule() {
    indexed();
}

#[test]
fn an_indexed_bit_is_set_cleared_and_assigned_in_its_own_lane_alone() {
    use oer_portable_values_bounded::Index;
    let mut memory = [0_u32; 0x40];
    let (mut task, _) = radio::radio0_host(&mut memory).unwrap();
    task.modify_config(|w| {
        w.set_hart_enable(Index::constant::<0>())
            .set_hart_enable(Index::constant::<1>());
    });
    task.modify_config(|w| {
        w.clear_hart_enable(Index::constant::<1>());
    });
    let config = task.read_config();
    assert!(config.hart_enable(Index::constant::<0>()), "lane 0 is kept");
    assert!(
        !config.hart_enable(Index::constant::<1>()),
        "lane 1 is cleared"
    );
    task.modify_config(|w| {
        w.assign_hart_enable(Index::constant::<1>(), true)
            .assign_hart_enable(Index::constant::<0>(), false);
    });
    let config = task.read_config();
    assert!(!config.hart_enable(Index::constant::<0>()));
    assert!(config.hart_enable(Index::constant::<1>()));
}
