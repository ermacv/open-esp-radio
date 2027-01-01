//! The register leaves of ordinary EDCA TX queue ownership.
//!
//! Logical queue `q` lives in physical bank `7 - q` of the queue-control and
//! queue-vector arrays; every leaf here takes the logical queue.

use oer_portable_machine_mmio::{Placement, Reaches};
use oer_portable_memory_dma::DmaWindow;
use oer_portable_values_bounded::Set;
use oer_portable_values_bounded::bits::U32;

use super::MacTxProtection;
use crate::mac::values::MacTxQueueIndex;
use crate::registers::{AcknowledgeMacTxCompletionConsumed, MacWords, dictionaries::Interface};

/// Replace both software request flags while the prepared queue is idle.
///
/// The descriptor-bound preparation owner calls this after vector formatting,
/// before ENABLE|VALID. A single fresh-read update preserves spacing and
/// replaces any CTS/RTS request retained from a previous PHY or attempt.
/// The vendor's start leaves the CTS request as it is: none of his chains asks
/// for one. Ours do, so each chain takes the last one's request off.
#[inline(always)]
#[optimize(speed)] pub(super) fn configure_protection<P: Placement>(
    control: &mut MacWords<P>,
    queue: MacTxQueueIndex,
    protection: MacTxProtection,
) {
    control.modify_protection(queue.bank(), |writer| {
        writer
            .set_software_cts(protection.software_cts())
            .set_software_rts(protection.software_rts());
    });
}

/// Clear the queue's software RTS request, preserving CTS and spacing.
///
/// Complete `hal_he_set_tx_protection` with its enable argument zero: one
/// fresh-read update of the request bit.
#[inline(always)]
#[optimize(speed)] pub(super) fn clear_software_rts<P: Placement>(
    registers: &mut MacWords<P>,
    queue: MacTxQueueIndex,
) {
    registers.modify_protection(queue.bank(), |writer| {
        writer.set_software_rts(crate::registers::protection::SoftwareRts::None);
    });
}

#[inline(always)]
pub(super) fn set_cca_force<P: Placement>(
    registers: &mut MacWords<P>,
    value: U32<{ crate::registers::cca_control::FORCE_WIDTH }>,
) {
    registers.modify_cca_control(|writer| {
        writer.set_force(value);
    });
}

/// The queues whose completion rose, all of one read.
#[inline(always)]
#[optimize(speed)] pub(super) fn completed<P: Placement>(registers: &MacWords<P>) -> Set<MacTxQueueIndex> {
    let state = registers.read_complete_state();
    Set::of_present([
        (state.queue_0(), MacTxQueueIndex::Zero),
        (state.queue_1(), MacTxQueueIndex::One),
        (state.queue_2(), MacTxQueueIndex::Two),
        (state.queue_3(), MacTxQueueIndex::Three),
        (state.queue_4(), MacTxQueueIndex::Four),
    ])
}

/// The queues that lost an internal collision, then those whose timeout edge rose, all of one read.
#[inline(always)]
pub(super) fn not_sent<P: Placement>(registers: &MacWords<P>) -> [Set<MacTxQueueIndex>; 2] {
    let state = registers.read_queue_state();
    [
        Set::of_present([
            (state.collision_queue_0(), MacTxQueueIndex::Zero),
            (state.collision_queue_1(), MacTxQueueIndex::One),
            (state.collision_queue_2(), MacTxQueueIndex::Two),
            (state.collision_queue_3(), MacTxQueueIndex::Three),
            (state.collision_queue_4(), MacTxQueueIndex::Four),
        ]),
        Set::of_present([
            (state.timeout_queue_0(), MacTxQueueIndex::Zero),
            (state.timeout_queue_1(), MacTxQueueIndex::One),
            (state.timeout_queue_2(), MacTxQueueIndex::Two),
            (state.timeout_queue_3(), MacTxQueueIndex::Three),
            (state.timeout_queue_4(), MacTxQueueIndex::Four),
        ]),
    ]
}

