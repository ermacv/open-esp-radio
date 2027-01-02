//! The HP system's light-sleep request: the PMU's sleep state, its waits,
//! the request and outcome, and the LP main timer that wakes it.
//!
//! [`Sleep`], the words with the waits of the chip's slow clock, implements the family sleep port
//! (`oer_soc_espressif_family_drivers_pmu::sleep::Registers`), one register operation per
//! method. The state it writes is the vendor's for a light sleep but that no domain is powered down: the
//! PLLs, the main crystal and, with the LP system asleep, the fast RC oscillator are off, the
//! regulators at a sleep's codes, the CPU stalls, and the clock gates follow the
//! request. Who asks has the harts on the crystal, the voltage's loop stopped and the PSRAM out of its clocks, and
//! runs from the SRAM. The active state a wake returns to is the bootstrap's
//! (`oer_soc_espressif_esp32s31_ip_pmu_block::ActivePower`), written at the start.
//!
//! Ours besides: the vendor powers the modem's top domain and the LP peripherals down too, and clears the
//! force bits of every domain, which stand here as the reset leaves them.
//!
//! SOURCE: HW_S31_VENDOR_SLEEP_WAKES_20270102 (the words as written); ESP-IDF 4d80c1b2 `components/esp_hw_support/port/esp32s31/pmu_sleep.c:203-353`
//! (`pmu_sleep_config_default`, `pmu_sleep_init`: the light-sleep power,
//! digital, analog and wait parameters), `.../private_include/pmu_param.h:22-56,258-275,361-534`
//! (the light-sleep defaults and machine constants), `pmu_param.c:87-173`
//! (the HP_SLEEP power and clock defaults) and `pmu_sleep.c:354-421`
//! (`pmu_sleep_start`: wake and reject enables, acknowledgements, request
//! and outcome).

use oer_portable_machine_mmio::{At, Placement};
use oer_portable_time_values::{CounterRate, Duration};
use oer_portable_values_bounded::bits::U32;
use oer_portable_values_counter::{Hertz, Ticks};
use oer_soc_espressif_esp32s31_ip_pmu_block::ACTIVE_OUTPUT;
use oer_soc_espressif_esp32s31_pac::{
    dictionaries::{PmuWakeSource, PmuWakeSources, WatchdogPause},
    ownership::SleepPeripherals,
    pmu::{
        PmuSleepControl, PmuSleepState,
        dictionaries::{CpuStall, PadHold, PowerDown},
        hp_sleep_hp_ck_power::HpSleepI2cIsoEn,
        hp_sleep_icg_modem::HpSleepDigIcgModemCode,
        hp_sleep_sysclk::HpSleepDigSysClkSel,
        slp_wakeup_cntl3::SleepPrtSel,
    },
    rtc_timer::RtcTimerWake,
};
use oer_soc_espressif_family_drivers_pmu::{
    Access,
    sleep::{
        Count, Counts, RawOutcome, Registers, RejectCauses, SleepClocks, SlowClock, WakeBy,
        WakeCauses,
    },
};

#[cfg(test)]
mod tests;

/// Where the PMU lies.
pub type PmuPlacement = At<oer_soc_espressif_esp32s31_pac::instances::Pmu>;
/// Where the LP main timer lies.
pub type RtcTimerPlacement = At<oer_soc_espressif_esp32s31_pac::instances::RtcTimer>;

/// The fast RC oscillator, the PMU's work clock.
enum FastClock {}

/// Its nominal rate: nobody measured it, so a wait counted on it is as long as it is told
/// only as far as the clock keeps that rate.
///
/// SOURCE: ESP-IDF 4d80c1b2 `components/soc/esp32s31/include/soc/clk_tree_defs.h:51`
/// (`SOC_CLK_RC_FAST_FREQ_APPROX` 17.5 MHz). The vendor converts with a calibrated period.
const FAST: CounterRate<FastClock> = CounterRate::new(Hertz::constant::<17_500_000>());

