//! Register-local AES operations over the generated parts, for any
//! placement: the owners call them, and host tests run them on memory.
#![forbid(unsafe_code)]

use oer_chips_esp32s31_pac::{aes, hp_sys_clkrst};
use oer_portable_bounded::Index;
use oer_portable_bounded::bits::U32;
use oer_portable_mmio::Placement;

use super::{BlockWords, KeyWords};

const WORDS: [Index<{ aes::text_in::COUNT }>; 4] = [
    Index::constant::<0>(),
    Index::constant::<1>(),
    Index::constant::<2>(),
    Index::constant::<3>(),
];
const KEY_WORDS: [Index<{ aes::key::COUNT }>; aes::key::COUNT] = [
    Index::constant::<0>(),
    Index::constant::<1>(),
    Index::constant::<2>(),
    Index::constant::<3>(),
    Index::constant::<4>(),
    Index::constant::<5>(),
    Index::constant::<6>(),
    Index::constant::<7>(),
];
const _: () = if aes::text_in::COUNT != 4 || aes::text_out::COUNT != 4 || aes::key::COUNT != 8 {
    panic!("AES block/key geometry");
};

pub(super) fn enable_clock<P: Placement>(clock: &mut hp_sys_clkrst::CryptoClock<P>) {
    clock.set_aes_bus_clock(oer_chips_esp32s31_pac::dictionaries::ClockGate::Enabled);
}
pub(super) fn disable_clock<P: Placement>(clock: &mut hp_sys_clkrst::CryptoClock<P>) {
    clock.set_aes_bus_clock(oer_chips_esp32s31_pac::dictionaries::ClockGate::Disabled);
}
pub(super) fn assert_reset<P: Placement>(clock: &mut hp_sys_clkrst::CryptoClock<P>) {
    clock.set_aes_module_reset(oer_chips_esp32s31_pac::dictionaries::Reset::Asserted);
}
pub(super) fn release_reset<P: Placement>(clock: &mut hp_sys_clkrst::CryptoClock<P>) {
    clock.set_aes_module_reset(oer_chips_esp32s31_pac::dictionaries::Reset::Released);
}
/// SOURCE: S31 aes_ll_reset_register: parent crypto and DS resets hold AES.
pub(super) fn release_parent_resets<P: Placement>(clock: &mut hp_sys_clkrst::CryptoClock<P>) {
    clock.modify_crypto_ctrl0(|w| {
        w.clear_reg_crypto_rst_en();
        w.clear_reg_crypto_ds_rst_en();
    });
}
pub(super) fn disable_interrupt<P: Placement>(program: &mut aes::AesProgram<P>) {
    program.modify_int_ena(|w| {
        w.clear_int_ena();
    });
}
pub(super) fn disable_dma<P: Placement>(program: &mut aes::AesProgram<P>) {
    program.modify_dma_enable(|w| {
        w.clear_dma_enable();
    });
}
pub(super) fn decrypt128<P: Placement>(program: &mut aes::AesProgram<P>) {
    program.modify_mode(|w| {
        w.set_mode(aes::mode::Mode::Decrypt128);
        w.set_use_hardware_key(aes::mode::UseHardwareKey::Software);
    });
}
pub(super) fn encrypt128<P: Placement>(program: &mut aes::AesProgram<P>) {
    program.modify_mode(|w| {
        w.set_mode(aes::mode::Mode::Encrypt128);
        w.set_use_hardware_key(aes::mode::UseHardwareKey::Software);
    });
}
pub(super) fn disable_pseudo_rounds<P: Placement>(program: &mut aes::AesProgram<P>) {
    program.modify_pseudo(|w| {
        w.clear_pseudo_en();
    });
}
pub(super) fn hold<P: Placement>(program: &mut aes::AesProgram<P>) {
    program.modify_free(|w| {
        w.clear_free();
    });
}
pub(super) fn write_key<P: Placement>(program: &mut aes::AesProgram<P>, words: &KeyWords) {
    for (index, word) in KEY_WORDS.into_iter().zip(words) {
        program.modify_key(index, |w| {
            w.set_data(*word);
        });
    }
}
pub(super) fn write_block<P: Placement>(program: &mut aes::AesProgram<P>, words: &BlockWords) {
    for (index, word) in WORDS.into_iter().zip(words) {
        program.modify_text_in(index, |w| {
            w.set_data(*word);
        });
    }
}
pub(super) fn start<P: Placement>(program: &mut aes::AesProgram<P>) {
    program.trigger_trigger_trigger();
}
pub(super) fn state<P: Placement>(program: &aes::AesProgram<P>) -> U32<2> {
    program.read_state().state()
}
pub(super) fn read_block<P: Placement>(program: &aes::AesProgram<P>) -> BlockWords {
    WORDS.map(|index| program.read_text_out(index).data())
}
