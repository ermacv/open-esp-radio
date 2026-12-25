use core::task::{Context, Waker};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::vec::Vec;

use crate::serve::{Ran, Trap, Unanswered};
use crate::test_messages::{Probe, ProbeArmed, ProbeMode, Switch, Switched, Trigger, Triggered};
use embassy_futures::block_on;
use embassy_futures::select::{Either as Race, select};
use oer_protocols_hil_protocol::base::{
    BootEvidence, End, GetBootStatus, GetImageKeys, GetLinkHealth, Hello, ImageKeySet,
    RejectReason, ResetReason, sorted_keys,
};
use oer_protocols_hil_protocol::{Envelope, FrameDecoder, Key, Message, WireKind};

use super::*;

crate::service! {
    /// A test service: an observation and a command.
    enum Probes (sessions = false, observer = ProbeObserver, commands = ProbeCommand, commander = ProbeCommander) {
        Switch(Switch) => observe switch,
        Probe(Probe) => command probe,
    }
}

crate::service! {
    /// A set whose command may end in a trap, as the fault service's.
    enum Trapping (sessions = false, observer = TrapObserver, commands = TrapCommand, commander = TrapCommander, traps = true) {
        Probe(Probe) => command probe,
    }
}

crate::service! {
    /// A set whose commands the image runs itself.
    enum Forwarded (sessions = false, observer = ForwardObserver, commands = ForwardCommand) {
        Probe(Probe) => command probe,
    }
}

crate::service! {
    /// A second service, composed beside the first.
    enum Others (sessions = false, observer = OtherObserver, commands = OtherCommand, commander = OtherCommander) {
        Trigger(Trigger) => command trigger,
    }
}

const BOOT: u64 = 77;

/// An early writer's FIFO that the host does not read.
struct Full;

impl oer_portable_records_diagnostics::Fifo for Full {
    type Counter = ();
    fn has_room(&self) -> bool {
        false
    }
    fn push(&mut self, _: u8) {
        panic!("a full FIFO is not written")
    }
    fn flush(&mut self) {}
    fn cycles(&self) -> oer_portable_values_counter::Reading<()> {
        oer_portable_values_counter::Reading::new(0)
    }
}

/// What an early writer left that lost `bytes` after `notes` notes.
fn left(notes: u32, bytes: usize) -> Tally {
    let mut tally = Tally::new();
    for number in 0..notes {
        assert_eq!(tally.number(), number);
    }
    let mut writer = oer_portable_records_diagnostics::FifoWriter::new(
        Full,
        &mut tally,
        oer_portable_records_diagnostics::Patience::NONE,
    );
    assert_eq!(writer.text(&std::vec![0; bytes]), bytes);
    tally
}

std::thread_local! {
    /// The answers the platform was told of.
    static ANSWERED: Cell<u32> = const { Cell::new(0) };
}

struct Chip;

impl Platform for Chip {
    fn answered(&self) {
        ANSWERED.set(ANSWERED.get() + 1);
    }
    fn boot_evidence(&self) -> BootEvidence {
        BootEvidence {
            reset_reason: ResetReason::Software,
            raw_reset_reason: 3,
            raw_reset_reason_hart1: 0,
            stood: [oer_protocols_hil_protocol::base::Stood::Held; 2],
            end: End::Restart,
            starts: 1,
        }
    }
}

const SERVED: [Key; 8] = sorted_keys([
    GetImageKeys::KEY,
    GetBootStatus::KEY,
    GetLinkHealth::KEY,
    Hello::KEY,
    Probe::KEY,
    ProbeArmed::KEY,
    Switch::KEY,
    Switched::KEY,
]);

/// The host side of the endpoint: bytes to deliver and bytes written.
#[derive(Clone, Default)]
struct Host {
    to_device: Rc<RefCell<VecDeque<Vec<u8>>>>,
    from_device: Rc<RefCell<Vec<u8>>>,
}

