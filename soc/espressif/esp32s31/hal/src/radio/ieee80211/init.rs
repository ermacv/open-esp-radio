//! Finite cold preparation of the ESP32-S31 Wi-Fi MAC.
//!
//! The register sequence is recovered from `libpp.a[hal_mac.o]::hal_init`,
//! `mac_txrx_init`, `mac_rxbuf_init`, and `mac_last_rxbuf_init`. It deliberately
//! stops before publishing an RX descriptor base: ownership of the DMA ring
//! remains with the receive ring, whose cold publication takes the open MAC.
//! The MAC core stays held until the prepared MAC is opened; RX stays stopped
//! until the walker is live.

mod cold;

use crate::radio::ieee80211::client::{MacAtRest, PreparedMac, ResetMac};
use crate::radio::ieee80211::registers::{MacPlacement, WifiRxDmaRegisters};
use crate::types::{MacInterface, PhyLowRate};
use oer_ip_espressif_wifi_mac_block::DelaySlot;
use oer_portable_time_contracts_clock::Timer;
use oer_portable_time_values::Duration;

pub use self::cold::{
    coex::{MacCoexEvent, MacCoexPti, MacCoexPtiSource, query_cold_priorities},
    hal_tail::MacSlowClockCalibration,
    handshake::{
        MAC_COLD_HANDSHAKE_DEADLINE, MAC_COLD_HANDSHAKE_RESAMPLE, MacColdStartError,
        MacColdStartOutcome,
    },
    he::{MacTxPowerSource, query_tx_power_table},
};

use self::cold::handshake::run_cold_handshake;

pub use crate::types::MacInterruptMask;

/// Station primary event mask, with TX queue collision disabled.
///
/// The radio interrupt handler publishes it when it activates an epoch; the
/// bit policy itself remains part of the MAC lifecycle. Queue collisions are
/// sampled from TX_COMMON. The separate INT1 HE color source is enabled by HE
/// initialization and is not controlled by this mask.
pub const MAC_STATION_INTERRUPT_MASK: MacInterruptMask = MacInterruptMask::STATION;

/// Platform entropy used by the on-chip branch of `hal_he_set_mac_delay`.
///
/// The vendor OS adapter obtains this from its `_random` callback. Keeping it
/// as a narrow trait prevents the MAC crate from borrowing a chip RNG
/// peripheral or depending on the vendor C ABI.
pub trait MacDelayEntropy {
    fn mac_delay_random(&mut self) -> u32;
}

/// Platform slow-clock calibration used by `hal_timer_update_by_rtc`.
///
/// This is the Rust ownership boundary corresponding to the vendor
/// `_slowclk_cal_get` callback. It keeps the open MAC independent of the
/// vendor function table and of any future platform clock peripheral.
pub trait MacSlowClockCalibrationSource {
    fn mac_slow_clock_calibration(&mut self) -> MacSlowClockCalibration;
}

/// Inputs for the role-neutral Wi-Fi MAC cold transition.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacColdStartConfig {
    /// How long the ready edge may stay unset, counted from the request.
    pub handshake_deadline: Duration,
    pub station_address: [u8; 6],
    pub access_point_address: [u8; 6],
}

/// What the platform and the PHY answer a cold preparation.
pub trait MacColdSources:
    MacCoexPtiSource + MacDelayEntropy + MacSlowClockCalibrationSource + MacTxPowerSource
{
}

impl<S: MacCoexPtiSource + MacDelayEntropy + MacSlowClockCalibrationSource + MacTxPowerSource>
    MacColdSources for S
{
}

