//! The HP system's sleep: the state that the unit applies in it ([`SleepState`]), and its waits, its request and its outcome
//! ([`SleepControl`]). The order of a request, and how long each wait is, are its caller's (the package `sleep`).
//!
//! The state written is the vendor's for a light sleep but that no domain is powered down: the
//! PLLs, the main crystal and, with the LP system asleep, the fast RC oscillator are off, the
//! regulators at a sleep's codes, the CPU stalls, and the clock gates follow the
//! request. Who asks has the harts on the crystal, the voltage's loop stopped and the PSRAM out of its clocks, and
//! runs from the SRAM. The active state a wake returns to is the bootstrap's
//! ([`ActivePower`](crate::ActivePower)), written at the start.
//!
//! Who asks for a deep one has the LP system's fast clock on the fast RC oscillator first. On the crystal, which this
//! sleep switches off, neither the timer's wake comes nor the watchdog's reset.
//!
//! Ours besides: the vendor powers the modem's top domain and the LP peripherals down too, clears the force bits of
//! every domain, which stand here as the reset leaves them, and writes the modem's state between a sleep and the
//! active one. A wake needs none of it.
//!
//! SOURCE: HW_S31_DEEP_SLEEP_WAKES_20270102.
//!
//! SOURCE: HW_S31_VENDOR_SLEEP_WAKES_20270102 (the words as written); ESP-IDF 4d80c1b2 `components/esp_hw_support/port/esp32s31/pmu_sleep.c:203-353`
//! (`pmu_sleep_config_default`, `pmu_sleep_init`: the light-sleep power,
//! digital, analog and wait parameters), `.../private_include/pmu_param.h:22-56,258-275,361-534`
//! (the light-sleep defaults and machine constants), `pmu_param.c:87-173`
//! (the HP_SLEEP power and clock defaults) and `pmu_sleep.c:354-421`
//! (`pmu_sleep_start`: wake and reject enables, acknowledgements, request
//! and outcome).

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_pac::{
    dictionaries::{PmuWakeSource, PmuWakeSources, WatchdogPause},
    pmu::{
        PmuSleepControl, PmuSleepState,
        dictionaries::{CpuStall, PadHold, PowerDown},
        hp_sleep_hp_ck_power::HpSleepI2cIsoEn,
        hp_sleep_icg_modem::HpSleepDigIcgModemCode,
        hp_sleep_sysclk::HpSleepDigSysClkSel,
        slp_wakeup_cntl3::SleepPrtSel,
    },
};

use crate::{ACTIVE_OUTPUT, Placed};

#[cfg(test)]
mod tests;

/// The HP system's functional and bus clock gates while it sleeps.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SleepClocks {
    /// Every gate the sleep state controls stays open: only the CPU stalls.
    Running,
    /// Every gate the sleep state controls closes.
    Gated,
}

/// How deep a sleep goes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Depth {
    /// The harts stall, and all else stands as it is awake.
    Shallow,
    /// The PLLs and the crystal go off, and the regulators to a sleep's codes.
    Deep,
}

/// The PMU's wake-cause word, for the record.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WakeCauses(pub u32);

/// The PMU's reject-cause word, for the record: its bits are not the wake causes'.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RejectCauses(pub u32);

/// What wakes the HP system.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WakeBy {
    /// The LP main timer's first target, alone.
    Timer,
    Nothing,
}

/// The PMU's raw sleep outcome, read without acknowledgement.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RawOutcome {
    /// Neither status is raised: the PMU is not through with the request.
    Pending,
    /// A wake source woke the HP system.
    Woke,
    /// A reject source refused the request.
    Rejected,
    /// Both statuses are raised.
    WokeAndRejected,
}

/// The unit's waits of a sleep, each as its field counts it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SleepWaits {
    /// The shortest sleep, of both systems, on the slow clock.
    pub min_sleep: U32<8>,
    /// The regulators' power-up: the harts' domain's on the fast clock, the LP system's on the slow one.
    pub hp_analog: U32<16>,
    pub lp_analog: U32<8>,
    /// The digital power: each system's power-up and the wait for its supply.
    pub hp_power: U32<9>,
    pub lp_power_up: U32<7>,
    pub lp_supply: U32<9>,
    /// The isolation and the reset, of both.
    pub control: U32<8>,
    /// The crystal and the PLLs until they are stable.
    pub crystal: U32<16>,
    pub pll: U32<16>,
}

/// The state that the unit applies while the HP system sleeps.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct SleepState<P: Placement = Placed> {
    state: PmuSleepState<P>,
}

impl<P: Placement> SleepState<P> {
    /// The device over its partition.
    pub const fn new(state: PmuSleepState<P>) -> Self {
        Self { state }
    }