impl Host {
    fn send<M: Message>(&self, session: u64, request: u32, body: M) {
        let mut encoder = FrameEncoder::new();
        let bytes = encoder
            .encode(&Envelope::new(BOOT, 0, session, request, body))
            .unwrap()
            .to_vec();
        self.to_device.borrow_mut().push_back(bytes);
    }

    /// Several frames delivered by one read.
    fn send_together(&self, frames: &[Vec<u8>]) {
        self.to_device.borrow_mut().push_back(frames.concat());
    }

    /// Every frame the device wrote: its request id, sequence and key.
    fn frames(&self) -> Vec<(u32, u32, Key)> {
        let mut decoder = FrameDecoder::new();
        let mut frames = Vec::new();
        decoder.feed(WireKind::Event, &self.from_device.borrow(), |frame| {
            let frame = frame.unwrap();
            assert_eq!(frame.boot_id, BOOT);
            frames.push((frame.request_id, frame.message_sequence, frame.key));
        });
        frames
    }
}

/// The device's one duplex endpoint over the host's queues.
/// The endpoint over it, after a writer that left the tally.
struct Endpoint(Host, Tally);

impl Transport for Endpoint {
    async fn receive<'p>(&mut self, place: &'p mut [u8]) -> &'p [u8] {
        loop {
            // A read is never longer than its place: the rest comes with
            // the next read.
            let read = {
                let mut queue = self.0.to_device.borrow_mut();
                queue.pop_front().map(|mut bytes| {
                    let length = bytes.len().min(place.len());
                    place[..length].copy_from_slice(&bytes[..length]);
                    let rest = bytes.split_off(length);
                    if !rest.is_empty() {
                        queue.push_front(rest);
                    }
                    length
                })
            };
            if let Some(length) = read {
                return &place[..length];
            }
            embassy_futures::yield_now().await;
        }
    }

    async fn send(&mut self, bytes: &[u8]) {
        self.0.from_device.borrow_mut().extend_from_slice(bytes);
    }

    fn take_before(&mut self) -> Tally {
        core::mem::replace(&mut self.1, Tally::new())
    }
}

/// Answers observations: counts them.
#[derive(Default)]
struct Observing {
    switches: Cell<u32>,
}

impl ProbeObserver for Observing {
    fn switch(&mut self, _request: Switch) -> Switched {
        self.switches.set(self.switches.get() + 1);
        Switched
    }
}

impl TrapObserver for Observing {}
impl ForwardObserver for Observing {}
impl OtherObserver for Observing {}

/// Answers commands once its gate opens; a gate that never opens is a
/// command that does not come back.
struct Commanding<'a> {
    gate: &'a Cell<bool>,
    started: &'a Cell<u32>,
}

async fn through(gate: &Cell<bool>) {
    while !gate.get() {
        embassy_futures::yield_now().await;
    }
}

impl ProbeCommander for Commanding<'_> {
    async fn probe(&mut self, Probe(mode): Probe) -> ProbeArmed {
        self.started.set(self.started.get() + 1);
        through(self.gate).await;
        ProbeArmed(mode)
    }
}

impl TrapCommander for Commanding<'_> {
    async fn probe(&mut self, Probe(mode): Probe) -> (ProbeArmed, After<Trap>) {
        through(self.gate).await;
        (ProbeArmed(mode), After::Trap(Trap))
    }
}

impl OtherCommander for Commanding<'_> {
    async fn trigger(&mut self, _request: Trigger) -> Triggered {
        Triggered
    }
}

/// The image's own run of its commands: one that gives no answer.
struct Silent;

impl Run<Silent> for ForwardCommand {
    type Answer = core::convert::Infallible;
    type Trap = core::convert::Infallible;
    async fn run(self, _commander: &mut Silent) -> Ran<Self::Answer, Self::Trap> {
        let ForwardCommand::Probe(Probe(_mode)) = self;
        Err(Unanswered)
    }
}

