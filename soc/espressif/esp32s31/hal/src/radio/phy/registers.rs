//! PHY register sets assembled from the PAC's unique ownership parts.
//! No register logic or additional claim lives in these compositions.
#![forbid(unsafe_code)]
use oer_ip_espressif_fe_block::registers as fe;
use oer_ip_espressif_wifi_bb_block::clocked::clocks;
use oer_ip_espressif_wifi_bb_block::registers as wifi_bb;
use oer_ip_espressif_wifi_mac_block::registers as wifi_mac;
use oer_portable_machine_mmio::{At, ClockedBy, Placement};
use oer_soc_espressif_esp32s31_pac::instances;

use crate::radio::domain::{WithCalibration, WithCoexistence};

#[cfg(test)]
pub(crate) mod host;
#[cfg(any(test, feature = "test-support"))]
pub mod journal;

/// Placements of the physical blocks a PHY operation spans.
pub trait PhyPlacement {
    type Fe: Placement;
    /// The placement of the baseband's parts, whose receive block's clock runs while the PHY's
    /// calibration module holds it.
    type WifiBb: Placement + ClockedBy<clocks::Bus, WithCalibration>;
    type WifiMac: Placement;
}
/// The chip's generated placements.
pub enum ChipPlacement {}
impl PhyPlacement for ChipPlacement {
    type Fe = At<instances::Fe>;
    type WifiBb = At<instances::WifiBb>;
    type WifiMac = At<instances::WifiMac>;
}
/// The calibration module of the PHY's clocks holds `CLK_WIFI_APB_EN`.
impl ClockedBy<clocks::Bus, WithCalibration> for At<instances::WifiBb> {}
/// The coexistence module of the modem's clocks holds `CLK_COEX_EN`.
impl ClockedBy<oer_ip_espressif_coex_block::grant_protect::clocks::Function, WithCoexistence>
    for At<instances::Coex>
{
}
#[cfg(test)]
impl ClockedBy<oer_ip_espressif_coex_block::grant_protect::clocks::Function, WithCoexistence>
    for oer_portable_machine_mmio::Host<'_>
{
}
#[cfg(test)]
impl ClockedBy<clocks::Bus, WithCalibration> for oer_portable_machine_mmio::Host<'_> {}
#[cfg(test)]
pub struct HostPlacement<'a>(core::marker::PhantomData<&'a mut [u32]>);
#[cfg(test)]
impl<'a> PhyPlacement for HostPlacement<'a> {
    type Fe = oer_portable_machine_mmio::Host<'a>;
    type WifiBb = oer_portable_machine_mmio::Host<'a>;
    type WifiMac = oer_portable_machine_mmio::Host<'a>;
}

/// Placements of the shared modem, analog bus and low-power blocks.
pub trait RadioPlacement: PhyPlacement {
    type HpClock: Placement;
    type Pmu: Placement;
    type ModemSyscon: Placement;
    type ModemLpcon: Placement;
    type LpAon: Placement;
    type LpPeri: Placement;
    type Tsens: Placement;
    type I2c: Placement;
    type I2cRam: Placement;
    type BtBb: Placement;
    type ModemDatadump: Placement;
    /// The coexistence's block, whose clock runs while its module is held.
    type Coex: Placement
        + ClockedBy<oer_ip_espressif_coex_block::grant_protect::clocks::Function, WithCoexistence>;
    /// The coexistence blocks the radio domain holds at this placement.
    type Coexistence: crate::radio::modem::ownership::CoexistenceBlocks<Self::Coex>;
}
impl RadioPlacement for ChipPlacement {
    type HpClock = At<oer_soc_espressif_esp32s31_pac::instances::HpSysClkrst>;
    type Pmu = At<oer_soc_espressif_esp32s31_pac::instances::Pmu>;
    type ModemSyscon = At<oer_soc_espressif_esp32s31_pac::instances::ModemSyscon>;
    type ModemLpcon = At<oer_soc_espressif_esp32s31_pac::instances::ModemLpcon>;
    type LpAon = At<oer_soc_espressif_esp32s31_pac::instances::LpAonClkrst>;
    type LpPeri = At<oer_soc_espressif_esp32s31_pac::instances::LpPericlkrst>;
    type Tsens = At<oer_soc_espressif_esp32s31_pac::instances::LpTsens>;
    type I2c = At<oer_soc_espressif_esp32s31_pac::instances::I2cAnaMst>;
    type I2cRam = At<oer_soc_espressif_esp32s31_pac::instances::I2cAnaMstMem>;
    type BtBb = At<oer_soc_espressif_esp32s31_pac::instances::BtBb>;
    type ModemDatadump = At<oer_soc_espressif_esp32s31_pac::instances::ModemDatadump>;
    type Coex = At<oer_soc_espressif_esp32s31_pac::instances::Coex>;
    type Coexistence = oer_soc_espressif_esp32s31_pac::ownership::CoexistencePeripherals;
}
#[cfg(test)]
impl<'a> RadioPlacement for HostPlacement<'a> {
    type HpClock = oer_portable_machine_mmio::Host<'a>;
    type Pmu = oer_portable_machine_mmio::Host<'a>;
    type ModemSyscon = oer_portable_machine_mmio::Host<'a>;
    type ModemLpcon = oer_portable_machine_mmio::Host<'a>;
    type LpAon = oer_portable_machine_mmio::Host<'a>;
    type LpPeri = oer_portable_machine_mmio::Host<'a>;
    type Tsens = oer_portable_machine_mmio::Host<'a>;
    type I2c = oer_portable_machine_mmio::Host<'a>;
    type I2cRam = oer_portable_machine_mmio::Host<'a>;
    type BtBb = oer_portable_machine_mmio::Host<'a>;
    type ModemDatadump = oer_portable_machine_mmio::Host<'a>;
    type Coex = oer_portable_machine_mmio::Host<'a>;
    type Coexistence =
        crate::radio::modem::ownership::GrantTimerBlock<oer_portable_machine_mmio::Host<'a>>;
}

