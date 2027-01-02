//! Stand doubles for the harness's tests: devices behind real links and a
//! board whose first reset restarts its device. Each link runs on virtual
//! time, which a device moves to a wait's deadline when it answers nothing
//! (`Device::unanswered`): the harness's own waits, at their production
//! values, end there.

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, VecDeque},
    io::Write,
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError, mpsc},
    task::Waker,
    thread,
    time::Duration,
};

use oer_board_host_link::{Link, test_support::Device};
use oer_host_os_clock::WaitClock;
use oer_lab_access::laboratory::{Event, Operation};
use oer_portable_time_values::Instant;
use oer_protocols_host_link_wire::{
    Hello,
    base::{GetHello, GetLinkHealth, LinkHealth},
};

use crate::finish::Board;
use crate::operate::{Equipment, Started, Watch};

pub(crate) const IMAGE: u32 = 0x5eed_0002;

/// The link counters a fake device answers `base::GetLinkHealth` with.
pub(crate) const LINK_HEALTH: LinkHealth = LinkHealth {
    rx_frames: 4,
    rx_torn: 0,
    rx_corrupt: 0,
    rx_overlong: 0,
    rx_undecoded: 0,
    tx_frames: 9,
    tx_dropped: 2,
};

pub(crate) fn hello() -> Hello {
    Hello {
        image: IMAGE,
        ..oer_board_host_link::test_support::HELLO
    }
}

/// How a device on a fresh link behaves.
#[derive(Clone, Copy)]
pub(crate) enum Behavior {
    /// It says Hello and answers `GetHello`.
    Answers,
    /// It said Hello once and answers nothing more: a lost response.
    Mute,
    /// Nothing at all.
    Silent,
}

/// A device on its own thread behind the returned link.
pub(crate) fn device(boot_id: u64, behavior: Behavior) -> Link {
    let (mut device, link) = Device::new(boot_id);
    if matches!(behavior, Behavior::Silent) {
        // The link waits for a Hello that never comes.
        device.unanswered();
    } else {
        device.hello(hello());
    }
    thread::spawn(move || answer(device, behavior));
    link
}

/// Serve `device` as `behavior` says until the host closes: every request
/// it does not answer is unanswered.
pub(crate) fn answer(mut device: Device, behavior: Behavior) {
    while let Some(request) = device.request() {
        if matches!(behavior, Behavior::Answers) && request.decode::<GetHello>().is_some() {
            device.hello(hello());
        } else if matches!(behavior, Behavior::Answers)
            && request.decode::<GetLinkHealth>().is_some()
        {
            device.send(request.request_id, &LINK_HEALTH);
        } else {
            device.unanswered();
        }
    }
}

/// A reset of the fake board: whether it restarts the device, and whether
/// the image answers after it.
pub(crate) struct Step {
    pub restarts: bool,
    pub image: bool,
}

/// A board that is reset by the first of `steps`.
pub(crate) struct FakeBoard {
    pub steps: Vec<Step>,
    pub image_up: Cell<bool>,
    pub resets: Cell<usize>,
    /// The device's running boot.
    pub boots: Cell<u64>,
    /// Links the board opens next on which the running image's Hello is
    /// lost: the device shows its boot by another frame and answers nothing.
    pub hellos_lost: Cell<usize>,
    /// Links the board opens next whose line closes at once: the old
    /// console of a device that left USB to enumerate again.
    pub closing_links: Cell<usize>,
    /// Connections the board refuses next: the device is away from USB.
    pub absent: Cell<usize>,
    /// How a device behaves on a link the board opens while its image runs,
    /// after its Hello.
    pub serve: fn(Device),
    /// The Hello of the image the board runs.
    pub hello: fn() -> Hello,
    /// The examinations the board was asked for, without a reset.
    pub examined: Cell<usize>,
    /// What its guest says to a line that begins with a word, the empty one as it starts.
    pub guest: &'static [(&'static str, &'static str)],
    /// How often the guest was written, and how often the own image behind it.
    pub visits: Cell<(usize, usize)>,
}

/// The console of a guest that has its answers ready.
struct Speaks {
    answers: &'static [(&'static str, &'static str)],
    said: std::cell::RefCell<std::collections::VecDeque<u8>>,
    /// The run is cancelled, which the word [`CANCELS`] does.
    cancelled: Cell<bool>,
}

