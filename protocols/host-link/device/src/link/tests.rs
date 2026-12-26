//! The link over a host's two queues: what a host says goes in as octets, and what it hears is
//! read by the receiver of its own side.

use core::cell::{Cell, RefCell};
use core::pin::pin;
use core::task::{Context, Waker};
use std::collections::VecDeque;
use std::rc::Rc;
use std::{format, string::String, vec, vec::Vec};

use embassy_futures::block_on;
use embassy_futures::select::{Either as Race, select};
use oer_portable_records_diagnostics::{Fifo, FifoWriter, Patience};
use oer_portable_time_model::VirtualClock;
use oer_protocols_host_link_line::{line, text};
use oer_protocols_host_link_wire::base::Base;
use oer_protocols_host_link_wire::{
    Head, LaneNames, LaneSaid, Level, Sent, Service, write, write_request,
};

use super::*;
use crate::lanes::{LanePlace, Logs, Said};
use crate::serve::{Answer, Trap};
use crate::service::NoRequests;
use crate::test_messages::{
    Get, Octets, Probe, ProbeArmed, ProbeMode, Put, Switch, Switched, Trigger, Triggered,
};

crate::service! {
    enum Probes (observer = ProbeObserver, commands = ProbeCommand, commander = Prober) {
        Probe(Probe) => command probe,
        Switch(Switch) => observe switch,
        Put(Put<'_>) => observe put,
        Get(Get) => observe get,
    }
}

crate::service! {
    enum Trapping (observer = TrapObserver, commands = TrapCommand, commander = Trapper, traps = true) {
        Probe(Probe) => command probe,
    }
}

crate::service! {
    /// Commands that the program runs itself.
    enum Forwarded (observer = ForwardObserver, commands = ForwardCommand) {
        Probe(Probe) => command probe,
    }
}

crate::service! {
    /// A second service, mounted beside the first.
    enum Others (observer = OtherObserver, commands = OtherCommand, commander = OtherCommander) {
        Trigger(Trigger) => command trigger,
    }
}

const BOOT: u64 = 77;

/// An early writer's FIFO that the host does not read.
struct Full;

impl Fifo for Full {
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
    let mut writer = FifoWriter::new(Full, &mut tally, Patience::NONE);
    assert_eq!(writer.text(&vec![0; bytes]), bytes);
    tally
}

/// How many answers the program was told of.
#[derive(Default)]
struct Told(Cell<u32>);

impl Program for Told {
    fn answered(&self) {
        self.0.set(self.0.get() + 1);
    }
}

crate::image_keys! {
    SERVED = [Probes]
}

fn identity() -> Identity<'static> {
    Identity {
        boot: BOOT,
        start: 9,
        image: 0xa0b0_c0d0,
        table: Table(5),
        keys: SERVED,
    }
}

/// The frame that asks `body` of `boot` as the request `request`.
fn asked<M: Message>(boot: u64, request: u16, body: &M) -> Vec<u8> {
    let head = Head {
        start: 9,
        number: request,
    };
    let mut place = [0; PLACE];
    write_request(&mut place, head, boot, RequestNumber(request), body)
        .expect("room")
        .to_vec()
}

/// The host's side of the stream: octets to deliver and octets written.
#[derive(Clone, Default)]
struct Host {
    to_device: Rc<RefCell<VecDeque<Vec<u8>>>>,
    from_device: Rc<RefCell<Vec<u8>>>,
}

impl Host {
    fn send<M: Message>(&self, request: u16, body: M) {
        self.octets(asked(BOOT, request, &body));
    }

    /// Octets delivered by one read.
    fn octets(&self, octets: Vec<u8>) {
        self.to_device.borrow_mut().push_back(octets);
    }

