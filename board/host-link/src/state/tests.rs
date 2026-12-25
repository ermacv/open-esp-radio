//! A device message no request waits for: counted by its boot and dropped,
//! and the boot's next request still answered. The state alone, without a
//! line, a thread or a clock.

use oer_protocols_host_link_wire::{
    Answer, Head, Hello, PLACE, Piece, Receiver, Refusal, RejectReason, RequestNumber, Sent,
    write_sent,
};

use super::{Runs, Said, State};
use crate::test_support::HELLO;

const BOOT: u64 = 7;

fn hello(boot: u64) -> Sent<'static> {
    Sent::Hello(Hello { boot, ..HELLO })
}

fn answer(request: u16) -> Sent<'static> {
    Sent::Answer(Answer {
        request: RequestNumber(request),
        payload: &[1, 2],
    })
}

/// The state is given what the device `sent` in the start `start` as its frame `number`.
fn take(state: &mut State, start: u8, number: u16, sent: &Sent<'_>) {
    let mut place = [0; PLACE];
    let mut octets = write_sent(&mut place, Head { start, number }, sent).unwrap();
    let mut receiver = Receiver::<PLACE>::new();
    let Some(Piece::Frame(frame)) = receiver.next(&mut octets) else {
        panic!("one frame")
    };
    state.receive(&frame);
}

/// A state that saw boot [`BOOT`]'s Hello in the start 1.
fn booted() -> State {
    let mut state = State::default();
    take(&mut state, 1, 0, &hello(BOOT));
    assert_eq!(state.hello().map(|boot| boot.boot_id), Some(BOOT));
    state
}

fn unawaited(state: &State) -> u64 {
    state.health().running.unwrap().unawaited
}

/// `request` of the running boot, answered by the device's frame `number`, takes its answer.
fn answered(state: &mut State, request: u16, number: u16) {
    let slot = RequestNumber(request);
    assert!(state.expect(slot));
    take(state, 1, number, &answer(request));
    assert_eq!(state.said(slot), Some(Said::Answer(vec![1, 2].into())));
    state.forget(slot);
}

#[test]
fn a_late_answer_after_forget_is_counted_and_dropped() {
    let mut state = booted();
    assert!(state.expect(RequestNumber(1)));
    state.forget(RequestNumber(1));
    take(&mut state, 1, 1, &answer(1));
    assert_eq!(unawaited(&state), 1);
    assert_eq!(state.said(RequestNumber(1)), None);
    answered(&mut state, 2, 2);
    assert_eq!(unawaited(&state), 1);
    assert_eq!(state.health().running.unwrap().missing, 0);
}

#[test]
fn a_refusal_reaches_its_slot_and_a_second_word_to_a_request_is_nobody_s() {
    let mut state = booted();
    let request = RequestNumber(1);
    assert!(state.expect(request));
    let refusal = Refusal {
        request,
        reason: RejectReason::Busy,
    };
    take(&mut state, 1, 1, &Sent::Refusal(refusal));
    take(&mut state, 1, 2, &answer(1));
    assert_eq!(state.said(request), Some(Said::Refusal(RejectReason::Busy)));
    assert_eq!(unawaited(&state), 1);
}

#[test]
fn an_unasked_message_is_unawaited_and_a_hello_is_the_boot_s() {
    let mut state = booted();
    take(&mut state, 1, 1, &answer(0));
    let hellos = state.hellos();
    take(&mut state, 1, 2, &hello(BOOT));
    assert_eq!(state.hellos(), hellos + 1);
    assert_eq!((state.boots(), unawaited(&state)), (1, 1));
    answered(&mut state, 2, 3);
}

#[test]
fn the_count_ends_with_its_boot_and_a_new_boot_starts_at_zero() {
    let mut state = booted();
    take(&mut state, 1, 1, &answer(0));
    take(&mut state, 1, 2, &answer(0));
    take(&mut state, 2, 0, &hello(BOOT + 1));
    let health = state.health();
    assert_eq!(health.boots, 2);
    assert_eq!(
        (health.past[0].boot_id, health.past[0].unawaited),
        (Some(BOOT), 2)
    );
    let running = health.running.unwrap();
    assert_eq!((running.boot_id, running.unawaited), (Some(BOOT + 1), 0));
}

/// A frame of another start ends the boot before it, and who runs now is not known until its
/// Hello: nobody is taken for the earlier boot meanwhile.
#[test]
fn a_restart_shows_without_its_hello() {
    let mut state = booted();
    assert_eq!(state.runs(BOOT), Runs::NoOther);
    take(&mut state, 2, 3, &answer(0));
    assert_eq!(state.runs(BOOT), Runs::Another { boot_id: None });
    assert_eq!((state.boot_id(), state.hello()), (None, None));
    // The three frames before this one are its loss.
    assert_eq!(state.health().running.unwrap().missing, 3);
    take(&mut state, 2, 4, &hello(BOOT + 1));
    let boot_id = Some(BOOT + 1);
    assert_eq!(state.runs(BOOT), Runs::Another { boot_id });
    assert_eq!(state.boots(), 2);
}

/// A start whose number has the low octet of the last one's shows by its Hello.
#[test]
fn another_boot_of_the_same_start_s_number_is_another_boot() {
    let mut state = booted();
    take(&mut state, 1, 0, &hello(BOOT + 1));
    assert_eq!(state.boot_id(), Some(BOOT + 1));
    let health = state.health();
    assert_eq!((health.boots, health.running.unwrap().missing), (2, 0));
}

#[test]
fn a_frame_that_comes_again_is_not_taken_again() {
    let mut state = booted();
    let request = RequestNumber(1);
    assert!(state.expect(request));
    take(&mut state, 1, 1, &answer(1));
    take(&mut state, 1, 1, &answer(1));
    assert_eq!(unawaited(&state), 0);
    assert_eq!(state.health().counters.repeated, 1);
}
