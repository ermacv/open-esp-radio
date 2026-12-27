//! The PHY owner over a journal of register accesses: one memory a block
//! of the chip, named by its instance and as large as its window, with
//! every part of the block over it, as the parts stand over the device's
//! words.

use oer_portable_machine_mmio::{Block, HostTooSmall, hook::Hooked};
use oer_portable_machine_model::{Answers, JournalBlock, JournalLog};
use oer_soc_espressif_esp32s31_pac as pac;
use oer_soc_espressif_esp32s31_testing_models::regions;

use super::{
    AgcRegisters, BasebandRegisters, ClockRegisters, FrequencyRegisters, PhyPlacement,
    RadioPhyParts, RadioPhyRegisters, RadioPlacement,
};
use crate::peripherals::temperature_sensor::{SarSide, TemperatureDevice};
use crate::radio::{
    domain::{PhyHardware, WithCalibration},
    phy::route::PhyRouteState,
};
use crate::system::owner::SensedHardware;

/// A register block's placement over one memory of a journal whose test
/// marks it with `M`.
type Journal<'a, A, M> = Hooked<'a, JournalLog<A, M>>;

/// The placement of every block over one journal.
pub struct JournalPlacement<'a, A: Answers, M>(core::marker::PhantomData<&'a JournalLog<A, M>>);

impl<'a, A: Answers, M: Copy> PhyPlacement for JournalPlacement<'a, A, M> {
    type Fe = Journal<'a, A, M>;
    type WifiBb = Journal<'a, A, M>;
    type WifiBbBrx = Journal<'a, A, M>;
    type WifiMac = Journal<'a, A, M>;
}

impl<'a, A: Answers, M: Copy> RadioPlacement for JournalPlacement<'a, A, M> {
    type HpClock = Journal<'a, A, M>;
    type Pmu = Journal<'a, A, M>;
    type ModemSyscon = Journal<'a, A, M>;
    type ModemLpcon = Journal<'a, A, M>;
    type LpAon = Journal<'a, A, M>;
    type LpPeri = Journal<'a, A, M>;
    type Tsens = Journal<'a, A, M>;
    type I2c = Journal<'a, A, M>;
    type I2cRam = Journal<'a, A, M>;
    type BtBb = Journal<'a, A, M>;
    type ModemDatadump = Journal<'a, A, M>;
    type Coex = Journal<'a, A, M>;
    type Coexistence = crate::radio::modem::ownership::GrantTimerBlock<Journal<'a, A, M>>;
}

/// The memories of the blocks the radio's parts stand over, the PHY's and the MAC's, one a
/// block.
#[derive(Clone, Copy, Debug)]
pub struct RadioMemories {
    pub(crate) bt_bb: JournalBlock,
    pub(crate) coex: JournalBlock,
    pub(crate) fe: JournalBlock,
    pub(crate) hp_sys_clkrst: JournalBlock,
    pub(crate) i2c_ana_mst: JournalBlock,
    pub(crate) i2c_ana_mst_mem: JournalBlock,
    pub(crate) lp_aon_clkrst: JournalBlock,
    pub(crate) lp_periclkrst: JournalBlock,
    pub(crate) lp_tsens: JournalBlock,
    pub(crate) modem_datadump: JournalBlock,
    pub(crate) modem_lpcon: JournalBlock,
    pub(crate) modem_pwr: JournalBlock,
    pub(crate) modem_syscon: JournalBlock,
    pub(crate) pmu: JournalBlock,
    pub(crate) wifi_bb: JournalBlock,
    pub(crate) wifi_bb_brx: JournalBlock,
    pub(crate) wifi_mac: JournalBlock,
}

impl RadioMemories {
    /// The memory of the Wi-Fi MAC's block: what the MAC's unit stands over by itself.
    pub const fn wifi_mac(self) -> JournalBlock {
        self.wifi_mac
    }

