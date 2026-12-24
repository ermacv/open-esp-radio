//! The atoms over host memory: each writes its own fields and reads them
//! back from their own places.

use std::{vec, vec::Vec};

use super::*;

fn words(fill: u32) -> Vec<u32> {
    vec![fill; instances::hp_sys_clkrst::SIZE / 4]
}

fn device(words: &mut [u32]) -> BootClocks<oer_portable_machine_mmio::Host<'_>> {
    BootClocks::new(HpSysClkrstBootClock::host(words).expect("host memory holds it"))
}

#[test]
fn a_staged_root_and_dividers_read_back_each_from_its_own_field() {
    let mut memory = words(0);
    let mut clocks = device(&mut memory);
    let dividers = BusDividers {
        cpu: 3,
        mem: MemDivider::Half,
        sys: 5,
        apb: 7,
    };
    for root in [
        CpuRoot::Cpll,
        CpuRoot::RcFast,
        CpuRoot::PllF240m,
        CpuRoot::Xtal,
    ] {
        clocks.stage(root, dividers);
        assert_eq!(clocks.root(), root);
        assert_eq!(clocks.dividers(), dividers);
    }
    clocks.stage(RESET_ROOT, RESET_DIVIDERS);
    assert_eq!(clocks.dividers(), RESET_DIVIDERS);
    assert_eq!(
        clocks.cpu_divider(),
        CpuDivider {
            integer: 0,
            fractional: false,
        }
    );
}

#[test]
fn a_stage_clears_the_fractional_parts_a_cpu_divider_reports() {
    let mut memory = words(u32::MAX);
    let mut clocks = device(&mut memory);
    assert!(clocks.cpu_divider().fractional);
    clocks.stage(CpuRoot::Cpll, BusDividers::default());
    assert!(!clocks.cpu_divider().fractional);
    let view = HpSysClkrstBootClock::host(&mut memory).expect("host memory holds it");
    assert_eq!(
        view.read_sys_freq_ctrl0().reg_sys_clk_div_numerator().get(),
        0
    );
    assert_eq!(
        view.read_apb_freq_ctrl0()
            .reg_apb_clk_div_denominator()
            .get(),
        0
    );
}

#[test]
fn the_flash_clock_reads_back_each_field_from_its_own_place() {
    let mut memory = words(0);
    let mut clocks = device(&mut memory);
    let uneven = [
        FlashClock {
            system: ClockGate::Enabled,
            pll: ClockGate::Disabled,
            core: ClockGate::Disabled,
            source: U32::constant::<2>(),
            divider: 3,
        },
        FlashClock {
            system: ClockGate::Disabled,
            pll: ClockGate::Enabled,
            core: ClockGate::Disabled,
            source: U32::constant::<1>(),
            divider: 0,
        },
        FlashClock {
            system: ClockGate::Disabled,
            pll: ClockGate::Disabled,
            core: ClockGate::Enabled,
            source: U32::constant::<0>(),
            divider: 9,
        },
    ];
    for clock in uneven {
        clocks.set_flash_clock(clock);
        assert_eq!(clocks.flash_clock(), clock);
    }
}

#[test]
fn the_psram_controller_s_resets_move_together_and_its_clocks_open() {
    let mut memory = words(0);
    let mut clocks = device(&mut memory);
    clocks.reset_psram_controller(Reset::Asserted);
    clocks.open_psram_bus_clock();
    clocks.select_psram_memory_pll();
    clocks.open_psram_function_clock();
    clocks.set_memory_pll_references(ReferenceDividers {
        reference_25m: ReferenceDivider::from_code(19),
        reference_50m: ReferenceDivider::from_code(9),
    });
    drop(clocks);
    let view = HpSysClkrstBootClock::host(&mut memory).expect("host memory holds it");
    let psram = view.read_psram_ctrl0();
    assert_eq!(psram.reg_psram_axi_rst_en(), Reset::Asserted);
    assert_eq!(psram.reg_psram_apb_rst_en(), Reset::Asserted);
    assert_eq!(psram.reg_psram_sys_clk_en(), ClockGate::Enabled);
    assert_eq!(psram.reg_psram_pll_clk_en(), ClockGate::Enabled);
    assert_eq!(psram.reg_psram_core_clk_en(), ClockGate::Enabled);
    assert_eq!(psram.reg_psram_clk_src_sel(), PSRAM_MEMORY_PLL_SOURCE);
    assert_eq!(view.read_ref_25m_ctrl0().reg_ref_25m_clk_div_num(), 19);
    assert_eq!(view.read_ref_50m_ctrl0().reg_ref_50m_clk_div_num(), 9);
    assert_eq!(
        view.read_ref_500m_ctrl0().reg_ref_500m_sel(),
        RegRef500mSel::Mpll
    );
    drop(view);
    let mut clocks = device(&mut memory);
    clocks.reset_psram_controller(Reset::Released);
    drop(clocks);
    let view = HpSysClkrstBootClock::host(&mut memory).expect("host memory holds it");
    let psram = view.read_psram_ctrl0();
    assert_eq!(psram.reg_psram_axi_rst_en(), Reset::Released);
    assert_eq!(psram.reg_psram_apb_rst_en(), Reset::Released);
}

