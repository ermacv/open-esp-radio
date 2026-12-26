//! The right to the MAC's four ordinary transmit queues, and what it does.
//!
//! The right lies in the open MAC ([`OpenMac`]) and is lent from it
//! ([`MacTransmit`]): so it ends with the opening, and the next one makes
//! another. Whether a queue holds a chain is the state of the device that
//! starts it: no queue's state is read to learn it.
//!
//! The MAC's reset after a stop ends every queue's chain
//! (`HW_WIFIMAC_RESET_TX_CHAIN_UNCHANGED_20261118`); its proof is the MAC at
//! its reset ([`ResetMac`]), which lends the queues once more, for the device
//! to settle those chains.
//!
//! A port that sends nothing gives the right up for the opening
//! ([`OpenMac::without_transmit`]): its MAC has no chain to cut.
//!
//! [`OpenMac`]: crate::radio::ieee80211::client::OpenMac
//! [`OpenMac::without_transmit`]: crate::radio::ieee80211::client::OpenMac::without_transmit
//! [`ResetMac`]: crate::radio::ieee80211::client::ResetMac

use oer_ip_espressif_wifi_mac_block::{
    Mac, MacTxAbortOutcome, MacTxBlockAckCompletion, MacTxCollided, MacTxCompleted,
    MacTxCompletionObservation, MacTxDetachStuck, MacTxEnds, MacTxProgram, MacTxQueueAborted,
    MacTxQueueIndex, MacTxTimedOut,
};
use oer_portable_values_bounded::Index;

use crate::layouts::DmaWindow;
use crate::radio::ieee80211::dma::transmit::TxInstallation;
use crate::radio::ieee80211::registers::{Chip, MacPlacement};
use oer_portable_memory_dma::arena::Brand;

/// The right to the four queues, as the type of an open MAC that sends names
/// it.
pub enum TxQueues {}

/// The right given up: the type of an open MAC that starts no chain until its
/// reset.
pub enum NoTransmit {}

/// The four queues, lent from the MAC that has the right to them.
///
/// Nothing but a MAC lends them:
///
/// ```compile_fail,E0451
/// use oer_ip_espressif_wifi_mac_block::Mac;
/// use oer_portable_machine_mmio::At;
/// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::Chip;
/// use oer_soc_espressif_esp32s31_pac::instances::WifiMac;
/// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::tx_queue::MacTransmit;
/// fn of(mac: &mut Mac<At<WifiMac>>) -> MacTransmit<'_, Chip> {
///     MacTransmit { mac }
/// }
/// ```
///
/// and one that gave the right up lends none:
///
/// ```compile_fail,E0599
/// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::OpenMac;
/// fn silent(open: OpenMac) {
///     let mut open = open.without_transmit();
///     let _queues = open.transmit();
/// }
/// ```
pub struct MacTransmit<'m, M: MacPlacement = Chip> {
    mac: &'m mut Mac<M::Mac>,
}

impl<'m, M: MacPlacement> MacTransmit<'m, M> {
    pub(crate) const fn of(mac: &'m mut Mac<M::Mac>) -> Self {
        Self { mac }
    }

    /// The queues over `registers` a host test lends, as over the journal of
    /// register accesses
    /// ([`with_mac`](crate::radio::ieee80211::registers::journal::with_mac)).
    #[cfg(any(test, feature = "test-support"))]
    pub fn over(
        registers: &'m mut crate::radio::ieee80211::registers::WifiRadioRegisters<M>,
    ) -> Self {
        Self::of(&mut registers.mac)
    }

    /// Program `queue` for the chain of `installation` whose first frame lies
    /// at the place `head` and start it. The caller's own state is the proof that
    /// the queue holds no chain: nothing is read.
    /// [`Mac::start_chain_mac_tx`](oer_ip_espressif_wifi_mac_block::Mac::start_chain_mac_tx).
    pub fn start_chain_tx<
        B: Brand<Window = DmaWindow>,
        const PLACE: usize,
        const N: usize,
        const BYTES: usize,
    >(
        &mut self,
        queue: MacTxQueueIndex,
        installation: &TxInstallation<B, PLACE, N, BYTES>,
        head: Index<N>,
        program: MacTxProgram,
    ) {
        self.mac
            .start_chain_mac_tx(queue, installation.head(head), program);
    }

    /// What ended on the four queues, each of the MAC's two words read once.
    pub fn tx_ends(&self) -> MacTxEnds {
        self.mac.mac_tx_ends()
    }

    /// The completion of a queue read completed, taken and acknowledged.
    pub fn take_tx_completion(&mut self, completed: MacTxCompleted) -> MacTxCompletionObservation {
        self.mac.take_mac_tx_completion(completed)
    }

    /// The completion of a queue read completed with the BlockAck it
    /// captured, taken and acknowledged.
    /// [`Mac::take_mac_block_ack_completion`](oer_ip_espressif_wifi_mac_block::Mac::take_mac_block_ack_completion).
    pub fn take_block_ack_completion(
        &mut self,
        completed: MacTxCompleted,
    ) -> MacTxBlockAckCompletion {
        self.mac.take_mac_block_ack_completion(completed)
    }

    /// MEASURE: ENABLE and VALID of `queue`, read once.
    pub fn stands_tx(&self, queue: MacTxQueueIndex) -> (bool, bool) {
        self.mac.stands_mac_tx(queue)
    }

    /// Detach `queue` after its completion was taken.
    /// [`Mac::detach_completed_mac_tx`](oer_ip_espressif_wifi_mac_block::Mac::detach_completed_mac_tx).
    ///
    /// # Errors
    ///
    /// [`MacTxDetachStuck`]: ENABLE or VALID still set after the disable,
    /// which the hardware must not do; the queue keeps its chain.
    pub fn detach_completed_tx(&mut self, queue: MacTxQueueIndex) -> Result<(), MacTxDetachStuck> {
        self.mac.detach_completed_mac_tx::<DmaWindow>(queue)
    }

    /// Take a queue read collided off the contention, its chain the software's again.
    /// [`Mac::take_collided_mac_tx`](oer_ip_espressif_wifi_mac_block::Mac::take_collided_mac_tx).
    pub fn take_collided_tx(&mut self, collided: MacTxCollided) {
        self.mac.take_collided_mac_tx::<DmaWindow>(collided);
    }

    /// Take `queue`, which waits for the air, back without its timeout's edge.
    /// [`Mac::take_back_mac_tx`](oer_ip_espressif_wifi_mac_block::Mac::take_back_mac_tx).
    pub fn take_back_tx<K: oer_portable_time_contracts_settle::SettleCounter + ?Sized>(
        &mut self,
        queue: MacTxQueueIndex,
        counter: &K,
    ) -> MacTxAbortOutcome<()> {
        self.mac.take_back_mac_tx::<DmaWindow, _>(queue, counter)
    }

    /// [`Mac::abort_mac_tx`](oer_ip_espressif_wifi_mac_block::Mac::abort_mac_tx).
    pub fn abort_tx_queue<K: oer_portable_time_contracts_settle::SettleCounter + ?Sized, R>(
        &mut self,
        timed_out: MacTxTimedOut,
        counter: &K,
        aborted: impl for<'aborted> FnOnce(MacTxQueueAborted<'aborted>) -> R,
    ) -> MacTxAbortOutcome<R> {
        self.mac
            .abort_mac_tx::<DmaWindow, _, _>(timed_out, counter, aborted)
    }
}