    /// Add to `log` a memory for each block, every word `fill`.
    pub fn new<A: Answers, M: Copy>(log: &mut JournalLog<A, M>, fill: u32) -> Self {
        Self {
            bt_bb: log.block(regions::bt_bb::REGION, fill),
            coex: log.block(regions::coex::REGION, fill),
            fe: log.block(regions::fe::REGION, fill),
            hp_sys_clkrst: log.block(regions::hp_sys_clkrst::REGION, fill),
            i2c_ana_mst: log.block(regions::i2c_ana_mst::REGION, fill),
            i2c_ana_mst_mem: log.block(regions::i2c_ana_mst_mem::REGION, fill),
            lp_aon_clkrst: log.block(regions::lp_aon_clkrst::REGION, fill),
            lp_periclkrst: log.block(regions::lp_periclkrst::REGION, fill),
            lp_tsens: log.block(regions::lp_tsens::REGION, fill),
            modem_datadump: log.block(regions::modem_datadump::REGION, fill),
            modem_lpcon: log.block(regions::modem_lpcon::REGION, fill),
            modem_pwr: log.block(regions::modem_pwr::REGION, fill),
            modem_syscon: log.block(regions::modem_syscon::REGION, fill),
            pmu: log.block(regions::pmu::REGION, fill),
            wifi_bb: log.block(regions::wifi_bb::REGION, fill),
            wifi_bb_brx: log.block(regions::wifi_bb_brx::REGION, fill),
            wifi_mac: log.block(regions::wifi_mac::REGION, fill),
        }
    }
}

/// Lend `run` the PHY's registers over `memories` of `log`, with a fresh
/// route state, as the radio domain lends them to the PHY's right.
pub fn with_hardware<A: Answers, M: Copy, R>(
    log: &JournalLog<A, M>,
    memories: RadioMemories,
    run: impl FnOnce(&mut PhyHardware<'_, JournalPlacement<'_, A, M>, WithCalibration>) -> R,
) -> Result<R, HostTooSmall> {
    with_sensed_hardware(log, memories, |sensed| run(sensed.hardware_mut()))
}

/// How the sensor's owner powers it before a journal's run: as before a
/// registration, or as before a wake.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SensorPower {
    /// `power_on_for_registration`: the readout path, then the power-on.
    ForRegistration,
    /// `power_on`.
    Plain,
}

/// [`with_hardware`], with the temperature sensor powered on the same
/// journal first, as the sensor's owner powers it before the PHY's
/// operation (its hold `settle`, on the run's clock), its reader beside the registers, and
/// switched off after `run`. The caller marks the part of the journal it compares inside
/// `run`: the power-on lies before it, the switch-off after.
pub fn with_powered_sensed_hardware<'l, A: Answers, M: Copy, R>(
    log: &'l JournalLog<A, M>,
    memories: RadioMemories,
    power: SensorPower,
    settle: impl FnOnce(),
    run: impl FnOnce(&mut SensedHardware<'_, JournalPlacement<'l, A, M>, WithCalibration>) -> R,
) -> Result<R, HostTooSmall> {
    lend(log, memories, |hardware, sensor, sar| {
        let mut powered = match power {
            SensorPower::ForRegistration => sensor.power_on_for_registration(sar, settle),
            SensorPower::Plain => sensor.power_on(sar, settle),
        };
        run(&mut SensedHardware::new(hardware, powered.reader()))
    })
}

/// [`with_hardware`], with the temperature sensor's reader beside the
/// registers, over the same memories, the sensor taken as powered: its
/// power is its owner's, not the procedure's under test.
pub fn with_sensed_hardware<'l, A: Answers, M: Copy, R>(
    log: &'l JournalLog<A, M>,
    memories: RadioMemories,
    run: impl FnOnce(&mut SensedHardware<'_, JournalPlacement<'l, A, M>, WithCalibration>) -> R,
) -> Result<R, HostTooSmall> {
    lend(log, memories, |hardware, sensor, _sar| {
        run(&mut SensedHardware::new(
            hardware,
            sensor.reader_taken_as_powered(),
        ))
    })
}

/// The temperature sensor's device over `memories` of `log`, lent to
/// `run`: a comparison of its own procedures.
pub fn with_temperature_device<'l, A: Answers, M: Copy, R>(
    log: &'l JournalLog<A, M>,
    memories: RadioMemories,
    run: impl FnOnce(
        &mut TemperatureDevice<JournalPlacement<'l, A, M>>,
        &mut SarSide<JournalPlacement<'l, A, M>>,
    ) -> R,
) -> Result<R, HostTooSmall> {
    lend(log, memories, |_hardware, sensor, sar| run(sensor, sar))
}

