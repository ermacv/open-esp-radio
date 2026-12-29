//! phy register and hardware operations.

use crate::radio::places::{Places, RadioPlaces};
use oer_ip_espressif_fe_block::registers as fe;
use oer_ip_espressif_wifi_bb_block::{clocked::Clocked, registers as wifi_bb};
use oer_ip_espressif_wifi_mac_block::registers as wifi_mac;
use oer_soc_espressif_esp32s31_ip_modem_syscon_block::BasebandConfig;
use oer_soc_espressif_esp32s31_ip_pmu_block::{ActivePower, Radio, RadioSupply};
use oer_soc_espressif_esp32s31_pac::instances;

use crate::system::owner::{CalibrationAccess, SharedPhyAccess, SharedPhyContext};

/// The PHY's own power, enable and reset fields, written off by the
/// take-down.
pub mod own_fields;

pub mod power_detector;

/// The radio's power, clock and reset words for a diagnostic record.
pub mod power_words;

pub mod prelude;

#[cfg(test)]
mod entry_tests;
#[cfg(test)]
mod observe_tests;
#[cfg(test)]
pub(crate) mod on_journal;

/// Owned physical register sets for PHY operations.
pub mod registers;
pub use registers::RadioPhyRegisters;

/// The width of a tuned channel, which the radio's domain and its MAC's reset are told.
pub use oer_ip_espressif_wifi_bb_block::channel::PhyChannelWidth;

/// The placement of the front end of the PHY that `R` lends.
type FrontEnd<R> =
    <<R as crate::system::owner::sealed::SharedPhyAccess>::Placement as Places>::At<instances::Fe>;

/// The placement of the Wi-Fi baseband of the PHY that `R` lends.
type Baseband<R> =
    <<R as crate::system::owner::sealed::SharedPhyAccess>::Placement as RadioPlaces>::WifiBb;

/// The placement of the words of the Wi-Fi MAC's aperture that the PHY that `R` lends has.
type MacWords<R> =
    <<R as crate::system::owner::sealed::SharedPhyAccess>::Placement as RadioPlaces>::WifiMac;

/// The placement of the modem's system words of the PHY that `R` lends.
type Modem<R> = <<R as crate::system::owner::sealed::SharedPhyAccess>::Placement as Places>::At<
    instances::ModemSyscon,
>;

/// The parallel bus to the RF circuits, lent.
pub fn pbus<R: SharedPhyAccess + ?Sized>(registers: &mut R) -> &mut fe::Pbus<FrontEnd<R>> {
    &mut crate::phy_blocks_mut(registers).phy_pbus
}

/// The memory of the tables that PBUS plays, lent.
pub fn pbus_memory<R: SharedPhyAccess + ?Sized>(
    registers: &mut R,
) -> &mut fe::PbusMemory<FrontEnd<R>> {
    &mut crate::phy_blocks_mut(registers).phy_memory
}

/// The estimator of the receiver's I and Q, lent.
pub fn estimator<R: SharedPhyAccess + ?Sized>(
    registers: &mut R,
) -> &mut fe::Estimator<FrontEnd<R>> {
    &mut crate::phy_blocks_mut(registers).phy_iq_estimator_oracle
}

/// The digital correction of the receiver's DC offset, lent.
pub fn receive_dc_offset<R: SharedPhyAccess + ?Sized>(
    registers: &mut R,
) -> &mut fe::ReceiveDcOffset<FrontEnd<R>> {
    &mut crate::phy_blocks_mut(registers).phy_rx_dco_oracle
}

/// The front end's own clocks, with the base index of its tables, lent.
pub fn front_end_clocks<R: SharedPhyAccess + ?Sized>(
    registers: &mut R,
) -> &mut fe::Clocks<FrontEnd<R>> {
    &mut crate::phy_blocks_mut(registers).phy_clock_oracle_fe
}

