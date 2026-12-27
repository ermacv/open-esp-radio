//! The right to the MAC's transmit queues, and what it does.
//!
//! The right lies in the open MAC ([`Open`]) and is lent from it ([`TxQueues`]): so it ends with
//! the opening, and the next one makes another. Whether a queue holds a chain is the state of the
//! device that starts it: no queue's state is read to learn it.
//!
//! The MAC's reset after a stop ends every queue's chain
//! (`HW_WIFIMAC_RESET_TX_CHAIN_UNCHANGED_20261118`); its proof is the MAC at its reset
//! ([`AtReset`]), which lends the queues once more, for the device to settle those chains.
//!
//! A port that sends nothing gives the right up for the opening ([`Open::silent`]): its MAC has no
//! chain to cut.

use core::marker::PhantomData;

use oer_portable_machine_mmio::{Placement, Reaches};
use oer_portable_memory_dma::{DmaWindow, arena::Brand};
use oer_portable_time_contracts_settle::SettleCounter;
use oer_portable_values_bounded::Index;

use super::TxInstallation;
use crate::{
    AtReset, Mac, MacTxAbortOutcome, MacTxBlockAckCompletion, MacTxCollided, MacTxCompleted,
    MacTxCompletionObservation, MacTxEnds, MacTxProgram, MacTxQueueAborted, MacTxQueueIndex,
    MacTxTimedOut, Open,
};

/// The right to the queues, as the type of an open MAC that sends names it.
pub enum Sends {}

/// The right given up: the type of an open MAC that starts no chain until its reset.
pub enum Silent {}

/// The queues, lent from the MAC that has the right to them; their descriptors lie in the
/// memory `M`.
///
/// Nothing but a MAC's state lends them:
///
/// ```compile_fail,E0451
/// use oer_ip_espressif_wifi_mac_block::{Mac, transmit::TxQueues};
/// use oer_portable_machine_mmio::Placement;
/// use oer_portable_memory_dma::DmaWindow;
/// fn of<P: Placement, M: DmaWindow>(mac: &mut Mac<P>) -> TxQueues<'_, P, M> {
///     TxQueues { mac, memory: core::marker::PhantomData }
/// }
/// ```
///
/// one that gave the right up lends none:
///
/// ```compile_fail,E0599
/// use oer_ip_espressif_wifi_mac_block::Open;
/// use oer_portable_machine_mmio::Reaches;
/// use oer_portable_memory_dma::DmaWindow;
/// fn silent<M: DmaWindow, P: Reaches<M>>(open: Open<P>) {
///     let mut open = open.silent();
///     let _queues = open.transmit::<M>();
/// }
/// ```
///
/// and no chain is taken from a queue past them:
///
/// ```compile_fail,E0624
/// use oer_ip_espressif_wifi_mac_block::{MacTxCompleted, Open, transmit::Silent};
/// use oer_portable_machine_mmio::Placement;
/// fn past<P: Placement>(open: &mut Open<P, Silent>, completed: MacTxCompleted) {
///     let _taken = open.take_mac_tx_completion(completed);
/// }
/// ```
pub struct TxQueues<'m, P: Placement, M> {
    mac: &'m mut Mac<P>,
    memory: PhantomData<M>,
}

impl<P: Placement> Open<P> {
    /// The transmit queues.
    pub const fn transmit<M: DmaWindow>(&mut self) -> TxQueues<'_, P, M>
    where
        P: Reaches<M>,
    {
        TxQueues {
            mac: self.mac(),
            memory: PhantomData,
        }
    }
}

impl<P: Placement> AtReset<P> {
    /// The queues, for the transmit half's retirement: its device settles the chains the reset
    /// ended.
    pub const fn retiring<M: DmaWindow>(&mut self) -> TxQueues<'_, P, M>
    where
        P: Reaches<M>,
    {
        TxQueues {
            mac: self.mac(),
            memory: PhantomData,
        }
    }
}

