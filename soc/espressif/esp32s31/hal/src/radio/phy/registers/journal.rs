//! The PHY owner over a journal of register accesses: every part over the
//! memory of the instance that its placement names, as the parts stand over
//! the device's words.

use oer_portable_machine_mmio::{Block, Shut};
use oer_portable_machine_model::{Answers, JournalLog, Region};
use oer_soc_espressif_esp32s31_pac::{self as pac, instances};
use oer_soc_espressif_esp32s31_testing_models::regions;

use super::{RadioPhyParts, RadioPhyRegisters};
use crate::peripherals::temperature_sensor::{Reader, Sensor, SensorSupply, ShutSensor};
use crate::radio::domain::{PhyHardware, WifiBusHeld, WithCalibration, WithPhy};
use crate::radio::places::journal::{InJournal, JournalPlaces};
use crate::system::owner::SensedHardware;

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

/// Lend `run` the PHY's registers over `log`, as the radio domain lends them to the PHY's right.
pub fn with_hardware<A: Answers, M: Copy, R>(
    log: &JournalLog<A, M>,
    run: impl FnOnce(&mut PhyHardware<'_, JournalPlaces<'_, A, M>, WithCalibration>) -> R,
) -> R {
    with_sensed_hardware(log, |sensed| run(sensed.hardware_mut()))
}

/// [`with_hardware`], with the temperature sensor's reader beside the
/// registers, the sensor taken as powered: its
/// power is its owner's, not the procedure's under test.
pub fn with_sensed_hardware<'l, A: Answers, M: Copy, R>(
    log: &'l JournalLog<A, M>,
    run: impl FnOnce(&mut SensedHardware<'_, JournalPlaces<'l, A, M>, WithCalibration>) -> R,
) -> R {
    with_hardware_and_sensor(log, |hardware, sensor, _supply| {
        let mut range = oer_ip_espressif_tsens_block::RangeSince::Stands;
        run(&mut SensedHardware::new(
            hardware,
            Reader::new(Sensor::new(sensor.opened(&())), &mut range),
        ))
    })
}

