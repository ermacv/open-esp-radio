//! PHY register sets assembled from the PAC's unique ownership parts.
//! No register logic or additional claim lives in these compositions.
#![forbid(unsafe_code)]
use oer_ip_espressif_fe_block::registers as fe;
use oer_ip_espressif_wifi_bb_block::registers::{self as wifi_bb, conditions::Published};
use oer_ip_espressif_wifi_mac_block::registers as wifi_mac;
use oer_portable_machine_mmio::Shut;
use oer_soc_espressif_esp32s31_pac::{
    instances, modem_lpcon, modem_syscon,
    ownership::{CoexistencePeripherals, RadioPhyPeripherals, SharedRadioPeripherals},
};

use crate::radio::places::RadioPlaces;
use oer_portable_machine_mmio::{ChipPlaces, Places};

/// The physical parts of the PHY. What stands behind a gate is shut: the front
/// end's parts and the baseband's before its receive block open by the PHY's module ([`WithPhy`](crate::radio::clocks::WithPhy)), the PHY's words in the MAC's block by
/// Wi-Fi's bus ([`WifiBusHeld`](crate::radio::clocks::WifiBusHeld)).
pub(crate) struct RadioPhyParts<P: RadioPlaces = ChipPlaces> {
    pub(crate) phy_agc_oracle_fe: Shut<fe::Agc<P::FrontEnd>, fe::clocks::Bus>,
    pub(crate) phy_agc_oracle_wifi_bb: Shut<wifi_bb::Agc<P::WifiBb>, Published>,
    pub(crate) phy_agc_oracle_wifi_bb_brx:
        Shut<wifi_bb::ReceiverAgc<P::WifiBb>, wifi_bb::clocks::Bus>,
    pub(crate) phy_baseband_config_oracle_fe: Shut<fe::Baseband<P::FrontEnd>, fe::clocks::Bus>,
    pub(crate) phy_baseband_config_oracle_wifi_bb:
        Shut<wifi_bb::Configuration<P::WifiBb>, Published>,
    pub(crate) phy_baseband_config_oracle_wifi_mac:
        Shut<wifi_mac::I2cTxRate<P::WifiMac>, wifi_mac::clocks::Bus>,
    pub(crate) phy_clock_oracle_fe: Shut<fe::Clocks<P::FrontEnd>, fe::clocks::Bus>,
    pub(crate) phy_clock_oracle_wifi_bb: Shut<wifi_bb::Clock<P::WifiBb>, Published>,
    pub(crate) phy_frequency_channel_oracle_fe: Shut<fe::Frequency<P::FrontEnd>, fe::clocks::Bus>,
    pub(crate) phy_frequency_channel_oracle_wifi_bb: Shut<wifi_bb::Channel<P::WifiBb>, Published>,
    pub(crate) phy_frequency_channel_oracle_wifi_mac:
        Shut<wifi_mac::ChannelOffset<P::WifiMac>, wifi_mac::clocks::Bus>,
    /// What the PMU gives the radio.
    pub(crate) radio_supply:
        oer_soc_espressif_esp32s31_ip_pmu_block::RadioSupply<P::At<instances::Pmu>>,
    /// The active state's clock power, in the radio's stage.
    pub(crate) active_power: oer_soc_espressif_esp32s31_ip_pmu_block::ActivePower<
        oer_soc_espressif_esp32s31_ip_pmu_block::Radio,
        P::At<instances::Pmu>,
    >,
    pub(crate) modem_syscon_radio:
        Shut<modem_syscon::ModemSysconRadio<P::ModemSystem>, modem_syscon::clocks::Bus>,
    pub(crate) phy_fedata_recovered: Shut<fe::FrontEndData<P::FrontEnd>, fe::clocks::Bus>,
    pub(crate) phy_iq_estimator_oracle: Shut<fe::Estimator<P::FrontEnd>, fe::clocks::Bus>,
    pub(crate) modem_lpcon_phy_tick:
        Shut<modem_lpcon::ModemLpconPhyTick<P::LowPower>, modem_lpcon::clocks::Bus>,
    pub(crate) lp_aon_clkrst:
        oer_soc_espressif_esp32s31_pac::lp_aonclkrst::LpAonClkrst<P::At<instances::LpAonClkrst>>,
    pub(crate) phy_memory: Shut<fe::PbusMemory<P::FrontEnd>, fe::clocks::Bus>,
    pub(crate) phy_pbus: Shut<fe::Pbus<P::FrontEnd>, fe::clocks::Bus>,
    pub(crate) phy_rx_dco_oracle: Shut<fe::ReceiveDcOffset<P::FrontEnd>, fe::clocks::Bus>,
}