    /// What each frame of the device says, by its number.
    fn heard<T>(&self, say: impl Fn(u16, Sent<'_>) -> T) -> Vec<T> {
        let octets = self.from_device.borrow();
        let mut octets = octets.as_slice();
        let mut receiver = Receiver::<PLACE>::new();
        let mut said = Vec::new();
        while let Some(piece) = receiver.next(&mut octets) {
            if let Piece::Frame(frame) = piece {
                assert_eq!(frame.head.start, 9);
                said.push(say(
                    frame.head.number,
                    frame.sent().expect("a device's frame"),
                ));
            }
        }
        said
    }

    /// As text: the number, the kind, the request that is answered and the answer's octets.
    fn frames(&self) -> Vec<String> {
        self.heard(|number, sent| match sent {
            Sent::Hello(hello) => format!("{number} hello {}", hello.boot),
            Sent::Answer(answer) => {
                format!("{number} answer {} {:?}", answer.request.0, answer.payload)
            }
            Sent::Refusal(refusal) => {
                format!(
                    "{number} refusal {} {:?}",
                    refusal.request.0, refusal.reason
                )
            }
            Sent::Log(log) => format!("{number} log {} {:?}", log.lane.0, log.values),
            Sent::Lost(lost) => format!("{number} lost {} {}", lost.lane.0, lost.lines),
            other => format!("{number} {other:?}"),
        })
    }

    /// The answer to `request` as `M`, once it came.
    fn answer<M: Message + serde::de::DeserializeOwned>(&self, request: u16) -> Option<M> {
        self.heard(|_, sent| match sent {
            Sent::Answer(answer) if answer.request.0 == request => {
                Some(read(answer.payload).expect("the message of its request"))
            }
            _ => None,
        })
        .into_iter()
        .flatten()
        .next()
    }
}

/// The stream over it, after a writer that left the tally.
struct Stream(Host, Tally);

impl Transport for Stream {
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

/// Answers observations: counts them, and keeps what it was given.
#[derive(Default)]
struct Observing {
    switches: u32,
    kept: Vec<u8>,
}

impl ProbeObserver for Observing {
    fn switch(&mut self, Switch: Switch) -> Switched {
        self.switches += 1;
        Switched
    }
    fn put(&mut self, Put(octets): Put<'_>) -> Switched {
        self.kept.extend(octets);
        Switched
    }
    fn get(&mut self, Get: Get) -> Octets<'_> {
        Octets(&self.kept)
    }
}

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

impl Prober for Commanding<'_> {
    async fn probe(&mut self, Probe(mode): Probe) -> ProbeArmed {
        self.started.set(self.started.get() + 1);
        through(self.gate).await;
        ProbeArmed(mode)
    }
}

impl Trapper for Commanding<'_> {
    async fn probe(&mut self, Probe(mode): Probe) -> (ProbeArmed, After<Trap>) {
        through(self.gate).await;
        (ProbeArmed(mode), After::Trap(Trap))
    }
}

impl OtherCommander for Commanding<'_> {
    async fn trigger(&mut self, Trigger: Trigger) -> Triggered {
        through(self.gate).await;
        Triggered
    }
}

/// A commanding value whose level gives no answer.
struct Silent;

impl Run<Silent> for ForwardCommand {
    type Answer = Infallible;
    type Trap = Infallible;
    async fn run(self, _: &mut Silent) -> Ran<Infallible, Infallible> {
        let Self::Probe(Probe(_)) = self;
        Err(Unanswered)
    }
}

/// What a run came to: the trap that ended it, if one did before `done` held for what the host
/// heard, and how many answers the program was told of.
fn run_after<R, O, C>(
    before: Tally,
    observer: &mut O,
    commander: &mut C,
    host: &Host,
    done: impl Fn(&Host) -> bool,
) -> (Option<<R::Command as Run<C>>::Trap>, u32)
where
    R: Serve<O>,
    R::Command: Run<C>,
{
    run_with::<R, O, C, 0, 1>(before, observer, commander, host, &mut Lanes::none(), done)
}