/// The PMU's minimum sleep, HP and LP, on the slow clock.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_hw_support/port/esp32s31/private_include/pmu_param.h:499-503,512`
/// (`min_slp_time_us` 450, LP and HP).
const MIN_SLEEP: Duration = Duration::from_micros(450);
/// The LP regulator's power-up wait, on the slow clock.
///
/// SOURCE: `pmu_param.h:502` (`lp.analog_wait_time_us` 154).
const LP_ANALOG_WAIT: Duration = Duration::from_micros(154);
/// `$wait` as its field counts it on the fast clock, rounded up; checked where the crate
/// compiles.
macro_rules! fast {
    ($wait:expr) => {
        const {
            match field(FAST.ticks_up($wait)) {
                Some(field) => field,
                None => panic!("a wait wider than its field"),
            }
        }
    };
}

/// `counts` as a field of `WIDTH` bits; none where it is wider.
const fn field<C, const WIDTH: u32>(counts: Ticks<C, u64>) -> Option<U32<WIDTH>> {
    match counts.narrow() {
        Some(counts) => match U32::new(counts.count()) {
            Ok(field) => Some(field),
            Err(_) => None,
        },
        None => None,
    }
}

/// The HP regulator's power-up wait.
///
/// SOURCE: `pmu_param.h:515` (`hp.analog_wait_time_us` 154).
const HP_ANALOG_WAIT: U32<16> = fast!(Duration::from_micros(154));
/// The main crystal's stabilization as a wake brings it back.
///
/// SOURCE: `pmu_param.h:527` (`hp.xtal_wait_stable_time_us` 250) and `pmu_sleep.c:195-199` (cycles of the
/// fast clock where the crystal was off).
const XTAL_STABLE: U32<16> = fast!(XTAL_WAIT);
const XTAL_WAIT: Duration = Duration::from_micros(250);
/// The PLLs' stabilization.
///
/// SOURCE: `pmu_param.h:528` (`hp.pll_wait_stable_time_us` 50).
const PLL_STABLE: U32<16> = fast!(Duration::from_micros(50));
/// The modem's wait at a wake, which the vendor reckons of what his wake costs: his figure on a board.
///
/// SOURCE: HW_S31_VENDOR_SLEEP_WAKES_20270102 (`MODEM_WAIT_TARGET` 0x8f25, by some counts another at each start).
const MODEM_WAIT: U32<20> = U32::constant::<0x8f25>();
/// The digital power supply and power-up waits, HP and LP.
///
/// SOURCE: `pmu_param.h:508-509,520-521` (`power_supply_wait_time_us`,
/// `power_up_wait_time_us` 2).
const POWER_WAIT: Duration = Duration::from_micros(2);
/// The isolation and reset waits, HP and LP.
///
/// SOURCE: `pmu_param.h:506-507,518-519` (`isolate_wait_time_us`,
/// `reset_wait_time_us` 1).
const CONTROL_WAIT: U32<8> = fast!(Duration::from_micros(1));

/// The waits of a sleep that the slow clock counts, at the rate it was measured at: each at
/// least as long as it is told. At a nominal rate they were not: the clock runs above it on
/// each board that was measured, and 450 us took 403 to 433.
///
/// SOURCE: HW_S31_RC_SLOW_THREE_BOARDS_20261225.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SlowWaits {
    min_sleep: U32<8>,
    lp_analog: U32<8>,
    /// The crystal's, where it stays on: the slow clock counts it then.
    crystal: U32<16>,
}

impl SlowWaits {
    /// The waits at `rate`, or none where a field is too narrow for one: at 566 kHz and
    /// above, four times what any board runs at.
    pub const fn at(rate: Hertz) -> Option<Self> {
        let rate = CounterRate::<SlowClock>::new(rate);
        match (
            field(rate.ticks_up(MIN_SLEEP)),
            field(rate.ticks_up(LP_ANALOG_WAIT)),
            field(rate.ticks_up(XTAL_WAIT)),
        ) {
            (Some(min_sleep), Some(lp_analog), Some(crystal)) => Some(Self {
                min_sleep,
                lp_analog,
                crystal,
            }),
            _ => None,
        }
    }
}