/// The PHY's registers and the temperature sensor's device over
/// `memories` of `log`, lent to `run`.
fn lend<'l, A: Answers, M: Copy, R>(
    log: &'l JournalLog<A, M>,
    memories: RadioMemories,
    run: impl for<'h> FnOnce(
        PhyHardware<'h, JournalPlacement<'l, A, M>, WithCalibration>,
        &'h mut TemperatureDevice<JournalPlacement<'l, A, M>>,
        &'h mut SarSide<JournalPlacement<'l, A, M>>,
    ) -> R,
) -> Result<R, HostTooSmall> {
    let Parts {
        mut registers,
        mut bus,
        mut sensor,
        mut sar,
    } = parts(log, memories)?;
    let mut restore = PhyRouteState::new(crate::radio::phy::registration::PhyRegistration::new());
    Ok(run(
        PhyHardware {
            registers: &mut registers,
            restore: &mut restore,
            bus: &mut bus,
            clocks: core::marker::PhantomData,
        },
        &mut sensor,
        &mut sar,
    ))
}

/// The PHY's module and the temperature sensor's device over `memories` of
/// `log`, given to `run`: a radio domain placed over the journal, with the
/// PHY's right and the analog bus, its modem clocks free. What a test of the
/// module's frames, and of the PHY's owner's operations over them, runs on.
pub fn with_phy_module<'l, A: Answers, M: Copy, R>(
    log: &'l JournalLog<A, M>,
    memories: RadioMemories,
    run: impl FnOnce(
        crate::radio::domain::PhyModule<'_, JournalPlacement<'l, A, M>>,
        (
            TemperatureDevice<JournalPlacement<'l, A, M>>,
            SarSide<JournalPlacement<'l, A, M>>,
        ),
    ) -> R,
) -> Result<R, HostTooSmall> {
    let Parts {
        registers,
        mut bus,
        sensor,
        sar,
    } = parts(log, memories)?;
    let mut radio = domain(log, memories, registers)?;
    let mut right = crate::radio::domain::PhyStateRight::issued();
    let answer = run(radio.phy_module(&mut right, &mut bus), (sensor, sar));
    right.returned();
    Ok(answer)
}

/// The radio's domain over `memories` of `log`, its modem clocks free: what a
/// test of its operations on another part of the same journal runs on.
pub(crate) fn with_domain<'l, A: Answers, M: Copy, R>(
    log: &'l JournalLog<A, M>,
    memories: RadioMemories,
    run: impl FnOnce(crate::radio::domain::RadioDomain<JournalPlacement<'l, A, M>>) -> R,
) -> Result<R, HostTooSmall> {
    let Parts { registers, .. } = parts(log, memories)?;
    Ok(run(domain(log, memories, registers)?))
}

/// The radio's domain of `registers`.
fn domain<'l, A: Answers, M: Copy>(
    log: &'l JournalLog<A, M>,
    memories: RadioMemories,
    registers: RadioPhyRegisters<JournalPlacement<'l, A, M>>,
) -> Result<crate::radio::domain::RadioDomain<JournalPlacement<'l, A, M>>, HostTooSmall> {
    let coexistence = crate::radio::modem::ownership::GrantTimerBlock {
        phy_grant_protect_timer: pac::coex::PhyGrantProtectTimer::new(Block::hooked(
            log,
            memories.coex,
        )?),
    };
    let shared_radio = crate::radio::modem::ownership::SharedBasebandParts {
        shared_radio_init_control: modules::wifi_mac::RadioInit::new(Block::hooked(
            log,
            memories.wifi_mac,
        )?),
    };
    let platform = crate::power::platform::PlatformClocks::of_parts(
        pac::modem_lpcon::ModemLpconChipClocks::new(Block::hooked(log, memories.modem_lpcon)?),
        pac::hp_sys_clkrst::HpSysClkrstPll160::new(Block::hooked(log, memories.hp_sys_clkrst)?),
    );
    Ok(crate::radio::domain::RadioDomain::new(
        crate::radio::modem::SharedRadioRegisters {
            radio_phy: registers,
            coexistence,
            shared_radio,
            platform,
        },
        PhyRouteState::new(crate::radio::phy::registration::PhyRegistration::new()),
    ))
}