/// The physical PHY and modem parts retained by the shared radio owner.
pub(crate) struct RadioPhyParts<P: RadioPlacement = ChipPlacement> {
    pub(crate) phy_agc_oracle_fe: fe::Agc<P::Fe>,
    pub(crate) phy_agc_oracle_wifi_bb: wifi_bb::Agc<P::WifiBb>,
    pub(crate) phy_agc_oracle_wifi_bb_brx: wifi_bb::ReceiverAgc<P::WifiBb>,
    pub(crate) phy_baseband_config_oracle_fe: fe::Baseband<P::Fe>,
    pub(crate) phy_baseband_config_oracle_wifi_bb: wifi_bb::Configuration<P::WifiBb>,
    pub(crate) phy_baseband_config_oracle_wifi_mac: wifi_mac::I2cTxRate<P::WifiMac>,
    pub(crate) phy_clock_oracle_fe: fe::Clocks<P::Fe>,
    pub(crate) phy_clock_oracle_wifi_bb: wifi_bb::Clock<P::WifiBb>,
    pub(crate) phy_frequency_channel_oracle_fe: fe::Frequency<P::Fe>,
    pub(crate) phy_frequency_channel_oracle_wifi_bb: wifi_bb::Channel<P::WifiBb>,
    pub(crate) phy_frequency_channel_oracle_wifi_mac: wifi_mac::ChannelOffset<P::WifiMac>,
    /// The modem's clock from the chip's tree.
    pub(crate) modem_clocks:
        oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::ModemClocks<P::HpClock>,
    /// The gates of the modem's low-power side.
    pub(crate) modem_lpcon_gates:
        oer_soc_espressif_esp32s31_ip_modem_lpcon_block::LowPowerGates<P::ModemLpcon>,
    /// What the PMU gives the radio.
    pub(crate) radio_supply: oer_soc_espressif_esp32s31_ip_pmu_block::RadioSupply<P::Pmu>,
    /// The active state's clock power, in the radio's stage.
    pub(crate) active_power: oer_soc_espressif_esp32s31_ip_pmu_block::ActivePower<
        oer_soc_espressif_esp32s31_ip_pmu_block::Radio,
        P::Pmu,
    >,
    pub(crate) modem_syscon_radio:
        oer_soc_espressif_esp32s31_ip_modem_syscon_block::BasebandConfig<P::ModemSyscon>,
    pub(crate) modem_syscon_clocks:
        oer_soc_espressif_esp32s31_ip_modem_syscon_block::ModemGates<P::ModemSyscon>,
    /// The resets of the modem's blocks, which it lends.
    pub(crate) modem_syscon_resets:
        oer_soc_espressif_esp32s31_ip_modem_syscon_block::ModemResets<P::ModemSyscon>,
    #[expect(
        dead_code,
        reason = "a block of the PHY no operation reads; the PHY's programs name its reader or leave it in the partition"
    )]
    pub(crate) phy_agc_recovered_gaps:
        oer_ip_espressif_wifi_bb_block::registers::ReceiveSense<P::WifiBb>,
    #[expect(
        dead_code,
        reason = "a block of the PHY no operation reads; the PHY's programs name its reader or leave it in the partition"
    )]
    pub(crate) phy_bb_recovered_gaps:
        oer_ip_espressif_wifi_bb_block::registers::ChannelCounters<P::WifiBb>,
    #[expect(
        dead_code,
        reason = "a block of the PHY no operation reads; the PHY's programs name its reader or leave it in the partition"
    )]
    pub(crate) phy_brx_recovered_gaps:
        oer_ip_espressif_wifi_bb_block::registers::ReceiverFrequency<P::WifiBb>,
    #[expect(
        dead_code,
        reason = "a block of the PHY no operation reads; the PHY's programs name its reader or leave it in the partition"
    )]
    pub(crate) phy_btagc_recovered:
        oer_soc_espressif_esp32s31_pac::bt_bb::PhyBtagcRecovered<P::BtBb>,
    #[expect(
        dead_code,
        reason = "a block of the PHY no operation reads; the PHY's programs name its reader or leave it in the partition"
    )]
    pub(crate) phy_fectrl_recovered: oer_ip_espressif_fe_block::registers::AntennaSwitch<P::Fe>,
    #[expect(
        dead_code,
        reason = "a block of the PHY no operation reads; the PHY's programs name its reader or leave it in the partition"
    )]
    pub(crate) phy_adc_dump_recovered_fe: oer_ip_espressif_fe_block::registers::AdcDump<P::Fe>,
    #[expect(
        dead_code,
        reason = "a block of the PHY no operation reads; the PHY's programs name its reader or leave it in the partition"
    )]
    pub(crate) phy_adc_dump_recovered_bt_bb:
        oer_soc_espressif_esp32s31_pac::bt_bb::PhyAdcDumpRecoveredBtBb<P::BtBb>,
    #[expect(
        dead_code,
        reason = "a block of the PHY no operation reads; the PHY's programs name its reader or leave it in the partition"
    )]
    pub(crate) phy_adc_dump_recovered_wifi_bb:
        oer_ip_espressif_wifi_bb_block::registers::SampleDump<P::WifiBb>,
    #[expect(
        dead_code,
        reason = "a block of the PHY no operation reads; the PHY's programs name its reader or leave it in the partition"
    )]
    pub(crate) phy_adc_dump_recovered_modem_datadump:
        oer_soc_espressif_esp32s31_pac::modem_datadump::PhyAdcDumpRecoveredModemDatadump<
            P::ModemDatadump,
        >,
    pub(crate) phy_fedata_recovered: oer_ip_espressif_fe_block::registers::FrontEndData<P::Fe>,
    #[expect(
        dead_code,
        reason = "a block of the PHY no operation reads; the PHY's programs name its reader or leave it in the partition"
    )]
    pub(crate) phy_fedata_wifi_recovered:
        oer_ip_espressif_fe_block::registers::WifiFrontEndData<P::Fe>,
    pub(crate) phy_iq_estimator_oracle: oer_ip_espressif_fe_block::registers::Estimator<P::Fe>,
    pub(crate) bluetooth_lp_timer_clock:
        oer_soc_espressif_esp32s31_pac::modem_lpcon::BluetoothLpTimerClock<P::ModemLpcon>,
    pub(crate) coex_lp_clock:
        oer_soc_espressif_esp32s31_pac::modem_lpcon::CoexLpClock<P::ModemLpcon>,
    pub(crate) modem_lpcon_power:
        oer_soc_espressif_esp32s31_ip_modem_lpcon_block::LowPowerSources<P::ModemLpcon>,
    pub(crate) modem_lpcon_phy_tick:
        oer_soc_espressif_esp32s31_ip_modem_lpcon_block::PhyTick<P::ModemLpcon>,
    pub(crate) rtc_slow_clock:
        oer_soc_espressif_esp32s31_ip_lp_aon_clkrst_block::RtcSlowClock<P::LpAon>,
    pub(crate) lp_aon_clkrst: oer_soc_espressif_esp32s31_pac::lp_aonclkrst::LpAonClkrst<P::LpAon>,
    pub(crate) phy_memory: oer_ip_espressif_fe_block::registers::PbusMemory<P::Fe>,
    #[expect(
        dead_code,
        reason = "a block of the PHY no operation reads; the PHY's programs name its reader or leave it in the partition"
    )]
    pub(crate) phy_nrx_recovered_gaps:
        oer_ip_espressif_wifi_bb_block::registers::ReceiveChain<P::WifiBb>,
    pub(crate) phy_pbus: oer_ip_espressif_fe_block::registers::Pbus<P::Fe>,
    pub(crate) phy_rx_dco_oracle: oer_ip_espressif_fe_block::registers::ReceiveDcOffset<P::Fe>,
}