/// The word to a guest behind which the run is cancelled.
pub(crate) const CANCELS: &str = "CANCELS";

impl Speaks {
    fn says(&self, word: &str) {
        if word == CANCELS {
            self.cancelled.set(true);
        }
        for (_, says) in self.answers.iter().filter(|(asked, _)| *asked == word) {
            self.said.borrow_mut().extend(says.as_bytes());
        }
    }
}

impl crate::guest::Wire for Speaks {
    fn send(&self, octets: &[u8]) -> Result<(), String> {
        let line = String::from_utf8_lossy(octets);
        self.says(line.split_whitespace().next().unwrap_or_default());
        Ok(())
    }

    /// A few octets at a time, as a console gives them; none when all was said, and nobody waits for more.
    fn next(&self, _: std::time::Duration) -> Result<Option<Vec<u8>>, String> {
        let mut said = self.said.borrow_mut();
        let few = said.len().min(7);
        Ok((few > 0).then(|| said.drain(..few).collect()))
    }

    fn cancelled(&self) -> bool {
        self.cancelled.get()
    }
}

/// What the fake board's examination answers: one hart halted at
/// [`EXAMINED_PC`], one not examined.
pub(crate) const EXAMINED_PC: u64 = 0x4200_0044;

impl FakeBoard {
    pub(crate) fn new(steps: Vec<Step>) -> Self {
        Self {
            serve: |device| answer(device, Behavior::Answers),
            hello,
            steps,
            image_up: Cell::new(false),
            resets: Cell::new(0),
            boots: Cell::new(100),
            hellos_lost: Cell::new(0),
            closing_links: Cell::new(0),
            absent: Cell::new(0),
            examined: Cell::new(0),
            guest: &[],
            visits: Cell::new((0, 0)),
        }
    }
}

impl Board for FakeBoard {
    fn examine(&self) -> Result<serde_json::Value, String> {
        self.examined.set(self.examined.get() + 1);
        Ok(serde_json::json!({
            "harts": [
                {"target": "chip.cpu0", "registers": {"pc": EXAMINED_PC, "mcause": 7, "mepc": EXAMINED_PC, "mtval": 0}},
                {"target": "chip.cpu1", "unexamined": "Target not examined yet"},
            ],
            "reset_cause": 3,
        }))
    }

    fn reset(&self) -> Result<(), String> {
        let step = self.steps.first().ok_or("no reset")?;
        self.resets.set(self.resets.get() + 1);
        if step.restarts {
            self.boots.set(self.boots.get() + 1);
            self.image_up.set(step.image);
        }
        Ok(())
    }
    fn power_cycle(&self) -> Result<(), String> {
        self.reset()
    }
    fn takes_its_guest(&self) -> Result<Box<dyn crate::guest::Wire>, String> {
        let (guest, own) = self.visits.get();
        self.visits.set((guest + 1, own));
        self.image_up.set(false);
        let speaks = Speaks {
            answers: self.guest,
            cancelled: Cell::new(false),
            said: std::cell::RefCell::default(),
        };
        speaks.says("");
        Ok(Box::new(speaks))
    }
    fn takes_its_own(&self) -> Result<(), String> {
        let (guest, own) = self.visits.get();
        self.visits.set((guest, own + 1));
        self.boots.set(self.boots.get() + 1);
        self.image_up.set(true);
        Ok(())
    }
    fn connect(&self) -> Result<Link, String> {
        if self.absent.get() > 0 {
            self.absent.set(self.absent.get() - 1);
            return Err("the board is not on USB".to_owned());
        }
        if self.closing_links.get() > 0 {
            self.closing_links.set(self.closing_links.get() - 1);
            // The device end goes at once: the line closes.
            let (device, link) = Device::new(self.boots.get());
            drop(device);
            return Ok(link);
        }
        if !self.image_up.get() {
            return Ok(device(self.boots.get(), Behavior::Silent));
        }
        let (mut device, link) = Device::new(self.boots.get());
        if self.hellos_lost.get() > 0 {
            self.hellos_lost.set(self.hellos_lost.get() - 1);
            device.unasked();
            device.unanswered();
            thread::spawn(move || answer(device, Behavior::Mute));
            return Ok(link);
        }
        device.hello((self.hello)());
        let serve = self.serve;
        thread::spawn(move || serve(device));
        Ok(link)
    }
}