/// The registers that every operation of the PHY is lent.
pub struct RadioPhyRegisters<P: RadioPlaces = ChipPlaces> {
    pub(crate) peripherals: RadioPhyParts<P>,
}

impl<P: RadioPlaces> RadioPhyRegisters<P> {
    /// Consume the generated ownership partition of the PHY.
    pub fn new(parts: RadioPhyPeripherals<P>) -> Self {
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
                radio_supply: oer_soc_espressif_esp32s31_ip_pmu_block::RadioSupply::new(
                    parts.pmu_radio,
                ),
                active_power: oer_soc_espressif_esp32s31_ip_pmu_block::ActivePower::new(
                    parts.pmu_active_ck_power,
                ),
                modem_syscon_radio: parts.modem_syscon_radio,
                phy_fedata_recovered: parts.phy_fedata_recovered,
                phy_iq_estimator_oracle: parts.phy_iq_estimator_oracle,
                modem_lpcon_phy_tick: parts.modem_lpcon_phy_tick,
                lp_aon_clkrst: parts.lp_aon_clkrst,
                phy_memory: parts.phy_memory,
                phy_pbus: parts.phy_pbus,
                phy_rx_dco_oracle: parts.phy_rx_dco_oracle,
            },
        }
    }
}

/// The PHY's grant-protect timer, shut behind the coexistence's clock.
pub type GrantTimer<C> = Shut<
    oer_ip_espressif_coex_block::registers::GrantProtect<C>,
    oer_ip_espressif_coex_block::registers::clocks::Function,
>;

/// All that is the PHY's: the registers of its operations, the timer of its request to the coexistence's
/// arbiter, and the word that the start of any radio writes in the MAC's block, which the PHY writes back
/// behind that block's reset ([`Self::write_back_in_the_mac`]). Whoever holds it by `&mut` is the one who may use
/// the PHY.
///
/// ```compile_fail,E0277
/// use oer_soc_espressif_esp32s31_hal::radio::phy::PhyPartition;
/// fn requires_clone<T: Clone>() {}
/// requires_clone::<PhyPartition>();
/// ```
#[must_use = "dropping the PHY's partition permanently loses its registers"]
pub struct PhyPartition<P: RadioPlaces = ChipPlaces> {
    pub(crate) registers: RadioPhyRegisters<P>,
    pub(crate) grant_timer: GrantTimer<P::Coex>,
    pub(crate) radio_init: Shut<wifi_mac::RadioInit<P::WifiMac>, wifi_mac::clocks::Bus>,
}

impl<P: RadioPlaces> PhyPartition<P> {
    /// Over the generated partitions. No MMIO.
    pub fn new(
        phy: RadioPhyPeripherals<P>,
        CoexistencePeripherals {
            phy_grant_protect_timer,
        }: CoexistencePeripherals<P>,
        SharedRadioPeripherals {
            shared_radio_init_control,
        }: SharedRadioPeripherals<P>,
    ) -> Self {
        Self {
            registers: RadioPhyRegisters::new(phy),
            grant_timer: phy_grant_protect_timer,
            radio_init: shared_radio_init_control,
        }
    }
}

/// Lend the analog bus's master the PHY is lent to one whole transaction
/// of [`oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block`].
pub fn analog_master<A: crate::radio::owner::SharedPhyAccess + ?Sized>(
    registers: &mut A,
) -> oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::Master<
    '_,
    <A::Placement as Places>::At<instances::I2cAnaMst>,
> {
    crate::radio::owner::analog_bus_mut(registers).into_master()
}