/// Runs the console over the host's endpoint for the service set `R` until `done`
/// holds for what the host received; the trap that ended it, if one did first.
fn run_with<R, O, C>(
    observer: &mut O,
    commander: &mut C,
    host: &Host,
    done: impl Fn(&Host) -> bool,
) -> Option<<R::Command as Run<C>>::Trap>
where
    R: Serve<O>,
    R::Command: Run<C>,
{
    run_after::<R, O, C>(Tally::new(), observer, commander, host, done)
}

/// As [`run_with`], after an early writer that left `before`.
fn run_after<R, O, C>(
    before: Tally,
    observer: &mut O,
    commander: &mut C,
    host: &Host,
    done: impl Fn(&Host) -> bool,
) -> Option<<R::Command as Run<C>>::Trap>
where
    R: Serve<O>,
    R::Command: Run<C>,
{
    let mut writer = Writer::new();
    let intake = Intake::new(BOOT, ImageKeySet::new(&SERVED).unwrap(), 0);
    let mut endpoint = Endpoint(host.clone(), before);
    let run = run::<R, O, C, _>(
        &mut writer,
        observer,
        commander,
        BOOT,
        &mut endpoint,
        &intake,
        &Chip,
    );
    let watch = async {
        for _ in 0..10_000 {
            if done(host) {
                return;
            }
            embassy_futures::yield_now().await;
        }
        panic!("the console did not finish: {:?}", host.frames());
    };
    match block_on(select(run, watch)) {
        Race::First(trap) => Some(trap),
        Race::Second(()) => None,
    }
}

/// Runs the console until `done`; the run must not end.
fn run_until<R, O, C>(
    observer: &mut O,
    commander: &mut C,
    host: &Host,
    done: impl Fn(&Host) -> bool,
) where
    R: Serve<O>,
    R::Command: Run<C>,
{
    if run_with::<R, O, C>(observer, commander, host, done).is_some() {
        panic!("the console ended: {:?}", host.frames());
    }
}

const REJECTED: Key = oer_protocols_hil_protocol::base::Rejected::KEY;

/// The reason of every rejection the device wrote, by request.
fn rejections(host: &Host) -> Vec<(u32, RejectReason)> {
    let mut decoder = FrameDecoder::new();
    let mut found = Vec::new();
    decoder.feed(WireKind::Event, &host.from_device.borrow(), |frame| {
        let frame = frame.unwrap();
        if let Some(rejected) = frame.decode::<oer_protocols_hil_protocol::base::Rejected>() {
            found.push((frame.request_id, rejected.unwrap().body.0));
        }
    });
    found
}

#[test]
fn hello_comes_first_and_base_requests_are_answered_in_order() {
    let host = Host::default();
    host.send(0, 5, GetBootStatus);
    host.send(0, 6, GetLinkHealth);
    run_until::<crate::base::NoRequests, _, _>(&mut (), &mut (), &host, |host| {
        host.frames().len() == 3
    });
    let frames = host.frames();
    assert_eq!(frames[0], (0, 0, Hello::KEY));
    assert_eq!(frames[1], (5, 1, BootEvidence::KEY));
    assert_eq!(
        frames[2],
        (6, 2, oer_protocols_hil_protocol::base::LinkHealth::KEY)
    );
    // The Hello that nobody asked for is no answer.
    assert_eq!(ANSWERED.get(), 2);
}

#[test]
fn an_observation_is_answered_in_the_step_that_decoded_it() {
    let host = Host::default();
    host.send(0, 3, Switch);
    let (gate, started) = (Cell::new(true), Cell::new(0));
    let mut observing = Observing::default();
    let mut commanding = Commanding {
        gate: &gate,
        started: &started,
    };
    run_until::<Probes, _, _>(&mut observing, &mut commanding, &host, |host| {
        host.frames().len() == 2
    });
    assert_eq!(host.frames()[1], (3, 1, Switched::KEY));
    assert_eq!((observing.switches.get(), started.get()), (1, 0));
    assert_eq!(ANSWERED.get(), 1);
}