pub(crate) fn rts(image: bool) -> Step {
    Step {
        restarts: true,
        image,
    }
}

/// `step` taken without restarting the device: the running boot goes on.
pub(crate) fn unmoved(step: Step) -> Step {
    Step {
        restarts: false,
        ..step
    }
}

/// A stand without equipment: no case of the test runs an operation.
pub(crate) const NO_EQUIPMENT: NoEquipment = NoEquipment;

pub(crate) struct NoEquipment;

impl Equipment for NoEquipment {
    fn start(&self, _: Operation) -> Result<Started, String> {
        Err("the stand has no equipment".to_owned())
    }

    fn file(&self, _: &str, _: &str) -> Result<(PathBuf, Box<dyn Write + Send>), String> {
        Err("the stand has no files".to_owned())
    }

    fn clock(&self) -> Arc<dyn WaitClock> {
        Arc::new(OperationTime::default())
    }

    fn watch(&self, _: &'static str, _: Duration) -> Watch {
        Watch::nobody()
    }
}

/// A stand without equipment whose time goes on by a [`TICK`] at each look at it.
#[derive(Default)]
pub(crate) struct Ticking(Arc<Ticks>);

#[derive(Default)]
struct Ticks(Mutex<u32>);

pub(crate) const TICK: Duration = Duration::from_millis(1);

impl oer_portable_time_contracts_clock::Clock for Ticks {
    fn now(&self) -> Instant {
        let mut ticks = lock(&self.0);
        *ticks += 1;
        Instant::from_micros(0).saturating_add(oer_host_os_clock::span(TICK * *ticks))
    }
}

impl WaitClock for Ticks {
    fn wake_at(&self, _: Instant, _: &Waker) -> Duration {
        Duration::ZERO
    }

    fn ended(&self, _: &Waker) {}
}

impl Equipment for Ticking {
    fn start(&self, _: Operation) -> Result<Started, String> {
        Err("the stand has no equipment".to_owned())
    }

    fn file(&self, _: &str, _: &str) -> Result<(PathBuf, Box<dyn Write + Send>), String> {
        Err("the stand has no files".to_owned())
    }

    fn clock(&self) -> Arc<dyn WaitClock> {
        Arc::clone(&self.0) as Arc<dyn WaitClock>
    }

    fn watch(&self, _: &'static str, _: Duration) -> Watch {
        Watch::nobody()
    }
}

