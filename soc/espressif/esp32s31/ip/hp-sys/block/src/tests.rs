use super::*;
use std::{vec, vec::Vec};

#[test]
fn the_memories_are_switched_on_out_of_the_hardware_s_control_and_off_again() {
    let mut words: Vec<u32> = vec![0; instances::hp_sys::SIZE.div_ceil(4)];
    let part = hp_system::EccMemoryPower::host(&mut words).expect("memory holds the part");
    let mut memories = EccMemories::new(part);
    memories.power_down();
    assert_eq!(
        memories.0.read_ecc_mem_lp_ctrl().ecc_mem_lp_en(),
        EccMemLpEn::Off
    );
    memories.power_up();
    let word = memories.0.read_ecc_mem_lp_ctrl();
    assert!(word.ecc_mem_lp_en() == EccMemLpEn::On && word.ecc_mem_lp_force_ctrl());
    memories.power_down();
    let word = memories.0.read_ecc_mem_lp_ctrl();
    assert!(word.ecc_mem_lp_en() == EccMemLpEn::Off && word.ecc_mem_lp_force_ctrl());
}