/// The modem's register bus clock's gate, as [`modem_bus_clock`] reads it.
pub use pac::hp_sys_clkrst::modem_ctrl0::RegModemClkEn;

/// The modem's register bus clock as `log`'s memory of `HP_SYS_CLKRST`
/// holds it now: what the PHY module's first hold opens and its last
/// release closes, last of all. `None` where the journal holds no such
/// memory.
pub fn modem_bus_clock<A: Answers, M: Copy>(log: &JournalLog<A, M>) -> Option<RegModemClkEn> {
    let (_, mut words) = log
        .memories()
        .into_iter()
        .find(|(region, _)| *region == regions::hp_sys_clkrst::REGION)?;
    let part = pac::hp_sys_clkrst::HpSysClkrstRadio::host(&mut words).ok()?;
    Some(part.read_modem_ctrl0().reg_modem_clk_en())
}

/// The modules the parts lie in: the PAC's, and the sensor's and the MAC's units'.
mod modules {
    pub(super) use oer_ip_espressif_tsens_block::registers as tsens;
    pub(super) use oer_ip_espressif_wifi_mac_block::registers as wifi_mac;
    pub(super) use oer_soc_espressif_esp32s31_pac::*;
}

/// The parts over a journal's memories: the PHY's registers, the analog
/// bus and the temperature sensor's device.
struct Parts<'l, A: Answers, M: Copy> {
    registers: RadioPhyRegisters<JournalPlacement<'l, A, M>>,
    bus: oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::AnalogBus<
        Journal<'l, A, M>,
        Journal<'l, A, M>,
    >,
    sensor: TemperatureDevice<JournalPlacement<'l, A, M>>,
    sar: SarSide<JournalPlacement<'l, A, M>>,
}

