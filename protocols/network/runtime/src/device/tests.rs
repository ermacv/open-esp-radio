extern crate std;

use oer_protocols_ieee802_wire::{EtherType, Eui48};
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::vec::Vec;

use core::task::{Context, Poll, Waker};

use oer_protocols_network_contracts_ethernet::{
    CopyReason, EthernetFrameView, FrameLengthError, FrameMeta, FramePort, FrameSource,
    FrameStorage, Holding, Keep, LentFrame, LinkSnapshot, LinkState, NetDevice, OwnedTransmit,
    PortRefusal, PortWakes, ReceivedFrame, StorageAdvanceRefused, Taken, Unpublished, WorkLeft,
};

use super::DevicePort;

struct Lent(Vec<u8>, Option<Arc<AtomicU32>>);

impl Drop for Lent {
    fn drop(&mut self) {
        if let Some(returned) = &self.1 {
            returned.fetch_add(1, Ordering::SeqCst);
        }
    }
}

impl FrameStorage for Lent {
    fn bytes(&self) -> &[u8] {
        &self.0
    }
    fn bytes_mut(&mut self) -> &mut [u8] {
        &mut self.0
    }
    fn advance(&mut self, by: usize) -> Result<(), StorageAdvanceRefused> {
        Err(StorageAdvanceRefused {
            by,
            length: self.0.len(),
        })
    }
}

enum Incoming {
    Lent(LentFrame<Lent>),
    Copied,
}

impl ReceivedFrame for Incoming {
    type Storage = Lent;
    type Copied = ();
    fn into_lent(self) -> Result<LentFrame<Lent>, ()> {
        match self {
            Self::Lent(frame) => Ok(frame),
            Self::Copied => Err(()),
        }
    }
    fn copy_reason((): &()) -> CopyReason {
        CopyReason::Pressure
    }
}

const FIELDS: [u8; 6] = [2, 0, 0, 0, 0, 1];

fn lent(payload: &[u8]) -> Incoming {
    lent_from(Lent(payload.to_vec(), None))
}

fn lent_from(storage: Lent) -> Incoming {
    let range = 0..storage.0.len();
    Incoming::Lent(
        LentFrame::new(
            storage,
            Eui48::new(FIELDS),
            Eui48::new(FIELDS),
            EtherType::IPV4,
            range,
        )
        .ok()
        .unwrap(),
    )
}

/// A switch of the tests' device: a copy that fails, a link change pending.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum DeviceSwitch {
    BadCopy,
    LinkChanged,
}

impl crate::tests::Switch for DeviceSwitch {
    fn bit(self) -> u16 {
        match self {
            Self::BadCopy => 1 << 0,
            Self::LinkChanged => 1 << 1,
        }
    }
}

/// A switch of the tests' transmit half: its queue full, its link down.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TransmitSwitch {
    Full,
    Down,
}

impl crate::tests::Switch for TransmitSwitch {
    fn bit(self) -> u16 {
        match self {
            Self::Full => 1 << 0,
            Self::Down => 1 << 1,
        }
    }
}

#[derive(Default)]
struct Device {
    incoming: VecDeque<Incoming>,
    switches: crate::tests::Switches<DeviceSwitch>,
}