/// The PMU's sleep words and the LP main timer's wake words, split from the
/// root's sleep partition.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct SleepRegisters<
    P: Placement = PmuPlacement,
    Q: Placement = PmuPlacement,
    T: Placement = RtcTimerPlacement,
> {
    state: PmuSleepState<P>,
    control: PmuSleepControl<Q>,
    timer: RtcTimerWake<T>,
}

/// A raw status as one read found it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RawStatus {
    Raised,
    Clear,
}

impl From<bool> for RawStatus {
    fn from(raised: bool) -> Self {
        if raised { Self::Raised } else { Self::Clear }
    }
}

/// What the PMU and the LP timer hold of the last sleep request.
///
/// After a reset it does not tell what woke the harts: the bootstrap holds the core beside
/// them at every start, and by the vendor's account the PMU clears the cause of both with
/// that core's request to sleep. Who needs it there reads it before that and hands it on.
///
/// SOURCE: ESP_IDF_4D80C1B2_S31_LP_CORE_STOP.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SleepRecord {
    pub wake_causes: WakeCauses,
    pub reject_causes: RejectCauses,
    /// The PMU's raw wake status.
    pub woke: RawStatus,
    /// The PMU's raw reject status.
    pub rejected: RawStatus,
    /// The LP timer's first target's raw wake status.
    pub target_fired: RawStatus,
    /// What the PMU is woken by.
    pub wake_enables: PmuWakeSources,
    /// Where the LP timer stood.
    pub rtc: Count,
}

impl<P: Placement, Q: Placement, T: Placement> SleepRegisters<P, Q, T> {
    /// Read what the last sleep request left, acknowledging nothing; the LP
    /// timer's count is captured first.
    pub fn record(&mut self) -> SleepRecord {
        self.timer.trigger_update_main_timer_update();
        let raw = self.control.read_int_raw();
        SleepRecord {
            wake_causes: WakeCauses(self.control.read_slp_wakeup_status0().wakeup_cause()),
            reject_causes: RejectCauses(self.control.read_slp_wakeup_status1().reject_cause()),
            woke: RawStatus::from(raw.soc_wakeup_int_raw()),
            rejected: RawStatus::from(raw.soc_sleep_reject_int_raw()),
            target_fired: RawStatus::from(self.timer.read_int_raw().soc_wakeup_int_raw()),
            wake_enables: self.control.read_slp_wakeup_cntl2().wakeup_ena(),
            rtc: self.captured(),
        }
    }

    /// The count of the last capture.
    fn captured(&self) -> Count {
        let high = self.timer.read_main_buf0_high().main_timer_buf0_high();
        let low = self.timer.read_main_buf0_low().main_timer_buf0_low();
        Count::new((u64::from(high) << 32) | u64::from(low))
    }

    /// The owner of a sleep whose slow waits are `waits`.
    pub const fn with_waits(self, waits: SlowWaits, state: State) -> Sleep<P, Q, T> {
        Sleep {
            registers: self,
            waits,
            state,
        }
    }
}

/// The sleep's words with the waits of this chip's slow clock: what the family's sequence
/// runs on.
pub struct Sleep<
    P: Placement = PmuPlacement,
    Q: Placement = PmuPlacement,
    T: Placement = RtcTimerPlacement,
> {
    registers: SleepRegisters<P, Q, T>,
    waits: SlowWaits,
    state: State,
}

/// How deep a sleep goes, and what it writes of the words that cost no depth.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct State {
    pub depth: Depth,
    pub forces: Forces,
    pub domains: Domains,
    pub modem: Words,
    pub retention: Words,
}