/// As [`run_after`], for a program with `lanes`.
fn run_with<R, O, C, const N: usize, const L: usize>(
    before: Tally,
    observer: &mut O,
    commander: &mut C,
    host: &Host,
    lanes: &mut Lanes<'_, N, L>,
    done: impl Fn(&Host) -> bool,
) -> (Option<<R::Command as Run<C>>::Trap>, u32)
where
    R: Serve<O>,
    R::Command: Run<C>,
{
    let mut writer = Writer::new();
    let mut stream = Stream(host.clone(), before);
    let (identity, told) = (identity(), Told::default());
    let run = run::<R, O, C, _, N, L>(
        &mut writer,
        observer,
        commander,
        &mut stream,
        &identity,
        &told,
        lanes,
    );
    let watch = async {
        for _ in 0..10_000 {
            if done(host) {
                return;
            }
            embassy_futures::yield_now().await;
        }
        panic!("the link did not finish: {:?}", host.frames());
    };
    let ended = match block_on(select(run, watch)) {
        Race::First(trap) => Some(trap),
        Race::Second(()) => None,
    };
    (ended, told.0.get())
}

/// Runs the link until `done`; the run must not end. How many answers the program was told of.
fn run_until<R, O, C>(
    observer: &mut O,
    commander: &mut C,
    host: &Host,
    done: impl Fn(&Host) -> bool,
) -> u32
where
    R: Serve<O>,
    R::Command: Run<C>,
{
    let (ended, told) = run_after::<R, O, C>(Tally::new(), observer, commander, host, done);
    if ended.is_some() {
        panic!("the link ended: {:?}", host.frames());
    }
    told
}

/// As [`run_until`] for [`Probes`] whose commands come back at once, until `frames` came.
fn probed(host: &Host, frames: usize) -> (Observing, u32) {
    let (gate, started) = (Cell::new(true), Cell::new(0));
    let mut observing = Observing::default();
    let mut commanding = Commanding {
        gate: &gate,
        started: &started,
    };
    run_until::<Probes, _, _>(&mut observing, &mut commanding, host, |host| {
        host.frames().len() == frames
    });
    (observing, started.get())
}

#[test]
fn hello_comes_first_and_says_who_the_program_is() {
    let host = Host::default();
    host.send(5, GetLinkHealth);
    host.octets(asked(0, 6, &GetHello));
    let told =
        run_until::<NoRequests, _, _>(&mut (), &mut (), &host, |host| host.frames().len() == 3);
    let heard = host.heard(|number, sent| match sent {
        Sent::Hello(hello) => Some((number, hello)),
        _ => None,
    });
    let hello = Hello {
        boot: BOOT,
        image: 0xa0b0_c0d0,
        table: Table(5),
        keys: SERVED.said(),
        lanes: LaneNames::NONE,
    };
    // One that nobody asked for, the answer between, and the one that a host without the
    // boot's name asked for.
    assert_eq!(heard, [Some((0, hello)), None, Some((2, hello))]);
    // The Hello that nobody asked for is no answer.
    assert_eq!(told, 2);
}

#[test]
fn the_keys_are_paged_out() {
    let host = Host::default();
    host.send(1, GetImageKeys { first: 0 });
    run_until::<NoRequests, _, _>(&mut (), &mut (), &host, |host| host.frames().len() == 2);
    let page: oer_protocols_host_link_wire::base::ImageKeyPage = host.answer(1).expect("a page");
    assert_eq!(page.keys.as_slice(), SERVED.keys());
    assert_eq!(
        SERVED.keys().len(),
        Base::KEYS.len() + Probes::KEYS.len() - 1
    );
}