/// The parts over `memories` of `log`.
fn parts<A: Answers, M: Copy>(
    log: &JournalLog<A, M>,
    memories: RadioMemories,
) -> Result<Parts<'_, A, M>, HostTooSmall> {
    macro_rules! parts {
        ($($name:ident: $module:ident::$part:ident @ $memory:ident),* $(,)?) => {
            $(
                let $name = modules::$module::$part::new(Block::hooked(log, memories.$memory)?);
            )*
        };
    }
    parts! {
        phy_agc_oracle_fe: fe::PhyAgcOracleFe @ fe,
        phy_agc_oracle_wifi_bb: wifi_bb::PhyAgcOracleWifiBb @ wifi_bb,
        phy_agc_oracle_wifi_bb_brx: wifi_bb_brx::PhyAgcOracleWifiBbBrx @ wifi_bb_brx,
        phy_baseband_config_oracle_fe: fe::PhyBasebandConfigOracleFe @ fe,
        phy_baseband_config_oracle_wifi_bb: wifi_bb::PhyBasebandConfigOracleWifiBb @ wifi_bb,
        phy_baseband_config_oracle_wifi_mac: wifi_mac::I2cTxRate @ wifi_mac,
        phy_clock_oracle_fe: fe::PhyClockOracleFe @ fe,
        phy_clock_oracle_wifi_bb: wifi_bb::PhyClockOracleWifiBb @ wifi_bb,
        phy_frequency_channel_oracle_fe: fe::PhyFrequencyChannelOracleFe @ fe,
        phy_frequency_channel_oracle_wifi_bb: wifi_bb::PhyFrequencyChannelOracleWifiBb @ wifi_bb,
        phy_frequency_channel_oracle_wifi_mac: wifi_mac::ChannelOffset @ wifi_mac,
        hp_sys_clkrst_radio: hp_sys_clkrst::HpSysClkrstRadio @ hp_sys_clkrst,
        pmu_radio: pmu::PmuRadio @ pmu,
        pmu_active_ck_power: pmu::PmuActiveCkPower @ pmu,
        modem_syscon_radio: modem_syscon::ModemSysconRadio @ modem_syscon,
        modem_syscon_clocks: modem_syscon::ModemSysconClocks @ modem_syscon,
        modem_syscon_resets: modem_syscon::ModemSysconResets @ modem_syscon,
        phy_agc_recovered_gaps: wifi_bb::PhyAgcRecoveredGaps @ wifi_bb,
        phy_bb_recovered_gaps: wifi_bb::PhyBbRecoveredGaps @ wifi_bb,
        phy_brx_recovered_gaps: wifi_bb_brx::PhyBrxRecoveredGaps @ wifi_bb_brx,
        phy_btagc_recovered: bt_bb::PhyBtagcRecovered @ bt_bb,
        phy_fectrl_recovered: fe::PhyFectrlRecovered @ fe,
        phy_adc_dump_recovered_fe: fe::PhyAdcDumpRecoveredFe @ fe,
        phy_adc_dump_recovered_bt_bb: bt_bb::PhyAdcDumpRecoveredBtBb @ bt_bb,
        phy_adc_dump_recovered_wifi_bb: wifi_bb::PhyAdcDumpRecoveredWifiBb @ wifi_bb,
        phy_adc_dump_recovered_modem_datadump: modem_datadump::PhyAdcDumpRecoveredModemDatadump @ modem_datadump,
        phy_fedata_recovered: fe::PhyFedataRecovered @ fe,
        phy_fedata_wifi_recovered: fe::PhyFedataWifiRecovered @ fe,
        phy_i2c_command_ram: i2c_ana_mst_mem::PhyI2cCommandRam @ i2c_ana_mst_mem,
        phy_iq_estimator_oracle: fe::PhyIqEstimatorOracle @ fe,
        bluetooth_lp_timer_clock: modem_lpcon::BluetoothLpTimerClock @ modem_lpcon,
        coex_lp_clock: modem_lpcon::CoexLpClock @ modem_lpcon,
        modem_lpcon_power: modem_lpcon::ModemLpconPower @ modem_lpcon,
        modem_lpcon_phy_tick: modem_lpcon::ModemLpconPhyTick @ modem_lpcon,
        lp_aon_radio_clock: lp_aonclkrst::LpAonRadioClock @ lp_aon_clkrst,
        lp_aon_clkrst: lp_aonclkrst::LpAonClkrst @ lp_aon_clkrst,
        i2c_ana_mst: i2c_ana_mst::I2cAnaMst @ i2c_ana_mst,
        phy_memory: fe::PhyMemory @ fe,
        phy_nrx_recovered_gaps: wifi_bb::PhyNrxRecoveredGaps @ wifi_bb,
        phy_pbus: fe::PhyPbus @ fe,
        phy_rx_dco_oracle: fe::PhyRxDcoOracle @ fe,
        lp_periclkrst: lp_peri_clkrst::LpPericlkrst @ lp_periclkrst,
        tsens_control: tsens::Control @ lp_tsens,
        pmu_sar_i2c: pmu::PmuSarI2c @ pmu,
    }
    let registers = RadioPhyRegisters {
        peripherals: RadioPhyParts {
            phy_agc_oracle: AgcRegisters {
                fe: phy_agc_oracle_fe,
                wifi_bb: phy_agc_oracle_wifi_bb,
                wifi_bb_brx: phy_agc_oracle_wifi_bb_brx,
            },
            phy_baseband_config_oracle: BasebandRegisters {
                fe: phy_baseband_config_oracle_fe,
                wifi_bb: phy_baseband_config_oracle_wifi_bb,
                wifi_mac: phy_baseband_config_oracle_wifi_mac,
            },
            phy_clock_oracle: ClockRegisters {
                fe: phy_clock_oracle_fe,
                wifi_bb: phy_clock_oracle_wifi_bb,
            },
            phy_frequency_channel_oracle: FrequencyRegisters {
                fe: phy_frequency_channel_oracle_fe,
                wifi_bb: phy_frequency_channel_oracle_wifi_bb,
                wifi_mac: phy_frequency_channel_oracle_wifi_mac,
            },
            hp_sys_clkrst_radio,
            pmu_radio,
            active_power: oer_soc_espressif_esp32s31_ip_pmu_block::ActivePower::new(
                pmu_active_ck_power,
            ),
            modem_syscon_radio,
            modem_syscon_clocks,
            modem_syscon_resets,
            phy_agc_recovered_gaps,
            phy_bb_recovered_gaps,
            phy_brx_recovered_gaps,
            phy_btagc_recovered,
            phy_fectrl_recovered,
            phy_adc_dump_recovered_fe,
            phy_adc_dump_recovered_bt_bb,
            phy_adc_dump_recovered_wifi_bb,
            phy_adc_dump_recovered_modem_datadump,
            phy_fedata_recovered,
            phy_fedata_wifi_recovered,
            phy_iq_estimator_oracle,
            bluetooth_lp_timer_clock,
            coex_lp_clock,
            modem_lpcon_power,
            modem_lpcon_phy_tick,
            lp_aon_radio_clock,
            lp_aon_clkrst,
            phy_memory,
            phy_nrx_recovered_gaps,
            phy_pbus,
            phy_rx_dco_oracle,
        },
    };
    let bus = oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::AnalogBus::new(
        i2c_ana_mst,
        phy_i2c_command_ram,
    );
    let sensor = TemperatureDevice::of_parts(
        lp_periclkrst,
        oer_ip_espressif_tsens_block::Sensor::new(tsens_control),
    );
    Ok(Parts {
        registers,
        bus,
        sensor,
        sar: SarSide::of_part(pmu_sar_i2c),
    })
}

