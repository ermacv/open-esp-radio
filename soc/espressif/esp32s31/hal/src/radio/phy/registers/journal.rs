//! The PHY owner over a journal of register accesses: every part over the
//! memory of the instance that its placement names, as the parts stand over
//! the device's words.

use oer_ip_espressif_wifi_bb_block::clocked::clocks;
use oer_portable_machine_mmio::{Block, ClockedBy, hook::Hooked};
use oer_portable_machine_model::{Answers, JournalLog, Region};
use oer_soc_espressif_esp32s31_pac::{self as pac, instances};
use oer_soc_espressif_esp32s31_testing_models::regions;

use super::{PhyPlacement, RadioPhyParts, RadioPhyRegisters, RadioPlacement};
use crate::peripherals::temperature_sensor::{Reader, Sensor, SensorSupply};
use crate::radio::{
    domain::{PhyHardware, WithCalibration, WithCoexistence},
    phy::route::PhyRouteState,
};
use crate::system::owner::SensedHardware;

/// The placement of the blocks of the instance `I` over a journal whose test
/// marks it with `M`.
type Journal<'a, A, M, I> = Hooked<'a, JournalLog<A, M>, I>;

impl<A: Answers, M: Copy> ClockedBy<clocks::Bus, WithCalibration>
    for Journal<'_, A, M, instances::WifiBb>
{
}
impl<A: Answers, M: Copy>
    ClockedBy<oer_ip_espressif_coex_block::grant_protect::clocks::Function, WithCoexistence>
    for Journal<'_, A, M, instances::Coex>
{
}

/// The placement of every block over one journal.
pub struct JournalPlacement<'a, A: Answers, M>(core::marker::PhantomData<&'a JournalLog<A, M>>);

impl<'a, A: Answers, M: Copy> PhyPlacement for JournalPlacement<'a, A, M> {
    type Fe = Journal<'a, A, M, instances::Fe>;
    type WifiBb = Journal<'a, A, M, instances::WifiBb>;
    type WifiMac = Journal<'a, A, M, instances::WifiMac>;
}

impl<'a, A: Answers, M: Copy> RadioPlacement for JournalPlacement<'a, A, M> {
    type HpClock = Journal<'a, A, M, instances::HpSysClkrst>;
    type Pmu = Journal<'a, A, M, instances::Pmu>;
    type ModemSyscon = Journal<'a, A, M, instances::ModemSyscon>;
    type ModemLpcon = Journal<'a, A, M, instances::ModemLpcon>;
    type LpAon = Journal<'a, A, M, instances::LpAonClkrst>;
    type LpPeri = Journal<'a, A, M, instances::LpPericlkrst>;
    type Tsens = Journal<'a, A, M, instances::LpTsens>;
    type I2c = Journal<'a, A, M, instances::I2cAnaMst>;
    type I2cRam = Journal<'a, A, M, instances::I2cAnaMstMem>;
    type BtBb = Journal<'a, A, M, instances::BtBb>;
    type ModemDatadump = Journal<'a, A, M, instances::ModemDatadump>;
    type Coex = Journal<'a, A, M, instances::Coex>;
    type Coexistence = crate::radio::modem::ownership::GrantTimerBlock<Self::Coex>;
}

/// Make in `log` the memory of each block that the radio's parts stand over, the PHY's and the MAC's, every word
/// `fill`: for a run that reaches them by address, as executed code does. Parts that are placed make their own.
pub fn stand<A: Answers, M: Copy>(log: &JournalLog<A, M>, fill: u32) {
    log.fill(fill);
    macro_rules! regions {
        ($($instance:ident),* $(,)?) => { [$(Region::of::<instances::$instance>()),*] };
    }
    for region in regions![
        BtBb,
        Coex,
        Fe,
        HpSysClkrst,
        I2cAnaMst,
        I2cAnaMstMem,
        LpAonClkrst,
        LpPericlkrst,
        LpTsens,
        ModemDatadump,
        ModemLpcon,
        ModemPwr,
        ModemSyscon,
        Pmu,
        WifiBb,
        WifiMac,
    ] {
        // One that a part made already stands.
        log.block(region, fill);
    }
}