/// The PHY's registers, the temperature sensor and what it stands on, over
/// `log`, lent to `run`: what a run over a sensor that its driver powers has.
pub fn with_hardware_and_sensor<'l, A: Answers, M: Copy, R>(
    log: &'l JournalLog<A, M>,
    run: impl for<'h> FnOnce(
        PhyHardware<'h, JournalPlaces<'l, A, M>, WithCalibration>,
        &'h mut ShutSensor<InJournal<'l, A, M, instances::LpTsens>>,
        &'h mut SensorSupply<JournalPlaces<'l, A, M>>,
    ) -> R,
) -> R {
    let Parts {
        mut registers,
        mut bus,
        mut sensor,
        mut sensor_supply,
    } = parts(log);
    run(
        PhyHardware {
            registers: &mut registers,
            bus: &mut bus,
            phy: WithPhy::held(),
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
        crate::radio::domain::PhyModule<'_, JournalPlaces<'l, A, M>>,
        (
            ShutSensor<InJournal<'l, A, M, instances::LpTsens>>,
            SensorSupply<JournalPlaces<'l, A, M>>,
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

/// What Wi-Fi's level lends a tuning, taken as it stands: a journal whose registers answer by the facts tells whether the
/// clock was on ([`hold_wifi`]).
pub const WIFI_BUS: WifiBusHeld = WifiBusHeld::by_a_module();

/// Wi-Fi's module held beside the PHY's, as its level holds it from its start on: the words of the MAC that the PHY
/// writes in a tuning lie behind its clocks.
pub fn hold_wifi<P: crate::radio::places::RadioPlaces>(
    module: &mut crate::radio::domain::PhyModule<'_, P>,
) {
    module.radio().hold_wifi();
}

/// The end of [`hold_wifi`], as Wi-Fi's level ends before the PHY does.
pub fn release_wifi<P: crate::radio::places::RadioPlaces>(
    module: &mut crate::radio::domain::PhyModule<'_, P>,
) {
    module.radio().wifi_held().release();
}

/// The radio's domain over `log`, its modem clocks free: what a
/// test of its operations on another part of the same journal runs on.
pub(crate) fn with_domain<'l, A: Answers, M: Copy, R>(
    log: &'l JournalLog<A, M>,
    run: impl FnOnce(crate::radio::domain::RadioDomain<JournalPlaces<'l, A, M>>) -> R,
) -> R {
    let Parts { registers, .. } = parts(log);
    run(domain(log, registers))
}

/// The radio's domain of `registers`.
fn domain<'l, A: Answers, M: Copy>(
    log: &'l JournalLog<A, M>,
    registers: RadioPhyRegisters<JournalPlaces<'l, A, M>>,
) -> crate::radio::domain::RadioDomain<JournalPlaces<'l, A, M>> {
    let coexistence = crate::radio::modem::ownership::GrantTimerBlock {
        phy_grant_protect_timer: Shut::new(
            oer_ip_espressif_coex_block::registers::GrantProtect::new(Block::hooked(log)),
        ),
    };
    let shared_radio = crate::radio::modem::ownership::SharedBasebandParts {
        shared_radio_init_control: Shut::new(modules::wifi_mac::RadioInit::new(Block::hooked(log))),
    };
    crate::radio::domain::RadioDomain::new(
        crate::radio::modem::SharedRadioRegisters {
            radio_phy: registers,
            coexistence,
            shared_radio,
        },
        reference(log),
    )
}

/// The radio's share of a clock tree over `log`'s memory. No access.
fn reference<A: Answers, M: Copy>(log: &JournalLog<A, M>) -> crate::radio::domain::Reference {
    let (_trunk, shares) = oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::BootClocks::new(
        pac::hp_sys_clkrst::HpSysClkrstBootClock::<InJournal<'_, A, M, instances::HpSysClkrst>>::new(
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
    InJournal<'l, A, M, instances::I2cAnaMst>,
    InJournal<'l, A, M, instances::I2cAnaMstMem>,
>;

/// The parts over a journal's memories: the PHY's registers, the analog
/// bus, the temperature sensor and what it stands on.
struct Parts<'l, A: Answers, M: Copy> {
    registers: RadioPhyRegisters<JournalPlaces<'l, A, M>>,
    bus: Bus<'l, A, M>,
    sensor: ShutSensor<InJournal<'l, A, M, instances::LpTsens>>,
    sensor_supply: SensorSupply<JournalPlaces<'l, A, M>>,
}

/// The parts over `log`.
fn parts<A: Answers, M: Copy>(log: &JournalLog<A, M>) -> Parts<'_, A, M> {
    macro_rules! parts {
        ($($name:ident: $module:ident::$part:ident),* $(,)?) => {
            $(
                let $name = modules::$module::$part::new(Block::hooked(log));
            )*
        };
        (shut: $($name:ident: $module:ident::$part:ident),* $(,)?) => {
            $(
                let $name = Shut::new(modules::$module::$part::new(Block::hooked(log)));
            )*
        };
    }
    parts! { shut:
        phy_agc_oracle_fe: fe::Agc,
        phy_agc_oracle_wifi_bb_brx: wifi_bb::ReceiverAgc,
        phy_baseband_config_oracle_fe: fe::Baseband,
        phy_baseband_config_oracle_wifi_mac: wifi_mac::I2cTxRate,
        phy_clock_oracle_fe: fe::Clocks,
        phy_frequency_channel_oracle_fe: fe::Frequency,
        phy_frequency_channel_oracle_wifi_mac: wifi_mac::ChannelOffset,
        modem_lpcon_chip_clocks: modem_lpcon::ModemLpconChipClocks,
        phy_fedata_recovered: fe::FrontEndData,
        phy_iq_estimator_oracle: fe::Estimator,
        bluetooth_lp_timer_clock: modem_lpcon::BluetoothLpTimerClock,
        coex_lp_clock: modem_lpcon::CoexLpClock,
        modem_lpcon_power: modem_lpcon::ModemLpconPower,
        modem_lpcon_phy_tick: modem_lpcon::ModemLpconPhyTick,
        phy_memory: fe::PbusMemory,
        phy_pbus: fe::Pbus,
        phy_rx_dco_oracle: fe::ReceiveDcOffset,
    }
    parts! {
        phy_agc_oracle_wifi_bb: wifi_bb::Agc,
        phy_baseband_config_oracle_wifi_bb: wifi_bb::Configuration,
        phy_clock_oracle_wifi_bb: wifi_bb::Clock,
        phy_frequency_channel_oracle_wifi_bb: wifi_bb::Channel,
        hp_sys_clkrst_radio: hp_sys_clkrst::HpSysClkrstRadio,
        pmu_radio: pmu::PmuRadio,
        pmu_active_ck_power: pmu::PmuActiveCkPower,
        modem_syscon_radio: modem_syscon::ModemSysconRadio,
        modem_syscon_clocks: modem_syscon::ModemSysconClocks,
        modem_syscon_resets: modem_syscon::ModemSysconResets,
        phy_i2c_command_ram: i2c_ana_mst_mem::PhyI2cCommandRam,
        lp_aon_radio_clock: lp_aonclkrst::LpAonRadioClock,
        lp_aon_clkrst: lp_aonclkrst::LpAonClkrst,
        i2c_ana_mst: i2c_ana_mst::I2cAnaMst,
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
            modem_lpcon_chip_clocks,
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
            phy_fedata_recovered,
            phy_iq_estimator_oracle,
            bluetooth_lp_timer_clock,
            coex_lp_clock,
            modem_lpcon_power,
            modem_lpcon_phy_tick,
            rtc_slow_clock: oer_soc_espressif_esp32s31_ip_lp_aon_clkrst_block::RtcSlowClock::new(
                lp_aon_radio_clock,
            ),
            lp_aon_clkrst,
            phy_memory,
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
        sensor: ShutSensor::new(tsens_control),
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

    /// `LP_AON_CLKRST.RTC_SAR2_PWDET_CCT`: the SAR2's mode as the power detector.
    pub const POWER_DETECTOR_MODE: Word = Word {
        region: regions::lp_aon_clkrst::REGION,
        offset: offset!(pac::lp_aonclkrst::rtc_sar2_pwdet_cct::OFFSET),
    };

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
    /// `LP_TSENS.CLK_CONF`: the word of the readout path, which the vendor opens and nobody here.
    pub const SENSOR_READOUT: Word = Word {
        region: regions::lp_tsens::REGION,
        offset: offset!(oer_ip_espressif_tsens_block::registers::clk_conf::OFFSET),
    };
    /// The sensor powered (`POWER_UP`).
    pub const SENSOR_POWER: u32 = oer_ip_espressif_tsens_block::registers::ctrl::POWER_UP_MASK;

    /// `WIFI_MAC.CHANNEL_TX_OFFSET_CONTROL`: the MAC's word that a tuning writes.
    pub const MAC_CHANNEL: Word = Word {
        region: regions::wifi_mac::REGION,
        offset: offset!(
            oer_ip_espressif_wifi_mac_block::registers::channel_tx_offset_control::OFFSET
        ),
    };
    /// The primary 20 MHz channel's place in it (`PRIMARY_20_CHANNEL_OFFSET`).
    pub const PRIMARY_PLACE: u32 = oer_ip_espressif_wifi_mac_block::registers::channel_tx_offset_control::PRIMARY_20_CHANNEL_OFFSET_MASK;
}
