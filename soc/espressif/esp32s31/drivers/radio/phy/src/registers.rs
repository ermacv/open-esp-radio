//! The PHY's registers and what an operation of the PHY is lent of them.

use crate::places::PhyPlaces;
use oer_ip_espressif_fe_block::registers as fe;
use oer_ip_espressif_wifi_bb_block::registers as wifi_bb;
use oer_ip_espressif_wifi_mac_block::registers as wifi_mac;
use oer_portable_machine_mmio::On;
use oer_portable_machine_mmio::RegisterOwner as _;
use oer_soc_espressif_esp32s31_ip_modem_syscon_block::BasebandConfig;
use oer_soc_espressif_esp32s31_ip_pmu_block::{ActivePower, Radio, RadioSupply};

use crate::registers::access::{
    CalibrationAccess, SharedPhyAccess, SharedPhyContext, WifiBusAccess, clocked_blocks_mut,
};

/// The PHY's own power, enable and reset fields, written off by the
/// take-down.
pub mod own_fields;

mod foreign_words;
mod lent;
mod module;
pub use lent::{LentGrant, LentRequest, PhyHardware, PhyLoan};
pub use module::{Calibrating, Clocked, PhyModule, Protecting};

pub mod power_detector;

pub mod prelude;

pub mod access;
mod sensed;
pub use sensed::{SensedHardware, SensorAccess};

#[cfg(test)]
mod entry_tests;
#[cfg(test)]
mod observe_tests;
#[cfg(test)]
pub(crate) mod on_journal;

/// Owned physical register sets for PHY operations.
pub mod partition;
pub use partition::{PhyPartition, PhyRegisters};

/// The placement of the front end of the PHY that `R` lends.
type FrontEnd<R> =
    <<R as crate::registers::access::sealed::SharedPhyAccess>::Placement as PhyPlaces>::FrontEnd;

/// The placement of the Wi-Fi baseband of the PHY that `R` lends.
type Baseband<R> =
    <<R as crate::registers::access::sealed::SharedPhyAccess>::Placement as oer_soc_espressif_esp32s31_drivers_radio_clocks::places::ClockPlaces>::WifiBb;

/// The baseband's automatic gain control and its words of the receive block, lent by `R`.
type LentAgc<'h, R> = wifi_bb::Agc<On<'h, Baseband<R>>>;
type LentReceiverAgc<'h, R> = wifi_bb::ReceiverAgc<On<'h, Baseband<R>>>;

/// The placement of the words of the Wi-Fi MAC's aperture that the PHY that `R` lends has.
type MacWords<R> =
    <<R as crate::registers::access::sealed::SharedPhyAccess>::Placement as oer_soc_espressif_esp32s31_drivers_radio_clocks::places::ClockPlaces>::WifiMac;

/// The placement of the modem's system words of the PHY that `R` lends.
type Modem<R> =
    <<R as crate::registers::access::sealed::SharedPhyAccess>::Placement as oer_soc_espressif_esp32s31_drivers_radio_clocks::places::ClockPlaces>::ModemSystem;

/// The parallel bus to the RF circuits, lent.
pub fn pbus<R: SharedPhyAccess + ?Sized>(registers: &mut R) -> fe::Pbus<On<'_, FrontEnd<R>>> {
    let (blocks, phy) = clocked_blocks_mut(registers);
    blocks.phy_pbus.opened(phy)
}

/// The memory of the tables that PBUS plays, lent.
pub fn pbus_memory<R: SharedPhyAccess + ?Sized>(
    registers: &mut R,
) -> fe::PbusMemory<On<'_, FrontEnd<R>>> {
    let (blocks, phy) = clocked_blocks_mut(registers);
    blocks.phy_memory.opened(phy)
}

/// The estimator of the receiver's I and Q, lent.
pub fn estimator<R: SharedPhyAccess + ?Sized>(
    registers: &mut R,
) -> fe::Estimator<On<'_, FrontEnd<R>>> {
    let (blocks, phy) = clocked_blocks_mut(registers);
    blocks.phy_iq_estimator_oracle.opened(phy)
}

/// The digital correction of the receiver's DC offset, lent.
pub fn receive_dc_offset<R: SharedPhyAccess + ?Sized>(
    registers: &mut R,
) -> fe::ReceiveDcOffset<On<'_, FrontEnd<R>>> {
    let (blocks, phy) = clocked_blocks_mut(registers);
    blocks.phy_rx_dco_oracle.opened(phy)
}

