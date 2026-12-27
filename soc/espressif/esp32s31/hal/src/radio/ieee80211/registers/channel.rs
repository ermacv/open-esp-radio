//! The MAC's activity, its queues' block for power save, and the words its stop
//! leaves.

use crate::types::MacPowerSaveTxBlock as PowerSaveTxBlock;
use oer_ip_espressif_wifi_mac_block::Open;
use oer_portable_machine_mmio::Fence;
use oer_soc_espressif_esp32s31_pac::modem_pwr::regdma_control::ActiveLink;

use core::ops::Deref;

use oer_ip_espressif_wifi_mac_block::{Mac, Priorities};

use super::{MacPlacement, WifiRadioRegisters};

oer_portable_values_bounded::members! {
    /// A bit of the words `hal_deinit` takes back.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum MacTakenBackBit {
        /// The default priority is enabled.
        DefaultPriority,
        /// `AUX_ENABLE` bit 0, which `hal_deinit` sets.
        StatisticsClear,
        /// `AUX_ENABLE` bit 1, which the cold preparation sets.
        AuxBit1,
        /// The cold handshake asked.
        HandshakeRequest,
        /// The cold handshake answered.
        HandshakeReady,
    }
}

/// The words `hal_deinit` takes back, as they read: what a stop leaves to the
/// block's reset. A probe's observation, which decides nothing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacTakenBackWords {
    /// The three coexistence priorities `hal_deinit` zeroes.
    pub priorities: Priorities,
    /// The bits of the other two words and the default priority's enable that
    /// read set.
    pub set: oer_portable_values_bounded::Set<MacTakenBackBit>,
}

/// The MAC's activity as `CONTROL` reports it: zero once the MAC is idle.
/// What its bits mean apart is not established.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacActivity(oer_portable_values_bounded::bits::U32<3>);

impl MacActivity {
    /// Whether the MAC is idle.
    pub fn is_idle(self) -> bool {
        self.0.get() == 0
    }

    /// The field's number, for a record.
    pub fn number(self) -> u8 {
        self.0.to_u8()
    }
}

impl<M: MacPlacement, S: Deref<Target = Mac<M::Mac>>> WifiRadioRegisters<M, S> {
    /// [`MacTakenBackWords`], each word read once.
    pub fn taken_back_words(&self) -> MacTakenBackWords {
        let aux = self.mac.txrx_suffix.read_aux_enable();
        let handshake = self.mac.cold_handshake.read_cold_handshake_control();
        MacTakenBackWords {
            priorities: self.mac.priorities(),
            set: oer_portable_values_bounded::Set::of_present([
                (
                    self.mac
                        .coex_init
                        .read_default_control()
                        .default_pti_enable(),
                    MacTakenBackBit::DefaultPriority,
                ),
                (
                    aux.hardware_statistics_clear_pulse(),
                    MacTakenBackBit::StatisticsClear,
                ),
                (aux.bit_1_opaque(), MacTakenBackBit::AuxBit1),
                (handshake.request(), MacTakenBackBit::HandshakeRequest),
                (handshake.ready(), MacTakenBackBit::HandshakeReady),
            ]),
        }
    }
}

impl<M: MacPlacement, Q> WifiRadioRegisters<M, Open<M::Mac, Q>> {
    /// Block or unblock the TX queues for station power management.
    ///
    /// SOURCE: complete pinned `libpp[pm.o]::pm_coex_go_to_sleep` and
    /// `pm_coex_schm_process` set bits 19:17 at `0x2010_4cac`, and
    /// `hal_pm_unblock_txq` clears them, each through one fresh-read RMW.
    pub fn set_power_save_tx_block(&mut self, block: PowerSaveTxBlock) {
        self.mac.control.modify_control(|w| {
            w.set_power_save_tx_block(block);
        });
        self.mac.control.order(Fence::All);
    }

    /// The MAC's activity field, which the vendor's stop polls to zero.
    pub fn mac_activity(&self) -> MacActivity {
        MacActivity(self.mac.control.read_control().active_state())
    }

    /// Select the Wi-Fi no-power-save REGDMA link.
    pub fn select_wifi_no_power_save_regdma_link(&mut self) {
        self.power.regdma_control.modify_regdma_control(|w| {
            w.set_active_link(ActiveLink::WifiNoPowerSave);
        });
        self.power.regdma_control.order(Fence::All);
    }
}

/// The MAC's activity as a device model for the journal.
#[cfg(any(test, feature = "test-support"))]
pub mod model;

#[cfg(test)]
mod tests;
