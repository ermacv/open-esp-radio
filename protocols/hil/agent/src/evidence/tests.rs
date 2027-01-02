use std::vec::Vec;

use embassy_futures::block_on;
use embassy_futures::select::select;
use oer_protocols_hil_protocol::{
    BootEvidence, CrashStack, DeviceTime, End, GetCrashStack, GetTime, GetUnservedLines,
    HartStacks, ResetReason, StackDepths, Stood, UnservedLines,
};
use oer_protocols_host_link_device::lanes::Lanes;
use oer_protocols_host_link_device::link::{Identity, Program, Transport, Writer, run};
use oer_protocols_host_link_device::service::NoRequests;
use oer_protocols_host_link_wire::{
    Head, Message as _, PLACE, Piece, Receiver, RequestNumber, Sent, Table, read, write_request,
};

use super::*;

crate::image_keys! {
    KEYS = []
}

struct ThisBoot(u32);

impl Boot for ThisBoot {
    fn boot_status(&mut self, GetBootStatus: GetBootStatus) -> BootEvidence {
        BootEvidence {
            reset_reason: ResetReason::Software,
            raw_reset_reason: 3,
            raw_reset_reason_hart1: 0,
            stood: [Stood::Held; 2],
            end: End::Restart,
            starts: self.0,
        }
    }

    fn stack_depths(&mut self, GetStackDepths: GetStackDepths) -> StackDepths {
        StackDepths {
            harts: [HartStacks::default(); 2],
        }
    }

    fn unserved_lines(&mut self, GetUnservedLines: GetUnservedLines) -> UnservedLines {
        UnservedLines { harts: [0; 2] }
    }

    fn time(&mut self, GetTime: GetTime) -> DeviceTime {
        DeviceTime { micros: None }
    }

    type CrashStack<'a> = CrashStack;

    fn crash_stack(&mut self, GetCrashStack: GetCrashStack) -> CrashStack {
        CrashStack::default()
    }
}

struct Unheard;

impl Program for Unheard {
    fn answered(&self) {}
}

/// A host that says one thing, and what it heard.
struct Host {
    says: Vec<u8>,
    heard: Vec<u8>,
}

impl Transport for Host {
    async fn receive<'p>(&mut self, place: &'p mut [u8]) -> &'p [u8] {
        let length = self.says.len().min(place.len());
        if length == 0 {
            core::future::pending::<()>().await;
        }
        for (to, from) in place.iter_mut().zip(self.says.drain(..length)) {
            *to = from;
        }
        &place[..length]
    }
    async fn send(&mut self, bytes: &[u8]) {
        self.heard.extend(bytes);
    }
    fn take_before(&mut self) -> oer_protocols_host_link_wire::Before {
        oer_protocols_host_link_wire::Before::NONE
    }
}

#[test]
fn an_image_serves_the_evidence_beside_its_services() {
    assert!(KEYS.contains(GetBootStatus::KEY) && KEYS.contains(BootEvidence::KEY));
    assert!(KEYS.contains(GetStackDepths::KEY) && KEYS.contains(StackDepths::KEY));
    assert!(KEYS.contains(GetUnservedLines::KEY) && KEYS.contains(UnservedLines::KEY));
    assert!(KEYS.contains(GetTime::KEY) && KEYS.contains(DeviceTime::KEY));
    assert!(KEYS.contains(GetCrashStack::KEY) && KEYS.contains(CrashStack::KEY));
    let mut place = [0; PLACE];
    let head = Head {
        start: 1,
        number: 0,
    };
    let says = write_request(&mut place, head, 7, RequestNumber(5), &GetBootStatus)
        .expect("room")
        .to_vec();
    let mut host = Host {
        says,
        heard: Vec::new(),
    };
    let identity = Identity {
        boot: 7,
        start: 1,
        image: 0,
        table: Table(0),
        keys: KEYS,
    };
    let mut observers = Observers {
        boot: ThisBoot(42),
        own: &mut (),
    };
    let mut writer = Writer::new();
    block_on(select(
        run::<Beside<NoRequests>, _, _>(
            &mut writer,
            &mut observers,
            &mut (),
            &mut host,
            &identity,
            &Unheard,
            &mut Lanes::none(),
        ),
        async {
            for _ in 0..100 {
                embassy_futures::yield_now().await;
            }
        },
    ));
    let mut receiver = Receiver::<PLACE>::new();
    let mut heard = host.heard.as_slice();
    let mut starts = Vec::new();
    while let Some(piece) = receiver.next(&mut heard) {
        if let Piece::Frame(frame) = piece
            && let Ok(Sent::Answer(answer)) = frame.sent()
        {
            let boot: BootEvidence = read(answer.payload).expect("the evidence");
            starts.push((answer.request, boot.starts));
        }
    }
    assert_eq!(starts, [(RequestNumber(5), 42)]);
}
