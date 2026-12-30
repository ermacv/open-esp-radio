//! Two indexed fields of two harts with named values: one names each value, one a few.

#[expect(
    dead_code,
    unused_imports,
    clippy::upper_case_acronyms,
    reason = "a synthetic chip's rendering, of which a test uses a part"
)]
mod pac {
    include!(concat!(env!("OUT_DIR"), "/indexed_values.rs"));
}
use oer_portable_values_bounded::{Index, bits::U32};
use pac::{
    radio,
    radio::config::{HartEnable, HartStall},
};

const FIRST: Index<2> = Index::constant::<0>();
const SECOND: Index<2> = Index::constant::<1>();

/// One type serves both lanes, and each lane keeps the other's value.
#[test]
fn a_family_whose_every_value_is_named_reads_and_writes_names() {
    let mut memory = [0_u32; 0x40];
    let (mut task, _) = radio::radio0_host(&mut memory).unwrap();
    task.modify_config(|w| {
        w.set_hart_enable(SECOND, HartEnable::On);
    });
    let config = task.read_config();
    assert_eq!(config.hart_enable(FIRST), HartEnable::Off);
    assert_eq!(config.hart_enable(SECOND), HartEnable::On);
    task.modify_config(|w| {
        w.set_hart_enable(FIRST, HartEnable::On)
            .set_hart_enable(SECOND, HartEnable::Off);
    });
    let config = task.read_config();
    assert_eq!(config.hart_enable(FIRST), HartEnable::On);
    assert_eq!(config.hart_enable(SECOND), HartEnable::Off);
}

/// A name is one of the numbers that the writer takes, and a number without a name reads as none.
#[test]
fn a_family_of_a_few_named_values_takes_a_name_and_any_number() {
    let mut memory = [0_u32; 0x40];
    let (mut task, _) = radio::radio0_host(&mut memory).unwrap();
    task.modify_config(|w| {
        w.set_hart_stall(FIRST, HartStall::Stall.into())
            .set_hart_stall(SECOND, HartStall::Run.into());
    });
    let config = task.read_config();
    assert_eq!(config.hart_stall_variant(FIRST), Some(HartStall::Stall));
    assert_eq!(config.hart_stall_variant(SECOND), Some(HartStall::Run));
    task.modify_config(|w| {
        w.set_hart_stall(SECOND, U32::constant::<3>());
    });
    let config = task.read_config();
    assert_eq!(config.hart_stall(SECOND).get(), 3);
    assert_eq!(config.hart_stall_variant(SECOND), None);
    assert_eq!(config.hart_stall_variant(FIRST), Some(HartStall::Stall));
}