/// The words a comparison with the vendor's steps names, each by its
/// journal place (its block's region and its offset) and the bits it
/// tests: what a tool outside the HAL writes an expectation with.
pub mod words {
    use super::{pac, regions};
    use oer_portable_machine_model::{Region, offset};
    use oer_portable_values_address_space::Offset;

    /// A word of a block on the journal.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub struct Word {
        /// Its block's region.
        pub region: Region,
        /// Its byte offset in the block.
        pub offset: Offset,
    }

    /// `PMU.IMM_HP_CK_POWER_0`: the baseband I2C tie's trigger word.
    pub const BB_I2C_TIE: Word = Word {
        region: regions::pmu::REGION,
        offset: offset!(pac::pmu::imm_hp_ck_power_0::OFFSET),
    };

    /// `PMU.ANA_PERI_PWR_CTRL`: the SAR's analog I2C power and reset.
    pub const SAR_POWER_WORD: Word = Word {
        region: regions::pmu::REGION,
        offset: offset!(pac::pmu::ana_peri_pwr_ctrl::OFFSET),
    };
    /// The SAR's analog I2C powered (`XPD_PERIF_I2C`).
    pub const SAR_POWERED: u32 = pac::pmu::ana_peri_pwr_ctrl::XPD_PERIF_I2C_MASK;
    /// The SAR's analog I2C out of reset (`RSTB_PERIF_I2C`).
    pub const SAR_RESET_RELEASED: u32 = pac::pmu::ana_peri_pwr_ctrl::RSTB_PERIF_I2C_MASK;

    /// `LP_PERI_CLKRST.TSENS_CTRL`: the sensor's clock and reset.
    pub const SENSOR_CLOCK_RESET: Word = Word {
        region: regions::lp_periclkrst::REGION,
        offset: offset!(pac::lp_peri_clkrst::tsens_ctrl::OFFSET),
    };
    /// The sensor's clock enabled (`LP_TSENS_CLK_EN`).
    pub const SENSOR_CLOCK: u32 = pac::lp_peri_clkrst::tsens_ctrl::LP_TSENS_CLK_EN_MASK;
    /// The sensor's reset asserted (`LP_TSENS_RST_EN`).
    pub const SENSOR_RESET: u32 = pac::lp_peri_clkrst::tsens_ctrl::LP_TSENS_RST_EN_MASK;

    /// `LP_TSENS.CTRL`: the sensor's control word.
    pub const SENSOR_CONTROL: Word = Word {
        region: regions::lp_tsens::REGION,
        offset: offset!(oer_ip_espressif_tsens_block::registers::ctrl::OFFSET),
    };
    /// The sensor powered (`POWER_UP`).
    pub const SENSOR_POWER: u32 = oer_ip_espressif_tsens_block::registers::ctrl::POWER_UP_MASK;
}