/// What an operation does once its events are given.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum After {
    /// It waits for its stop, and then ends with this result.
    Stopped(Result<u8, &'static str>),
    /// It ends with it at once.
    Itself(Result<u8, &'static str>),
    /// No stop ends it.
    Nothing,
}

/// Equipment that runs the operations it was given, in their order, and keeps the files in
/// memory. Its log says what came in which order.
pub(crate) struct FakeEquipment {
    operations: RefCell<VecDeque<(Vec<Event>, After)>>,
    files: Arc<Mutex<BTreeMap<String, Vec<u8>>>>,
    log: Arc<Mutex<Vec<String>>>,
    time: Arc<OperationTime>,
    /// The octets that a file takes.
    room: usize,
    /// Its drop lets go the threads whose operations nothing ended.
    held: Mutex<Vec<mpsc::Sender<()>>>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl FakeEquipment {
    pub(crate) fn new(operations: Vec<(Vec<Event>, After)>) -> Self {
        Self {
            operations: RefCell::new(operations.into()),
            files: Arc::default(),
            log: Arc::default(),
            time: Arc::default(),
            room: usize::MAX,
            held: Mutex::default(),
        }
    }

    pub(crate) fn with_room(self, room: usize) -> Self {
        Self { room, ..self }
    }

    pub(crate) fn log(&self) -> Vec<String> {
        lock(&self.log).clone()
    }

    pub(crate) fn octets(&self, file: &str) -> Vec<u8> {
        lock(&self.files).get(file).cloned().unwrap_or_default()
    }
}

struct FakeFile {
    name: String,
    room: usize,
    files: Arc<Mutex<BTreeMap<String, Vec<u8>>>>,
}

impl Write for FakeFile {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let mut files = lock(&self.files);
        let kept = files.entry(self.name.clone()).or_default();
        if kept.len() + bytes.len() > self.room {
            return Err(std::io::Error::other("no space is left"));
        }
        kept.extend(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Equipment for FakeEquipment {
    fn start(&self, _: Operation) -> Result<Started, String> {
        let (events, after) = self
            .operations
            .borrow_mut()
            .pop_front()
            .ok_or("no operation is left")?;
        lock(&self.log).push("start".to_owned());
        self.time.begins();
        let mut events = VecDeque::from(events);
        let (stop, stopped) = mpsc::channel();
        let (hold, released) = mpsc::channel();
        lock(&self.held).push(hold);
        let (log, time) = (Arc::clone(&self.log), Arc::clone(&self.time));
        let (stop_log, stop_time) = (Arc::clone(&self.log), Arc::clone(&self.time));
        Ok(Started {
            events: Box::new(move || {
                if let Some(event) = events.pop_front() {
                    return event;
                }
                let result = match after {
                    After::Itself(result) => result,
                    After::Stopped(result) => {
                        time.waits();
                        // A stop that was let go never comes.
                        stopped
                            .recv()
                            .map_or(Err("nobody can stop it"), |()| result)
                    }
                    After::Nothing => {
                        time.waits();
                        let _nobody = released.recv();
                        Err("the equipment is gone")
                    }
                };
                lock(&log).push("end".to_owned());
                Event::Finished(result.map(Into::into).map_err(str::to_owned))
            }),
            stop: Arc::new(move || {
                let mut log = lock(&stop_log);
                if after != After::Nothing {
                    stop_time.stops();
                }
                // Asked again after its end, it has nobody to tell.
                if stop.send(()).is_ok() && log.last().is_none_or(|last| last != "end") {
                    log.push("stop".to_owned());
                }
            }),
        })
    }

    fn file(&self, case: &str, name: &str) -> Result<(PathBuf, Box<dyn Write + Send>), String> {
        let name = format!("{case}-{name}");
        Ok((
            PathBuf::from(&name),
            Box::new(FakeFile {
                name,
                room: self.room,
                files: Arc::clone(&self.files),
            }),
        ))
    }

    fn clock(&self) -> Arc<dyn WaitClock> {
        Arc::clone(&self.time) as Arc<dyn WaitClock>
    }

    fn watch(&self, _: &'static str, _: Duration) -> Watch {
        Watch::nobody()
    }
}

/// Time that moves to a wait's deadline where the operation waited for gives nothing by itself,
/// and stands still else. So a wait that would be endless ends at its limit.
pub(crate) struct OperationTime(Mutex<Standing>);

struct Standing {
    now: Instant,
    source: Source,
    blocked: Vec<(Waker, Instant)>,
}

/// What the operation will still give by itself.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Source {
    /// Its events, or its end.
    Gives,
    /// Nothing before its stop.
    Waits,
    /// Its end: its stop was asked, perhaps before it began to wait for it.
    Stopped,
}

impl Default for OperationTime {
    fn default() -> Self {
        Self(Mutex::new(Standing {
            now: Instant::EPOCH,
            source: Source::Gives,
            blocked: Vec::new(),
        }))
    }
}

impl OperationTime {
    /// An operation begins.
    fn begins(&self) {
        lock(&self.0).source = Source::Gives;
    }

    /// Its stop was asked, which ends it.
    fn stops(&self) {
        lock(&self.0).source = Source::Stopped;
    }

    /// It has given its events: every wait for it comes to its limit.
    fn waits(&self) {
        let woken = {
            let mut standing = lock(&self.0);
            if standing.source == Source::Stopped {
                return;
            }
            standing.source = Source::Waits;
            let woken = std::mem::take(&mut standing.blocked);
            standing.now = woken
                .iter()
                .fold(standing.now, |now, (_, deadline)| now.max(*deadline));
            woken
        };
        for (waker, _) in woken {
            waker.wake();
        }
    }
}

impl oer_portable_time_contracts_clock::Clock for OperationTime {
    fn now(&self) -> Instant {
        lock(&self.0).now
    }
}

impl WaitClock for OperationTime {
    fn wake_at(&self, deadline: Instant, waker: &Waker) -> Duration {
        let mut standing = lock(&self.0);
        if standing.source == Source::Waits {
            standing.now = standing.now.max(deadline);
            Duration::ZERO
        } else {
            standing.blocked.push((waker.clone(), deadline));
            Duration::MAX
        }
    }

    fn ended(&self, waker: &Waker) {
        lock(&self.0)
            .blocked
            .retain(|(blocked, _)| !blocked.will_wake(waker));
    }
}