#[test]
fn a_request_of_another_boot_is_refused_whatever_it_asks() {
    let host = Host::default();
    // Only who asks for Hello may name no boot.
    host.octets(asked(0, 1, &GetLinkHealth));
    host.octets(asked(BOOT + 1, 2, &GetHello));
    host.octets(asked(BOOT - 1, 3, &Switch));
    let (observing, _) = probed(&host, 4);
    assert_eq!(
        host.frames()[1..],
        [
            "1 refusal 1 BootId",
            "2 refusal 2 BootId",
            "3 refusal 3 BootId"
        ]
    );
    assert_eq!(observing.switches, 0);
}

#[test]
fn a_request_that_nobody_serves_and_one_that_is_not_its_key_s_are_refused() {
    let host = Host::default();
    host.send(1, Trigger);
    // The key of a probe, and a mode that there is none of.
    let mut place = [0; PLACE];
    let head = Head {
        start: 9,
        number: 2,
    };
    let odd = write(
        &mut place,
        oer_protocols_host_link_wire::Kind::Request,
        head,
        |octets| {
            octets.push(&BOOT.to_le_bytes());
            octets.push(&[2, 0]);
            octets.push(&Probe::KEY.0);
            octets.push(&[7]);
        },
    );
    host.octets(odd.expect("room").to_vec());
    host.send(3, GetLinkHealth);
    let (_, started) = probed(&host, 4);
    assert_eq!(
        host.frames()[1..3],
        [
            "1 refusal 1 Unsupported",
            "2 refusal 2 InvalidConfiguration"
        ]
    );
    assert_eq!(started, 0);
    let health: LinkHealth = host.answer(3).expect("the health");
    assert_eq!((health.rx_frames, health.rx_undecoded), (3, 1));
}

#[test]
fn an_observation_is_answered_in_the_step_that_heard_it() {
    let host = Host::default();
    host.send(3, Switch);
    let (observing, started) = probed(&host, 2);
    assert_eq!(host.frames(), ["0 hello 77", "1 answer 3 []"]);
    assert_eq!((observing.switches, started), (1, 0));
}

/// The octets of a request go from the frame it came in to who is given them, and those of an
/// answer from where they lie into the frame: more than any message that is owned here.
#[test]
fn a_request_and_an_answer_borrow_their_octets() {
    let host = Host::default();
    let octets: Vec<u8> = (0..500).map(|octet| octet as u8).collect();
    host.octets(asked(BOOT, 1, &Put(&octets)));
    host.send(2, Get);
    let (observing, _) = probed(&host, 3);
    assert_eq!(observing.kept, octets);
    let told = host.heard(|_, sent| match sent {
        Sent::Answer(answer) if answer.request.0 == 2 => read::<Octets<'_>>(answer.payload)
            .expect("octets")
            .0
            .to_vec(),
        _ => Vec::new(),
    });
    assert_eq!(told[2], octets);
}

#[test]
fn a_command_is_answered_when_it_comes_back_and_the_link_meanwhile() {
    let host = Host::default();
    host.send(9, Probe(ProbeMode::Stall));
    host.send(10, Switch);
    let (gate, started) = (Cell::new(false), Cell::new(0));
    let mut commanding = Commanding {
        gate: &gate,
        started: &started,
    };
    let told =
        run_until::<Probes, _, _>(&mut Observing::default(), &mut commanding, &host, |host| {
            if host.frames().len() == 2 {
                gate.set(true);
            }
            host.frames().len() == 3
        });
    assert_eq!(
        host.frames(),
        ["0 hello 77", "1 answer 10 []", "2 answer 9 [1]"]
    );
    assert_eq!(told, 2);
}

