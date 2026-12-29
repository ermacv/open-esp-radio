//! The lines over host memory from HP_SYS's base: a raise stores one whole,
//! a lower stores zero, and each line reaches its own word alone.

use std::{vec, vec::Vec};

use oer_portable_machine_mmio::InterruptSource;
use oer_soc_espressif_esp32s31_pac::{hp_system, instances};

use super::{FromCpu0, FromCpu0Irq, FromCpu1Irq, FromCpu2Irq, FromCpu3, FromCpu3Irq};

fn memory(fill: u32) -> Vec<u32> {
    vec![fill; instances::hp_sys::SIZE / 4]
}

#[test]
fn a_raise_stores_one_and_a_lower_stores_zero_in_the_line_s_word_alone() {
    let mut words = memory(0xa5a5_a5a4);
    let before = words.clone();
    let line =
        FromCpu0::new(hp_system::FromCpu0::host(&mut words).expect("host memory holds the block"))
            .0;
    line.raise();
    assert!(line.raised());
    drop(line);
    let mut expected = before.clone();
    expected[hp_system::hp_cpu_int_from_cpu_0::OFFSET / 4] = 1;
    assert_eq!(words, expected);
    let line =
        FromCpu0::new(hp_system::FromCpu0::host(&mut words).expect("host memory holds the block"))
            .0;
    line.lower();
    assert!(!line.raised());
    drop(line);
    expected[hp_system::hp_cpu_int_from_cpu_0::OFFSET / 4] = 0;
    assert_eq!(words, expected);
}

#[test]
fn line_three_reaches_its_own_word() {
    let mut words = memory(0);
    FromCpu3::new(hp_system::FromCpu3::host(&mut words).expect("host memory holds the block"))
        .0
        .raise();
    let raised: Vec<usize> = (0..words.len())
        .filter(|index| words[*index] != 0)
        .collect();
    assert_eq!(raised, [hp_system::hp_cpu_int_from_cpu_3::OFFSET / 4]);
}

#[test]
fn each_interrupt_part_names_its_line_s_source() {
    assert_eq!(
        [
            FromCpu0Irq::SOURCE,
            FromCpu1Irq::SOURCE,
            FromCpu2Irq::SOURCE,
            FromCpu3Irq::SOURCE,
        ],
        [
            <hp_system::FromCpu0 as InterruptSource>::SOURCE,
            <hp_system::FromCpu1 as InterruptSource>::SOURCE,
            <hp_system::FromCpu2 as InterruptSource>::SOURCE,
            <hp_system::FromCpu3 as InterruptSource>::SOURCE,
        ]
    );
}

/// The line a hart is woken by fences on both sides: what a raise announces is in
/// memory before the store, and what a lower is followed by is read after it.
#[test]
fn a_line_raises_behind_its_fence_and_lowers_before_it() {
    use oer_portable_machine_mmio::{Block, Fence};
    use oer_portable_machine_model::{Unmarked, compare_runs};
    use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;

    let parted = compare_runs::<_, Unmarked>(
        || FromFacts,
        |log| {
            let part = hp_system::FromCpu0::new(Block::hooked_at(&*log, instances::HpSys));
            let (line, _) = FromCpu0::new(part);
            line.raise_behind_memory();
            line.lower_before_memory();
        },
        |log| {
            let line = hp_system::FromCpu0::new(Block::hooked_at(&*log, instances::HpSys));
            line.order(Fence::MemoryThenDevice);
            line.store_set_hp_cpu_int_from_cpu_0();
            line.read_hp_cpu_int_from_cpu_0();
            line.store_clear_hp_cpu_int_from_cpu_0();
            line.order(Fence::DeviceThenMemory);
        },
    );
    assert_eq!(parted, None);
}