/// The front end's own settings: its tones, the correction of I and Q, the power detector and the
/// measurement of the transmitter's DC offset, lent.
pub fn front_end_baseband<R: SharedPhyAccess + ?Sized>(
    registers: &mut R,
) -> &mut fe::Baseband<FrontEnd<R>> {
    &mut crate::phy_blocks_mut(registers).phy_baseband_config_oracle_fe
}

/// What a diagnostic reads of the front end's settings: shared, so it writes none of them.
pub struct FrontEndRead<'h, P: RadioPlaces> {
    /// The tones, the correction of I and Q and the power detector.
    pub baseband: &'h fe::Baseband<P::At<instances::Fe>>,
    /// The digital correction of the receiver's DC offset.
    pub receive_dc_offset: &'h fe::ReceiveDcOffset<P::At<instances::Fe>>,
}

/// The front end's settings for a diagnostic's reading.
pub fn front_end_read<R: SharedPhyAccess + ?Sized>(
    registers: &R,
) -> FrontEndRead<'_, R::Placement> {
    let blocks = crate::phy_blocks(registers);
    FrontEndRead {
        baseband: &blocks.phy_baseband_config_oracle_fe,
        receive_dc_offset: &blocks.phy_rx_dco_oracle,
    }
}

/// The channel's frequency and the memory of its records, lent.
pub fn front_end_frequency<R: SharedPhyAccess + ?Sized>(
    registers: &mut R,
) -> &mut fe::Frequency<FrontEnd<R>> {
    &mut crate::phy_blocks_mut(registers).phy_frequency_channel_oracle_fe
}

/// The front end's word of the automatic gain control, lent.
pub fn front_end_agc<R: SharedPhyAccess + ?Sized>(registers: &mut R) -> &mut fe::Agc<FrontEnd<R>> {
    &mut crate::phy_blocks_mut(registers).phy_agc_oracle_fe
}

/// The front end's data path, whose directions it resets, lent.
pub fn front_end_data<R: SharedPhyAccess + ?Sized>(
    registers: &mut R,
) -> &mut fe::FrontEndData<FrontEnd<R>> {
    &mut crate::phy_blocks_mut(registers).phy_fedata_recovered
}

/// The bus to the analog registers with the memory of its commands, lent.
pub fn analog_bus<R: SharedPhyAccess + ?Sized>(
    registers: &mut R,
) -> &mut crate::radio::places::RadioAnalogBus<
    <R as crate::system::owner::sealed::SharedPhyAccess>::Placement,
> {
    crate::system::owner::analog_bus_mut(registers)
}

/// The baseband's automatic gain control, lent.
pub fn baseband_agc<R: SharedPhyAccess + ?Sized>(
    registers: &mut R,
) -> &mut wifi_bb::Agc<Baseband<R>> {
    &mut crate::phy_blocks_mut(registers).phy_agc_oracle_wifi_bb
}

/// The gain control's words of the baseband's receive block, lent with its other words. The receive
/// block answers with its bus's clock alone (HW_S31_WIFI_BB_BRX_NEEDS_WIFI_APB_20261226), so the loan
/// of the calibration's guard is asked, which holds it.
pub fn baseband_receiver_agc<R: CalibrationAccess + ?Sized>(
    registers: &mut R,
) -> (
    Clocked<'_, wifi_bb::ReceiverAgc<Baseband<R>>>,
    &mut wifi_bb::Agc<Baseband<R>>,
) {
    let (registers, clocks) =
        crate::system::owner::sealed::CalibrationAccess::clocked_mut(registers);
    let blocks = &mut registers.peripherals;
    (
        blocks.phy_agc_oracle_wifi_bb_brx.clocked(clocks),
        &mut blocks.phy_agc_oracle_wifi_bb,
    )
}

/// The baseband's configuration, lent.
pub fn baseband_configuration<R: SharedPhyAccess + ?Sized>(
    registers: &mut R,
) -> &mut wifi_bb::Configuration<Baseband<R>> {
    &mut crate::phy_blocks_mut(registers).phy_baseband_config_oracle_wifi_bb
}