#[test]
fn a_command_is_answered_when_it_comes_back_and_the_base_module_meanwhile() {
    let host = Host::default();
    host.send(0, 9, Probe(ProbeMode::Stall));
    host.send(0, 10, GetBootStatus);
    let (gate, started) = (Cell::new(false), Cell::new(0));
    let mut observing = Observing::default();
    let mut commanding = Commanding {
        gate: &gate,
        started: &started,
    };
    run_until::<Probes, _, _>(&mut observing, &mut commanding, &host, |host| {
        if host.frames().len() == 2 {
            gate.set(true);
        }
        host.frames().len() == 3
    });
    assert_eq!(
        host.frames(),
        [
            (0, 0, Hello::KEY),
            (10, 1, BootEvidence::KEY),
            (9, 2, ProbeArmed::KEY)
        ]
    );
    assert_eq!(ANSWERED.get(), 2);
}

#[test]
fn while_a_command_does_not_come_back_an_observation_is_answered_a_second_command_is_busy_and_the_base_module_answers()
 {
    let host = Host::default();
    host.send(0, 1, Probe(ProbeMode::Stall));
    let (gate, started) = (Cell::new(false), Cell::new(0));
    let mut observing = Observing::default();
    let mut commanding = Commanding {
        gate: &gate,
        started: &started,
    };
    let sent = Cell::new(false);
    run_until::<Probes, _, _>(&mut observing, &mut commanding, &host, |host| {
        if started.get() == 1 && !sent.get() {
            sent.set(true);
            host.send(0, 2, Switch);
            host.send(0, 3, Probe(ProbeMode::Complete));
            host.send(0, 4, GetBootStatus);
        }
        host.frames().len() == 4
    });
    assert_eq!(
        host.frames(),
        [
            (0, 0, Hello::KEY),
            (2, 1, Switched::KEY),
            (3, 2, REJECTED),
            (4, 3, BootEvidence::KEY)
        ]
    );
    assert_eq!(rejections(&host), [(3, RejectReason::Busy)]);
    assert_eq!(started.get(), 1, "the second command never ran");
    assert!(!gate.get(), "the first command is still in work");
}

/// One request's frame, for [`Host::send_together`].
fn frame<M: Message>(request: u32, body: M) -> Vec<u8> {
    FrameEncoder::new()
        .encode(&Envelope::new(BOOT, 0, 0, request, body))
        .unwrap()
        .to_vec()
}

/// The host's decoding counts as the link's health reports them.
fn link_health(host: &Host) -> Option<oer_protocols_hil_protocol::base::LinkHealth> {
    let mut found = None;
    let mut decoder = FrameDecoder::new();
    decoder.feed(WireKind::Event, &host.from_device.borrow(), |frame| {
        if let Some(link) = frame
            .unwrap()
            .decode::<oer_protocols_hil_protocol::base::LinkHealth>()
        {
            found = Some(link.unwrap().body);
        }
    });
    found
}

#[test]
fn reads_holding_a_command_an_observation_and_a_second_command_answer_each_once() {
    // One delivery, read as the buffer allows: the first read holds the
    // command, the observation and the start of the second command.
    let host = Host::default();
    host.send_together(&[
        frame(1, Probe(ProbeMode::Stall)),
        frame(2, Switch),
        frame(3, Probe(ProbeMode::Complete)),
    ]);
    let (gate, started) = (Cell::new(false), Cell::new(0));
    let mut observing = Observing::default();
    let mut commanding = Commanding {
        gate: &gate,
        started: &started,
    };
    let asked = Cell::new(false);
    run_until::<Probes, _, _>(&mut observing, &mut commanding, &host, |host| {
        let frames = host.frames().len();
        if frames == 3 {
            gate.set(true);
        }
        if frames == 4 && !asked.get() {
            asked.set(true);
            host.send(0, 4, GetLinkHealth);
        }
        frames == 5
    });
    assert_eq!(
        host.frames()[..4],
        [
            (0, 0, Hello::KEY),
            (2, 1, Switched::KEY),
            (3, 2, REJECTED),
            (1, 3, ProbeArmed::KEY)
        ]
    );
    assert_eq!(rejections(&host), [(3, RejectReason::Busy)]);
    assert_eq!((observing.switches.get(), started.get()), (1, 1));
    let link = link_health(&host).expect("the link's health");
    // Four frames received, each decoded once and none in error.
    assert_eq!(
        (link.rx_frames, link.rx_cobs_errors, link.rx_decode_errors),
        (4, 0, 0)
    );
}

