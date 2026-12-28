//! PHY register sets assembled from the PAC's unique ownership parts.
//! No register logic or additional claim lives in these compositions.
#![forbid(unsafe_code)]
use oer_ip_espressif_wifi_mac_block::registers as wifi_mac;
use oer_portable_machine_mmio::{At, Placement};
use oer_soc_espressif_esp32s31_pac::{fe, instances, wifi_bb, wifi_bb_brx};

#[cfg(test)]
pub(crate) mod host;
#[cfg(any(test, feature = "test-support"))]
pub mod journal;

/// Placements of the physical blocks a PHY operation spans.
pub trait PhyPlacement {
    type Fe: Placement;
    type WifiBb: Placement;
    type WifiBbBrx: Placement;
    type WifiMac: Placement;
}
/// The chip's generated placements.
pub enum ChipPlacement {}
impl PhyPlacement for ChipPlacement {
    type Fe = At<instances::Fe>;
    type WifiBb = At<instances::WifiBb>;
    type WifiBbBrx = At<instances::WifiBbBrx>;
    type WifiMac = At<instances::WifiMac>;
}
#[cfg(test)]
pub struct HostPlacement<'a>(core::marker::PhantomData<&'a mut [u32]>);
#[cfg(test)]
impl<'a> PhyPlacement for HostPlacement<'a> {
    type Fe = oer_portable_machine_mmio::Host<'a>;
    type WifiBb = oer_portable_machine_mmio::Host<'a>;
    type WifiBbBrx = oer_portable_machine_mmio::Host<'a>;
    type WifiMac = oer_portable_machine_mmio::Host<'a>;
}

/// Exclusive parts used by the phy_agc_oracle operations.
pub struct AgcRegisters<P: PhyPlacement = ChipPlacement> {
    pub(crate) fe: fe::PhyAgcOracleFe<P::Fe>,
    pub(crate) wifi_bb: wifi_bb::PhyAgcOracleWifiBb<P::WifiBb>,
    pub(crate) wifi_bb_brx: wifi_bb_brx::PhyAgcOracleWifiBbBrx<P::WifiBbBrx>,
}

/// Exclusive parts used by the phy_baseband_config_oracle operations.
pub struct BasebandRegisters<P: PhyPlacement = ChipPlacement> {
    pub(crate) fe: fe::PhyBasebandConfigOracleFe<P::Fe>,
    pub(crate) wifi_bb: wifi_bb::PhyBasebandConfigOracleWifiBb<P::WifiBb>,
    pub(crate) wifi_mac: wifi_mac::I2cTxRate<P::WifiMac>,
}

#[cfg(test)]
impl<'a> BasebandRegisters<HostPlacement<'a>> {
    pub(crate) fn host(
        words: &'a mut [u32],
    ) -> Result<Self, oer_portable_machine_mmio::HostTooSmall> {
        const REQUIRED: usize = 7989;
        if words.len() < REQUIRED {
            return Err(oer_portable_machine_mmio::HostTooSmall {
                required: REQUIRED * 4,
                available: words.len() * 4,
            });
        }
        let rest = words;
        let (_, rest) = rest.split_at_mut(0);
        let (fe, rest) = rest.split_at_mut(777);
        let (_, rest) = rest.split_at_mut(3319);
        let (wifi_mac, rest) = rest.split_at_mut(292);
        let (_, rest) = rest.split_at_mut(2780);
        let (wifi_bb, rest) = rest.split_at_mut(821);
        let _ = rest;
        Ok(Self {
            fe: fe::PhyBasebandConfigOracleFe::host(fe)?,
            wifi_bb: wifi_bb::PhyBasebandConfigOracleWifiBb::host(wifi_bb)?,
            wifi_mac: wifi_mac::I2cTxRate::host(wifi_mac)?,
        })
    }
}

/// Exclusive parts used by the phy_clock_oracle operations.
pub struct ClockRegisters<P: PhyPlacement = ChipPlacement> {
    pub(crate) fe: fe::PhyClockOracleFe<P::Fe>,
    pub(crate) wifi_bb: wifi_bb::PhyClockOracleWifiBb<P::WifiBb>,
}