/// The front end's own clocks, with the base index of its tables, lent.
pub fn front_end_clocks<R: SharedPhyAccess + ?Sized>(
    registers: &mut R,
) -> fe::Clocks<On<'_, FrontEnd<R>>> {
    let (blocks, phy) = clocked_blocks_mut(registers);
    blocks.phy_clock_oracle_fe.opened(phy)
}

/// The front end's own settings: its tones, the correction of I and Q, the power detector and the
/// measurement of the transmitter's DC offset, lent.
pub fn front_end_baseband<R: SharedPhyAccess + ?Sized>(
    registers: &mut R,
) -> fe::Baseband<On<'_, FrontEnd<R>>> {
    let (blocks, phy) = clocked_blocks_mut(registers);
    blocks.phy_baseband_config_oracle_fe.opened(phy)
}

/// What a diagnostic reads of the front end's settings: shared, so it writes none of them.
pub struct FrontEndRead<'h, P: PhyPlaces> {
    /// The tones, the correction of I and Q and the power detector.
    pub baseband: &'h fe::Baseband<P::FrontEnd>,
    /// The digital correction of the receiver's DC offset.
    pub receive_dc_offset: &'h fe::ReceiveDcOffset<P::FrontEnd>,
}

/// The front end's settings for a diagnostic's reading.
pub fn front_end_read<R: SharedPhyAccess + ?Sized>(
    registers: &R,
) -> FrontEndRead<'_, R::Placement> {
    let (registers, phy) =
        crate::registers::access::sealed::SharedPhyAccess::clocked_to_read(registers);
    let blocks = &registers;
    FrontEndRead {
        baseband: blocks.phy_baseband_config_oracle_fe.read(phy),
        receive_dc_offset: blocks.phy_rx_dco_oracle.read(phy),
    }
}

/// The channel's frequency and the memory of its records, lent.
pub fn front_end_frequency<R: SharedPhyAccess + ?Sized>(
    registers: &mut R,
) -> fe::Frequency<On<'_, FrontEnd<R>>> {
    let (blocks, phy) = clocked_blocks_mut(registers);
    blocks.phy_frequency_channel_oracle_fe.opened(phy)
}

/// The front end's word of the automatic gain control, lent.
pub fn front_end_agc<R: SharedPhyAccess + ?Sized>(
    registers: &mut R,
) -> fe::Agc<On<'_, FrontEnd<R>>> {
    let (blocks, phy) = clocked_blocks_mut(registers);
    blocks.phy_agc_oracle_fe.opened(phy)
}

/// The front end's data path, whose directions it resets, lent.
pub fn front_end_data<R: SharedPhyAccess + ?Sized>(
    registers: &mut R,
) -> fe::FrontEndData<On<'_, FrontEnd<R>>> {
    let (blocks, phy) = clocked_blocks_mut(registers);
    blocks.phy_fedata_recovered.opened(phy)
}

/// The bus to the analog registers with the memory of its commands, lent.
pub fn analog_bus<R: SharedPhyAccess + ?Sized>(
    registers: &mut R,
) -> crate::places::OpenAnalogBus<
    '_,
    <R as crate::registers::access::sealed::SharedPhyAccess>::Placement,
> {
    crate::registers::access::analog_bus_mut(registers)
}

/// The baseband's automatic gain control, lent.
pub fn baseband_agc<R: SharedPhyAccess + ?Sized>(registers: &mut R) -> LentAgc<'_, R> {
    let (blocks, phy) = clocked_blocks_mut(registers);
    blocks.phy_agc_oracle_wifi_bb.opened(phy)
}

/// The gain control's words of the baseband's receive block, lent with its other words. The receive
/// block answers with its bus's clock alone (HW_S31_WIFI_BB_BRX_NEEDS_WIFI_APB_20261226), so the loan
/// of the calibration's guard is asked, which holds it.
pub fn baseband_receiver_agc<R: CalibrationAccess + ?Sized>(
    registers: &mut R,
) -> (LentReceiverAgc<'_, R>, LentAgc<'_, R>) {
    let (blocks, phy, clocks) =
        crate::registers::access::sealed::CalibrationAccess::clocked_mut(registers);
    (
        blocks.phy_agc_oracle_wifi_bb_brx.opened(clocks),
        blocks.phy_agc_oracle_wifi_bb.opened(phy),
    )
}

/// The baseband's configuration, lent.
pub fn baseband_configuration<R: SharedPhyAccess + ?Sized>(
    registers: &mut R,
) -> wifi_bb::Configuration<On<'_, Baseband<R>>> {
    let (blocks, phy) = clocked_blocks_mut(registers);
    blocks.phy_baseband_config_oracle_wifi_bb.opened(phy)
}