impl<M: DmaWindow, P: Reaches<M>> TxQueues<'_, P, M> {
    /// Program `queue` for the chain of `installation` whose first frame lies
    /// at the place `head` and start it. The caller's own state is the proof that
    /// the queue holds no chain: nothing is read.
    pub fn start_chain_tx<
        B: Brand<Window = M>,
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

    /// Measure branch: the start of a chain whose head a test gives.
    pub fn start_modelled(
        &mut self,
        queue: MacTxQueueIndex,
        head: oer_portable_memory_dma::DmaRef<crate::registers::layouts::WifiTxDmaDescriptor<M>>,
        program: MacTxProgram,
    ) {
        self.mac.start_chain_mac_tx(queue, head, program);
    }
    /// Measure branch: a queue's timeout alone.
    pub fn timeout_modelled(&mut self, queue: MacTxQueueIndex, timeout: u32) {
        self.mac.write_mac_tx_timeout(
            queue,
            oer_portable_values_bounded::bits::U32::new(timeout).expect("twelve bits"),
        );
    }
    /// Measure branch: ENABLE and VALID alone.
    pub fn publish_modelled(&mut self, queue: MacTxQueueIndex) {
        self.mac.publish_modelled::<M>(queue);
    }

    /// What ended on the queues, each of the MAC's two words read once.
    pub fn tx_ends(&self) -> MacTxEnds {
        self.mac.mac_tx_ends()
    }

    /// The completion of a queue read completed, taken and acknowledged.
    pub fn take_tx_completion(&mut self, completed: MacTxCompleted) -> MacTxCompletionObservation {
        self.mac.take_mac_tx_completion(completed)
    }

    /// The completion of a queue read completed with the BlockAck it
    /// captured, taken and acknowledged.
    pub fn take_block_ack_completion(
        &mut self,
        completed: MacTxCompleted,
    ) -> MacTxBlockAckCompletion {
        self.mac.take_mac_block_ack_completion(completed)
    }

    /// Take a queue read collided off the contention, its chain the software's again.
    pub fn take_collided_tx(&mut self, collided: MacTxCollided) {
        self.mac.take_collided_mac_tx::<M>(collided);
    }

    /// Take `queue`, which waits for the air, back without its timeout's edge.
    pub fn take_back_tx<K: SettleCounter + ?Sized>(
        &mut self,
        queue: MacTxQueueIndex,
        counter: &K,
    ) -> MacTxAbortOutcome<()> {
        self.mac.take_back_mac_tx::<M, _>(queue, counter)
    }

    /// Abort the queue read `timed_out`, its chain given back through `aborted` where the MAC had
    /// not taken it.
    pub fn abort_tx_queue<K: SettleCounter + ?Sized, R>(
        &mut self,
        timed_out: MacTxTimedOut,
        counter: &K,
        aborted: impl for<'aborted> FnOnce(MacTxQueueAborted<'aborted>) -> R,
    ) -> MacTxAbortOutcome<R> {
        self.mac
            .abort_mac_tx::<M, _, _>(timed_out, counter, aborted)
    }

    /// The PPDU's words of `queue` alone, the chain at `head`: what a comparison with the vendor's
    /// function of that extent runs. The queue does not start.
    #[cfg(any(test, feature = "test-support"))]
    pub fn program_ppdu(
        &mut self,
        queue: MacTxQueueIndex,
        head: oer_portable_memory_dma::DmaRef<crate::registers::layouts::WifiTxDmaDescriptor<M>>,
        program: MacTxProgram,
    ) {
        self.mac.program_ppdu(queue, head, program);
    }

    /// What `queue` contends with alone, for the same reader.
    #[cfg(any(test, feature = "test-support"))]
    pub fn configure_edca(
        &mut self,
        queue: MacTxQueueIndex,
        aifsn: crate::MacAifsn,
        backoff: crate::MacBackoff,
        interface: crate::registers::dictionaries::Interface,
    ) {
        self.mac.configure_edca(queue, aifsn, backoff, interface);
    }
}