/// One delivery, read as the place allows: the first read holds the command, the observation and
/// the beginning of the second command.
#[test]
fn while_a_command_is_in_work_an_observation_is_answered_and_a_second_command_is_busy() {
    let host = Host::default();
    host.octets(
        [
            asked(BOOT, 1, &Probe(ProbeMode::Stall)),
            asked(BOOT, 2, &Switch),
            asked(BOOT, 3, &Probe(ProbeMode::Complete)),
            asked(BOOT, 4, &GetImageKeys { first: 99 }),
        ]
        .concat(),
    );
    let (gate, started) = (Cell::new(false), Cell::new(0));
    let mut commanding = Commanding {
        gate: &gate,
        started: &started,
    };
    run_until::<Probes, _, _>(&mut Observing::default(), &mut commanding, &host, |host| {
        host.frames().len() == 4
    });
    assert_eq!(host.frames()[1..3], ["1 answer 2 []", "2 refusal 3 Busy"]);
    assert!(host.frames()[3].starts_with("3 answer 4 "));
    assert_eq!(started.get(), 1, "the second command never ran");
    assert!(!gate.get(), "the first command is still in work");
}

#[test]
fn the_health_counts_what_was_heard_and_what_was_none() {
    let host = Host::default();
    let mut corrupt = asked(BOOT, 1, &Switch);
    corrupt[6] ^= 1;
    host.octets(
        [
            // A torn frame, a corrupt one, and one that is longer than any.
            asked(BOOT, 1, &Switch)[..9].to_vec(),
            corrupt,
            vec![b'x'; PLACE + 9],
            asked(BOOT, 2, &Switch),
            asked(BOOT, 3, &GetLinkHealth),
        ]
        .concat(),
    );
    probed(&host, 3);
    let health: LinkHealth = host.answer(3).expect("the health");
    assert_eq!(
        health,
        LinkHealth {
            rx_frames: 2,
            rx_torn: 1,
            rx_corrupt: 1,
            // Its two parts.
            rx_overlong: 2,
            rx_undecoded: 0,
            // Hello and the answer before this one.
            tx_frames: 2,
            tx_dropped: 0,
        }
    );
}

#[test]
fn a_command_that_gives_no_answer_is_refused_internal_and_counted() {
    let host = Host::default();
    host.send(1, Probe(ProbeMode::Complete));
    let sent = Cell::new(false);
    run_until::<Forwarded, _, _>(&mut Observing::default(), &mut Silent, &host, |host| {
        if host.frames().len() == 2 && !sent.replace(true) {
            host.send(2, GetLinkHealth);
        }
        host.frames().len() == 3
    });
    assert_eq!(host.frames()[1], "1 refusal 1 Internal");
    let health: LinkHealth = host.answer(2).expect("the health");
    assert_eq!(health.tx_dropped, 1, "the unanswered command is counted");
}

/// A response that does not serialize.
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

impl Answer for Refusing {
    fn write<'f>(&self, frame: Frame<'f>) -> Written<'f> {
        frame.write(self)
    }
}

/// A program whose every request is an observation that cannot be answered.
struct Unanswerable;

impl Serve<()> for Unanswerable {
    type Command = Infallible;
    fn serve<'f>(asked: &Request<'_>, (): &mut (), frame: Frame<'f>) -> Served<'f, Infallible> {
        // Longer than a frame, or no message at all.
        let long = Octets(&[0; PLACE]);
        Served::Observed(match asked.request.0 {
            1 => frame.write(&long),
            _ => frame.write(&Refusing),
        })
    }
}

/// A frame that could not be made has used no number, so the host sees no gap.
#[test]
fn an_answer_that_fits_no_frame_is_refused_internal_and_what_follows_it_is_answered() {
    let host = Host::default();
    host.octets([asked(BOOT, 1, &Switch), asked(BOOT, 2, &Switch)].concat());
    let told =
        run_until::<Unanswerable, _, _>(&mut (), &mut (), &host, |host| host.frames().len() == 3);
    assert_eq!(
        host.frames(),
        ["0 hello 77", "1 refusal 1 Internal", "2 refusal 2 Internal"]
    );
    assert_eq!(told, 0, "a refusal is no answer");
}