/// Words that the vendor's start writes and a power-on has otherwise.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Words {
    AsReset,
    AsVendor,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Depth {
    /// The harts stall, and all else stands as it is awake.
    Shallow,
    /// The PLLs and the crystal go off, and the regulators to a sleep's codes.
    Deep,
}

/// The force bits of the power domains and of the memory, with the words that the vendor writes beside them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Forces {
    /// As the reset leaves them: each domain is forced to stay powered, out of its reset and not isolated.
    AsReset,
    /// As the vendor's start and his sleep write them: none forced.
    Released,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Domains {
    /// All of them stay powered.
    Powered,
    /// The modem's top domain and the LP peripherals go down, as the vendor has them.
    ModemAndLpPeripheralsDown,
}

impl<P: Placement, Q: Placement, T: Placement> Sleep<P, Q, T> {
    /// The next sleep goes to `state`.
    pub const fn to(&mut self, state: State) {
        self.state = state;
    }

    /// The words, at rest.
    pub fn into_registers(self) -> SleepRegisters<P, Q, T> {
        self.registers
    }
}

impl<P: Placement, Q: Placement, T: Placement> Sleep<P, Q, T> {
    /// The force bits and the words beside them, as the vendor's start and his sleep write them.
    ///
    /// SOURCE: ESP-IDF b30ad8ba `components/esp_hw_support/port/esp32s31/pmu_init.c:178-210`
    /// (`pmu_power_domain_force_default`) and `components/esp_sleep/port/esp32s31/pmu_sleep.c:252-275`
    /// (`pmu_sleep_power_init`: the memory's mask, the LP system's active state);
    /// HW_S31_VENDOR_SLEEP_WAKES_20270102 (the words as written).
    fn release(&mut self) {
        let control = &mut self.registers.control;
        control.modify_power_pd_top_cntl(|w| {
            w.clear_force_top_reset()
                .clear_force_top_iso()
                .clear_force_top_pu()
                .clear_force_top_no_reset()
                .clear_force_top_no_iso()
                .clear_force_top_pd();
        });
        control.modify_power_pd_hp_alive_cntl(|w| {
            w.clear_force_hp_alive_reset()
                .clear_force_hp_alive_iso()
                .clear_force_hp_alive_pu()
                .clear_force_hp_alive_no_reset()
                .clear_force_hp_alive_no_iso()
                .clear_force_hp_alive_pd();
        });
        control.modify_power_pd_modem_pwr_cntl(|w| {
            w.clear_force_modem_pwr_reset()
                .clear_force_modem_pwr_iso()
                .clear_force_modem_pwr_pu()
                .clear_force_modem_pwr_no_reset()
                .clear_force_modem_pwr_no_iso()
                .clear_force_modem_pwr_pd();
        });
        control.modify_power_pd_hpcpu_cntl(|w| {
            w.clear_force_hp_cpu_reset()
                .clear_force_hp_cpu_iso()
                .clear_force_hp_cpu_pu()
                .clear_force_hp_cpu_no_reset()
                .clear_force_hp_cpu_no_iso()
                .clear_force_hp_cpu_pd();
        });
        control.modify_power_pd_hpcnnt_cntl(|w| {
            w.clear_force_hp_cnnt_reset()
                .clear_force_hp_cnnt_iso()
                .clear_force_hp_cnnt_pu()
                .clear_force_hp_cnnt_no_reset()
                .clear_force_hp_cnnt_no_iso()
                .clear_force_hp_cnnt_pd();
        });
        control.modify_power_pd_modem_top_cntl(|w| {
            w.clear_force_modem_top_reset()
                .clear_force_modem_top_iso()
                .clear_force_modem_top_pu()
                .clear_force_modem_top_no_reset()
                .clear_force_modem_top_no_iso()
                .clear_force_modem_top_pd();
        });
        control.modify_power_pd_lpperi_cntl(|w| {
            w.clear_force_lp_peri_reset()
                .clear_force_lp_peri_iso()
                .clear_force_lp_peri_pu()
                .clear_force_lp_peri_no_reset()
                .clear_force_lp_peri_no_iso()
                .clear_force_lp_peri_pd();
        });
        control.modify_power_pd_mem_cntl(|w| {
            w.set_force_hp_mem_iso(U32::constant::<0>())
                .set_force_hp_mem_pd(U32::constant::<0>())
                .set_force_hp_mem_no_iso(U32::constant::<0>())
                .set_force_hp_mem_pu(U32::constant::<8>());
        });
        control.modify_power_pd_mem_mask(|w| {
            let whole = U32::constant::<0x1f>();
            w.set_pd_hp_mem0_mask(whole)
                .set_pd_hp_mem1_mask(whole)
                .set_pd_hp_mem2_mask(whole);
        });
        // No copy is made at the way in, by either: the words say by which clocks one would be.
        control.modify_hp_sleep_backup(|w| {
            w.set_hp_active2sleep_backup_modem_clk_code(U32::constant::<2>())
                .set_hp_modem2sleep_backup_mode(U32::constant::<0x11>())
                .set_hp_active2sleep_backup_mode(U32::constant::<0x10>());
        });
        control.modify_hp_sleep_backup_clk(|w| {
            w.set_hp_sleep_backup_icg_func_en(u32::MAX);
        });
        control.modify_hp_sleep_backup1_clk(|w| {
            w.set_hp_sleep_backup_icg_func1_en(u32::MAX);
        });
        control.modify_slp_wakeup_cntl5(|w| {
            w.set_modem_wait_target(MODEM_WAIT);
        });
        let state = &mut self.registers.state;
        state.modify_hp_sleep_lp_dig_power(|w| {
            w.clear_hp_sleep_lp_mem_dslp()
                .clear_hp_sleep_pd_lp_peri_pd_en();
        });
    }