/// Exclusive parts used by the phy_frequency_channel_oracle operations.
pub struct FrequencyRegisters<P: PhyPlacement = ChipPlacement> {
    pub(crate) fe: fe::PhyFrequencyChannelOracleFe<P::Fe>,
    pub(crate) wifi_bb: wifi_bb::PhyFrequencyChannelOracleWifiBb<P::WifiBb>,
    pub(crate) wifi_mac: wifi_mac::ChannelOffset<P::WifiMac>,
}

#[cfg(test)]
impl<'a> FrequencyRegisters<HostPlacement<'a>> {
    pub(crate) fn host(
        words: &'a mut [u32],
    ) -> Result<Self, oer_portable_machine_mmio::HostTooSmall> {
        const REQUIRED: usize = 7994;
        if words.len() < REQUIRED {
            return Err(oer_portable_machine_mmio::HostTooSmall {
                required: REQUIRED * 4,
                available: words.len() * 4,
            });
        }
        let rest = words;
        let (_, rest) = rest.split_at_mut(0);
        let (fe, rest) = rest.split_at_mut(542);
        let (_, rest) = rest.split_at_mut(3554);
        let (wifi_mac, rest) = rest.split_at_mut(257);
        let (_, rest) = rest.split_at_mut(2815);
        let (wifi_bb, rest) = rest.split_at_mut(826);
        let _ = rest;
        Ok(Self {
            fe: fe::PhyFrequencyChannelOracleFe::host(fe)?,
            wifi_bb: wifi_bb::PhyFrequencyChannelOracleWifiBb::host(wifi_bb)?,
            wifi_mac: wifi_mac::ChannelOffset::host(wifi_mac)?,
        })
    }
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
    type Coex: Placement;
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
    pub(crate) phy_agc_oracle: AgcRegisters<P>,
    pub(crate) phy_baseband_config_oracle: BasebandRegisters<P>,
    pub(crate) phy_clock_oracle: ClockRegisters<P>,
    pub(crate) phy_frequency_channel_oracle: FrequencyRegisters<P>,
    pub(crate) hp_sys_clkrst_radio:
        oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::HpSysClkrstRadio<P::HpClock>,
    pub(crate) pmu_radio: oer_soc_espressif_esp32s31_pac::pmu::PmuRadio<P::Pmu>,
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
        oer_soc_espressif_esp32s31_pac::wifi_bb::PhyAgcRecoveredGaps<P::WifiBb>,
    #[expect(
        dead_code,
        reason = "a block of the PHY no operation reads; the PHY's programs name its reader or leave it in the partition"
    )]
    pub(crate) phy_bb_recovered_gaps:
        oer_soc_espressif_esp32s31_pac::wifi_bb::PhyBbRecoveredGaps<P::WifiBb>,
    #[expect(
        dead_code,
        reason = "a block of the PHY no operation reads; the PHY's programs name its reader or leave it in the partition"
    )]
    pub(crate) phy_brx_recovered_gaps:
        oer_soc_espressif_esp32s31_pac::wifi_bb_brx::PhyBrxRecoveredGaps<P::WifiBbBrx>,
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
    pub(crate) phy_fectrl_recovered: oer_soc_espressif_esp32s31_pac::fe::PhyFectrlRecovered<P::Fe>,
    #[expect(
        dead_code,
        reason = "a block of the PHY no operation reads; the PHY's programs name its reader or leave it in the partition"
    )]
    pub(crate) phy_adc_dump_recovered_fe:
        oer_soc_espressif_esp32s31_pac::fe::PhyAdcDumpRecoveredFe<P::Fe>,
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
        oer_soc_espressif_esp32s31_pac::wifi_bb::PhyAdcDumpRecoveredWifiBb<P::WifiBb>,
    #[expect(
        dead_code,
        reason = "a block of the PHY no operation reads; the PHY's programs name its reader or leave it in the partition"
    )]
    pub(crate) phy_adc_dump_recovered_modem_datadump:
        oer_soc_espressif_esp32s31_pac::modem_datadump::PhyAdcDumpRecoveredModemDatadump<
            P::ModemDatadump,
        >,
    pub(crate) phy_fedata_recovered: oer_soc_espressif_esp32s31_pac::fe::PhyFedataRecovered<P::Fe>,
    #[expect(
        dead_code,
        reason = "a block of the PHY no operation reads; the PHY's programs name its reader or leave it in the partition"
    )]
    pub(crate) phy_fedata_wifi_recovered:
        oer_soc_espressif_esp32s31_pac::fe::PhyFedataWifiRecovered<P::Fe>,
    pub(crate) phy_iq_estimator_oracle:
        oer_soc_espressif_esp32s31_pac::fe::PhyIqEstimatorOracle<P::Fe>,
    pub(crate) bluetooth_lp_timer_clock:
        oer_soc_espressif_esp32s31_pac::modem_lpcon::BluetoothLpTimerClock<P::ModemLpcon>,
    pub(crate) coex_lp_clock:
        oer_soc_espressif_esp32s31_pac::modem_lpcon::CoexLpClock<P::ModemLpcon>,
    pub(crate) modem_lpcon_power:
        oer_soc_espressif_esp32s31_ip_modem_lpcon_block::LowPowerSources<P::ModemLpcon>,
    pub(crate) modem_lpcon_phy_tick:
        oer_soc_espressif_esp32s31_ip_modem_lpcon_block::PhyTick<P::ModemLpcon>,
    pub(crate) lp_aon_radio_clock:
        oer_soc_espressif_esp32s31_pac::lp_aonclkrst::LpAonRadioClock<P::LpAon>,
    pub(crate) lp_aon_clkrst: oer_soc_espressif_esp32s31_pac::lp_aonclkrst::LpAonClkrst<P::LpAon>,
    pub(crate) phy_memory: oer_soc_espressif_esp32s31_pac::fe::PhyMemory<P::Fe>,
    #[expect(
        dead_code,
        reason = "a block of the PHY no operation reads; the PHY's programs name its reader or leave it in the partition"
    )]
    pub(crate) phy_nrx_recovered_gaps:
        oer_soc_espressif_esp32s31_pac::wifi_bb::PhyNrxRecoveredGaps<P::WifiBb>,
    pub(crate) phy_pbus: oer_soc_espressif_esp32s31_pac::fe::PhyPbus<P::Fe>,
    pub(crate) phy_rx_dco_oracle: oer_soc_espressif_esp32s31_pac::fe::PhyRxDcoOracle<P::Fe>,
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
                phy_agc_oracle: AgcRegisters {
                    fe: parts.phy_agc_oracle_fe,
                    wifi_bb: parts.phy_agc_oracle_wifi_bb,
                    wifi_bb_brx: parts.phy_agc_oracle_wifi_bb_brx,
                },
                phy_baseband_config_oracle: BasebandRegisters {
                    fe: parts.phy_baseband_config_oracle_fe,
                    wifi_bb: parts.phy_baseband_config_oracle_wifi_bb,
                    wifi_mac: parts.phy_baseband_config_oracle_wifi_mac,
                },
                phy_clock_oracle: ClockRegisters {
                    fe: parts.phy_clock_oracle_fe,
                    wifi_bb: parts.phy_clock_oracle_wifi_bb,
                },
                phy_frequency_channel_oracle: FrequencyRegisters {
                    fe: parts.phy_frequency_channel_oracle_fe,
                    wifi_bb: parts.phy_frequency_channel_oracle_wifi_bb,
                    wifi_mac: parts.phy_frequency_channel_oracle_wifi_mac,
                },
                hp_sys_clkrst_radio: parts.hp_sys_clkrst_radio,
                pmu_radio: parts.pmu_radio,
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
                lp_aon_radio_clock: parts.lp_aon_radio_clock,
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