#[test]
fn a_trap_ends_the_run_only_after_its_answer_is_written() {
    let host = Host::default();
    host.send(1, Probe(ProbeMode::Complete));
    let (gate, started) = (Cell::new(true), Cell::new(0));
    let mut commanding = Commanding {
        gate: &gate,
        started: &started,
    };
    let (ended, told) = run_after::<Trapping, _, _>(
        Tally::new(),
        &mut Observing::default(),
        &mut commanding,
        &host,
        |_| false,
    );
    assert!(matches!(ended, Some(Trap)));
    assert_eq!(host.frames(), ["0 hello 77", "1 answer 1 [0]"]);
    assert_eq!(told, 1);
}

impl TrapObserver for Observing {}
impl ForwardObserver for Observing {}
impl OtherObserver for Observing {}

/// The program's run of its commands: an answer that cannot be made, and a trap after it.
struct Mute;

impl Run<Mute> for ForwardCommand {
    type Answer = Refusing;
    type Trap = Trap;
    async fn run(self, _: &mut Mute) -> Ran<Refusing, Trap> {
        Ok((Refusing, After::Trap(Trap)))
    }
}

#[test]
fn a_trap_whose_answer_was_not_written_does_not_end_the_run() {
    let host = Host::default();
    host.send(1, Probe(ProbeMode::Complete));
    host.send(2, Probe(ProbeMode::Complete));
    run_until::<Forwarded, _, _>(&mut Observing::default(), &mut Mute, &host, |host| {
        host.frames().len() == 3
    });
    assert_eq!(host.frames()[1], "1 refusal 1 Internal");
    assert!(
        host.frames()[2].starts_with("2 refusal 2 "),
        "the run goes on"
    );
}