    /// Write the whole state of a sleep to `depth`, with the clock gates of `clocks`.
    pub fn configure(&mut self, depth: Depth, clocks: SleepClocks) {
        let gates = match clocks {
            SleepClocks::Running => u32::MAX,
            SleepClocks::Gated => 0,
        };
        let deep = depth == Depth::Deep;
        let state = &mut self.state;
        state.modify_hp_sleep_dig_power(|w| {
            w.set_hp_sleep_vdd_spi_pd_en(PowerDown::Powered)
                .set_hp_sleep_pd_hp_alive_pd_en(PowerDown::Powered)
                .clear_hp_sleep_hp_mem_dslp()
                .set_hp_sleep_pd_hp_mem_pd_en(U32::constant::<0>())
                .set_hp_sleep_pd_modem_top_pd_en(PowerDown::Powered)
                .set_hp_sleep_pd_hp_cnnt_pd_en(PowerDown::Powered)
                .set_hp_sleep_pd_hp_cpu_pd_en(PowerDown::Powered)
                .set_hp_sleep_pd_modem_pwr_pd_en(PowerDown::Powered)
                .set_hp_sleep_pd_top_pd_en(PowerDown::Powered);
        });
        state.modify_hp_sleep_icg_hp_func(|w| {
            w.set_hp_sleep_dig_icg_func_en(gates);
        });
        state.modify_hp_sleep_icg_hp_apb(|w| {
            w.set_hp_sleep_dig_icg_apb_en(gates);
        });
        state.modify_hp_sleep_icg_hp_func1(|w| {
            w.set_hp_sleep_dig_icg_func1_en(gates);
        });
        state.modify_hp_sleep_icg_hp_apb1(|w| {
            w.set_hp_sleep_dig_icg_apb1_en(gates);
        });
        state.modify_hp_sleep_icg_modem(|w| {
            w.set_hp_sleep_dig_icg_modem_code(HpSleepDigIcgModemCode::Sleep);
        });
        // The system clock comes from the crystal's side, to which the harts went before the request: the
        // PLLs are off in the sleep, and a wake finds the harts where they stood
        // (`pmu_param.c:160-173`, `sysclk_slp_sel` 1).
        state.modify_hp_sleep_sysclk(|w| {
            w.clear_hp_sleep_dig_sys_clk_no_div()
                .assign_hp_sleep_icg_sys_clock_en(matches!(clocks, SleepClocks::Running))
                .assign_hp_sleep_sys_clk_slp_sel(deep)
                .set_hp_sleep_icg_slp_sel()
                .set_hp_sleep_dig_sys_clk_sel(HpSleepDigSysClkSel::Xtal);
        });
        // The pads take their configuration of a sleep, with the PSRAM's held (`pmu_param.h:361-368`). The C
        // channel stays open; the watchdogs count on, for a sleep that nothing ends is ended by the RTC
        // watchdog alone, and the CPU stalls. The vendor lets them count where its caller has that
        // watchdog run through the sleep (`RTC_SLEEP_USE_RTC_WDT`, `pmu_param.h:366`).
        // SOURCE: HW_S31_WATCHDOG_ENDS_A_SLEEP_20270102.
        state.modify_hp_sleep_hp_sys_cntl(|w| {
            w.set_hp_sleep_c_channel()
                .set_hp_sleep_uart_wakeup_en()
                .set_hp_sleep_lp_pad_hold_all(PadHold::Released)
                .set_hp_sleep_hp_pad_hold_all(PadHold::Released)
                .assign_hp_sleep_dig_pad_slp_sel(deep)
                .set_hp_sleep_dig_pause_wdt(WatchdogPause::Running)
                .set_hp_sleep_dig_cpu_stall(CpuStall::Stalled);
        });
        // Every PLL is off with its analog I2C, whose registers are isolated and keep what they hold, and the
        // crystal is off.
        state.modify_hp_sleep_hp_ck_power(|w| {
            w.clear_hp_sleep_xpd_xtalx2()
                .set_hp_sleep_i2c_iso_en(if deep {
                    HpSleepI2cIsoEn::Isolated
                } else {
                    HpSleepI2cIsoEn::NotIsolated
                })
                .assign_hp_sleep_i2c_retention(deep)
                .assign_hp_sleep_xpd_bb_i2c(!deep)
                .assign_hp_sleep_xpd_cpll_i2c(!deep)
                .assign_hp_sleep_xpd_bbpll_i2c(!deep)
                .clear_hp_sleep_xpd_apll_i2c()
                .assign_hp_sleep_xpd_mpll_i2c(!deep)
                .assign_hp_sleep_xpd_cpll(!deep)
                .assign_hp_sleep_xpd_bbpll(!deep)
                .clear_hp_sleep_xpd_apll()
                .assign_hp_sleep_xpd_mpll(!deep);
        });
        state.modify_hp_sleep_xtal(|w| {
            w.assign_hp_sleep_xpd_xtal(!deep);
        });
        state.modify_hp_sleep_bias(|w| {
            w.clear_hp_sleep_xpd_bias()
                .set_hp_sleep_dbg_atten(U32::constant::<0>())
                .set_hp_sleep_pd_cur(PowerDown::Powered)
                .set_sleep();
        });
        // Each regulator at the code of a light sleep, as the crystal and the fast RC oscillator are off.
        // SOURCE: `pmu_sleep.c:229-234` and `pmu_param.h` (`PMU_HP_DBIAS_LIGHTSLEEP_0V6`,
        // `PMU_LP_DBIAS_LIGHTSLEEP_0V7`); HW_S31_VENDOR_SLEEP_WAKES_20270102 (the two codes as written).
        state.modify_hp_sleep_hp_regulator0(|w| {
            w.clear_hp_sleep_hp_regulator_slp_connect_en()
                .clear_hp_sleep_hp_regulator_slp_mem_xpd()
                .clear_hp_sleep_hp_regulator_slp_logic_xpd()
                .set_hp_sleep_hp_regulator_xpd()
                .set_hp_sleep_hp_regulator_slp_mem_dbias(U32::constant::<0>())
                .set_hp_sleep_hp_regulator_slp_logic_dbias(U32::constant::<0>())
                .set_hp_sleep_hp_regulator_dbias(if deep {
                    U32::constant::<1>()
                } else {
                    ACTIVE_OUTPUT
                });
        });
        state.modify_hp_sleep_hp_regulator1(|w| {
            w.set_hp_sleep_hp_regulator_drv_b(U32::constant::<0>());
        });
        // The fast RC oscillator runs while the harts alone sleep, for the PMU works by it.
        state.modify_hp_sleep_lp_ck_power(|w| {
            w.clear_hp_sleep_xpd_xtal32k()
                .clear_hp_sleep_xpd_rc32k()
                .set_hp_sleep_xpd_fosc_clk()
                .clear_hp_sleep_pd_osc_clk();
        });
        // The LP system's sleep: its peripherals stay powered, which the vendor's do not, and its
        // oscillators are off but the slow clock.
        state.modify_lp_sleep_lp_dig_power(|w| {
            w.clear_lp_sleep_lp_mem_dslp()
                .clear_lp_sleep_pd_lp_peri_pd_en();
        });
        state.modify_lp_sleep_lp_ck_power(|w| {
            w.clear_lp_sleep_xpd_xtal32k()
                .clear_lp_sleep_xpd_rc32k()
                .assign_lp_sleep_xpd_fosc_clk(!deep)
                .clear_lp_sleep_pd_osc_clk();
        });
        state.modify_lp_sleep_xtal(|w| {
            w.assign_lp_sleep_xpd_xtal(!deep);
        });
        state.modify_lp_sleep_bias(|w| {
            w.clear_lp_sleep_xpd_bias()
                .set_lp_sleep_dbg_atten(U32::constant::<0>())
                .set_lp_sleep_pd_cur(PowerDown::Powered)
                .set_sleep();
        });
        state.modify_lp_sleep_lp_regulator0(|w| {
            w.clear_lp_sleep_lp_regulator_slp_xpd()
                .set_lp_sleep_lp_regulator_xpd()
                .set_lp_sleep_lp_regulator_slp_dbias(U32::constant::<0>())
                .set_lp_sleep_lp_regulator_dbias(if deep {
                    U32::constant::<12>()
                } else {
                    ACTIVE_OUTPUT
                });
        });
        state.modify_lp_sleep_lp_regulator1(|w| {
            w.set_lp_sleep_lp_regulator_drv_b(U32::constant::<0>());
        });
    }
}