/// The baseband's own clock gate, lent.
pub fn baseband_clock<R: SharedPhyAccess + ?Sized>(
    registers: &mut R,
) -> wifi_bb::Clock<On<'_, Baseband<R>>> {
    let (blocks, phy) = clocked_blocks_mut(registers);
    blocks.phy_clock_oracle_wifi_bb.opened(phy)
}

/// The channel's width and frequency in the baseband, lent.
pub fn baseband_channel<R: SharedPhyAccess + ?Sized>(
    registers: &mut R,
) -> wifi_bb::Channel<On<'_, Baseband<R>>> {
    let (blocks, phy) = clocked_blocks_mut(registers);
    blocks.phy_frequency_channel_oracle_wifi_bb.opened(phy)
}

/// The channel's place in the MAC's aperture, lent. The word lies behind the clock of Wi-Fi's register bus, which the
/// loan has to show.
///
/// ```compile_fail,E0277
/// use oer_soc_espressif_esp32s31_drivers_radio_phy::registers::{Clocked, mac_channel_offset};
/// fn placed(clocked: &mut Clocked<'_>) {
///     let _ = mac_channel_offset(&mut clocked.hardware());
/// }
/// ```
pub fn mac_channel_offset<R: WifiBusAccess + ?Sized>(
    registers: &mut R,
) -> wifi_mac::ChannelOffset<On<'_, MacWords<R>>> {
    let (registers, bus) =
        crate::registers::access::sealed::WifiBusAccess::beside_wifi_mut(registers);
    registers.phy_frequency_channel_oracle_wifi_mac.opened(bus)
}

/// The transmit rate's word of the analog bus in the MAC's aperture, lent.
pub fn mac_i2c_tx_rate<R: WifiBusAccess + ?Sized>(
    registers: &mut R,
) -> wifi_mac::I2cTxRate<On<'_, MacWords<R>>> {
    let (registers, bus) =
        crate::registers::access::sealed::WifiBusAccess::beside_wifi_mut(registers);
    registers.phy_baseband_config_oracle_wifi_mac.opened(bus)
}

/// What the PMU gives the radio, lent: the RF circuits' power and the tie of the baseband's analog
/// bus.
pub fn radio_supply<R: SharedPhyAccess + ?Sized>(
    registers: &mut R,
) -> RadioSupply<
    On<
        '_,
        <R::Placement as oer_soc_espressif_esp32s31_drivers_radio_clocks::places::ClockPlaces>::Pmu,
    >,
> {
    RadioSupply::new(
        crate::registers::access::phy_blocks_mut(registers)
            .pmu_radio
            .lent(),
    )
}

/// The active state's clock power, lent: the front end's and its baseband's are the PHY's.
pub fn active_power<R: SharedPhyAccess + ?Sized>(
    registers: &mut R,
) -> ActivePower<
    Radio,
    On<
        '_,
        <R::Placement as oer_soc_espressif_esp32s31_drivers_radio_clocks::places::ClockPlaces>::Pmu,
    >,
> {
    ActivePower::new(
        crate::registers::access::phy_blocks_mut(registers)
            .pmu_active_ck_power
            .lent(),
    )
}

/// The baseband's settings in the modem's system words, lent. The word is the PHY's: at the vendor
/// every writer of it is a `phy_*` function (BLOB_S31_WIFI_BB_CFG_WRITERS_20261214).
pub fn modem_baseband<R: SharedPhyAccess + ?Sized>(
    registers: &mut R,
) -> BasebandConfig<On<'_, Modem<R>>> {
    let (blocks, phy) = clocked_blocks_mut(registers);
    BasebandConfig::new(blocks.modem_syscon_radio.opened(phy))
}

/// The Wi-Fi baseband's enable as it stands.
///
/// SOURCE: ROM_REV0_PHY_PBUS: complete `phy_pbus_force_mode` loads `MODEM_SYSCON.WIFI_BB_CFG` and
/// branches on `WIFI_ENABLE` (bit 1): the vendor's own read of the bit (Blobray
/// `register-accesses`, the rev0 ROM).
pub fn wifi_baseband(
    registers: &impl SharedPhyContext,
) -> oer_soc_espressif_esp32s31_ip_modem_syscon_block::WifiEnable {
    let (registers, phy) =
        crate::registers::access::sealed::SharedPhyAccess::clocked_to_read(registers);
    registers
        .modem_syscon_radio
        .read(phy)
        .read_wifi_bb_cfg()
        .wifi_enable()
}