/// Lend `run` the PHY's registers over `log`, with a fresh
/// route state, as the radio domain lends them to the PHY's right.
pub fn with_hardware<A: Answers, M: Copy, R>(
    log: &JournalLog<A, M>,
    run: impl FnOnce(&mut PhyHardware<'_, JournalPlacement<'_, A, M>, WithCalibration>) -> R,
) -> R {
    with_sensed_hardware(log, |sensed| run(sensed.hardware_mut()))
}

/// [`with_hardware`], with the temperature sensor's reader beside the
/// registers, the sensor taken as powered: its
/// power is its owner's, not the procedure's under test.
pub fn with_sensed_hardware<'l, A: Answers, M: Copy, R>(
    log: &'l JournalLog<A, M>,
    run: impl FnOnce(&mut SensedHardware<'_, JournalPlacement<'l, A, M>, WithCalibration>) -> R,
) -> R {
    with_hardware_and_sensor(log, |hardware, sensor, _supply| {
        let mut range = oer_ip_espressif_tsens_block::RangeSince::Stands;
        run(&mut SensedHardware::new(
            hardware,
            Reader::new(sensor, &mut range),
        ))
    })
}

/// The PHY's registers, the temperature sensor and what it stands on, over
/// `log`, lent to `run`: what a run over a sensor that its driver powers has.
pub fn with_hardware_and_sensor<'l, A: Answers, M: Copy, R>(
    log: &'l JournalLog<A, M>,
    run: impl for<'h> FnOnce(
        PhyHardware<'h, JournalPlacement<'l, A, M>, WithCalibration>,
        &'h mut Sensor<<JournalPlacement<'l, A, M> as RadioPlacement>::Tsens>,
        &'h mut SensorSupply<JournalPlacement<'l, A, M>>,
    ) -> R,
) -> R {
    let Parts {
        mut registers,
        mut bus,
        mut sensor,
        mut sensor_supply,
    } = parts(log);
    let mut restore = PhyRouteState::new(crate::radio::phy::registration::PhyRegistration::new());
    run(
        PhyHardware {
            registers: &mut registers,
            restore: &mut restore,
            bus: &mut bus,
            clocks: WithCalibration::held(),
        },
        &mut sensor,
        &mut sensor_supply,
    )
}

/// The PHY's module, the temperature sensor and what it stands on, over
/// `log`, given to `run`: a radio domain placed over the journal, with the
/// PHY's right and the analog bus, its modem clocks free. What a test of the
/// module's frames, and of the PHY's owner's operations over them, runs on.
pub fn with_phy_module<'l, A: Answers, M: Copy, R>(
    log: &'l JournalLog<A, M>,
    run: impl FnOnce(
        crate::radio::domain::PhyModule<'_, JournalPlacement<'l, A, M>>,
        (
            Sensor<<JournalPlacement<'l, A, M> as RadioPlacement>::Tsens>,
            SensorSupply<JournalPlacement<'l, A, M>>,
        ),
    ) -> R,
) -> R {
    let Parts {
        registers,
        mut bus,
        sensor,
        sensor_supply,
    } = parts(log);
    let mut radio = domain(log, registers);
    let mut right = crate::radio::domain::PhyStateRight::issued();
    let answer = run(
        radio.phy_module(&mut right, &mut bus),
        (sensor, sensor_supply),
    );
    right.returned();
    answer
}

/// The radio's domain over `log`, its modem clocks free: what a
/// test of its operations on another part of the same journal runs on.
pub(crate) fn with_domain<'l, A: Answers, M: Copy, R>(
    log: &'l JournalLog<A, M>,
    run: impl FnOnce(crate::radio::domain::RadioDomain<JournalPlacement<'l, A, M>>) -> R,
) -> R {
    let Parts { registers, .. } = parts(log);
    run(domain(log, registers))
}

/// The radio's domain of `registers`.
fn domain<'l, A: Answers, M: Copy>(
    log: &'l JournalLog<A, M>,
    registers: RadioPhyRegisters<JournalPlacement<'l, A, M>>,
) -> crate::radio::domain::RadioDomain<JournalPlacement<'l, A, M>> {
    let coexistence = crate::radio::modem::ownership::GrantTimerBlock {
        phy_grant_protect_timer: oer_ip_espressif_coex_block::registers::GrantProtect::new(
            Block::hooked(log),
        ),
    };
    let shared_radio = crate::radio::modem::ownership::SharedBasebandParts {
        shared_radio_init_control: modules::wifi_mac::RadioInit::new(Block::hooked(log)),
    };
    crate::radio::domain::RadioDomain::new(
        crate::radio::modem::SharedRadioRegisters {
            radio_phy: registers,
            coexistence,
            shared_radio,
        },
        PhyRouteState::new(crate::radio::phy::registration::PhyRegistration::new()),
        reference(log),
    )
}