#[test]
fn two_services_mounted_together_answer_each_its_own_requests() {
    let host = Host::default();
    let (gate, started) = (Cell::new(true), Cell::new(0));
    let commanding = || Commanding {
        gate: &gate,
        started: &started,
    };
    let mut observers = (Observing::default(), Observing::default());
    let mut commanders = (commanding(), commanding());
    host.send(1, Trigger);
    let asked = Cell::new(1);
    run_until::<crate::service::Either<Probes, Others>, _, _>(
        &mut observers,
        &mut commanders,
        &host,
        |host| {
            // Each after the answer of the one before.
            if host.frames().len() > asked.get() {
                asked.set(asked.get() + 1);
                match asked.get() {
                    2 => host.send(2, Switch),
                    3 => host.send(3, Probe(ProbeMode::Stall)),
                    _ => {}
                }
            }
            host.frames().len() == 4
        },
    );
    assert_eq!(
        host.frames()[1..],
        ["1 answer 1 []", "2 answer 2 []", "3 answer 3 [1]"]
    );
    assert_eq!((observers.0.switches, observers.1.switches), (1, 0));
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
fn the_bytes_the_early_writer_dropped_are_reported_when_the_link_starts() {
    let host = Host::default();
    host.send(1, GetLinkHealth);
    let (ended, _) = run_after::<NoRequests, _, _>(left(5, 37), &mut (), &mut (), &host, |host| {
        host.frames().len() == 2
    });
    assert!(ended.is_none(), "the run goes on");
    // The report goes on from the number the early writer left, and the frame behind it is
    // whole.
    assert_eq!(decoded(&host.from_device.borrow()), [(5, vec![37])]);
}

#[test]
fn a_note_s_line_lies_whole_in_the_place_of_a_frame() {
    // What a frame left there is no part of the line.
    let mut place = [0xa5; PLACE];
    let line = note_line(&mut place, &Note::diag_lost(37), 0).to_vec();
    assert_eq!(decoded(&line), [(0, vec![37])]);
    assert!(line.len() <= MAX_NOTE_LINE && !line.contains(&0xa5));
}

/// A host that stops reading: write `stuck` does not come back.
struct Stuck {
    stuck: usize,
    calls: usize,
}

impl Transport for Stuck {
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

#[test]
fn a_request_is_answered_only_once_the_frame_and_its_trailer_are_written() {
    let request = asked(BOOT, 1, &GetLinkHealth);
    for stuck in [1, 2, 3] {
        let mut writer = Writer::new();
        let (identity, told) = (identity(), Told::default());
        let mut output = Stuck { stuck, calls: 0 };
        let mut observer = ();
        let mut rest = request.as_slice();
        let mut lanes = Lanes::none();
        let fed = pin!(feed::<NoRequests, (), _, 0, 1>(
            &mut writer,
            &mut observer,
            &mut output,
            &identity,
            &told,
            &mut lanes,
            &mut rest,
        ));
        let polled = fed.poll(&mut Context::from_waker(Waker::noop()));
        assert_eq!(polled.is_pending(), stuck <= 2);
        assert_eq!(told.0.get(), u32::from(stuck > 2), "{stuck}");
    }
}

/// The Hello names the lanes; a line comes behind the answer to what the host asked before it,
/// and a loss before the line that follows it.
#[test]
fn the_lines_of_a_lane_come_behind_what_the_host_asked() {
    let host = Host::default();
    host.send(1, GetImageKeys { first: 99 });
    let clock = VirtualClock::<2>::default();
    let mut place = LanePlace::<2>::new(Logs::FromTheStart(Level::Info));
    let (mut lane, end) = place.split(text!("work"), &clock);
    let mut lanes = Lanes::new([end]);
    for number in 0..4_u8 {
        lane.say(Level::Info, || line!(Info, "{}", number));
    }
    run_with::<NoRequests, _, _, _, _>(Tally::new(), &mut (), &mut (), &host, &mut lanes, |host| {
        host.frames().len() == 5
    });
    let frames = host.frames();
    assert!(frames[1].starts_with("1 answer 1 "));
    assert_eq!(
        frames[2..],
        ["2 log 1 [1, 0]", "3 log 1 [1, 1]", "4 lost 1 2"]
    );
    let named = host.heard(|_, sent| match sent {
        Sent::Hello(hello) => hello.lanes.iter().collect(),
        _ => Vec::new(),
    });
    let work = LaneSaid {
        name: text!("work"),
        least: Some(Level::Info),
    };
    assert_eq!(named[0], [work]);
}

/// A lane that waits for its host says nothing until it is asked, also while a command works.
#[test]
fn a_lane_speaks_once_the_host_asks_it() {
    let host = Host::default();
    host.send(1, Probe(ProbeMode::Stall));
    let clock = VirtualClock::<2>::default();
    let mut place = LanePlace::<2>::new(Logs::WhenAsked);
    let (lane, end) = place.split(text!("work"), &clock);
    let lane = RefCell::new(lane);
    let mut lanes = Lanes::new([end]);
    let say = || lane.borrow_mut().say(Level::Warn, || line!(Warn, "said"));
    assert_eq!(say(), Said::NotAsked);
    let (gate, started) = (Cell::new(false), Cell::new(0));
    let (asked, said) = (Cell::new(false), Cell::new(false));
    let mut commanding = Commanding {
        gate: &gate,
        started: &started,
    };
    run_with::<Probes, _, _, _, _>(
        Tally::new(),
        &mut Observing::default(),
        &mut commanding,
        &host,
        &mut lanes,
        |host| {
            match (host.frames().len(), asked.replace(true)) {
                (1, false) => {
                    let least = Some(Level::Warn);
                    host.send(
                        2,
                        SetLevels {
                            lanes: 0b101,
                            least,
                        },
                    );
                }
                (2, _) if !said.replace(true) => assert_eq!(say(), Said::Queued),
                _ => {}
            }
            host.frames().len() == 3
        },
    );
    assert_eq!(host.answer(2), Some(LevelsSet { lanes: 0b001 }));
    assert!(!gate.get(), "the command is still in work");
    assert_eq!(host.frames()[2], "2 log 1 []");
}