#[test]
fn a_rejection_names_the_request() {
    let host = Host::default();
    host.send(3, 4, Probe(ProbeMode::Complete));
    let (gate, started) = (Cell::new(true), Cell::new(0));
    let mut commanding = Commanding {
        gate: &gate,
        started: &started,
    };
    run_until::<Probes, _, _>(&mut Observing::default(), &mut commanding, &host, |host| {
        host.frames().len() == 2
    });
    assert_eq!(host.frames()[1], (4, 1, REJECTED));
    assert_eq!(rejections(&host), [(4, RejectReason::InvalidState)]);
    assert_eq!(ANSWERED.get(), 0, "a refusal is no answer");
}

#[test]
fn a_command_that_gives_no_answer_is_refused_internal_and_counted() {
    let host = Host::default();
    host.send(0, 1, Probe(ProbeMode::Complete));
    let sent = Cell::new(false);
    run_until::<Forwarded, _, _>(&mut Observing::default(), &mut Silent, &host, |host| {
        if host.frames().len() == 2 && !sent.get() {
            sent.set(true);
            host.send(0, 2, GetLinkHealth);
        }
        host.frames().len() == 3
    });
    assert_eq!(rejections(&host), [(1, RejectReason::Internal)]);
    let mut dropped = None;
    let mut decoder = FrameDecoder::new();
    decoder.feed(WireKind::Event, &host.from_device.borrow(), |frame| {
        if let Some(link) = frame
            .unwrap()
            .decode::<oer_protocols_hil_protocol::base::LinkHealth>()
        {
            dropped = Some(link.unwrap().body.tx_dropped);
        }
    });
    assert_eq!(dropped, Some(1), "the unanswered command is counted");
}

/// A response its encoder refuses.
#[derive(Debug, serde::Deserialize, postcard_schema::Schema)]
struct Refusing;

impl serde::Serialize for Refusing {
    fn serialize<S: serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
        Err(serde::ser::Error::custom("refused"))
    }
}

impl Message for Refusing {
    const PATH: &'static str = "test/refusing";
}

impl crate::serve::Answer for Refusing {
    fn write<'f>(&self, frame: Frame<'f>) -> Written<'f> {
        frame.write(self)
    }
}

#[test]
fn an_unencodable_answer_is_refused_internal_and_counted() {
    // An answer the encoder refuses: a frame too long for its buffer.
    let host = Host::default();
    let mut writer = Writer::new();
    let written = writer
        .frames
        .frame(
            BOOT,
            RequestIdentity {
                boot_id: BOOT,
                session_id: 0,
                request_id: 1,
            },
        )
        .write(&Refusing);
    let delivery = block_on(send(
        &mut writer.counts,
        &mut Endpoint(host.clone(), Tally::new()),
        written,
    ));
    assert!(matches!(delivery, Delivery::Unencoded));
    assert_eq!(writer.counts.dropped, 1);
    assert!(host.frames().is_empty());
}

/// An image whose every request is an observation that the encoder refuses.
struct Unencodable;

impl crate::base::Requests for Unencodable {
    const SESSIONS: bool = false;
    type Trap = core::convert::Infallible;
    fn decode(
        _: &oer_protocols_hil_protocol::Frame<'_>,
    ) -> Option<Result<Self, oer_protocols_hil_protocol::DecodeError>> {
        Some(Ok(Self))
    }
}

impl Serve<()> for Unencodable {
    type Command = core::convert::Infallible;
    fn serve<'f>(self, (): &mut (), frame: Frame<'f>) -> Served<'f, Self::Command> {
        Served::Observed(frame.write(&Refusing))
    }
}