/// The unit's waits of a sleep, what wakes from it, its request and its outcome.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct SleepControl<P: Placement = Placed> {
    control: PmuSleepControl<P>,
}

impl<P: Placement> SleepControl<P> {
    /// The device over its partition.
    pub const fn new(control: PmuSleepControl<P>) -> Self {
        Self { control }
    }

    /// Write the waits.
    pub fn set_waits(&mut self, waits: &SleepWaits) {
        let control = &mut self.control;
        control.modify_slp_wakeup_cntl3(|w| {
            w.set_lp_min_slp_val(waits.min_sleep.to_u8())
                .set_hp_min_slp_val(waits.min_sleep.to_u8())
                .set_sleep_prt_sel(SleepPrtSel::HpLpSleep);
        });
        control.modify_slp_wakeup_cntl7(|w| {
            w.set_ana_wait_target(waits.hp_analog.to_u16());
        });
        control.modify_slp_wakeup_cntl5(|w| {
            w.set_lp_ana_wait_target(waits.lp_analog.to_u8());
        });
        control.modify_power_wait_timer0(|w| {
            w.set_dg_hp_powerup_timer(waits.hp_power)
                .set_dg_hp_pd_wait_timer(waits.hp_power);
        });
        control.modify_power_wait_timer1(|w| {
            w.set_dg_lp_powerup_timer(waits.lp_power_up)
                .set_dg_lp_pd_wait_timer(waits.lp_supply);
        });
        control.modify_power_wait_timer2(|w| {
            let wait = waits.control.to_u8();
            w.set_dg_lp_iso_wait_timer(wait)
                .set_dg_lp_rst_wait_timer(wait)
                .set_dg_hp_iso_wait_timer(wait)
                .set_dg_hp_rst_wait_timer(wait);
        });
        control.modify_power_ck_wait_cntl(|w| {
            w.set_pmu_wait_xtl_stable(waits.crystal.to_u16())
                .set_pmu_wait_pll_stable(waits.pll.to_u16());
        });
    }