    /// How the retention runs at each change of state, and by which clocks. None is switched on.
    ///
    /// SOURCE: ESP-IDF b30ad8ba `components/esp_hw_support/port/esp32s31/pmu_param.c:313-345`;
    /// HW_S31_VENDOR_SLEEP_WAKES_20270102 (the words as written).
    fn retention(&mut self) {
        let state = &mut self.registers.state;
        state.modify_hp_active_backup(|w| {
            w.set_hp_sleep2active_backup_modem_clk_code(U32::constant::<2>())
                .set_hp_modem2active_backup_modem_clk_code(U32::constant::<2>())
                .set_hp_modem2active_backup_mode(U32::constant::<2>());
        });
        state.modify_hp_active_backup_clk(|w| {
            w.set_hp_active_backup_icg_func_en(u32::MAX);
        });
        state.modify_hp_active_backup1_clk(|w| {
            w.set_hp_active_backup_icg_func1_en(u32::MAX);
        });
        state.modify_hp_modem_backup(|w| {
            w.set_hp_sleep2modem_backup_modem_clk_code(U32::constant::<1>())
                .set_hp_sleep2modem_backup_mode(U32::constant::<1>());
        });
        state.modify_hp_modem_backup_clk(|w| {
            w.set_hp_modem_backup_icg_func_en(u32::MAX);
        });
        state.modify_hp_modem_backup1_clk(|w| {
            w.set_hp_modem_backup_icg_func1_en(u32::MAX);
        });
    }

