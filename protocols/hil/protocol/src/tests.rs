use oer_protocols_host_link_wire::{
    Head, PLACE, Piece, Receiver, RequestNumber, Sent, read, write_answer,
};

use super::*;

/// What the host reads of the answer `boot`.
fn transmit<A: oer_protocols_host_link_wire::Message + serde::de::DeserializeOwned>(boot: &A) -> A {
    let mut place = [0; PLACE];
    let head = Head {
        start: 0,
        number: 0,
    };
    let frame = write_answer(&mut place, head, RequestNumber(1), boot).expect("a frame");
    let mut receiver = Receiver::<PLACE>::new();
    let mut frame = frame;
    let Some(Piece::Frame(frame)) = receiver.next(&mut frame) else {
        panic!("one frame")
    };
    let Ok(Sent::Answer(answer)) = frame.sent() else {
        panic!("an answer")
    };
    read(answer.payload).expect("the evidence")
}

#[test]
fn boot_evidence_round_trips() {
    for reset_reason in [
        ResetReason::Other,
        ResetReason::Software,
        ResetReason::MainWatchdog1,
        ResetReason::PowerGlitch,
    ] {
        let boot = BootEvidence {
            reset_reason,
            raw_reset_reason: 3,
            raw_reset_reason_hart1: 3,
            stood: [Stood::At(7), Stood::Held],
            end: End::Restart,
            starts: 1,
        };
        assert_eq!(transmit(&boot), boot);
    }
}

/// Every address that a chip keeps fits one frame.
#[test]
fn a_whole_crash_stack_fits_a_frame() {
    let mut whole = CrashStack::default();
    for _ in 0..CRASH_ADDRESSES {
        whole
            .found
            .push(FoundAddress {
                words: u16::MAX,
                address: u32::MAX,
            })
            .unwrap();
    }
    assert_eq!(transmit(&whole), whole);
}

/// The boot evidence with the largest end of each kind fits one frame.
#[test]
fn the_largest_end_fits_a_frame() {
    use std::string::String;
    let text = |bytes: usize| String::from("x").repeat(bytes);
    let exception = End::Exception(ExceptionFault {
        trap: TrapState {
            hart: u8::MAX,
            mcause: u32::MAX,
            mepc: u32::MAX,
            mtval: u32::MAX,
            ra: u32::MAX,
            sp: u32::MAX,
            mscratch: u32::MAX,
            failed_access: None,
        },
        observed: Some(TrapObservation {
            stop_confirmed: true,
            mtvec: u32::MAX,
            mtvt: u32::MAX,
            pending: [u32::MAX; TRAP_SOURCE_WORDS],
        }),
    });
    let panic = End::Panic(PlatformPanic {
        hart: u8::MAX,
        in_interrupt: true,
        interrupted_pc: Some(u32::MAX),
        file: text(48).as_str().try_into().unwrap(),
        line: u32::MAX,
        column: u32::MAX,
    });
    let fault = End::Fault {
        name: text(END_NAME).as_str().try_into().unwrap(),
        hart: u32::MAX,
        observations: [u32::MAX; 4],
    };
    let trapped = LockupException {
        cause: u32::MAX,
        mtval: u32::MAX,
        mepc: u32::MAX,
    };
    let locked = Stood::Locked {
        first: trapped,
        later: trapped,
    };
    for end in [exception, panic, fault] {
        let boot = BootEvidence {
            reset_reason: ResetReason::CpuLockup,
            raw_reset_reason: u8::MAX,
            raw_reset_reason_hart1: u8::MAX,
            stood: [locked; 2],
            end,
            starts: u32::MAX,
        };
        assert_eq!(transmit(&boot), boot);
    }
}
