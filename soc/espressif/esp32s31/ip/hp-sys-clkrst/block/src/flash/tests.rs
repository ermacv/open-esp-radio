//! The word over host memory from the block's base.

use super::*;
use oer_portable_machine_mmio::Host;
use oer_soc_espressif_esp32s31_pac::instances;
use std::{vec, vec::Vec};

fn words(fill: u32) -> Vec<u32> {
    vec![fill; instances::hp_sys_clkrst::SIZE / 4]
}

fn device(words: &mut [u32]) -> FlashControllerClock<Host<'_>> {
    FlashControllerClock::new(HpSysClkrstFlashClock::host(words).expect("host memory holds it"))
}

#[test]
fn the_flash_clock_reads_back_each_field_from_its_own_place() {
    let mut memory = words(0);
    let mut word = device(&mut memory);
    let uneven = [
        FlashClock {
            system: ClockGate::Enabled,
            pll: ClockGate::Disabled,
            core: ClockGate::Disabled,
            source: FlashClockSource::Cpll,
            divider: Divider::by::<4>(),
        },
        FlashClock {
            system: ClockGate::Disabled,
            pll: ClockGate::Enabled,
            core: ClockGate::Disabled,
            source: FlashClockSource::Bbpll,
            divider: Divider::by::<1>(),
        },
        FlashClock {
            system: ClockGate::Disabled,
            pll: ClockGate::Disabled,
            core: ClockGate::Enabled,
            source: FlashClockSource::Xtal,
            divider: Divider::by::<10>(),
        },
    ];
    for clock in uneven {
        word.set(clock);
        assert_eq!(word.read(), Some(clock));
    }
}

#[test]
fn the_flash_controller_s_resets_move_together_and_keep_its_clock() {
    let mut memory = words(0);
    let mut word = device(&mut memory);
    let clock = FlashClock {
        system: ClockGate::Enabled,
        pll: ClockGate::Enabled,
        core: ClockGate::Enabled,
        source: FlashClockSource::Bbpll,
        divider: Divider::by::<4>(),
    };
    word.set(clock);
    for reset in [Reset::Asserted, Reset::Released] {
        word.reset_controller(reset);
        drop(word);
        let view = HpSysClkrstFlashClock::host(&mut memory).expect("host memory holds it");
        let flash = view.read_flash_ctrl0();
        assert_eq!(flash.reg_flash_axi_rst_en(), reset);
        assert_eq!(flash.reg_flash_apb_rst_en(), reset);
        drop(view);
        word = device(&mut memory);
        assert_eq!(word.read(), Some(clock), "the clock's fields are kept");
        assert_eq!(
            word.resets(),
            FlashControllerResets {
                axi: ResetLine {
                    state: reset,
                    held_out: false,
                },
                apb: ResetLine {
                    state: reset,
                    held_out: false,
                },
            }
        );
    }
}

#[test]
fn each_flash_reset_line_is_read_from_its_own_fields() {
    // Each line's state and hold-out apart from the other's: one asserted
    // and held out, the other released and free, and then the reverse.
    for (axi, apb) in [
        (
            ResetLine {
                state: Reset::Asserted,
                held_out: true,
            },
            ResetLine {
                state: Reset::Released,
                held_out: false,
            },
        ),
        (
            ResetLine {
                state: Reset::Released,
                held_out: false,
            },
            ResetLine {
                state: Reset::Asserted,
                held_out: true,
            },
        ),
        (
            ResetLine {
                state: Reset::Asserted,
                held_out: false,
            },
            ResetLine {
                state: Reset::Released,
                held_out: true,
            },
        ),
    ] {
        let mut memory = words(0);
        let mut view = HpSysClkrstFlashClock::host(&mut memory).expect("host memory holds it");
        view.modify_flash_ctrl0(|w| {
            w.set_reg_flash_axi_rst_en(axi.state)
                .set_reg_flash_apb_rst_en(apb.state)
                .assign_reg_flash_axi_force_norst(axi.held_out)
                .assign_reg_flash_apb_force_norst(apb.held_out);
        });
        drop(view);
        let word = device(&mut memory);
        assert_eq!(word.resets(), FlashControllerResets { axi, apb });
    }
}

/// Code 3 is no source by the vendor's table.
#[test]
fn a_clock_of_no_source_is_none() {
    let mut memory = words(u32::MAX);
    assert_eq!(device(&mut memory).read(), None);
}