#[test]
fn the_flash_controller_s_resets_move_together_and_keep_its_clock() {
    let mut memory = words(0);
    let mut clocks = device(&mut memory);
    let clock = FlashClock {
        system: ClockGate::Enabled,
        pll: ClockGate::Enabled,
        core: ClockGate::Enabled,
        source: U32::constant::<1>(),
        divider: 3,
    };
    clocks.set_flash_clock(clock);
    for reset in [Reset::Asserted, Reset::Released] {
        clocks.reset_flash_controller(reset);
        drop(clocks);
        let view = HpSysClkrstBootClock::host(&mut memory).expect("host memory holds it");
        let flash = view.read_flash_ctrl0();
        assert_eq!(flash.reg_flash_axi_rst_en(), reset);
        assert_eq!(flash.reg_flash_apb_rst_en(), reset);
        assert_eq!(
            view.read_psram_ctrl0().reg_psram_axi_rst_en(),
            Reset::Released
        );
        drop(view);
        clocks = device(&mut memory);
        assert_eq!(clocks.flash_clock(), clock, "the clock's fields are kept");
        assert_eq!(
            clocks.flash_controller_resets(),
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
        let mut view = HpSysClkrstBootClock::host(&mut memory).expect("host memory holds it");
        view.modify_flash_ctrl0(|w| {
            w.set_reg_flash_axi_rst_en(axi.state)
                .set_reg_flash_apb_rst_en(apb.state)
                .assign_reg_flash_axi_force_norst(axi.held_out)
                .assign_reg_flash_apb_force_norst(apb.held_out);
        });
        drop(view);
        let clocks = device(&mut memory);
        assert_eq!(
            clocks.flash_controller_resets(),
            FlashControllerResets { axi, apb }
        );
    }
}

#[test]
fn a_calibration_s_stop_bit_is_cleared_to_start_and_set_to_stop() {
    let mut memory = words(0);
    let mut clocks = device(&mut memory);
    clocks.stop_cpll_calibration();
    assert!(!clocks.cpll_calibrated());
    clocks.start_cpll_calibration();
    drop(clocks);
    let view = HpSysClkrstBootClock::host(&mut memory).expect("host memory holds it");
    assert!(!view.read_ana_pll_ctrl0().reg_cpu_pll_cal_stop());
    drop(view);
    let mut clocks = device(&mut memory);
    clocks.stop_cpll_calibration();
    drop(clocks);
    let view = HpSysClkrstBootClock::host(&mut memory).expect("host memory holds it");
    assert!(view.read_ana_pll_ctrl0().reg_cpu_pll_cal_stop());
}

#[test]
fn an_update_is_refused_while_one_runs_and_started_when_none_does() {
    let mut memory = words(0);
    let mut clocks = device(&mut memory);
    assert!(!clocks.update_pending());
    assert_eq!(clocks.start_update(), Ok(()));
    // Host memory keeps the bit the start wrote: the update reads running.
    assert!(clocks.update_pending());
    assert!(clocks.start_update().is_err());
}

mod calibration {
    use oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::{
        HpSysClkrstTimg0Calibration, timergrp0_tgrt_ctrl0::RegTimergrp0TgrtClkSrcSel,
    };
    use std::vec;

    use crate::CalibrationClock;

    /// The target word's two fields: the source, the divider.
    fn fields(words: &mut [u32]) -> (Option<RegTimergrp0TgrtClkSrcSel>, u16) {
        let word = HpSysClkrstTimg0Calibration::host(words)
            .expect("the words")
            .read_timergrp0_tgrt_ctrl0();
        (
            word.reg_timergrp0_tgrt_clk_src_sel_variant(),
            word.reg_timergrp0_tgrt_clk_div_num(),
        )
    }

    #[test]
    fn the_selection_names_rc_slow_undivided_and_its_end_leaves_it_so() {
        let mut words =
            vec![u32::MAX; oer_soc_espressif_esp32s31_pac::instances::hp_sys_clkrst::SIZE / 4];
        {
            let mut clock = CalibrationClock::new(
                HpSysClkrstTimg0Calibration::host(&mut words).expect("the words"),
            );
            let held = clock.select_rc_slow().during(|| 7);
            assert_eq!(held, 7);
        }
        assert_eq!(
            fields(&mut words),
            (Some(RegTimergrp0TgrtClkSrcSel::RcSlow), 0)
        );
    }
}

#[test]
fn both_clocks_of_the_bus_monitor_open_beside_what_else_the_word_holds() {
    use oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::HpSysClkrstBusMonitor;
    for (fill, kept) in [(0, false), (u32::MAX, true)] {
        let mut memory = words(fill);
        BusMonitorClock::new(HpSysClkrstBusMonitor::host(&mut memory).expect("the word")).open();
        let word = HpSysClkrstBusMonitor::host(&mut memory)
            .expect("the word")
            .read_busmon_ctrl0();
        assert!(word.reg_busmon_core0_clk_en() && word.reg_busmon_core1_clk_en());
        assert_eq!(word.reg_busmon_core0_rst_en(), kept);
        assert_eq!(word.reg_busmon_core1_clk_force_on(), kept);
    }
}