/// Shared PHY/modem ownership, assembled by the reset root.
pub struct RadioPhyRegisters<P: RadioPlacement = ChipPlacement> {
    pub(crate) peripherals: RadioPhyParts<P>,
}

impl RadioPhyRegisters {
    /// Consume the generated ownership partition of the PHY.
    pub(crate) fn new(
        parts: oer_soc_espressif_esp32s31_pac::ownership::RadioPhyPeripherals,
    ) -> Self {
        Self {
            peripherals: RadioPhyParts {
                phy_agc_oracle_fe: parts.phy_agc_oracle_fe,
                phy_agc_oracle_wifi_bb: parts.phy_agc_oracle_wifi_bb,
                phy_agc_oracle_wifi_bb_brx: parts.phy_agc_oracle_wifi_bb_brx,
                phy_baseband_config_oracle_fe: parts.phy_baseband_config_oracle_fe,
                phy_baseband_config_oracle_wifi_bb: parts.phy_baseband_config_oracle_wifi_bb,
                phy_baseband_config_oracle_wifi_mac: parts.phy_baseband_config_oracle_wifi_mac,
                phy_clock_oracle_fe: parts.phy_clock_oracle_fe,
                phy_clock_oracle_wifi_bb: parts.phy_clock_oracle_wifi_bb,
                phy_frequency_channel_oracle_fe: parts.phy_frequency_channel_oracle_fe,
                phy_frequency_channel_oracle_wifi_bb: parts.phy_frequency_channel_oracle_wifi_bb,
                phy_frequency_channel_oracle_wifi_mac: parts.phy_frequency_channel_oracle_wifi_mac,
                modem_clocks: oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::ModemClocks::new(
                    parts.hp_sys_clkrst_radio,
                ),
                modem_lpcon_gates:
                    oer_soc_espressif_esp32s31_ip_modem_lpcon_block::LowPowerGates::new(
                        parts.modem_lpcon_chip_clocks,
                    ),
                radio_supply: oer_soc_espressif_esp32s31_ip_pmu_block::RadioSupply::new(
                    parts.pmu_radio,
                ),
                active_power: oer_soc_espressif_esp32s31_ip_pmu_block::ActivePower::new(
                    parts.pmu_active_ck_power,
                ),
                modem_syscon_radio:
                    oer_soc_espressif_esp32s31_ip_modem_syscon_block::BasebandConfig::new(
                        parts.modem_syscon_radio,
                    ),
                modem_syscon_clocks:
                    oer_soc_espressif_esp32s31_ip_modem_syscon_block::ModemGates::new(
                        parts.modem_syscon_clocks,
                    ),
                modem_syscon_resets:
                    oer_soc_espressif_esp32s31_ip_modem_syscon_block::ModemResets::new(
                        parts.modem_syscon_resets,
                    ),
                phy_agc_recovered_gaps: parts.phy_agc_recovered_gaps,
                phy_bb_recovered_gaps: parts.phy_bb_recovered_gaps,
                phy_brx_recovered_gaps: parts.phy_brx_recovered_gaps,
                phy_btagc_recovered: parts.phy_btagc_recovered,
                phy_fectrl_recovered: parts.phy_fectrl_recovered,
                phy_adc_dump_recovered_fe: parts.phy_adc_dump_recovered_fe,
                phy_adc_dump_recovered_bt_bb: parts.phy_adc_dump_recovered_bt_bb,
                phy_adc_dump_recovered_wifi_bb: parts.phy_adc_dump_recovered_wifi_bb,
                phy_adc_dump_recovered_modem_datadump: parts.phy_adc_dump_recovered_modem_datadump,
                phy_fedata_recovered: parts.phy_fedata_recovered,
                phy_fedata_wifi_recovered: parts.phy_fedata_wifi_recovered,
                phy_iq_estimator_oracle: parts.phy_iq_estimator_oracle,
                bluetooth_lp_timer_clock: parts.bluetooth_lp_timer_clock,
                coex_lp_clock: parts.coex_lp_clock,
                modem_lpcon_power:
                    oer_soc_espressif_esp32s31_ip_modem_lpcon_block::LowPowerSources::new(
                        parts.modem_lpcon_power,
                    ),
                modem_lpcon_phy_tick: oer_soc_espressif_esp32s31_ip_modem_lpcon_block::PhyTick::new(
                    parts.modem_lpcon_phy_tick,
                ),
                rtc_slow_clock:
                    oer_soc_espressif_esp32s31_ip_lp_aon_clkrst_block::RtcSlowClock::new(
                        parts.lp_aon_radio_clock,
                    ),
                lp_aon_clkrst: parts.lp_aon_clkrst,
                phy_memory: parts.phy_memory,
                phy_nrx_recovered_gaps: parts.phy_nrx_recovered_gaps,
                phy_pbus: parts.phy_pbus,
                phy_rx_dco_oracle: parts.phy_rx_dco_oracle,
            },
        }
    }
}

/// Lend the analog bus's master the PHY is lent to one whole transaction
/// of [`oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block`].
pub fn analog_master<A: crate::system::owner::SharedPhyAccess + ?Sized>(
    registers: &mut A,
) -> oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::Master<
    '_,
    <A::Placement as RadioPlacement>::I2c,
> {
    crate::system::owner::analog_bus_mut(registers).master()
}
