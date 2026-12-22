//! The register leaves of ordinary EDCA TX queue ownership.
//!
//! Logical queue `q` lives in physical bank `3 - q` of the queue-control and
//! queue-vector arrays; every leaf here takes the logical queue.

use crate::types::MacTxQueueIndex;
use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::bits::U32;
use oer_portable_values_bounded::{Index, Set};
use oer_soc_espressif_esp32s31_pac::wifi_mac::{
    AcknowledgeMacTxCompletionConsumed, WifiMacTxCommon, WifiMacTxQueueControl,
    WifiMacTxQueueVector,
};

use super::MacTxProtection;
use crate::radio::ieee80211::registers::MacInterface;

/// The register-array element of an ordinary logical queue.
#[inline(always)]
pub(crate) const fn bank(queue: MacTxQueueIndex) -> Index<4> {
    match queue {
        MacTxQueueIndex::Zero => Index::constant::<3>(),
        MacTxQueueIndex::One => Index::constant::<2>(),
        MacTxQueueIndex::Two => Index::constant::<1>(),
        MacTxQueueIndex::Three => Index::constant::<0>(),
    }
}

/// The upper half of the eight-entry HE array holds ordinary queues.
#[inline(always)]
pub(crate) const fn he_queue_control(queue: MacTxQueueIndex) -> Index<8> {
    match queue {
        MacTxQueueIndex::Zero => Index::constant::<7>(),
        MacTxQueueIndex::One => Index::constant::<6>(),
        MacTxQueueIndex::Two => Index::constant::<5>(),
        MacTxQueueIndex::Three => Index::constant::<4>(),
    }
}