    /// The state of the modem awake with the harts asleep, which lies between a sleep and the active one: the vendor's start writes them, and a power-on leaves the state with every
    /// clock open and nothing held.
    ///
    /// SOURCE: ESP-IDF b30ad8ba `components/esp_hw_support/port/esp32s31/pmu_param.c:57-68,143-160,200-210,260-280`
    /// (the defaults of the modem's state) and
    /// `components/esp_sleep/port/esp32s31/pmu_sleep.c:297-299,317-323` (the pads and the regulator's code written anew by
    /// each sleep); HW_S31_VENDOR_SLEEP_WAKES_20270102 (the words as written).
    fn modem_state(&mut self, lp_pads: PadHold) {
        let state = &mut self.registers.state;
        state.modify_hp_modem_icg_hp_func(|w| {
            w.set_hp_modem_dig_icg_func_en(0);
        });
        state.modify_hp_modem_icg_hp_func1(|w| {
            // The bus and the event matrix.
            w.set_hp_modem_dig_icg_func1_en(0x8100);
        });
        state.modify_hp_modem_icg_hp_apb(|w| {
            w.set_hp_modem_dig_icg_apb_en(0);
        });
        state.modify_hp_modem_icg_hp_apb1(|w| {
            w.set_hp_modem_dig_icg_apb1_en(0);
        });
        state.modify_hp_modem_icg_modem(|w| {
            w.set_hp_modem_dig_icg_modem_code(U32::constant::<1>());
        });
        state.modify_hp_modem_sysclk(|w| {
            w.clear_hp_modem_dig_sys_clk_no_div()
                .set_hp_modem_icg_sys_clock_en()
                .set_hp_modem_sys_clk_slp_sel()
                .set_hp_modem_icg_slp_sel()
                .set_hp_modem_dig_sys_clk_sel(U32::constant::<0>());
        });
        state.modify_hp_modem_hp_sys_cntl(|w| {
            w.set_hp_modem_c_channel()
                .clear_hp_modem_uart_wakeup_en()
                .assign_hp_modem_lp_pad_hold_all(lp_pads == PadHold::Held)
                .clear_hp_modem_hp_pad_hold_all()
                .clear_hp_modem_dig_pad_slp_sel()
                .set_hp_modem_dig_pause_wdt()
                .set_hp_modem_dig_cpu_stall();
        });
        state.modify_hp_modem_hp_ck_power(|w| {
            w.clear_hp_modem_xpd_xtalx2()
                .set_hp_modem_i2c_iso_en()
                .set_hp_modem_i2c_retention()
                .set_hp_modem_xpd_bb_i2c()
                .set_hp_modem_xpd_cpll_i2c()
                .set_hp_modem_xpd_bbpll_i2c()
                .clear_hp_modem_xpd_apll_i2c()
                .clear_hp_modem_xpd_mpll_i2c()
                .set_hp_modem_xpd_cpll()
                .set_hp_modem_xpd_bbpll()
                .clear_hp_modem_xpd_apll()
                .clear_hp_modem_xpd_mpll();
        });
        state.modify_hp_modem_hp_regulator0(|w| {
            w.clear_hp_modem_hp_regulator_slp_connect_en()
                .clear_hp_modem_hp_regulator_slp_mem_xpd()
                .clear_hp_modem_hp_regulator_slp_logic_xpd()
                .set_hp_modem_hp_regulator_xpd()
                .set_hp_modem_hp_regulator_slp_mem_dbias(U32::constant::<0>())
                .set_hp_modem_hp_regulator_slp_logic_dbias(U32::constant::<0>())
                .set_hp_modem_hp_regulator_dbias(U32::constant::<0x17>());
        });
    }
}

impl SleepRegisters {
    /// Own the root's sleep partition.
    pub(crate) fn new(peripherals: SleepPeripherals) -> Self {
        let SleepPeripherals {
            pmu_sleep_state,
            pmu_sleep_control,
            rtc_timer_wake,
        } = peripherals;
        Self {
            state: pmu_sleep_state,
            control: pmu_sleep_control,
            timer: rtc_timer_wake,
        }
    }
}

impl<P: Placement, Q: Placement, T: Placement> Registers for Sleep<P, Q, T> {
    /// Twice the PMU's minimum sleep: the minimum and the entry.
    fn min_sleep(&self) -> Counts {
        Counts::new(u64::from(self.waits.min_sleep.get())).saturating_mul(2)
    }