#[inline(always)]
pub(super) fn completion_pending<P: Placement>(
    registers: &MacWords<P>,
    queue: MacTxQueueIndex,
) -> bool {
    let state = registers.read_complete_state();
    match queue {
        MacTxQueueIndex::Zero => state.queue_0(),
        MacTxQueueIndex::One => state.queue_1(),
        MacTxQueueIndex::Two => state.queue_2(),
        MacTxQueueIndex::Three => state.queue_3(),
        MacTxQueueIndex::Four => state.queue_4(),
    }
}

#[inline(always)]
pub(super) fn collision_pending<P: Placement>(
    registers: &MacWords<P>,
    queue: MacTxQueueIndex,
) -> bool {
    let state = registers.read_queue_state();
    match queue {
        MacTxQueueIndex::Zero => state.collision_queue_0(),
        MacTxQueueIndex::One => state.collision_queue_1(),
        MacTxQueueIndex::Two => state.collision_queue_2(),
        MacTxQueueIndex::Three => state.collision_queue_3(),
        MacTxQueueIndex::Four => state.collision_queue_4(),
    }
}

#[inline(always)]
pub(super) fn timeout_pending<P: Placement>(
    registers: &MacWords<P>,
    queue: MacTxQueueIndex,
) -> bool {
    let state = registers.read_queue_state();
    match queue {
        MacTxQueueIndex::Zero => state.timeout_queue_0(),
        MacTxQueueIndex::One => state.timeout_queue_1(),
        MacTxQueueIndex::Two => state.timeout_queue_2(),
        MacTxQueueIndex::Three => state.timeout_queue_3(),
        MacTxQueueIndex::Four => state.timeout_queue_4(),
    }
}

#[inline(always)]
#[optimize(speed)] pub(super) fn queue_in_trigger_flow<P: Placement>(
    registers: &MacWords<P>,
    queue: MacTxQueueIndex,
) -> bool {
    let state = registers.read_queue_state();
    match queue {
        MacTxQueueIndex::Zero => state.trigger_flow_queue_0(),
        MacTxQueueIndex::One => state.trigger_flow_queue_1(),
        MacTxQueueIndex::Two => state.trigger_flow_queue_2(),
        MacTxQueueIndex::Three => state.trigger_flow_queue_3(),
        // It is armed for no Trigger (`MacHeTbQueue`).
        MacTxQueueIndex::Four => false,
    }
}

/// The completion event of ordinary logical queue `queue`.
#[optimize(speed)] const fn completion_event(queue: MacTxQueueIndex) -> AcknowledgeMacTxCompletionConsumed {
    match queue {
        MacTxQueueIndex::Zero => AcknowledgeMacTxCompletionConsumed::Queue0,
        MacTxQueueIndex::One => AcknowledgeMacTxCompletionConsumed::Queue1,
        MacTxQueueIndex::Two => AcknowledgeMacTxCompletionConsumed::Queue2,
        MacTxQueueIndex::Three => AcknowledgeMacTxCompletionConsumed::Queue3,
        MacTxQueueIndex::Four => AcknowledgeMacTxCompletionConsumed::Queue4,
    }
}

/// Acknowledge the completion of `queue` with every event the clear word
/// holds now.
///
/// SOURCE(esp32s31): BLOB_LIBPP_HAL_MAC_TX, PROMOTED_LMAC_TX: the vendor reads
/// `COMPLETE_CLEAR` and writes it back with the completed queue's bit set.
#[inline(always)]
#[optimize(speed)] pub(super) fn acknowledge_completion<P: Placement>(
    registers: &mut MacWords<P>,
    queue: MacTxQueueIndex,
) {
    let consumed = completion_event(queue);
    let sampled = registers.sample_acknowledge_mac_tx_completion();
    registers.acknowledge_acknowledge_mac_tx_completion(sampled, Some(consumed));
}

