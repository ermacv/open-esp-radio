//! A device message no request waits for: counted by its boot and dropped,
//! and the boot's next request still answered. The state alone, without a
//! line, a thread or a clock.

use oer_protocols_hil_protocol::{
    Message,
    base::{BootEvidence, End, Hello, LinkHealth, ResetReason},
};

use super::State;
use crate::{Received, test_support::HELLO};

const BOOT: u64 = 7;

const HEALTH: LinkHealth = LinkHealth {
    rx_frames: 1,
    rx_cobs_errors: 0,
    rx_checksum_errors: 0,
    rx_decode_errors: 0,
    rx_overflows: 0,
    tx_frames: 2,
    tx_dropped: 0,
    notes_dropped: 0,
};

const EVIDENCE: BootEvidence = BootEvidence {
    reset_reason: ResetReason::PowerOn,
    raw_reset_reason: 1,
    raw_reset_reason_hart1: 0,
    stood: [oer_protocols_hil_protocol::base::Stood::Held; 2],
    end: End::Unrecorded,
    starts: 1,
};

/// A device message of boot `boot_id`, as the worker hands it over.
fn message<M: Message>(
    boot_id: u64,
    sequence: u32,
    session_id: u64,
    request_id: u32,
    body: &M,
) -> Received {
    let mut buffer = [0; 64];
    let payload = postcard::to_slice(body, &mut buffer).unwrap().to_vec();
    Received {
        boot_id,
        message_sequence: sequence,
        session_id,
        request_id,
        key: M::KEY,
        payload,
    }
}

/// A state that saw boot [`BOOT`]'s Hello.
fn booted() -> State {
    let mut state = State::default();
    state.receive(message(BOOT, 0, 0, 0, &HELLO));
    assert_eq!(state.hello().map(|boot| boot.hello), Some(HELLO));
    state
}

fn unawaited(state: &State) -> u64 {
    state.health().running.unwrap().unawaited
}

/// Request `request_id` of the running boot, answered by the device's
/// message `sequence`, takes its answer.
fn answered(state: &mut State, request_id: u32, sequence: u32) {
    assert!(state.expect(BOOT, request_id, LinkHealth::KEY));
    state.receive(message(BOOT, sequence, 0, request_id, &HEALTH));
    let answer = state.response(request_id).unwrap();
    assert_eq!(answer.decode::<LinkHealth>(), Some(Ok(HEALTH)));
    state.forget(request_id);
}

#[test]
fn a_late_answer_after_forget_is_counted_and_dropped() {
    let mut state = booted();
    assert!(state.expect(BOOT, 1, LinkHealth::KEY));
    state.forget(1);
    state.receive(message(BOOT, 1, 0, 1, &HEALTH));
    assert_eq!(unawaited(&state), 1);
    assert!(state.response(1).is_none());
    answered(&mut state, 2, 2);
    assert_eq!(unawaited(&state), 1);
    assert_eq!(state.health().running.unwrap().missing, 0);
}

#[test]
fn an_answer_of_another_key_is_counted_and_dropped() {
    let mut state = booted();
    assert!(state.expect(BOOT, 1, BootEvidence::KEY));
    state.receive(message(BOOT, 1, 0, 1, &HEALTH));
    assert_eq!(unawaited(&state), 1);
    assert!(state.response(1).is_none(), "the slot still waits");
    state.receive(message(BOOT, 2, 0, 1, &EVIDENCE));
    assert_eq!(
        state.response(1).unwrap().decode::<BootEvidence>(),
        Some(Ok(EVIDENCE))
    );
    state.forget(1);
    answered(&mut state, 2, 3);
    assert_eq!(unawaited(&state), 1);
}

#[test]
fn an_answer_of_another_session_is_counted_and_dropped() {
    let mut state = booted();
    assert!(state.expect(BOOT, 1, LinkHealth::KEY));
    state.receive(message(BOOT, 1, 5, 1, &HEALTH));
    assert_eq!(unawaited(&state), 1);
    assert!(state.response(1).is_none(), "the slot still waits");
    state.forget(1);
    answered(&mut state, 2, 2);
    assert_eq!(unawaited(&state), 1);
}

#[test]
fn an_unasked_message_is_unawaited_and_a_hello_is_the_boot_s() {
    let mut state = booted();
    state.receive(message(BOOT, 1, 0, 0, &HEALTH));
    state.receive(message(BOOT, 2, 0, 0, &HELLO));
    // A Hello outside a request, as the answer to discovery, is the boot's.
    state.receive(message(BOOT, 3, 0, 9, &HELLO));
    assert_eq!(unawaited(&state), 1);
    answered(&mut state, 2, 4);
}

#[test]
fn the_count_ends_with_its_boot_and_a_new_boot_starts_at_zero() {
    let mut state = booted();
    state.receive(message(BOOT, 1, 0, 0, &HEALTH));
    state.receive(message(BOOT, 2, 0, 0, &HEALTH));
    state.receive(message(BOOT + 1, 0, 0, 0, &HELLO));
    let health = state.health();
    assert_eq!(health.boots, 2);
    assert_eq!(
        (health.past[0].boot_id, health.past[0].unawaited),
        (BOOT, 2)
    );
    let running = health.running.unwrap();
    assert_eq!((running.boot_id, running.unawaited), (BOOT + 1, 0));
}

#[test]
fn a_hello_that_answers_get_hello_reaches_its_slot() {
    let mut state = booted();
    assert!(state.expect(BOOT, 1, Hello::KEY));
    state.receive(message(BOOT, 1, 0, 1, &HELLO));
    assert_eq!(
        state.response(1).unwrap().decode::<Hello>(),
        Some(Ok(HELLO))
    );
    assert_eq!(unawaited(&state), 0);
}
