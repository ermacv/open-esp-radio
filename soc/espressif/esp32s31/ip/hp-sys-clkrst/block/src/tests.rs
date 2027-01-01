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
        cpu: Divider::by::<4>(),
        mem: MemDivider::Half,
        sys: Divider::by::<6>(),
        apb: Divider::by::<8>(),
    };
    for root in [
        CpuRoot::Cpll,
        CpuRoot::RcFast,
        CpuRoot::PllF240m,
        CpuRoot::Xtal,
    ] {
        clocks.stage(root, dividers);
        assert_eq!(clocks.root(), root);
        assert_eq!(clocks.dividers(), Some(dividers));
    }
    clocks.stage(RESET_ROOT, RESET_DIVIDERS);
    assert_eq!(clocks.dividers(), Some(RESET_DIVIDERS));
}

#[test]
fn a_divider_with_a_fractional_part_is_none_and_a_stage_clears_it() {
    let mut memory = words(u32::MAX);
    let mut clocks = device(&mut memory);
    assert_eq!(clocks.dividers(), None);
    clocks.stage(CpuRoot::Cpll, BusDividers::default());
    assert_eq!(clocks.dividers(), Some(BusDividers::default()));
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
fn the_memory_pll_s_references_are_divided_and_fed_from_it() {
    let mut memory = words(0);
    device(&mut memory).set_memory_pll_references(ReferenceDividers {
        reference_25m: Divider::by::<20>(),
        reference_50m: Divider::by::<10>(),
    });
    let view = HpSysClkrstBootClock::host(&mut memory).expect("host memory holds it");
    assert_eq!(view.read_ref_25m_ctrl0().reg_ref_25m_clk_div_num(), 19);
    assert_eq!(view.read_ref_50m_ctrl0().reg_ref_50m_clk_div_num(), 9);
    assert_eq!(
        view.read_ref_500m_ctrl0().reg_ref_500m_sel(),
        RegRef500mSel::Mpll
    );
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
    use oer_soc_espressif_esp32s31_pac::{
        dictionaries::{ClockGate, Reset},
        hp_sys_clkrst::HpSysClkrstBusMonitor,
    };
    for (fill, kept) in [(0, false), (u32::MAX, true)] {
        let mut memory = words(fill);
        BusMonitorClock::new(HpSysClkrstBusMonitor::host(&mut memory).expect("the word")).open();
        let word = HpSysClkrstBusMonitor::host(&mut memory)
            .expect("the word")
            .read_busmon_ctrl0();
        assert_eq!(
            [
                word.reg_busmon_core0_clk_en(),
                word.reg_busmon_core1_clk_en()
            ],
            [ClockGate::Enabled; 2]
        );
        assert_eq!(word.reg_busmon_core0_rst_en() == Reset::Asserted, kept);
        assert_eq!(word.reg_busmon_core1_clk_force_on(), kept);
        let mut clock =
            BusMonitorClock::new(HpSysClkrstBusMonitor::host(&mut memory).expect("the word"));
        assert_eq!(clock.are_open(), [true; 2]);
        clock.close();
        assert_eq!(clock.are_open(), [false; 2]);
        let word = HpSysClkrstBusMonitor::host(&mut memory)
            .expect("the word")
            .read_busmon_ctrl0();
        assert_eq!(word.reg_busmon_core0_rst_en() == Reset::Asserted, kept);
        assert_eq!(word.reg_busmon_core1_clk_force_on(), kept);
    }
}

/// The power-on reset's four rates from the crystal, as the vendor's text has them.
#[test]
fn the_reset_s_dividers_give_the_crystal_s_rates() {
    use oer_portable_values_counter::Hertz;
    assert_eq!(
        rates(Hertz::constant::<40_000_000>(), RESET_DIVIDERS),
        Some(ClockRates {
            cpu: Hertz::constant::<40_000_000>(),
            mem: Hertz::constant::<20_000_000>(),
            sys: Hertz::constant::<13_333_333>(),
            apb: Hertz::constant::<6_666_666>(),
        })
    );
    // A branch without a whole hertz has no rate.
    assert_eq!(rates(Hertz::constant::<1>(), RESET_DIVIDERS), None);
}

/// The gate opens alone: its word keeps its divider, and no other word is written.
#[test]
fn the_160_mhz_reference_s_gate_is_one_bit() {
    for found in [0, u32::MAX] {
        let mut memory = words(found);
        let mut expected = memory.clone();
        HpSysClkrstBootClock::host(&mut expected)
            .expect("host memory holds it")
            .modify_ref_160m_ctrl0(|w| {
                w.set_reg_ref_160m_clk_en(ClockGate::Enabled);
            });
        let _open = device(&mut memory).open_reference_160m();
        assert_eq!(memory, expected);
        // Both holders give their shares back, and have them again as it opens.
        let open = memory.clone();
        {
            let words = HpSysClkrstBootClock::host(&mut memory).expect("host memory holds it");
            let (mut trunk, shares) = Trunk::handed_over(words);
            let shut = trunk.shut_reference_160m(shares.radio, shares.voltage);
            assert_eq!(trunk.observe_reference_160m(), ClockGate::Disabled);
            let (_radio, _voltage) = trunk.open_reference_160m(shut);
            assert_eq!(trunk.observe_reference_160m(), ClockGate::Enabled);
        }
        assert_eq!(memory, open);
    }
}