    fn configure_state(&mut self, _: Access<'_>, clocks: SleepClocks) {
        let gates = match clocks {
            SleepClocks::Running => u32::MAX,
            SleepClocks::Gated => 0,
        };
        let State {
            depth,
            forces,
            domains,
            modem,
            retention,
        } = self.state;
        if forces == Forces::Released {
            self.release();
        }
        let deep = depth == Depth::Deep;
        let goes_down = match domains {
            Domains::Powered => PowerDown::Powered,
            Domains::ModemAndLpPeripheralsDown => PowerDown::PoweredDown,
        };
        // The LP pads are held where the LP peripherals lose their power.
        let lp_pads = match domains {
            Domains::Powered => PadHold::Released,
            Domains::ModemAndLpPeripheralsDown => PadHold::Held,
        };
        if modem == Words::AsVendor {
            self.modem_state(lp_pads);
        }
        if retention == Words::AsVendor {
            self.retention();
        }
        let state = &mut self.registers.state;
        state.modify_hp_sleep_dig_power(|w| {
            w.set_hp_sleep_vdd_spi_pd_en(PowerDown::Powered)
                .set_hp_sleep_pd_hp_alive_pd_en(PowerDown::Powered)
                .clear_hp_sleep_hp_mem_dslp()
                .set_hp_sleep_pd_hp_mem_pd_en(U32::constant::<0>())
                .set_hp_sleep_pd_modem_top_pd_en(goes_down)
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
                .set_hp_sleep_lp_pad_hold_all(lp_pads)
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
                .assign_lp_sleep_pd_lp_peri_pd_en(domains == Domains::ModemAndLpPeripheralsDown);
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

    fn configure_waits(&mut self, _: Access<'_>) {
        const HP_POWER: U32<9> = fast!(POWER_WAIT);
        const LP_POWER_UP: U32<7> = fast!(POWER_WAIT);
        const LP_SUPPLY: U32<9> = fast!(POWER_WAIT);
        let waits = self.waits;
        let crystal = match self.state.depth {
            Depth::Shallow => waits.crystal,
            Depth::Deep => XTAL_STABLE,
        };
        let control = &mut self.registers.control;
        control.modify_slp_wakeup_cntl3(|w| {
            w.set_lp_min_slp_val(waits.min_sleep.to_u8())
                .set_hp_min_slp_val(waits.min_sleep.to_u8())
                .set_sleep_prt_sel(SleepPrtSel::HpLpSleep);
        });
        control.modify_slp_wakeup_cntl7(|w| {
            w.set_ana_wait_target(HP_ANALOG_WAIT.to_u16());
        });
        control.modify_slp_wakeup_cntl5(|w| {
            w.set_lp_ana_wait_target(waits.lp_analog.to_u8());
        });
        control.modify_power_wait_timer0(|w| {
            w.set_dg_hp_powerup_timer(HP_POWER)
                .set_dg_hp_pd_wait_timer(HP_POWER);
        });
        control.modify_power_wait_timer1(|w| {
            w.set_dg_lp_powerup_timer(LP_POWER_UP)
                .set_dg_lp_pd_wait_timer(LP_SUPPLY);
        });
        control.modify_power_wait_timer2(|w| {
            let wait = CONTROL_WAIT.to_u8();
            w.set_dg_lp_iso_wait_timer(wait)
                .set_dg_lp_rst_wait_timer(wait)
                .set_dg_hp_iso_wait_timer(wait)
                .set_dg_hp_rst_wait_timer(wait);
        });
        control.modify_power_ck_wait_cntl(|w| {
            w.set_pmu_wait_xtl_stable(crystal.to_u16())
                .set_pmu_wait_pll_stable(PLL_STABLE.to_u16());
        });
    }

    fn capture_rtc(&mut self, _: Access<'_>) {
        self.registers.timer.trigger_update_main_timer_update();
    }

    fn captured_rtc(&self, _: Access<'_>) -> Count {
        self.registers.captured()
    }

    fn acknowledge_rtc_wake(&mut self, _: Access<'_>) {
        self.registers.timer.trigger_int_clr_soc_wakeup_int_clr();
    }

    fn rtc_wake_pending(&mut self, _: Access<'_>) -> bool {
        self.registers.timer.read_int_raw().soc_wakeup_int_raw()
    }

    fn arm_rtc_target(&mut self, _: Access<'_>, at: Count) {
        let [a, b, c, d, e, f, ..] = at.count().to_le_bytes();
        let (low, high) = (u32::from_le_bytes([a, b, c, d]), u16::from_le_bytes([e, f]));
        self.registers.timer.modify_tar0_high(|w| {
            w.set_main_timer_tar_high0(high);
        });
        self.registers.timer.modify_tar0_low(|w| {
            w.set_main_timer_tar_low0(low);
        });
        self.registers.timer.trigger_tar0_high_main_timer_tar_en0();
    }

    fn select_wake(&mut self, _: Access<'_>, by: WakeBy) {
        let sources = match by {
            WakeBy::Timer => PmuWakeSources::EMPTY.with(PmuWakeSource::RtcTimer),
            WakeBy::Nothing => PmuWakeSources::EMPTY,
        };
        self.registers.control.modify_slp_wakeup_cntl2(|w| {
            w.set_wakeup_ena(sources);
        });
    }

    fn disable_reject(&mut self, _: Access<'_>) {
        self.registers.control.modify_slp_wakeup_cntl1(|w| {
            w.set_sleep_reject_ena(0);
        });
        self.registers.control.modify_slp_wakeup_cntl0(|w| {
            w.clear_slp_reject_en();
        });
    }

    fn acknowledge_outcome(&mut self, _: Access<'_>) {
        self.registers
            .control
            .trigger_hp_int_clr_soc_wakeup_int_clr();
        self.registers
            .control
            .trigger_hp_int_clr_soc_sleep_reject_int_clr();
        self.registers
            .control
            .trigger_slp_wakeup_cntl4_slp_reject_cause_clr();
    }

    fn request_sleep(&mut self, _: Access<'_>) {
        self.registers.control.trigger_slp_wakeup_cntl0_sleep_req();
    }

    fn outcome(&mut self, _: Access<'_>) -> RawOutcome {
        let raw = self.registers.control.read_int_raw();
        match (raw.soc_wakeup_int_raw(), raw.soc_sleep_reject_int_raw()) {
            (false, false) => RawOutcome::Pending,
            (true, false) => RawOutcome::Woke,
            (false, true) => RawOutcome::Rejected,
            (true, true) => RawOutcome::WokeAndRejected,
        }
    }

    fn wake_causes(&self, _: Access<'_>) -> WakeCauses {
        WakeCauses(
            self.registers
                .control
                .read_slp_wakeup_status0()
                .wakeup_cause(),
        )
    }

    fn reject_causes(&self, _: Access<'_>) -> RejectCauses {
        RejectCauses(
            self.registers
                .control
                .read_slp_wakeup_status1()
                .reject_cause(),
        )
    }
}

#[cfg(any(test, feature = "test-support"))]
impl<'a, 'b, 'c>
    SleepRegisters<
        oer_portable_machine_mmio::Host<'a>,
        oer_portable_machine_mmio::Host<'b>,
        oer_portable_machine_mmio::Host<'c>,
    >
{
    /// The sleep words over host memory, each part from its instance's
    /// base.
    pub fn host(
        state: &'a mut [u32],
        control: &'b mut [u32],
        timer: &'c mut [u32],
    ) -> Result<Self, oer_portable_machine_mmio::HostTooSmall> {
        Ok(Self {
            state: PmuSleepState::host(state)?,
            control: PmuSleepControl::host(control)?,
            timer: RtcTimerWake::host(timer)?,
        })
    }
}