#[inline(always)]
pub(super) fn acknowledge_collision<P: Placement>(
    registers: &mut MacWords<P>,
    queue: MacTxQueueIndex,
) {
    match queue {
        MacTxQueueIndex::Zero => registers.trigger_queue_state_clear_collision_queue_0(),
        MacTxQueueIndex::One => registers.trigger_queue_state_clear_collision_queue_1(),
        MacTxQueueIndex::Two => registers.trigger_queue_state_clear_collision_queue_2(),
        MacTxQueueIndex::Three => registers.trigger_queue_state_clear_collision_queue_3(),
        MacTxQueueIndex::Four => registers.trigger_queue_state_clear_collision_queue_4(),
    }
}

#[inline(always)]
pub(super) fn acknowledge_timeout<P: Placement>(
    registers: &mut MacWords<P>,
    queue: MacTxQueueIndex,
) {
    match queue {
        MacTxQueueIndex::Zero => registers.trigger_queue_state_clear_timeout_queue_0(),
        MacTxQueueIndex::One => registers.trigger_queue_state_clear_timeout_queue_1(),
        MacTxQueueIndex::Two => registers.trigger_queue_state_clear_timeout_queue_2(),
        MacTxQueueIndex::Three => registers.trigger_queue_state_clear_timeout_queue_3(),
        MacTxQueueIndex::Four => registers.trigger_queue_state_clear_timeout_queue_4(),
    }
}

#[inline(always)]
pub(super) fn queue_valid<P: Placement>(registers: &MacWords<P>, queue: MacTxQueueIndex) -> bool {
    registers.read_control_n(queue.bank()).valid()
}

#[inline(always)]
pub(super) fn invalidate_queue<M: DmaWindow, P: Reaches<M>>(
    registers: &mut MacWords<P>,
    queue: MacTxQueueIndex,
) {
    registers.modify_control_n::<M>(queue.bank(), |writer| {
        writer.clear_valid();
    });
}

#[inline(always)]
pub(super) fn disable_queue<M: DmaWindow, P: Reaches<M>>(
    registers: &mut MacWords<P>,
    queue: MacTxQueueIndex,
) {
    registers.modify_control_n::<M>(queue.bank(), |writer| {
        writer.clear_valid().clear_enable();
    });
}

/// Start the prepared queue: ENABLE and VALID in one change of its control word.
///
/// SOURCE(esp32s31): complete `libpp[hal_mac_tx.o]::hal_mac_txq_enable`, its one change of a register, run
/// against this (`BLOB_LIBPP_TX_START_RUN_20261228`).
#[inline(always)]
#[optimize(speed)] pub(super) fn publish_queue<M: DmaWindow, P: Reaches<M>>(
    registers: &mut MacWords<P>,
    queue: MacTxQueueIndex,
) {
    registers.modify_control_n::<M>(queue.bank(), |writer| {
        writer.set_valid().set_enable();
    });
}

/// Publish the three independent EDCA fields for one ordinary logical queue.
///
/// SOURCE(esp32s31): complete `libpp.a[hal_mac_tx.o]::hal_mac_tx_config_edca`.
/// Each field is a separate fresh-read RMW edge in this exact order.
#[inline(always)]
pub(super) fn configure_edca<P: Placement>(
    registers: &mut MacWords<P>,
    queue: MacTxQueueIndex,
    aifsn: U32<{ crate::registers::config::AIFSN_WIDTH }>,
    contention_window: U32<{ crate::registers::config::CONTENTION_WINDOW_WIDTH }>,
    interface: Interface,
) {
    let bank = queue.bank();
    registers.modify_config(bank, |writer| {
        writer.set_aifsn(aifsn);
    });
    registers.modify_config(bank, |writer| {
        writer.set_contention_window(contention_window);
    });
    registers.modify_config(bank, |writer| {
        writer.set_interface(interface);
    });
}