impl NetDevice for Device {
    type RxFrame = Incoming;
    fn link(&self) -> LinkSnapshot {
        LinkSnapshot {
            state: LinkState::Up,
            epoch: 1,
        }
    }
    fn poll_link(&mut self, _: &mut Context<'_>) -> Poll<LinkSnapshot> {
        if self.switches.take(DeviceSwitch::LinkChanged) {
            Poll::Ready(self.link())
        } else {
            Poll::Pending
        }
    }
    fn receive_queue_len(&self) -> usize {
        self.incoming.len()
    }
    fn poll_receive_ready(&mut self, _: &mut Context<'_>) -> Poll<()> {
        if self.incoming.is_empty() {
            Poll::Pending
        } else {
            Poll::Ready(())
        }
    }
    fn try_receive(&mut self) -> Option<Incoming> {
        self.incoming.pop_front()
    }
    fn read_copied<R>(
        &mut self,
        (): (),
        read: impl FnOnce(EthernetFrameView<'_>) -> R,
    ) -> Result<R, FrameLengthError> {
        if self.switches.has(DeviceSwitch::BadCopy) {
            return Err(FrameLengthError::MissingCopy);
        }
        Ok(read(EthernetFrameView {
            destination: Eui48::new(FIELDS),
            source: Eui48::new(FIELDS),
            ether_type: EtherType::IPV4,
            payload: b"copied",
        }))
    }
}

/// The transmit half that owns `free` buffers of `room` octets each, and
/// the queue a frame goes to the device by.
#[derive(Default)]
struct Transmit {
    sent: Vec<Vec<u8>>,
    free: usize,
    room: usize,
    switches: crate::tests::Switches<TransmitSwitch>,
    flushes: u32,
    room_polls: u32,
    /// Times the port asked for what the device returned.
    takes: u32,
    /// Memory the device returned that the stack has not taken back.
    returned: u32,
    /// Memory the stack took back.
    taken_back: u32,
    /// The tickets given so far.
    tickets: u32,
    /// Frames whose buffer the device gave back, their ends not yet handed
    /// on: each buffer is free again only when its notice is taken.
    ended: VecDeque<u32>,
}

impl Transmit {
    fn take_back(&mut self) {
        self.taken_back += core::mem::take(&mut self.returned);
    }
}

impl OwnedTransmit for Transmit {
    type Ticket = u32;
    type Notice = u32;
    fn publish<E>(
        &mut self,
        meta: FrameMeta,
        fill: impl FnOnce(&mut oer_protocols_network_contracts_ethernet::Slot<'_>) -> Result<(), E>,
    ) -> Result<u32, Unpublished<PortRefusal, E>> {
        if self.switches.has(TransmitSwitch::Down) {
            return Err(Unpublished::Port(PortRefusal::LinkDown));
        }
        if self.free == 0 || self.switches.has(TransmitSwitch::Full) {
            return Err(Unpublished::Port(PortRefusal::NoRoom));
        }
        if meta.length > self.room {
            return Err(Unpublished::Port(PortRefusal::BadFrame));
        }
        let mut bytes = std::vec![0; meta.length];
        fill(&mut oer_protocols_network_contracts_ethernet::Slot::new(
            &mut bytes, None,
        ))
        .map_err(Unpublished::Fill)?;
        self.free -= 1;
        self.tickets += 1;
        self.sent.push(bytes);
        Ok(self.tickets)
    }
    fn take_notice(&mut self) -> Option<u32> {
        if self.ended.is_empty() {
            self.take_back();
            self.takes += 1;
        }
        let ticket = self.ended.pop_front()?;
        self.free += 1;
        Some(ticket)
    }
    fn poll_notice(&self) -> Poll<()> {
        if self.ended.is_empty() {
            Poll::Pending
        } else {
            Poll::Ready(())
        }
    }
    fn poll_room(&mut self, _: &mut Context<'_>) -> Poll<()> {
        self.take_back();
        self.room_polls += 1;
        if self.free == 0 || self.switches.has(TransmitSwitch::Full) {
            Poll::Pending
        } else {
            Poll::Ready(())
        }
    }
    fn flush(&mut self) {
        self.flushes += 1;
    }
    fn reclaim(&mut self) {
        self.take_back();
        self.takes += 1;
    }
}

type Port = DevicePort<Device, Transmit>;

fn port() -> Port {
    DevicePort::new(
        Device::default(),
        Transmit {
            free: 2,
            room: 64,
            ..Transmit::default()
        },
    )
}

/// A frame of `length` octets that is not IP.
const fn meta(length: usize) -> FrameMeta {
    FrameMeta { length, dscp: None }
}

/// A fill's own error.
#[derive(Debug, Eq, PartialEq)]
struct Declined;

fn octets(slot: &mut oer_protocols_network_contracts_ethernet::Slot<'_>) -> Result<(), Declined> {
    slot.open().0.fill(7);
    Ok(())
}

/// A fill no port may call.
fn unreachable_fill(
    why: &'static str,
) -> impl FnOnce(&mut oer_protocols_network_contracts_ethernet::Slot<'_>) -> Result<(), Declined> {
    move |_| panic!("{why}")
}

/// Whether registering says the port has something now. Registration
/// reports it and never wakes the caller for it.
fn ready_at_once(port: &mut Port) -> bool {
    let woken = std::sync::Arc::new(Woken::default());
    let waker = Waker::from(woken.clone());
    let ready = port.register(&mut Context::from_waker(&waker)).is_ready();
    assert!(
        !woken.0.load(std::sync::atomic::Ordering::SeqCst),
        "readiness is returned, not woken"
    );
    ready
}

#[derive(Default)]
struct Woken(std::sync::atomic::AtomicBool);

impl std::task::Wake for Woken {
    fn wake(self: std::sync::Arc<Self>) {
        self.0.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

#[test]
fn a_lent_frame_and_a_copied_one_are_both_shown() {
    let mut port = port();
    port.device
        .incoming
        .extend([lent(b"lent"), Incoming::Copied]);
    let mut seen = Vec::new();
    let mut show = |frame: EthernetFrameView<'_>, holding| {
        seen.push((frame.payload.to_vec(), holding));
        Keep::Drop
    };
    assert!(matches!(port.take_frame(&mut show), Taken::Read));
    assert!(matches!(port.take_frame(&mut show), Taken::Read));
    assert!(matches!(
        port.take_frame(|_, _| panic!("nothing waits")),
        Taken::Empty
    ));
    assert_eq!(
        seen,
        [
            (b"lent".to_vec(), Holding::Lendable),
            (b"copied".to_vec(), Holding::Copied(CopyReason::Pressure))
        ]
    );
}

#[test]
fn a_kept_lent_frame_is_the_reader_s_until_it_drops_and_a_copy_stays_the_device_s() {
    let returned = Arc::new(AtomicU32::new(0));
    let mut port = port();
    port.device
        .incoming
        .push_back(lent_from(Lent(b"kept".to_vec(), Some(returned.clone()))));
    port.device.incoming.push_back(Incoming::Copied);
    let Taken::Kept(kept) = port.take_frame(|_, _| Keep::Keep) else {
        panic!("a lendable frame is kept");
    };
    assert_eq!(returned.load(Ordering::SeqCst), 0, "the reader holds it");
    assert_eq!(kept.view().unwrap().payload, b"kept");
    drop(kept);
    assert_eq!(returned.load(Ordering::SeqCst), 1, "its drop returns it");
    assert!(
        matches!(port.take_frame(|_, _| Keep::Keep), Taken::Read),
        "a copy is not the reader's to keep"
    );
}

#[test]
fn a_frame_the_device_cannot_show_is_counted() {
    let mut port = port();
    port.device.switches.on(DeviceSwitch::BadCopy);
    port.device.incoming.push_back(Incoming::Copied);
    assert!(matches!(
        port.take_frame(|_, _| panic!("unreadable")),
        Taken::Read
    ));
    assert_eq!(port.unreadable(), 1);
}

#[test]
fn a_frame_goes_to_the_device_in_a_buffer() {
    let mut port = port();
    port.publish(meta(4), octets).unwrap();
    assert_eq!(port.transmit.sent, [std::vec![7; 4]]);
    assert_eq!(port.transmit.free, 1);
    port.flush();
    assert_eq!(port.transmit.flushes, 1);
}

#[test]
fn no_room_refuses_before_the_frame_is_written() {
    let mut port = port();
    port.transmit.free = 0;
    let refused = port.publish(meta(4), unreachable_fill("no buffer to write"));
    assert_eq!(refused, Err(Unpublished::Port(PortRefusal::NoRoom)));
    let mut port = self::port();
    port.transmit.switches.on(TransmitSwitch::Full);
    let refused = port.publish(meta(4), unreachable_fill("no room"));
    assert_eq!(refused, Err(Unpublished::Port(PortRefusal::NoRoom)));
}

#[test]
fn a_frame_too_long_for_its_buffer_keeps_the_buffer_and_waits_for_nothing() {
    let mut port = port();
    let refused = port.publish(meta(100), unreachable_fill("no buffer holds it"));
    assert_eq!(refused, Err(Unpublished::Port(PortRefusal::BadFrame)));
    assert_eq!(port.transmit.free, 2);
    assert!(!ready_at_once(&mut port));
}

#[test]
fn a_failed_fill_comes_back_as_the_fill_s_and_keeps_the_buffer() {
    let mut port = port();
    let refused = port.publish(meta(4), |_| Err(Declined));
    assert_eq!(refused, Err(Unpublished::Fill(Declined)));
    assert_eq!(port.transmit.free, 2);
    assert!(port.transmit.sent.is_empty());
    assert!(
        !ready_at_once(&mut port),
        "it waits for nothing of the port"
    );
}

#[test]
fn an_idle_port_with_room_wakes_nobody() {
    assert!(!ready_at_once(&mut port()));
}

/// The memory the device returned comes back at each registration, with no
/// frame to send, and wakes nobody by itself.
#[test]
fn an_idle_port_takes_back_the_memory_the_device_returned() {
    let mut port = port();
    port.transmit.returned = 3;
    assert!(!ready_at_once(&mut port));
    assert_eq!(port.transmit.taken_back, 3);
    assert!(port.transmit.sent.is_empty());
}

#[test]
fn room_wakes_only_a_frame_that_met_none() {
    let mut port = port();
    port.transmit.switches.on(TransmitSwitch::Full);
    assert!(port.publish(meta(4), octets).is_err());
    assert!(!ready_at_once(&mut port), "still no room");
    assert_eq!(port.transmit.room_polls, 1, "it asked");
    port.transmit.switches.off(TransmitSwitch::Full);
    assert!(ready_at_once(&mut port));
    port.publish(meta(4), octets).unwrap();
    assert!(!ready_at_once(&mut port), "that frame went");
}

#[test]
fn no_buffer_wakes_nobody_until_one_is_free() {
    let mut port = port();
    port.transmit.free = 0;
    assert_eq!(
        port.publish(meta(4), octets),
        Err(Unpublished::Port(PortRefusal::NoRoom))
    );
    assert!(!ready_at_once(&mut port));
    port.transmit.free = 1;
    assert!(ready_at_once(&mut port));
}

#[test]
fn a_received_frame_and_a_link_change_wake_at_once() {
    let mut port = port();
    port.device.incoming.push_back(lent(b"in"));
    assert!(ready_at_once(&mut port));
    port.device.incoming.clear();
    port.device.switches.on(DeviceSwitch::LinkChanged);
    assert!(ready_at_once(&mut port));
    assert!(!ready_at_once(&mut port));
}

#[test]
fn a_down_link_with_room_wakes_nobody_until_it_changes() {
    let mut port = port();
    port.transmit.switches.on(TransmitSwitch::Down);
    assert_eq!(
        port.publish(meta(4), octets),
        Err(Unpublished::Port(PortRefusal::LinkDown))
    );
    assert!(!ready_at_once(&mut port), "room is not what it waits for");
    assert_eq!(
        port.transmit.room_polls, 1,
        "asked for returned memory only"
    );
    port.device.switches.on(DeviceSwitch::LinkChanged);
    assert!(ready_at_once(&mut port));
}

#[test]
fn a_refusal_says_what_it_leaves_of_the_work() {
    assert_eq!(Port::leaves(&PortRefusal::BadFrame), WorkLeft::Ends);
    assert_eq!(Port::leaves(&PortRefusal::NoRoom), WorkLeft::Waits);
    assert_eq!(Port::leaves(&PortRefusal::LinkDown), WorkLeft::Waits);
    let lost = PortRefusal::BufferLost { place: 0 };
    assert_eq!(Port::leaves(&lost), WorkLeft::EndsWithPort);
}

/// The return path without a service: the port's owner gives back the
/// received frames and takes back the returned memory, and registers for
/// the next of each.
#[test]
fn a_port_without_its_service_still_gives_back_and_takes_back() {
    let returned = Arc::new(AtomicU32::new(0));
    let mut port = port();
    port.device
        .incoming
        .push_back(lent_from(Lent(b"held".to_vec(), Some(returned.clone()))));
    port.transmit.returned = 2;
    let woken = std::sync::Arc::new(Woken::default());
    let waker = Waker::from(woken.clone());
    port.serve_returns(&mut Context::from_waker(&waker));
    assert_eq!(returned.load(Ordering::SeqCst), 1);
    assert_eq!(port.transmit.taken_back, 2);
    assert!(port.device.incoming.is_empty());
}

#[test]
fn a_stop_gives_back_every_frame_and_takes_back_the_returned_memory() {
    let returned = Arc::new(AtomicU32::new(0));
    let mut port = port();
    for _ in 0..3 {
        let storage = Lent(b"held".to_vec(), Some(returned.clone()));
        port.device.incoming.push_back(lent_from(storage));
    }
    port.device.incoming.push_back(Incoming::Copied);
    port.transmit.returned = 2;
    port.transmit.switches.on(TransmitSwitch::Full);
    assert!(
        port.publish(meta(4), octets).is_err(),
        "a frame waits for room"
    );
    port.transmit.switches.off(TransmitSwitch::Full);
    port.give_back();
    assert!(
        !ready_at_once(&mut port),
        "the ended exchange leaves no frame waiting for room"
    );
    assert_eq!(returned.load(Ordering::SeqCst), 3);
    assert_eq!(port.device.incoming.len(), 0);
    assert_eq!(
        port.transmit.taken_back, 2,
        "and takes back the returned memory"
    );
}

#[test]
fn each_frame_the_device_takes_has_its_own_ticket() {
    let mut port = port();
    let first = port.publish(meta(4), octets).unwrap();
    let second = port.publish(meta(4), octets).unwrap();
    assert_ne!(first, second);
    assert_eq!(port.transmit.free, 0);
}

/// The port hands each end on as its transmit half gives it, and asks for
/// what the device returned only when none is held.
#[test]
fn the_ends_go_on_as_the_transmit_half_gives_them() {
    let mut port = port();
    let first = port.publish(meta(4), octets).unwrap();
    let second = port.publish(meta(4), octets).unwrap();
    port.transmit.ended.extend([first, second]);
    let takes = port.transmit.takes;
    assert_eq!(port.take_notice(), Some(first));
    assert_eq!(port.take_notice(), Some(second));
    assert_eq!(port.transmit.takes, takes, "ends held go without asking");
    assert_eq!(port.take_notice(), None);
    assert!(port.transmit.takes > takes);
}

#[test]
fn a_waiting_end_wakes_the_service() {
    let mut port = port();
    assert!(!ready_at_once(&mut port));
    let first = port.publish(meta(4), octets).unwrap();
    port.transmit.ended.push_back(first);
    assert!(ready_at_once(&mut port));
    assert_eq!(port.take_notice(), Some(first));
    assert!(!ready_at_once(&mut port));
}

/// After its service ended, the port's give-back frees the buffers whose
/// ends no policy will settle.
#[test]
fn a_give_back_frees_the_buffers_of_ends_no_policy_settles() {
    let mut port = port();
    let first = port.publish(meta(4), octets).unwrap();
    let second = port.publish(meta(4), octets).unwrap();
    port.transmit.ended.extend([first, second]);
    assert_eq!(port.transmit.free, 0);
    port.give_back();
    assert_eq!(port.transmit.free, 2);
    assert_eq!(port.take_notice(), None);
}