/// Replace both software request flags while the prepared queue is idle.
///
/// The descriptor-bound preparation owner calls this after vector formatting,
/// before ENABLE|VALID. A single fresh-read update preserves spacing and
/// replaces any CTS/RTS request retained from a previous PHY or attempt.
#[inline(always)]
pub(crate) fn configure_protection<P: Placement>(
    control: &mut WifiMacTxQueueControl<P>,
    queue: MacTxQueueIndex,
    protection: MacTxProtection,
) {
    control.modify_protection(bank(queue), |writer| {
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
pub(crate) fn clear_software_rts<P: Placement>(
    registers: &mut WifiMacTxQueueControl<P>,
    queue: MacTxQueueIndex,
) {
    registers.modify_protection(bank(queue), |writer| {
        writer.set_software_rts(
            oer_soc_espressif_esp32s31_pac::wifi_mac::protection::SoftwareRts::None,
        );
    });
}

/// Disable the HE threshold in logical queue order, retaining byte-threshold state.
///
/// Complete `hal_he_disable_rts_threshold`; this does not clear software RTS.
#[inline(always)]
pub(crate) fn disable_he_rts_threshold<P: Placement>(vector: &mut WifiMacTxQueueVector<P>) {
    for queue in MacTxQueueIndex::ALL {
        vector.modify_he_rts_control(bank(queue), |writer| {
            writer.set_he_rts_disabled();
        });
    }
}

#[inline(always)]
pub(crate) fn set_cca_force<P: Placement>(
    registers: &mut WifiMacTxCommon<P>,
    value: U32<{ oer_soc_espressif_esp32s31_pac::wifi_mac::cca_control::FORCE_WIDTH }>,
) -> u32 {
    registers.modify_cca_control(|writer| {
        writer.set_force(value);
    });
    0
}

/// The set of `queue` alone where its bit is up, else of none.
#[inline(always)]
const fn risen(bit: bool, queue: MacTxQueueIndex) -> Set<MacTxQueueIndex> {
    if bit { queue.set() } else { Set::EMPTY }
}

/// The queues whose completion rose, all of one read.
#[inline(always)]
pub(crate) fn completed<P: Placement>(registers: &WifiMacTxCommon<P>) -> Set<MacTxQueueIndex> {
    let state = registers.read_complete_state();
    risen(state.queue_0(), MacTxQueueIndex::Zero)
        | risen(state.queue_1(), MacTxQueueIndex::One)
        | risen(state.queue_2(), MacTxQueueIndex::Two)
        | risen(state.queue_3(), MacTxQueueIndex::Three)
}

/// The queues whose timeout edge rose, all of one read.
#[inline(always)]
pub(crate) fn timed_out<P: Placement>(registers: &WifiMacTxCommon<P>) -> Set<MacTxQueueIndex> {
    let state = registers.read_queue_state();
    risen(state.timeout_queue_0(), MacTxQueueIndex::Zero)
        | risen(state.timeout_queue_1(), MacTxQueueIndex::One)
        | risen(state.timeout_queue_2(), MacTxQueueIndex::Two)
        | risen(state.timeout_queue_3(), MacTxQueueIndex::Three)
}

#[inline(always)]
pub(crate) fn completion_pending<P: Placement>(
    registers: &WifiMacTxCommon<P>,
    queue: MacTxQueueIndex,
) -> bool {
    let state = registers.read_complete_state();
    match queue {
        MacTxQueueIndex::Zero => state.queue_0(),
        MacTxQueueIndex::One => state.queue_1(),
        MacTxQueueIndex::Two => state.queue_2(),
        MacTxQueueIndex::Three => state.queue_3(),
    }
}

#[inline(always)]
pub(crate) fn collision_pending<P: Placement>(
    registers: &WifiMacTxCommon<P>,
    queue: MacTxQueueIndex,
) -> bool {
    let state = registers.read_queue_state();
    match queue {
        MacTxQueueIndex::Zero => state.collision_queue_0(),
        MacTxQueueIndex::One => state.collision_queue_1(),
        MacTxQueueIndex::Two => state.collision_queue_2(),
        MacTxQueueIndex::Three => state.collision_queue_3(),
    }
}

#[inline(always)]
pub(crate) fn timeout_pending<P: Placement>(
    registers: &WifiMacTxCommon<P>,
    queue: MacTxQueueIndex,
) -> bool {
    let state = registers.read_queue_state();
    match queue {
        MacTxQueueIndex::Zero => state.timeout_queue_0(),
        MacTxQueueIndex::One => state.timeout_queue_1(),
        MacTxQueueIndex::Two => state.timeout_queue_2(),
        MacTxQueueIndex::Three => state.timeout_queue_3(),
    }
}

#[inline(always)]
pub(crate) fn queue_in_trigger_flow<P: Placement>(
    registers: &WifiMacTxCommon<P>,
    queue: MacTxQueueIndex,
) -> bool {
    let state = registers.read_queue_state();
    match queue {
        MacTxQueueIndex::Zero => state.trigger_flow_queue_0(),
        MacTxQueueIndex::One => state.trigger_flow_queue_1(),
        MacTxQueueIndex::Two => state.trigger_flow_queue_2(),
        MacTxQueueIndex::Three => state.trigger_flow_queue_3(),
    }
}

/// The completion event of ordinary logical queue `queue`.
const fn completion_event(queue: MacTxQueueIndex) -> AcknowledgeMacTxCompletionConsumed {
    match queue {
        MacTxQueueIndex::Zero => AcknowledgeMacTxCompletionConsumed::Queue0,
        MacTxQueueIndex::One => AcknowledgeMacTxCompletionConsumed::Queue1,
        MacTxQueueIndex::Two => AcknowledgeMacTxCompletionConsumed::Queue2,
        MacTxQueueIndex::Three => AcknowledgeMacTxCompletionConsumed::Queue3,
    }
}

/// Acknowledge the completion of `queue` with every event the clear word
/// holds now.
///
/// SOURCE: BLOB_LIBPP_HAL_MAC_TX, PROMOTED_LMAC_TX: the vendor reads
/// `COMPLETE_CLEAR` and writes it back with the completed queue's bit set.
#[inline(always)]
pub(crate) fn acknowledge_completion<P: Placement>(
    registers: &mut WifiMacTxCommon<P>,
    queue: MacTxQueueIndex,
) {
    let consumed = completion_event(queue);
    let sampled = registers.sample_acknowledge_mac_tx_completion();
    registers.acknowledge_acknowledge_mac_tx_completion(sampled, Some(consumed));
}

#[inline(always)]
pub(crate) fn acknowledge_timeout<P: Placement>(
    registers: &mut WifiMacTxCommon<P>,
    queue: MacTxQueueIndex,
) {
    match queue {
        MacTxQueueIndex::Zero => registers.trigger_queue_state_clear_timeout_queue_0(),
        MacTxQueueIndex::One => registers.trigger_queue_state_clear_timeout_queue_1(),
        MacTxQueueIndex::Two => registers.trigger_queue_state_clear_timeout_queue_2(),
        MacTxQueueIndex::Three => registers.trigger_queue_state_clear_timeout_queue_3(),
    }
}

#[inline(always)]
pub(crate) fn queue_enabled<P: Placement>(
    registers: &WifiMacTxQueueControl<P>,
    queue: MacTxQueueIndex,
) -> bool {
    registers.read_control_n(bank(queue)).enable()
}

#[inline(always)]
pub(crate) fn queue_valid<P: Placement>(
    registers: &WifiMacTxQueueControl<P>,
    queue: MacTxQueueIndex,
) -> bool {
    registers.read_control_n(bank(queue)).valid()
}

#[inline(always)]
pub(crate) fn invalidate_queue<P: Placement>(
    registers: &mut WifiMacTxQueueControl<P>,
    queue: MacTxQueueIndex,
) {
    registers.modify_control_n(bank(queue), |writer| {
        writer.clear_valid();
    });
}

#[inline(always)]
pub(crate) fn disable_queue<P: Placement>(
    registers: &mut WifiMacTxQueueControl<P>,
    queue: MacTxQueueIndex,
) {
    registers.modify_control_n(bank(queue), |writer| {
        writer.clear_valid().clear_enable();
    });
}

#[inline(always)]
pub(crate) fn publish_queue<P: Placement>(
    registers: &mut WifiMacTxQueueControl<P>,
    queue: MacTxQueueIndex,
) {
    registers.modify_control_n(bank(queue), |writer| {
        writer.set_valid().set_enable();
    });
}

/// Publish the three independent EDCA fields for one ordinary logical queue.
///
/// SOURCE: complete `libpp.a[hal_mac_tx.o]::hal_mac_tx_config_edca`.
/// Each field is a separate fresh-read RMW edge in this exact order.
#[inline(always)]
pub(crate) fn configure_edca<P: Placement>(
    registers: &mut WifiMacTxQueueControl<P>,
    queue: MacTxQueueIndex,
    aifsn: U32<{ oer_soc_espressif_esp32s31_pac::wifi_mac::config::AIFSN_WIDTH }>,
    contention_window: U32<
        { oer_soc_espressif_esp32s31_pac::wifi_mac::config::CONTENTION_WINDOW_WIDTH },
    >,
    interface: MacInterface,
) {
    let bank = bank(queue);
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

#[cfg(test)]
mod tests;