/// The baseband's own clock gate, lent.
pub fn baseband_clock<R: SharedPhyAccess + ?Sized>(
    registers: &mut R,
) -> &mut wifi_bb::Clock<Baseband<R>> {
    &mut crate::phy_blocks_mut(registers).phy_clock_oracle_wifi_bb
}

/// The channel's width and frequency in the baseband, lent.
pub fn baseband_channel<R: SharedPhyAccess + ?Sized>(
    registers: &mut R,
) -> &mut wifi_bb::Channel<Baseband<R>> {
    &mut crate::phy_blocks_mut(registers).phy_frequency_channel_oracle_wifi_bb
}

/// The channel's place in the MAC's aperture, lent.
pub fn mac_channel_offset<R: SharedPhyAccess + ?Sized>(
    registers: &mut R,
) -> &mut wifi_mac::ChannelOffset<MacWords<R>> {
    &mut crate::phy_blocks_mut(registers).phy_frequency_channel_oracle_wifi_mac
}

/// The transmit rate's word of the analog bus in the MAC's aperture, lent.
pub fn mac_i2c_tx_rate<R: SharedPhyAccess + ?Sized>(
    registers: &mut R,
) -> &mut wifi_mac::I2cTxRate<MacWords<R>> {
    &mut crate::phy_blocks_mut(registers).phy_baseband_config_oracle_wifi_mac
}

/// What the PMU gives the radio, lent: the RF circuits' power and the tie of the baseband's analog
/// bus.
pub fn radio_supply<R: SharedPhyAccess + ?Sized>(
    registers: &mut R,
) -> &mut RadioSupply<<R::Placement as Places>::At<instances::Pmu>> {
    &mut crate::phy_blocks_mut(registers).radio_supply
}

/// The active state's clock power, lent: the front end's and its baseband's are the PHY's.
pub fn active_power<R: SharedPhyAccess + ?Sized>(
    registers: &mut R,
) -> &mut ActivePower<Radio, <R::Placement as Places>::At<instances::Pmu>> {
    &mut crate::phy_blocks_mut(registers).active_power
}

/// The baseband's settings in the modem's system words, lent. The word is the PHY's: at the vendor
/// every writer of it is a `phy_*` function (BLOB_S31_WIFI_BB_CFG_WRITERS_20261214).
pub fn modem_baseband<R: SharedPhyAccess + ?Sized>(
    registers: &mut R,
) -> &mut BasebandConfig<Modem<R>> {
    &mut crate::phy_blocks_mut(registers).modem_syscon_radio
}

/// The Wi-Fi baseband's enable as it stands.
///
/// SOURCE: ROM_REV0_PHY_PBUS: complete `phy_pbus_force_mode` loads `MODEM_SYSCON.WIFI_BB_CFG` and
/// branches on `WIFI_ENABLE` (bit 1): the vendor's own read of the bit (Blobray
/// `register-accesses`, the rev0 ROM).
pub fn wifi_baseband(registers: &impl SharedPhyContext) -> crate::types::PhyWifiEnable {
    crate::phy_blocks(registers)
        .modem_syscon_radio
        .read()
        .wifi_enable()
}

/// MEASURE (762/3, not for a merge): the noise floor's code.
#[cfg_attr(
    target_arch = "riscv32",
    expect(
        unsafe_code,
        reason = "a measure: a word of Wi-Fi's, read inside a pass"
    )
)]
pub fn trial_noise_floor() -> u32 {
    #[cfg(target_arch = "riscv32")]
    {
        // SAFETY: a measure: one volatile load of a word of the baseband, its clocks held by the pass.
        unsafe { core::ptr::read_volatile(0x2010_708c as *const u32) & 0xfff }
    }
    #[cfg(not(target_arch = "riscv32"))]
    0
}