/// The radio's share of a clock tree over `log`'s memory. No access.
fn reference<A: Answers, M: Copy>(log: &JournalLog<A, M>) -> crate::radio::domain::Reference {
    let (_trunk, shares) = oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::BootClocks::new(
        pac::hp_sys_clkrst::HpSysClkrstBootClock::<Journal<'_, A, M, instances::HpSysClkrst>>::new(
            Block::hooked(log),
        ),
    )
    .share_out();
    shares.radio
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

/// The modules the parts lie in: the PAC's, and the units' of the front end, of the sensor and of the MAC.
mod modules {
    pub(super) use oer_ip_espressif_fe_block::registers as fe;
    pub(super) use oer_ip_espressif_tsens_block::registers as tsens;
    pub(super) use oer_ip_espressif_wifi_bb_block::registers as wifi_bb;
    pub(super) use oer_ip_espressif_wifi_mac_block::registers as wifi_mac;
    pub(super) use oer_soc_espressif_esp32s31_pac::*;
}

/// The analog bus over a journal.
type Bus<'l, A, M> = oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::AnalogBus<
    Journal<'l, A, M, instances::I2cAnaMst>,
    Journal<'l, A, M, instances::I2cAnaMstMem>,
>;

/// The parts over a journal's memories: the PHY's registers, the analog
/// bus, the temperature sensor and what it stands on.
struct Parts<'l, A: Answers, M: Copy> {
    registers: RadioPhyRegisters<JournalPlacement<'l, A, M>>,
    bus: Bus<'l, A, M>,
    sensor: Sensor<<JournalPlacement<'l, A, M> as RadioPlacement>::Tsens>,
    sensor_supply: SensorSupply<JournalPlacement<'l, A, M>>,
}