#[test]
fn an_unencodable_observation_is_refused_internal_and_what_follows_it_is_answered() {
    let host = Host::default();
    host.send_together(&[
        frame(1, Probe(ProbeMode::Complete)),
        frame(2, Probe(ProbeMode::Complete)),
    ]);
    run_until::<Unencodable, _, _>(&mut (), &mut (), &host, |host| rejections(host).len() == 2);
    assert_eq!(
        rejections(&host),
        [(1, RejectReason::Internal), (2, RejectReason::Internal)]
    );
}

#[test]
fn a_trap_ends_the_run_only_after_its_answer_is_written() {
    let host = Host::default();
    host.send(0, 1, Probe(ProbeMode::Complete));
    let (gate, started) = (Cell::new(true), Cell::new(0));
    let mut commanding = Commanding {
        gate: &gate,
        started: &started,
    };
    let ended =
        run_with::<Trapping, _, _>(&mut Observing::default(), &mut commanding, &host, |_| false);
    assert!(matches!(ended, Some(Trap)));
    assert_eq!(host.frames(), [(0, 0, Hello::KEY), (1, 1, ProbeArmed::KEY)]);
}

/// The image's run of its commands: an answer its encoder refuses, and a trap after it.
struct Mute;

impl Run<Mute> for ForwardCommand {
    type Answer = Refusing;
    type Trap = Trap;
    async fn run(self, _commander: &mut Mute) -> Ran<Self::Answer, Self::Trap> {
        Ok((Refusing, After::Trap(Trap)))
    }
}

#[test]
fn a_trap_whose_answer_was_not_written_does_not_end_the_run() {
    let host = Host::default();
    host.send(0, 1, Probe(ProbeMode::Complete));
    let sent = Cell::new(false);
    run_until::<Forwarded, _, _>(&mut Observing::default(), &mut Mute, &host, |host| {
        if host.frames().len() == 2 && !sent.get() {
            sent.set(true);
            host.send(0, 2, GetBootStatus);
        }
        host.frames().len() == 3
    });
    assert_eq!(rejections(&host), [(1, RejectReason::Internal)]);
    let (request, _, key) = host.frames()[2];
    assert_eq!((request, key), (2, BootEvidence::KEY), "the run goes on");
}

#[test]
fn two_services_composed_answer_each_its_own_requests() {
    let host = Host::default();
    host.send(0, 1, Trigger);
    let sent = Cell::new(false);
    let (gate, started) = (Cell::new(true), Cell::new(0));
    let mut observers = (Observing::default(), Observing::default());
    let mut commanders = (
        Commanding {
            gate: &gate,
            started: &started,
        },
        Commanding {
            gate: &gate,
            started: &started,
        },
    );
    run_until::<crate::base::Either<Probes, Others>, _, _>(
        &mut observers,
        &mut commanders,
        &host,
        |host| {
            if host.frames().len() == 2 && !sent.get() {
                sent.set(true);
                host.send(0, 2, Switch);
                host.send(0, 3, Probe(ProbeMode::Complete));
            }
            host.frames().len() == 4
        },
    );
    assert_eq!(
        host.frames(),
        [
            (0, 0, Hello::KEY),
            (1, 1, Triggered::KEY),
            (2, 2, Switched::KEY),
            (3, 3, ProbeArmed::KEY)
        ]
    );
    assert_eq!(observers.0.switches.get(), 1);
}

fn decoded(bytes: &[u8]) -> Vec<(u32, Vec<u32>)> {
    bytes
        .split(|&byte| byte == b'\n')
        .filter_map(|line| line.strip_suffix(b"\r").or(Some(line)))
        .filter_map(|line| {
            let mut scratch = [0; oer_portable_records_diagnostics::MAX_PAYLOAD + 7];
            match oer_portable_records_diagnostics::decode(line, &mut scratch) {
                Ok(Some((sequence, oer_portable_records_diagnostics::Record::Note(note)))) => {
                    Some((sequence, note.words().to_vec()))
                }
                _ => None,
            }
        })
        .collect()
}

