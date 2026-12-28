//! PHY operations spanning physical blocks, with host-testable placements.
#![forbid(unsafe_code)]
use super::{
    agc::ops as agc,
    baseband::ops as bb,
    frequency::ops as frequency,
    registers::{RadioPhyParts, RadioPlacement},
};
use oer_soc_espressif_esp32s31_ip_modem_syscon_block::AgcUpdate;

// SOURCE: ROM_REV0_PHY_AGC. The system update follows all fourteen AGC edges.
pub(crate) fn update_agc<P: RadioPlacement>(parts: &mut RadioPhyParts<P>) {
    agc::update_baseband_registers(&mut parts.phy_agc_oracle);
    parts
        .modem_syscon_radio
        .set_agc_update(AgcUpdate::RegisterUpdatesEnabled);
}
// SOURCE: complete rev0 ROM phy_bb_reg_init.
pub(crate) fn initialize_baseband<P: RadioPlacement>(parts: &mut RadioPhyParts<P>) {
    bb::initialize_baseband_prefix(&mut parts.phy_baseband_config_oracle);
    frequency::initialize_nrx_baseband(&mut parts.phy_frequency_channel_oracle);
    bb::initialize_baseband_middle(&mut parts.phy_baseband_config_oracle);
    parts
        .modem_syscon_radio
        .set_agc_update(AgcUpdate::Initialization);
    bb::initialize_baseband_tail(&mut parts.phy_baseband_config_oracle);
}
// SOURCE: complete rev0 ROM phy_bb_bss_cbw40; its last three writes are the front end's.
pub(crate) fn configure_bss_cbw<P: RadioPlacement>(
    parts: &mut RadioPhyParts<P>,
    width: crate::radio::phy::frequency::PhyChannelWidth,
) {
    use crate::radio::phy::frequency::PhyChannelWidth;
    use oer_soc_espressif_esp32s31_pac::modem_syscon::wifi_bb_cfg::BssCbw40Digital;
    frequency::configure_bss_cbw_prefix(&mut parts.phy_frequency_channel_oracle, width);
    parts.modem_syscon_radio.set_40mhz(match width {
        PhyChannelWidth::Mhz20 => BssCbw40Digital::Disabled,
        PhyChannelWidth::Mhz40SecondaryAbove | PhyChannelWidth::Mhz40SecondaryBelow => {
            BssCbw40Digital::Enabled
        }
    });
}