    /// Make `by` the only wake source.
    pub fn select_wake(&mut self, by: WakeBy) {
        let sources = match by {
            WakeBy::Timer => PmuWakeSources::EMPTY.with(PmuWakeSource::RtcTimer),
            WakeBy::Nothing => PmuWakeSources::EMPTY,
        };
        self.control.modify_slp_wakeup_cntl2(|w| {
            w.set_wakeup_ena(sources);
        });
    }

    /// Let nothing reject a request.
    pub fn disable_reject(&mut self) {
        self.control.modify_slp_wakeup_cntl1(|w| {
            w.set_sleep_reject_ena(0);
        });
        self.control.modify_slp_wakeup_cntl0(|w| {
            w.clear_slp_reject_en();
        });
    }

    /// Acknowledge the raw wake and reject status and the reject cause.
    pub fn acknowledge_outcome(&mut self) {
        self.control.trigger_hp_int_clr_soc_wakeup_int_clr();
        self.control.trigger_hp_int_clr_soc_sleep_reject_int_clr();
        self.control.trigger_slp_wakeup_cntl4_slp_reject_cause_clr();
    }

    /// Ask for the sleep.
    pub fn request(&mut self) {
        self.control.trigger_slp_wakeup_cntl0_sleep_req();
    }

    /// The raw wake and reject status, in one read.
    pub fn outcome(&self) -> RawOutcome {
        let raw = self.control.read_int_raw();
        match (raw.soc_wakeup_int_raw(), raw.soc_sleep_reject_int_raw()) {
            (false, false) => RawOutcome::Pending,
            (true, false) => RawOutcome::Woke,
            (false, true) => RawOutcome::Rejected,
            (true, true) => RawOutcome::WokeAndRejected,
        }
    }

    /// What woke the unit last.
    ///
    /// After a reset it does not tell what woke the harts: the bootstrap holds the core beside
    /// them at every start, and by the vendor's account the unit clears the cause of both with
    /// that core's request to sleep. Who needs it there reads it before that and hands it on.
    ///
    /// SOURCE: ESP_IDF_4D80C1B2_S31_LP_CORE_STOP.
    pub fn wake_causes(&self) -> WakeCauses {
        WakeCauses(self.control.read_slp_wakeup_status0().wakeup_cause())
    }

    /// What refused its last request.
    pub fn reject_causes(&self) -> RejectCauses {
        RejectCauses(self.control.read_slp_wakeup_status1().reject_cause())
    }
}

#[cfg(any(test, feature = "test-support"))]
impl<'a> SleepState<oer_portable_machine_mmio::Host<'a>> {
    /// The words over host memory from the unit's base.
    pub fn host(words: &'a mut [u32]) -> Result<Self, oer_portable_machine_mmio::HostTooSmall> {
        Ok(Self::new(PmuSleepState::host(words)?))
    }
}

#[cfg(any(test, feature = "test-support"))]
impl<'a> SleepControl<oer_portable_machine_mmio::Host<'a>> {
    /// The words over host memory from the unit's base.
    pub fn host(words: &'a mut [u32]) -> Result<Self, oer_portable_machine_mmio::HostTooSmall> {
        Ok(Self::new(PmuSleepControl::host(words)?))
    }
}