#[test]
fn the_bytes_the_early_writer_dropped_are_reported_when_the_console_starts() {
    let host = Host::default();
    let ended =
        run_after::<crate::base::NoRequests, _, _>(left(5, 37), &mut (), &mut (), &host, |host| {
            !decoded(&host.from_device.borrow()).is_empty()
        });
    assert!(ended.is_none(), "the run goes on");
    // The report goes on from the number the early writer left.
    assert_eq!(decoded(&host.from_device.borrow()), [(5, std::vec![37])]);
}

#[test]
fn a_note_s_line_lies_in_the_encoder_s_place_whole_and_the_next_frame_after_it_is_whole_too() {
    let mut encoder = FrameEncoder::new();
    // What a frame left there is no part of the line.
    encoder.place().fill(0xa5);
    let line = note_line(&mut encoder, &Note::diag_lost(37), 0).to_vec();
    assert_eq!(
        decoded(&line)
            .iter()
            .map(|(_, words)| words.as_slice())
            .collect::<Vec<_>>(),
        [[37]]
    );
    assert!(line.len() <= MAX_NOTE_LINE && !line.contains(&0xa5));
    let request = Envelope::new(BOOT, 0, 0, 1, GetBootStatus);
    let after = encoder.encode(&request).expect("a frame").to_vec();
    assert_eq!(after, FrameEncoder::new().encode(&request).unwrap());
}

#[test]
fn a_request_is_answered_only_once_the_frame_and_its_trailer_are_written() {
    use oer_portable_records_diagnostics::fault::{Class, Domain, Head, Record};
    struct Observed {
        retained: RefCell<Record>,
    }
    impl Platform for Observed {
        fn boot_evidence(&self) -> BootEvidence {
            Chip.boot_evidence()
        }
        fn answered(&self) {
            self.retained
                .borrow_mut()
                .report(|_| Ok::<_, ()>(()))
                .unwrap();
        }
    }
    /// A host that stops reading: write `stuck` does not come back.
    struct Output {
        stuck: usize,
        calls: usize,
    }
    impl Transport for Output {
        async fn receive<'p>(&mut self, _: &'p mut [u8]) -> &'p [u8] {
            core::future::pending().await
        }
        async fn send(&mut self, _: &[u8]) {
            self.calls += 1;
            if self.calls == self.stuck {
                core::future::pending::<()>().await;
            }
        }
        fn take_before(&mut self) -> Tally {
            Tally::new()
        }
    }
    let mut encoder = oer_protocols_hil_protocol::FrameEncoder::new();
    let request = encoder
        .encode(&Envelope::new(BOOT, 0, 0, 1, GetBootStatus))
        .unwrap()
        .to_vec();
    for stuck in [1, 2, 3] {
        let mut retained = Record::EMPTY;
        let head = Head {
            class: Class::RustPanic,
            domain: Domain::Postmortem,
            reason: 2,
            hart: 0,
            context: 0,
            start: 0,
        };
        retained.write_in(head, |octets: &mut [u8; 44]| *octets = [7; 44]);
        let platform = Observed {
            retained: RefCell::new(retained),
        };
        let mut writer = Writer::new();
        let intake = Intake::new(BOOT, ImageKeySet::new(&SERVED).unwrap(), 0);
        let base = Base {
            boot: BOOT,
            image_keys: intake.image_keys(),
            platform: &platform,
        };
        let mut output = Output { stuck, calls: 0 };
        let mut observer = ();
        let mut rest = request.as_slice();
        let fed = core::pin::pin!(feed::<_, crate::base::NoRequests, (), _>(
            &mut writer,
            &mut observer,
            &mut output,
            &intake,
            &base,
            &mut rest,
        ));
        let polled = fed.poll(&mut Context::from_waker(Waker::noop()));
        assert_eq!(polled.is_pending(), stuck <= 2);
        if stuck <= 2 {
            assert_eq!(*platform.retained.borrow(), retained);
        } else {
            assert!(platform.retained.borrow().peek().is_err());
        }
    }
}