/// The parts over `log`.
fn parts<A: Answers, M: Copy>(log: &JournalLog<A, M>) -> Parts<'_, A, M> {
    macro_rules! parts {
        ($($name:ident: $module:ident::$part:ident),* $(,)?) => {
            $(
                let $name = modules::$module::$part::new(Block::hooked(log));
            )*
        };
    }
    parts! {
        phy_agc_oracle_fe: fe::Agc,
        phy_agc_oracle_wifi_bb: wifi_bb::Agc,
        phy_agc_oracle_wifi_bb_brx: wifi_bb::ReceiverAgc,
        phy_baseband_config_oracle_fe: fe::Baseband,
        phy_baseband_config_oracle_wifi_bb: wifi_bb::Configuration,
        phy_baseband_config_oracle_wifi_mac: wifi_mac::I2cTxRate,
        phy_clock_oracle_fe: fe::Clocks,
        phy_clock_oracle_wifi_bb: wifi_bb::Clock,
        phy_frequency_channel_oracle_fe: fe::Frequency,
        phy_frequency_channel_oracle_wifi_bb: wifi_bb::Channel,
        phy_frequency_channel_oracle_wifi_mac: wifi_mac::ChannelOffset,
        hp_sys_clkrst_radio: hp_sys_clkrst::HpSysClkrstRadio,
        modem_lpcon_chip_clocks: modem_lpcon::ModemLpconChipClocks,
        pmu_radio: pmu::PmuRadio,
        pmu_active_ck_power: pmu::PmuActiveCkPower,
        modem_syscon_radio: modem_syscon::ModemSysconRadio,
        modem_syscon_clocks: modem_syscon::ModemSysconClocks,
        modem_syscon_resets: modem_syscon::ModemSysconResets,
        phy_agc_recovered_gaps: wifi_bb::ReceiveSense,
        phy_bb_recovered_gaps: wifi_bb::ChannelCounters,
        phy_brx_recovered_gaps: wifi_bb::ReceiverFrequency,
        phy_btagc_recovered: bt_bb::PhyBtagcRecovered,
        phy_fectrl_recovered: fe::AntennaSwitch,
        phy_adc_dump_recovered_fe: fe::AdcDump,
        phy_adc_dump_recovered_bt_bb: bt_bb::PhyAdcDumpRecoveredBtBb,
        phy_adc_dump_recovered_wifi_bb: wifi_bb::SampleDump,
        phy_adc_dump_recovered_modem_datadump: modem_datadump::PhyAdcDumpRecoveredModemDatadump,
        phy_fedata_recovered: fe::FrontEndData,
        phy_fedata_wifi_recovered: fe::WifiFrontEndData,
        phy_i2c_command_ram: i2c_ana_mst_mem::PhyI2cCommandRam,
        phy_iq_estimator_oracle: fe::Estimator,
        bluetooth_lp_timer_clock: modem_lpcon::BluetoothLpTimerClock,
        coex_lp_clock: modem_lpcon::CoexLpClock,
        modem_lpcon_power: modem_lpcon::ModemLpconPower,
        modem_lpcon_phy_tick: modem_lpcon::ModemLpconPhyTick,
        lp_aon_radio_clock: lp_aonclkrst::LpAonRadioClock,
        lp_aon_clkrst: lp_aonclkrst::LpAonClkrst,
        i2c_ana_mst: i2c_ana_mst::I2cAnaMst,
        phy_memory: fe::PbusMemory,
        phy_nrx_recovered_gaps: wifi_bb::ReceiveChain,
        phy_pbus: fe::Pbus,
        phy_rx_dco_oracle: fe::ReceiveDcOffset,
        lp_periclkrst: lp_peri_clkrst::LpPericlkrst,
        tsens_control: tsens::Control,
        pmu_sar_i2c: pmu::PmuSarI2c,
    }
    let registers = RadioPhyRegisters {
        peripherals: RadioPhyParts {
            phy_agc_oracle_fe,
            phy_agc_oracle_wifi_bb,
            phy_agc_oracle_wifi_bb_brx,
            phy_baseband_config_oracle_fe,
            phy_baseband_config_oracle_wifi_bb,
            phy_baseband_config_oracle_wifi_mac,
            phy_clock_oracle_fe,
            phy_clock_oracle_wifi_bb,
            phy_frequency_channel_oracle_fe,
            phy_frequency_channel_oracle_wifi_bb,
            phy_frequency_channel_oracle_wifi_mac,
            modem_clocks: oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::ModemClocks::new(
                hp_sys_clkrst_radio,
            ),
            modem_lpcon_gates: oer_soc_espressif_esp32s31_ip_modem_lpcon_block::LowPowerGates::new(
                modem_lpcon_chip_clocks,
            ),
            radio_supply: oer_soc_espressif_esp32s31_ip_pmu_block::RadioSupply::new(pmu_radio),
            active_power: oer_soc_espressif_esp32s31_ip_pmu_block::ActivePower::new(
                pmu_active_ck_power,
            ),
            modem_syscon_radio:
                oer_soc_espressif_esp32s31_ip_modem_syscon_block::BasebandConfig::new(
                    modem_syscon_radio,
                ),
            modem_syscon_clocks: oer_soc_espressif_esp32s31_ip_modem_syscon_block::ModemGates::new(
                modem_syscon_clocks,
            ),
            modem_syscon_resets: oer_soc_espressif_esp32s31_ip_modem_syscon_block::ModemResets::new(
                modem_syscon_resets,
            ),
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
            modem_lpcon_power:
                oer_soc_espressif_esp32s31_ip_modem_lpcon_block::LowPowerSources::new(
                    modem_lpcon_power,
                ),
            modem_lpcon_phy_tick: oer_soc_espressif_esp32s31_ip_modem_lpcon_block::PhyTick::new(
                modem_lpcon_phy_tick,
            ),
            rtc_slow_clock: oer_soc_espressif_esp32s31_ip_lp_aon_clkrst_block::RtcSlowClock::new(
                lp_aon_radio_clock,
            ),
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
    Parts {
        registers,
        bus,
        sensor: Sensor::new(tsens_control),
        sensor_supply: SensorSupply::new(
            oer_soc_espressif_esp32s31_ip_lp_periclkrst_block::SensorClock::new(lp_periclkrst),
            oer_soc_espressif_esp32s31_ip_pmu_block::SarSide::new(pmu_sar_i2c),
        ),
    }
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
