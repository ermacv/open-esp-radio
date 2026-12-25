//! Finite cold preparation of the ESP32-S31 Wi-Fi MAC.
//!
//! The register sequence is recovered from `libpp.a[hal_mac.o]::hal_init`,
//! `mac_txrx_init`, `mac_rxbuf_init`, and `mac_last_rxbuf_init`. It deliberately
//! stops before publishing an RX descriptor base: ownership of the DMA ring
//! remains with the receive ring, whose cold publication takes the open MAC.
//! The MAC core stays held until the prepared MAC is opened; RX stays stopped
//! until the walker is live.

mod cold;

use crate::radio::ieee80211::client::{PreparedMac, ReadyMac, ResetMac, StartingMac};
use crate::radio::ieee80211::registers::{MacPlacement, WifiRxDmaRegisters};
use crate::types::{MacInterface, PhyLowRate};
use oer_ip_espressif_wifi_mac_block::{ColdStart, DelaySlot};

pub use self::cold::{
    coex::{MacCoexEvent, MacCoexPti, MacCoexPtiSource, query_cold_priorities},
    hal_tail::MacSlowClockCalibration,
    he::{MacTxPowerSource, query_tx_power_table},
};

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

/// What the MAC answered to one look at its ready edge.
#[must_use = "a MAC that was asked to start goes on, or home by its block's reset"]
pub enum Started<M: MacPlacement> {
    /// It is ready to be configured.
    Ready(ReadyMac<M>),
    /// Not yet: it is looked at again, or given up.
    Pending(StartingMac<M>),
}

impl<M: MacPlacement> ResetMac<M> {
    /// The first part of the one cold preparation of this reset: the MAC is asked to start.
    /// `walker` is the receive walker's registers, lent for its enable.
    ///
    /// The walker's enable is cleared first: the block's reset sets it, with
    /// BASE at a value of no storage's
    /// (`HW_WIFIMAC_RESET_SETS_WALKER_ENABLE_20261116`), and nothing of the MAC
    /// is asked before the walker is off. The vendor clears it right after the
    /// reset and again in `mac_txrx_init`'s suffix, and so does [`ReadyMac::configure`] again.
    ///
    /// The vendor's `wifi_reset_mac()` after `wifi_clock_enable()` is Wi-Fi's level's: this MAC is
    /// at its reset.
    pub fn begin_cold_start(self, walker: &mut WifiRxDmaRegisters<M>) -> StartingMac<M> {
        let Self { mut access } = self;
        walker.clear_mac_rx_walker_enable();
        walker.order_device_accesses();
        access.registers.mac.request_cold_start();
        StartingMac { access }
    }
}

impl<M: MacPlacement> StartingMac<M> {
    /// The second part: the ready edge, looked at once. How often and how long is its caller's.
    ///
    /// SOURCE: complete pinned `libpp[hal_mac.o]::hal_init`, offsets `0x00..0x3a`; the vendor waits
    /// forever for the edge. Its interrupt cleanup after it (mask and clear every MAC event) is
    /// the run's, which clears both banks as it opens them.
    pub fn look(self) -> Started<M> {
        let Self { access } = self;
        match access.registers.mac.cold_start() {
            ColdStart::Ready => Started::Ready(ReadyMac { access }),
            ColdStart::Pending => Started::Pending(Self { access }),
        }
    }
}

impl<M: MacPlacement> ReadyMac<M> {
    /// The last part: the role-neutral configuration of the MAC, one stretch without a wait.
    /// `platform` answers what the platform and the PHY give, `walker` is the receive walker's
    /// registers, lent for its enable and its `RX_CONTROL` edges.
    ///
    /// The ordered MAC writes come from the complete pinned `libpp.a` bodies
    /// named in this module's documentation. The preparation owns no descriptor
    /// storage and leaves the common MAC gates closed: the core's opening is the
    /// next state's, the ring's publication its owner's. The MAC's interrupt
    /// bank is its own owner's, which keeps it masked until the ring's keeper
    /// runs.
    pub fn configure<S: MacColdSources>(
        self,
        walker: &mut WifiRxDmaRegisters<M>,
        platform: &mut S,
        config: MacColdStartConfig,
    ) -> PreparedMac<M> {
        let Self { mut access } = self;
        let registers = &mut access.registers;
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

        // The IRQ suffix of `hal_enable_mac`, the bank's enable, is the run's
        // (`OpenMac::open_interrupts`); the core-enable edge is the opening's.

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

        PreparedMac { access }
    }
}

#[cfg(test)]
mod tests;