impl<M: MacPlacement> ResetMac<M> {
    /// The one cold preparation of this reset, in the Wi-Fi owner's own task:
    /// the role-neutral configuration of the MAC. `platform` answers what the
    /// platform and the PHY give, `walker` is the receive walker's registers,
    /// lent for its enable and its `RX_CONTROL` edges.
    ///
    /// The walker's enable is cleared first: the block's reset sets it, with
    /// BASE at a value of no storage's
    /// (`HW_WIFIMAC_RESET_SETS_WALKER_ENABLE_20261116`), and nothing of the MAC
    /// is asked before the walker is off. The vendor clears it right after the
    /// reset and again in `mac_txrx_init`'s suffix, and so does this one again.
    ///
    /// The ordered MAC writes come from the complete pinned `libpp.a` bodies
    /// named in this module's documentation. The preparation owns no descriptor
    /// storage and leaves the common MAC gates closed: the core's opening is the
    /// next state's, the ring's publication its owner's. The MAC's interrupt
    /// bank is its own owner's, which keeps it masked until the ring's keeper
    /// runs.
    ///
    /// # Errors
    ///
    /// Why the MAC did not start cold, with the MAC at rest: its block is reset
    /// again before its next preparation.
    pub async fn prepare<S: MacColdSources, T: Timer>(
        self,
        walker: &mut WifiRxDmaRegisters<M>,
        platform: &mut S,
        timer: &T,
        config: MacColdStartConfig,
    ) -> Result<(PreparedMac<M>, MacColdStartOutcome), (MacAtRest<M>, MacColdStartError)> {
        let Self { mut access } = self;
        let registers = &mut access.registers;
        walker.clear_mac_rx_walker_enable();
        walker.order_device_accesses();

        // The vendor lifecycle's `wifi_reset_mac()` after `wifi_clock_enable()` is
        // Wi-Fi's level's: this MAC is at its reset.
        let outcome =
            match run_cold_handshake(&mut registers.mac, timer, config.handshake_deadline).await {
                Ok(outcome) => outcome,
                Err(error) => return Err((MacAtRest { access }, error)),
            };
        // The handshake is complete, but no receive addresses or ring exist yet.
        // Keep the core held throughout configuration and the first BASE write.
        registers.mac.hold();

        // Direct prefix, all three exact on-chip HE callback paths, then suffix.
        registers.mac.init_txrx_prefix();
        let delay_slot = DelaySlot::from_random(platform.mac_delay_random());
        registers.mac.init_txrx_callbacks(delay_slot);
        registers.mac.init_txrx_suffix();
        walker.clear_mac_rx_walker_enable();

        // Complete four-queue direct/leaf transaction from `hal_init`.
        registers.mac.init_receive_policies();

        // `mac_rxbuf_init`'s prefix is the receive ring's cold publication's,
        // before its one BASE (`RxRing::publish_cold`).

        registers.mac.init_he_prefix();
        // Complete hal_init_tx_pwr queries its calibrated PHY pairs before its
        // first MAC table write. The fixed Rust value owns that snapshot, of the
        // entries that are read (`TxPowerEntry`); no MAC code retains a pointer
        // into PHY or vendor global state.
        let tx_power = query_tx_power_table(platform);
        registers.mac.init_transmit_power(&tx_power);
        // The vendor's dbg_read_tx_power follows here
        // (`BLOB_LIBPP_DBG_READ_TX_POWER`): 25 more queries of the PHY, their
        // answers dropped. Its ROM reasserts fields of the PHY's that our PHY's
        // initialization owns; ours would compute and drop, so it is not made.
        registers.mac.init_he_suffix();

        // Complete `mac_last_rxbuf_init`, including its three separate enable RMWs.
        registers.mac.init_last_rx_buffer();

        // `phy_disable_low_rate`, invoked by `hal_mac_disable_low_rate`.
        registers.configure_phy_low_rate(PhyLowRate::Disabled);
        // REDUNDANT: the baseband's hang time again: the three callbacks above
        // wrote this value, and nothing between changes it. SOURCE: the pinned
        // `libpp.a`, whose `hal_mac_disable_low_rate` ends in
        // `hal_he_set_bbrxhung_time(0)`; the pair `mac-start`. Not known: an
        // effect of the write beyond its value. So it stays.
        registers.mac.set_bb_rx_hang_time();

        // `hal_crypto_init`: even unencrypted promiscuous frames traverse the
        // common RX crypto bypass block.
        registers.mac.initialize_crypto_bypass();

        // Complete `hal_attenna_init`: 34 RMW edges, including both reverse
        // traversals of the eight queue/vector-bank words.
        registers.mac.init_antenna();

        // Complete direct hal_init tail before its first COEX operation. The OSI
        // callback result retains whether the platform actually supplied a
        // calibration.
        let slow_clock_calibration = platform.mac_slow_clock_calibration();
        registers.mac.init_tail();
        walker.enable_mac_rx_hw_beacon_reload();
        registers.start_timer_update_by_slow_clock(slow_clock_calibration.register_value());

        // Complete seventeen-edge COEX/PTI tail. Query values in the blob's exact
        // callback order before the finite program.
        registers
            .mac
            .init_priorities(query_cold_priorities(platform));

        // The IRQ suffix of `hal_enable_mac`, the station mask's publication,
        // belongs to the MAC bank's owner; the core-enable edge is the opening's.

        // Complete `wifi_set_rx_policy(0)`, which the vendor calls after
        // `hal_init` and before it enables the walker: both interface addresses,
        // each made valid by its publication, then both contexts closed. With both
        // contexts open and no rule set, the MAC took each frame to either address
        // as its own and acknowledged none
        // (`HW_WIFIMAC_ADDRESS_WITHOUT_A_RULE_20261224`); with both closed it took
        // none. The owner of an interface's rule makes its address valid again.
        registers
            .mac
            .publish_address(MacInterface::Station, config.station_address);
        registers
            .mac
            .publish_address(MacInterface::AccessPoint, config.access_point_address);
        registers.mac.disable_receive_policies();

        Ok((PreparedMac { access }, outcome))
    }
}

#[cfg(test)]
mod tests;
