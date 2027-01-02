//! The service with fake drivers in the test's own process; clients talk to
//! it over socket pairs.

use std::sync::atomic::AtomicU64;

use super::*;
use oer_host_os_clock::VirtualTime;
use oer_host_os_files::{Errno, Fault, FileSystem as _, Memory};
use oer_lab_client::client::{Client, Ended, Event, ROUTE_BUDGET, Waited};

const A: &str = "02:00:00:00:00:0a";

fn board(mac: &str) -> String {
    format!("board:{mac}")
}

/// A gate a fake holds until the test opens it.
#[derive(Default)]
struct Gate {
    open: Mutex<bool>,
    changed: Condvar,
}

impl Gate {
    fn opened() -> Self {
        let gate = Self::default();
        gate.open();
        gate
    }

    fn open(&self) {
        *lock(&self.open) = true;
        self.changed.notify_all();
    }

    fn close(&self) {
        *lock(&self.open) = false;
    }

    fn pass(&self) {
        let mut open = lock(&self.open);
        while !*open {
            open = self
                .changed
                .wait(open)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
}

/// A count of steps one side posts and the other takes, in order; once
/// released every take returns at once, so a failing test never leaves a
/// fake waiting.
#[derive(Default)]
struct Steps {
    state: Mutex<(usize, bool)>,
    changed: Condvar,
}

impl Steps {
    fn post(&self) {
        let mut state = lock(&self.state);
        state.0 = state.0.saturating_add(1);
        self.changed.notify_all();
    }

    fn release(&self) {
        lock(&self.state).1 = true;
        self.changed.notify_all();
    }

    fn take(&self) {
        let mut state = lock(&self.state);
        loop {
            if state.1 {
                return;
            }
            if let Some(rest) = state.0.checked_sub(1) {
                state.0 = rest;
                return;
            }
            state = self
                .changed
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
}

/// Releases its steps however the test leaves.
struct ReleaseOnDrop<'a>(&'a Steps);

impl Drop for ReleaseOnDrop<'_> {
    fn drop(&mut self) {
        self.0.release();
    }
}

/// Recoveries pass `recovery` and confirm `confirmation`; a `hold`
/// operation keeps its hardware busy until `hardware` opens, whether or not
/// it was asked to stop; `wait` runs until it is asked to stop, which closes
/// its input; `echo`
/// returns its input; `flood` writes `flood` bytes at once; `episodes`
/// writes [`BURST`] bytes, posts `written` and waits for `go`, [`FLOOD`] in
/// all. `claims` lists the claims each operation ran with.
struct Fake {
    recovery: Gate,
    confirmation: Mutex<Confirmation>,
    hardware: Gate,
    recoveries: AtomicU64,
    claims: Mutex<Vec<Vec<Claim>>>,
    /// What preparing a granted resource returns, once `preparation` opens.
    prepared: Mutex<Result<(), String>>,
    preparation: Gate,
    /// Resources whose recovery leaves them unavailable, emission unknown.
    unavailable: Mutex<Vec<String>>,
    /// The `episodes` operation posts one after each burst it wrote.
    written: Steps,
    /// The `episodes` operation waits for one after each burst.
    go: Steps,
    /// Why the attached boards could not be read, when they could not.
    unread: Mutex<Option<String>>,
    /// The `wait` operations that ended on their stop.
    stopped: AtomicU64,
    /// Its recoveries panic: their driver ends without a confirmation.
    panics: AtomicBool,
    /// The flash requests its drivers were asked to run, as they came.
    flashes: Mutex<Vec<Operation>>,
    /// Who uses the boards of its computer.
    holds: oer_board_device::hold::Memory,
}

impl Fake {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            recovery: Gate::opened(),
            confirmation: Mutex::new(Confirmation::Ready),
            hardware: Gate::opened(),
            recoveries: AtomicU64::new(0),
            claims: Mutex::new(Vec::new()),
            prepared: Mutex::new(Ok(())),
            preparation: Gate::opened(),
            unavailable: Mutex::new(Vec::new()),
            written: Steps::default(),
            go: Steps::default(),
            unread: Mutex::new(None),
            stopped: AtomicU64::new(0),
            panics: AtomicBool::new(false),
            flashes: Mutex::new(Vec::new()),
            holds: oer_board_device::hold::Memory::default(),
        })
    }
}

const FLOOD: usize = 4 * OUTPUT_BUDGET;
/// What the `episodes` operation writes between two steps: exactly what the
/// service queues and what a client holds for its reader.
const BURST: usize = OUTPUT_BUDGET;
const _: () = {
    if ROUTE_BUDGET != BURST || !BURST.is_multiple_of(1024) || !FLOOD.is_multiple_of(BURST) {
        panic!("a burst must equal both budgets and be written in whole 1024-byte chunks");
    }
};

impl Drivers for Fake {
    fn recover(&self, recovery: &Recovery) -> Confirmation {
        self.recovery.pass();
        self.recoveries.fetch_add(1, Ordering::SeqCst);
        if self.panics.load(Ordering::SeqCst) {
            panic!("the fake's driver ends without a confirmation");
        }
        if lock(&self.unavailable).contains(&recovery.resource) {
            return Confirmation::Unavailable {
                reason: "unreachable".to_owned(),
                emission: oer_lab_records::readiness::Emission::Unknown,
            };
        }
        lock(&self.confirmation).clone()
    }

    fn attached(&self) -> Result<Vec<(String, String)>, String> {
        lock(&self.unread).clone().map_or(Ok(Vec::new()), Err)
    }

    fn inventory(&self) -> Result<Vec<oer_lab_client::protocol::AttachedBoard>, String> {
        lock(&self.unread).clone().map_or(Ok(Vec::new()), Err)
    }

    fn hubs(&self) -> Result<String, String> {
        Ok(String::new())
    }

    fn resources(&self) -> Result<Vec<String>, String> {
        Ok(vec![board(A)])
    }

    fn prepare(&self, _: &str, _: &[Claim]) -> Result<(), String> {
        self.preparation.pass();
        lock(&self.prepared).clone()
    }

    fn run(
        &self,
        operation: &Operation,
        claims: &[Claim],
        io: OperationIo,
    ) -> Result<serde_json::Value, String> {
        lock(&self.claims).push(claims.to_vec());
        // A flash is recorded and answered as written.
        if let Operation::Flash { .. } = operation {
            lock(&self.flashes).push(operation.clone());
            return Ok(serde_json::json!({ "written": true }));
        }
        // The fake's other operations are consoles whose board names what
        // they do.
        let Operation::Console { board, .. } = operation else {
            return Err("the fake runs flashes and consoles only".to_owned());
        };
        match board.as_str() {
            "hold" => {
                self.hardware.pass();
                Ok(serde_json::json!("released"))
            }
            "wait" => {
                // A stop closes the operation's input: the fake waits for
                // that end, then reads the stop it came with.
                while io.input.recv().is_ok() {}
                if io.stop.load(Ordering::SeqCst) {
                    self.stopped.fetch_add(1, Ordering::SeqCst);
                    Ok(serde_json::json!("stopped"))
                } else {
                    Err("the input closed without a stop".to_owned())
                }
            }
            "flood" => {
                for _ in 0..FLOOD / 1024 {
                    io.output.write(&[b'x'; 1024]);
                }
                Ok(serde_json::json!("flooded"))
            }
            "air" => Ok(serde_json::json!(
                io.air
                    .iter()
                    .map(|range| (range.span.low().get(), range.span.high().get()))
                    .collect::<Vec<_>>()
            )),
            "episodes" => {
                for _ in 0..FLOOD / BURST {
                    for _ in 0..BURST / 1024 {
                        io.output.write(&[b'x'; 1024]);
                    }
                    self.written.post();
                    self.go.take();
                }
                Ok(serde_json::json!("episodes"))
            }
            "echo" => {
                while let Ok(chunk) = io.input.recv() {
                    io.output.write(&chunk);
                }
                Ok(serde_json::json!("echoed"))
            }
            other => Err(format!("no fake operation {other:?}")),
        }
    }
}

/// The fake's operation `name` (see [`Fake`]).
fn command(name: &str) -> Operation {
    Operation::Console {
        board: name.to_owned(),
        reset: false,
    }
}

/// The wall clock of every service: it stands still, and a lease ends all the same.
fn wall() -> SystemTime {
    SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000)
}

/// The directory of the service's records in its file system.
const ARBITER: &str = "/state/arbiter";
/// The run of the service under test.
const RUN: &str = "0123456789abcdef";

fn open(fs: &Arc<Memory>, fake: &Arc<Fake>) -> Service {
    open_on(fs, fake, VirtualTime::new())
}

/// A service whose leases are measured in `time`, and whose waits for
/// recoveries end only when `time` declares them unanswered.
fn open_on(fs: &Arc<Memory>, fake: &Arc<Fake>, time: Arc<VirtualTime>) -> Service {
    open_reporting(fs, fake, time, AfterConfirmation::Returns)
}

/// As [`open_on`], with what each recovery's worker does once it published
/// its confirmation.
fn open_reporting(
    fs: &Arc<Memory>,
    fake: &Arc<Fake>,
    time: Arc<VirtualTime>,
    after_confirmation: AfterConfirmation,
) -> Service {
    Service::open(
        RUN.to_owned(),
        oer_lab_arbiter::Arbiter::at(fs.clone(), ARBITER).unwrap(),
        vec![board(A)],
        (fake.clone(), Arc::new(fake.holds.clone())),
        Box::new(wall),
        time,
        after_confirmation,
    )
    .unwrap()
}

fn client(service: &Service) -> Client {
    Client::connect(service.connect().unwrap(), "test").unwrap()
}

fn request(owner: &str) -> LeaseRequest {
    LeaseRequest {
        owner: owner.to_owned(),
        work: "test".to_owned(),
        scenarios: Vec::new(),
        run: None,
        claims: vec![Claim::board(A)],
        one_of: Vec::new(),
        maintenance: None,
        divisible: false,
    }
}

fn ready(status: &Status) -> bool {
    status.resources.iter().all(|(_, readiness)| {
        matches!(
            readiness,
            oer_lab_records::readiness::Readiness::Ready { .. }
        )
    })
}

fn readiness(service: &Service) -> oer_lab_records::readiness::Readiness {
    service
        .status()
        .resources
        .into_iter()
        .find(|(resource, _)| *resource == board(A))
        .map(|(_, readiness)| readiness)
        .unwrap()
}

#[test]
fn a_client_of_protocol_5_is_refused_at_its_hello_before_any_operation() {
    // A client built while a flash request still named its way to the board
    // greets with protocol 5 and sends its requests at once: the service
    // refuses the hello and ends the connection, so nothing after it is
    // served.
    assert_eq!(PROTOCOL, 37);
    let fs = Arc::new(Memory::new());
    let fake = Fake::new();
    let service = open(&fs, &fake);
    // Idle, so that the old client is refused rather than told to wait.
    service.wait_until(ready);
    // Both frames are in the socket before the service reads any: its
    // refusal of the hello cannot close the connection under the second
    // write.
    let (mut stream, served) = std::os::unix::net::UnixStream::pair().unwrap();
    for request in [
        Request::Hello {
            protocol: 5,
            client: "beacon-stamp".to_owned(),
            run: None,
        },
        Request::Start {
            id: 1,
            operation: command("hold"),
        },
    ] {
        Frame::message(&request)
            .unwrap()
            .write(&mut stream)
            .unwrap();
    }
    service.attach(served).unwrap();
    let Some(Frame::Message(json)) = Frame::read(&mut stream).unwrap() else {
        panic!("no reply");
    };
    let Reply::Refused { reason } = serde_json::from_slice(&json).unwrap() else {
        panic!("not refused");
    };
    assert!(
        reason.contains("protocol 5") && reason.contains("service 37"),
        "{reason}"
    );
    // The connection ends: its end, or a reset for the request the
    // service never read, and no reply to the operation.
    assert!(
        !matches!(Frame::read(&mut stream), Ok(Some(_))),
        "a reply after the refusal"
    );
    assert!(service.status().holders.is_empty());
}

/// A capture may listen where another lease's run is, so an operation is told of every range.
#[test]
fn an_operation_is_told_of_the_air_that_every_lease_claims() {
    use oer_lab_records::claims::spectrum::{Emits, Need, Spectrum};
    let fs = Arc::new(Memory::new());
    let fake = Fake::new();
    let service = open(&fs, &fake);
    service.wait_until(ready);
    let mut listener = client(&service);
    listener.acquire(request("ann"), &mut |_| {}).unwrap();
    let mut air = || {
        listener
            .run(command("air"), &mut std::io::sink(), None)
            .unwrap()
    };
    assert_eq!(air(), serde_json::json!([]));
    let mut runner = client(&service);
    let channel = oer_lab_capture::channel::Ghz2_4Channel::mhz20(1).unwrap();
    let range = Spectrum::wifi(channel, Need::Strict, Emits::Normal);
    let lease = LeaseRequest {
        claims: range.claims().into(),
        ..request("bob")
    };
    runner.acquire(lease, &mut |_| {}).unwrap();
    assert_eq!(air(), serde_json::json!([[2_402_000, 2_422_000]]));
    assert_eq!(runner.release(), oer_lab_client::client::Ended::Clean);
    assert_eq!(air(), serde_json::json!([]));
}

/// A range whose edges are exchanged would order its lease against no other.
#[test]
fn a_claim_that_names_no_range_of_the_air_is_refused() {
    let fs = Arc::new(Memory::new());
    let fake = Fake::new();
    let service = open(&fs, &fake);
    service.wait_until(ready);
    let claims = |edges: &str| {
        vec![
            Claim::board(A),
            Claim::shared(format!("spectrum:{edges}:strict:normal")),
        ]
    };
    let mut runner = client(&service);
    let lease = |edges| LeaseRequest {
        claims: claims(edges),
        ..request("bob")
    };
    let refusal = runner
        .acquire(lease("2426000-2424000"), &mut |_| {})
        .unwrap_err()
        .to_string();
    assert!(refusal.contains("2426000-2424000"), "{refusal}");
    let granted = runner
        .acquire(lease("2424000-2426000"), &mut |_| {})
        .unwrap();
    let mut joined = client(&service);
    let refusal = joined
        .join(&granted.token, claims("2426000-2424000"), Vec::new())
        .unwrap_err()
        .to_string();
    assert!(refusal.contains("no range of the air"), "{refusal}");
}

#[test]
fn a_flash_of_this_protocol_reaches_the_drivers_as_its_client_sent_it() {
    // A flash names no way to the board: the service hands the request of a
    // client of this protocol to its drivers unchanged, which write over
    // USB, and answers what they answered.
    assert_eq!(PROTOCOL, 37);
    let fs = Arc::new(Memory::new());
    let fake = Fake::new();
    let service = open(&fs, &fake);
    service.wait_until(ready);
    let mut holder = client(&service);
    holder.acquire(request("ann"), &mut |_| {}).unwrap();
    let flash = Operation::Flash {
        board: A.to_owned(),
        bundle: "/bundles/probe".to_owned(),
        image: oer_lab_records::journal::ImageIdentity {
            name: "probe".to_owned(),
            sha256: String::new(),
            commit: None,
            dirty: None,
            origin: "test".to_owned(),
        },
        owner: "ann".to_owned(),
        skip_carried: false,
    };
    assert_eq!(
        holder
            .run(flash.clone(), &mut std::io::sink(), None)
            .unwrap(),
        serde_json::json!({ "written": true })
    );
    assert_eq!(*lock(&fake.flashes), [flash]);
}

#[test]
fn a_lost_client_releases_nothing_while_its_hardware_work_runs() {
    let fs = Arc::new(Memory::new());
    let fake = Fake::new();
    let service = open(&fs, &fake);
    service.wait_until(ready);
    fake.hardware.close();

    let mut lost = client(&service);
    lost.acquire(request("ann"), &mut |_| {}).unwrap();
    let id = 1;
    lost.send_raw(&Request::Start {
        id,
        operation: command("hold"),
    })
    .unwrap();
    service.wait_until(|status| status.holders.iter().any(|h| h.operations == 1));
    lost.sever();
    service.wait_until(|status| status.holders.iter().all(|h| h.ending));

    let waiter = service.clone();
    let next = std::thread::spawn(move || {
        let mut next = client(&waiter);
        next.acquire(request("bob"), &mut |_| {}).map(|_| next)
    });
    // Either the next client waits, or (wrongly) it was granted the board.
    service.wait_until(|status| {
        !status.waiting.is_empty() || status.holders.iter().any(|holder| !holder.ending)
    });
    let status = service.status();
    assert_eq!(
        status.holders.len(),
        1,
        "the lost lease still holds the board"
    );
    assert!(status.holders[0].ending);
    assert!(matches!(
        readiness(&service),
        oer_lab_records::readiness::Readiness::InUse { .. }
    ));
    assert_eq!(
        fake.recoveries.load(Ordering::SeqCst),
        1,
        "only the first recovery"
    );

    fake.hardware.open();
    let _next = next.join().unwrap().unwrap();
    assert_eq!(fake.recoveries.load(Ordering::SeqCst), 2);
    let history = history(&fs);
    assert!(history.contains("\"abandoned\""), "{history}");
}

#[test]
fn a_failed_recovery_holds_the_board_until_a_person_returns_it() {
    let fs = Arc::new(Memory::new());
    let fake = Fake::new();
    let service = open(&fs, &fake);
    service.wait_until(ready);
    *lock(&fake.confirmation) = Confirmation::Unavailable {
        reason: "neither its image nor its ROM answered".to_owned(),
        emission: oer_lab_records::readiness::Emission::Unknown,
    };
    let mut first = client(&service);
    first.acquire(request("ann"), &mut |_| {}).unwrap();
    // The release waits for the recovery and names what it left.
    let Ended::Unavailable(unavailable) = first.release() else {
        panic!("the release did not name the board left unavailable");
    };
    assert!(
        unavailable
            .iter()
            .any(|(resource, reason)| *resource == board(A)
                && reason.contains("neither its image nor its ROM answered")),
        "{unavailable:?}"
    );
    service.wait_until(|status| !ready(status));
    service.wait_until(|status| {
        status.resources.iter().any(|(_, readiness)| {
            matches!(
                readiness,
                oer_lab_records::readiness::Readiness::Unavailable { .. }
            )
        })
    });

    let waiter = service.clone();
    let next = std::thread::spawn(move || {
        let mut next = client(&waiter);
        next.acquire(request("bob"), &mut |_| {}).map(|_| next)
    });
    service.wait_until(|status| !status.waiting.is_empty());
    assert!(service.status().holders.is_empty());
    *lock(&fake.confirmation) = Confirmation::Ready;
    let mut person = client(&service);
    assert!(person.return_resource("board:unknown").is_err());
    person.return_resource(&board(A)).unwrap();
    let _next = next.join().unwrap().unwrap();
}

/// One that waits is told who has the board and for which command, and told again as that changes.
#[test]
fn one_that_waits_is_told_who_has_the_board_and_when_that_changes() {
    let fs = Arc::new(Memory::new());
    let fake = Fake::new();
    let service = open(&fs, &fake);
    service.wait_until(ready);
    let mut holder = client(&service);
    // Granted at once: nothing is said.
    let mut silent = Vec::new();
    let mut say = |waited: Waited<'_>| silent.push(format!("{waited:?}"));
    holder.acquire(request("ann"), &mut say).unwrap();
    assert!(silent.is_empty(), "{silent:?}");

    let waiter = service.clone();
    let next = std::thread::spawn(move || {
        let mut next = client(&waiter);
        let mut told = Vec::new();
        let granted = next.acquire(request("bob"), &mut |waited| {
            if let Waited::For(waiting) = waited {
                told.push(waiting.told(std::time::Duration::ZERO, std::time::Duration::ZERO));
            }
        });
        granted.map(|_| (told, next))
    });
    service.wait_until(|status| !status.waiting.is_empty());
    // The queue is looked at again, and nothing is another for the one that waits.
    let mut beside = client(&service);
    let air = LeaseRequest {
        claims: vec![Claim::shared(oer_lab_records::claims::AIR)],
        ..request("eve")
    };
    beside.acquire(air, &mut |_| {}).unwrap();
    beside.release().into_result().unwrap();
    fake.recovery.close();
    let release = std::thread::spawn(move || holder.release().into_result());
    service.wait_until(|status| status.holders.is_empty() && !status.recovering.is_empty());
    fake.recovery.open();
    release.join().unwrap().unwrap();
    let (told, _next) = next.join().unwrap().unwrap();
    assert_eq!(told.len(), 2, "{told:?}");
    assert!(
        told[0].contains("ann uses ") && told[0].contains(" for `test`"),
        "{told:?}"
    );
    assert!(told[1].contains("brings"), "{told:?}");
}

/// A request for one of several boards is told which it has, and a command inside the lease that takes any is given
/// that one; a choice of what is no board of the stand is refused.
#[test]
fn a_lease_of_any_board_says_which_and_a_command_inside_it_has_that_one() {
    let fs = Arc::new(Memory::new());
    let fake = Fake::new();
    let service = open(&fs, &fake);
    service.wait_until(ready);
    let any = |one_of| LeaseRequest {
        claims: Vec::new(),
        one_of,
        ..request("ann")
    };
    let choice = || vec![Claim::board(A)];
    let mut holder = client(&service);
    let granted = holder.acquire(any(choice()), &mut |_| {}).unwrap();
    assert_eq!(granted.claims, choice());
    let inside = |one_of| client(&service).join(&granted.token, Vec::new(), one_of);
    let other = Claim::board("02:00:00:00:00:77");
    let joined = inside(vec![other.clone(), Claim::board(A)]).unwrap();
    assert_eq!(joined.claims, choice());
    assert!(
        inside(vec![other.clone()])
            .unwrap_err()
            .contains("no board")
    );
    for wrong in [other, Claim::exclusive("router"), Claim::stand()] {
        let refused = client(&service).acquire(any(vec![wrong]), &mut |_| {});
        assert!(refused.unwrap_err().contains("no board"));
    }
}

#[test]
fn a_restart_with_a_lease_held_recovers_its_board_before_the_next_grant() {
    let fs = Arc::new(Memory::new());
    let fake = Fake::new();
    let before = open(&fs, &fake);
    before.wait_until(ready);
    let mut holder = client(&before);
    holder.acquire(request("ann"), &mut |_| {}).unwrap();

    // The service stops with the lease held; a new one opens its state.
    fake.recovery.close();
    fake.holds.holders_died();
    let after = open(&fs, &fake);
    let waiter = after.clone();
    let next = std::thread::spawn(move || {
        let mut next = client(&waiter);
        next.acquire(request("bob"), &mut |_| {}).map(|_| next)
    });
    after.wait_until(|status| !status.waiting.is_empty());
    assert!(after.status().holders.is_empty());
    assert!(matches!(
        readiness(&after),
        oer_lab_records::readiness::Readiness::Recovering { .. }
    ));
    fake.recovery.open();
    let _next = next.join().unwrap().unwrap();
    let history = history(&fs);
    assert!(history.contains("\"abandoned\""), "{history}");
}

#[test]
fn a_slow_reader_loses_output_visibly_and_never_holds_the_operation() {
    let fs = Arc::new(Memory::new());
    let fake = Fake::new();
    let _released = (ReleaseOnDrop(&fake.written), ReleaseOnDrop(&fake.go));
    let service = open(&fs, &fake);
    service.wait_until(ready);
    let mut slow = client(&service);
    slow.acquire(request("ann"), &mut |_| {}).unwrap();
    let mut flood = slow.start(command("episodes")).unwrap();

    // The operation writes four bursts, each held back until the test lets
    // the next one go. A burst is a full budget, so the client holds the
    // first and drops the second while the test reads nothing. A round trip
    // through the service ends each step: its reply follows the burst on
    // the one connection, so the client took every frame of the burst
    // before the reply returned.
    let (mut received, mut lost, mut reports) = (0usize, 0u64, 0u32);
    for burst in 0..FLOOD / BURST {
        fake.written.take();
        slow.status().unwrap();
        if burst == 1 {
            // The loss of the first episode is reported alone: the third
            // burst is not written until the test read it.
            loop {
                match flood.event() {
                    Event::Output(bytes) => received += bytes.len(),
                    Event::Lost(bytes) => {
                        assert_eq!(bytes, BURST as u64);
                        lost += bytes;
                        reports += 1;
                        break;
                    }
                    Event::Finished(result) => panic!("finished before a loss: {result:?}"),
                    Event::Ready => panic!("this operation has no readiness"),
                }
            }
            assert_eq!(received, BURST);
        }
        fake.go.post();
    }

    let mut finished = None;
    while finished.is_none() {
        match flood.event() {
            Event::Output(bytes) => received += bytes.len(),
            // Every report is a part of the loss, never all of it.
            Event::Lost(bytes) => {
                lost += bytes;
                reports += 1;
            }
            Event::Finished(result) => finished = Some(result),
            Event::Ready => panic!("this operation has no readiness"),
        }
    }
    assert_eq!(finished, Some(Ok(serde_json::json!("episodes"))));
    assert_eq!(reports, 2);
    assert_eq!(received as u64 + lost, FLOOD as u64);
}

#[test]
fn output_beyond_the_budget_is_counted_as_lost_and_never_waited_for() {
    // No writer drains this outbox: the queue holds a budget and the rest
    // is lost.
    let outbox = Outbox::new();
    let output = Output {
        outbox: outbox.clone(),
        operation: 1,
        lost: Arc::new(Mutex::new(0)),
    };
    for _ in 0..FLOOD / 1024 {
        output.write(&[b'x'; 1024]);
    }
    assert_eq!(*lock(&output.lost), (FLOOD - OUTPUT_BUDGET) as u64);
    assert_eq!(lock(&outbox.queue).data_bytes, OUTPUT_BUDGET);
}

#[test]
fn a_command_inside_the_lease_joins_it_and_its_loss_stops_only_its_work() {
    let fs = Arc::new(Memory::new());
    let fake = Fake::new();
    let service = open(&fs, &fake);
    service.wait_until(ready);
    let mut holder = client(&service);
    let granted = holder.acquire(request("ann"), &mut |_| {}).unwrap();

    let mut outsider = client(&service);
    assert!(
        outsider
            .join("not-a-token", vec![Claim::board(A)], Vec::new())
            .is_err()
    );
    assert!(
        outsider
            .join(
                &granted.token,
                vec![Claim::board("02:00:00:00:00:0b")],
                Vec::new()
            )
            .is_err(),
        "a claim the lease does not hold"
    );

    let mut inside = client(&service);
    assert_eq!(
        inside
            .join(&granted.token, vec![Claim::board(A)], Vec::new())
            .unwrap()
            .lease,
        granted.lease
    );
    let mut output = Vec::new();
    let echoed = inside
        .run(
            command("echo"),
            &mut output,
            Some(Box::new(&b"through the service"[..])),
        )
        .unwrap();
    assert_eq!(echoed, serde_json::json!("echoed"));
    assert_eq!(output, b"through the service");

    fake.hardware.close();
    inside
        .send_raw(&Request::Start {
            id: 9,
            operation: command("hold"),
        })
        .unwrap();
    service.wait_until(|status| status.holders.iter().any(|h| h.operations == 1));
    inside.sever();
    fake.hardware.open();
    service.wait_until(|status| status.holders.iter().all(|h| h.operations == 0));
    let status = service.status();
    assert_eq!(status.holders.len(), 1);
    assert!(
        !status.holders[0].ending,
        "the enclosing lease is still held"
    );
    assert_eq!(holder.release(), Ended::Clean);
}

#[test]
fn a_released_lease_waits_for_its_operations() {
    let fs = Arc::new(Memory::new());
    let fake = Fake::new();
    let service = open(&fs, &fake);
    service.wait_until(ready);
    fake.hardware.close();
    let mut holder = client(&service);
    holder.acquire(request("ann"), &mut |_| {}).unwrap();
    holder
        .send_raw(&Request::Start {
            id: 1,
            operation: command("hold"),
        })
        .unwrap();
    service.wait_until(|status| status.holders.iter().any(|h| h.operations == 1));
    holder.send_raw(&Request::Release).unwrap();
    service.wait_until(|status| status.holders.iter().all(|h| h.ending));
    assert_eq!(
        service.status().holders.len(),
        1,
        "the lease waits for its operation"
    );
    assert!(matches!(
        readiness(&service),
        oer_lab_records::readiness::Readiness::InUse { .. }
    ));
    fake.hardware.open();
    assert_eq!(holder.ended(), Ended::Clean);
}

/// The lease history the service in `fs` wrote.
fn history(fs: &Memory) -> String {
    let path = std::path::Path::new(ARBITER).join("history.jsonl");
    fs.read(&path)
        .map_or_else(|_| String::new(), |bytes| String::from_utf8(bytes).unwrap())
}

#[test]
fn a_lease_at_the_hard_limit_is_revoked_and_its_work_stopped() {
    let fs = Arc::new(Memory::new());
    let fake = Fake::new();
    let time = VirtualTime::new();
    let service = open_on(&fs, &fake, Arc::clone(&time));
    service.wait_until(ready);
    let mut holder = client(&service);
    holder.acquire(request("ann"), &mut |_| {}).unwrap();
    holder
        .send_raw(&Request::Start {
            id: 1,
            operation: command("wait"),
        })
        .unwrap();
    service.wait_until(|status| status.holders.iter().any(|h| h.operations == 1));
    service.tick();
    assert!(!service.status().holders[0].ending, "not before the limit");
    time.advance(HARD_LIMIT);
    service.tick();
    assert_eq!(holder.ended(), Ended::Clean);
    assert_eq!(
        fake.stopped.load(Ordering::SeqCst),
        1,
        "its work ended on its stop"
    );
    assert!(holder.revoked().unwrap().contains("hard limit"));
    assert!(history(&fs).contains("\"hard-limit\""));
}

#[test]
fn waiting_maintenance_preempts_the_holders_it_conflicts_with() {
    let fs = Arc::new(Memory::new());
    let fake = Fake::new();
    let service = open(&fs, &fake);
    service.wait_until(ready);
    let mut holder = client(&service);
    holder.acquire(request("ann"), &mut |_| {}).unwrap();
    let waiter = service.clone();
    let maintenance = std::thread::spawn(move || {
        let mut maintenance = client(&waiter);
        let lease = LeaseRequest {
            maintenance: Some("install fixture software".to_owned()),
            claims: Vec::new(),
            ..request("bob")
        };
        maintenance.acquire(lease, &mut |_| {}).map(|_| maintenance)
    });
    assert_eq!(holder.ended(), Ended::Clean);
    assert!(
        holder
            .revoked()
            .unwrap()
            .contains("install fixture software")
    );
    let _maintenance = maintenance.join().unwrap().unwrap();
    assert!(history(&fs).contains("\"preempted-on-request\""));
}

#[test]
fn a_person_preempts_a_lease_and_its_client_hears_why() {
    let fs = Arc::new(Memory::new());
    let fake = Fake::new();
    let service = open(&fs, &fake);
    service.wait_until(ready);
    let mut holder = client(&service);
    let granted = holder.acquire(request("ann"), &mut |_| {}).unwrap();
    let mut person = client(&service);
    assert!(person.preempt(granted.lease, "bob", " ").is_err());
    assert!(person.preempt(granted.lease + 100, "bob", "stuck").is_err());
    person.preempt(granted.lease, "bob", "stuck run").unwrap();
    assert_eq!(holder.ended(), Ended::Clean);
    assert_eq!(
        holder.revoked().as_deref(),
        Some("preempted by bob: stuck run")
    );
}

#[test]
fn divisible_work_is_asked_to_yield_to_a_waiter_with_a_higher_balance() {
    let fs = Arc::new(Memory::new());
    let fake = Fake::new();
    let time = VirtualTime::new();
    let service = open_on(&fs, &fake, Arc::clone(&time));
    service.wait_until(ready);
    let mut holder = client(&service);
    let divisible = LeaseRequest {
        divisible: true,
        ..request("ann")
    };
    holder.acquire(divisible, &mut |_| {}).unwrap();
    let waiter = service.clone();
    let next = std::thread::spawn(move || {
        let mut next = client(&waiter);
        next.acquire(request("bob"), &mut |_| {}).map(|_| next)
    });
    service.wait_until(|status| !status.waiting.is_empty());
    time.advance(MIN_SLICE);
    service.tick();
    // The notice arrives with the next reply the holder reads.
    holder.status().unwrap();
    assert!(holder.yield_requested().unwrap().contains("bob"));
    assert_eq!(holder.release(), Ended::Clean);
    let _next = next.join().unwrap().unwrap();
}

#[test]
fn a_recovery_past_its_deadline_leaves_the_board_unavailable_and_untouched() {
    let fs = Arc::new(Memory::new());
    let fake = Fake::new();
    fake.recovery.close();
    let time = VirtualTime::new();
    let start = (&*time as &dyn WaitClock).now();
    let service = open_on(&fs, &fake, Arc::clone(&time));
    // The driver never answers: the wait for its confirmation reaches its
    // deadline, on the service's wait clock.
    time.unanswered();
    service.wait_until(|status| {
        status.resources.iter().any(|(_, readiness)| {
            matches!(
                readiness,
                oer_lab_records::readiness::Readiness::Unavailable { reason, .. }
                    if reason.contains("did not finish")
            )
        })
    });
    assert_eq!(
        (&*time as &dyn WaitClock).now(),
        start.saturating_add(oer_host_os_clock::span(RECOVERY_DEADLINE))
    );
    let mut person = client(&service);
    let refused = person.return_resource(&board(A)).unwrap_err();
    assert!(refused.contains("still runs"), "{refused}");
    fake.recovery.open();
    service.wait_until(|status| status.recovering.is_empty());
    // The driver returned: a person may return the board.
    person.return_resource(&board(A)).unwrap();
}

#[test]
fn a_grant_the_service_cannot_record_is_refused() {
    let fs = Arc::new(Memory::new());
    let fake = Fake::new();
    let service = open(&fs, &fake);
    service.wait_until(ready);
    // The state's file refuses its write, as the kernel refuses a file the
    // service may not write.
    fs.fail(
        oer_host_os_files::Operation::Create,
        Fault::Refuse(Errno::ACCESS),
    );
    let refused = client(&service).acquire(request("ann"), &mut |_| {});
    fs.heal();
    assert_eq!(
        refused.unwrap_err(),
        "the LAB service cannot record its state"
    );
    assert!(service.status().holders.is_empty());
    service.wait_until(ready);
    client(&service)
        .acquire(request("ann"), &mut |_| {})
        .unwrap();
}

#[test]
fn an_operation_is_a_duplex_stream_for_its_client() {
    use std::io::{Read as _, Write as _};
    let fs = Arc::new(Memory::new());
    let fake = Fake::new();
    let service = open(&fs, &fake);
    service.wait_until(ready);
    let mut holder = client(&service);
    holder.acquire(request("ann"), &mut |_| {}).unwrap();
    let mut echo = holder.start(command("echo")).unwrap();
    echo.write_all(b"console line\n").unwrap();
    echo.input().close().unwrap();
    let mut read = String::new();
    echo.read_to_string(&mut read).unwrap();
    assert_eq!(read, "console line\n");
}

#[test]
fn a_joined_command_works_only_with_the_claims_it_joined_for() {
    let fs = Arc::new(Memory::new());
    let fake = Fake::new();
    let service = open(&fs, &fake);
    service.wait_until(ready);
    let mut holder = client(&service);
    let mut lease = request("ann");
    lease
        .claims
        .push(Claim::shared(oer_lab_records::claims::AIR));
    let granted = holder.acquire(lease, &mut |_| {}).unwrap();
    let mut joined = client(&service);
    let narrowed = joined
        .join(&granted.token, vec![Claim::board(A)], Vec::new())
        .unwrap();
    assert_ne!(narrowed.token, granted.token);
    joined
        .run(command("hold"), &mut std::io::sink(), None)
        .unwrap();
    assert_eq!(
        lock(&fake.claims).last().cloned(),
        Some(vec![Claim::board(A)])
    );
    // What the joined client hands on allows no more than it holds.
    let air = Claim::shared(oer_lab_records::claims::AIR);
    let refused = client(&service)
        .join(&narrowed.token, vec![air.clone()], Vec::new())
        .unwrap_err();
    assert!(refused.contains("does not allow"), "{refused}");
    client(&service)
        .join(&narrowed.token, vec![Claim::board(A)], Vec::new())
        .unwrap();
    client(&service)
        .join(&granted.token, vec![air], Vec::new())
        .unwrap();
    holder
        .run(command("hold"), &mut std::io::sink(), None)
        .unwrap();
    assert_eq!(lock(&fake.claims).last().map(Vec::len), Some(2));
}

#[test]
fn input_beyond_the_window_flows_by_credit() {
    let fs = Arc::new(Memory::new());
    let fake = Fake::new();
    let service = open(&fs, &fake);
    service.wait_until(ready);
    let mut holder = client(&service);
    holder.acquire(request("ann"), &mut |_| {}).unwrap();
    let running = holder.start(command("echo")).unwrap();
    let input = running.input();
    let chunks = 4 * oer_lab_client::protocol::INPUT_WINDOW;
    let feeder = std::thread::spawn(move || {
        for chunk in 0..chunks {
            input.send(&[u8::try_from(chunk % 251).unwrap()]).unwrap();
        }
        input.close().unwrap();
    });
    let mut echoed = Vec::new();
    let result = running.finish(&mut echoed).unwrap();
    feeder.join().unwrap();
    assert_eq!(result, serde_json::json!("echoed"));
    assert_eq!(
        echoed,
        (0..chunks)
            .map(|chunk| u8::try_from(chunk % 251).unwrap())
            .collect::<Vec<_>>()
    );
}

#[test]
fn input_sent_beyond_the_window_fails_the_operation() {
    let fs = Arc::new(Memory::new());
    let fake = Fake::new();
    let service = open(&fs, &fake);
    service.wait_until(ready);
    fake.hardware.close();
    // A client that ignores its credits, frame by frame.
    let mut stream = service.connect().unwrap();
    let mut send = |request: &Request| Frame::message(request).unwrap().write(&mut stream).unwrap();
    send(&Request::Hello {
        protocol: oer_lab_client::protocol::PROTOCOL,
        client: "test".to_owned(),
        run: None,
    });
    send(&Request::Acquire {
        lease: request("ann"),
    });
    loop {
        let Some(Frame::Message(json)) = Frame::read(&mut stream).unwrap() else {
            continue;
        };
        if let Reply::Granted { .. } = serde_json::from_slice(&json).unwrap() {
            break;
        }
    }
    let mut send = |request: &Request| Frame::message(request).unwrap().write(&mut stream).unwrap();
    send(&Request::Start {
        id: 1,
        operation: command("hold"),
    });
    service.wait_until(|status| status.holders.iter().any(|holder| holder.operations == 1));
    for _ in 0..=oer_lab_client::protocol::INPUT_WINDOW {
        Frame::Data {
            operation: 1,
            bytes: vec![0],
        }
        .write(&mut stream)
        .unwrap();
    }
    // The service reads a connection in order: its answer to a status
    // request comes after it took every frame before.
    Frame::message(&Request::Status)
        .unwrap()
        .write(&mut stream)
        .unwrap();
    loop {
        let Some(Frame::Message(json)) = Frame::read(&mut stream).unwrap() else {
            continue;
        };
        if let Reply::Status { .. } = serde_json::from_slice(&json).unwrap() {
            break;
        }
    }
    fake.hardware.open();
    let finished = loop {
        let Some(Frame::Message(json)) = Frame::read(&mut stream).unwrap() else {
            continue;
        };
        if let Reply::Finished { result, .. } = serde_json::from_slice(&json).unwrap() {
            break result;
        }
    };
    let error = finished.unwrap_err();
    assert!(error.contains("beyond its window"), "{error}");
}

#[test]
fn a_release_answers_once_its_resources_recovered() {
    let fs = Arc::new(Memory::new());
    let fake = Fake::new();
    let service = open(&fs, &fake);
    service.wait_until(ready);
    let mut holder = client(&service);
    holder.acquire(request("ann"), &mut |_| {}).unwrap();
    fake.recovery.close();
    let (released, answer) = mpsc::channel();
    let releasing = std::thread::spawn(move || {
        let _ = released.send(holder.release());
    });
    service.wait_until(|status| status.recovering.contains(&board(A)));
    assert!(answer.try_recv().is_err());
    fake.recovery.open();
    assert_eq!(answer.recv().unwrap(), Ended::Clean);
    releasing.join().unwrap();
}

#[test]
fn a_resource_that_cannot_be_prepared_refuses_the_lease_and_is_recovered_again() {
    let fs = Arc::new(Memory::new());
    let fake = Fake::new();
    let service = open(&fs, &fake);
    service.wait_until(ready);
    let recovered = fake.recoveries.load(Ordering::SeqCst);
    *lock(&fake.prepared) = Err("its power did not come back".to_owned());
    let mut holder = client(&service);
    let refused = holder.acquire(request("ann"), &mut |_| {}).unwrap_err();
    assert!(refused.contains("its power did not come back"), "{refused}");
    service.wait_until(|status| status.holders.is_empty() && ready(status));
    assert_eq!(fake.recoveries.load(Ordering::SeqCst), recovered + 1);
}

#[test]
fn the_first_operation_after_a_grant_is_never_refused_as_early() {
    let fs = Arc::new(Memory::new());
    let fake = Fake::new();
    let service = open(&fs, &fake);
    service.wait_until(ready);
    fake.preparation.close();
    let opener = OpenOnDrop(&fake.preparation);
    let granted = service.clone();
    let holder = std::thread::spawn(move || {
        let mut holder = client(&granted);
        holder.acquire(request("ann"), &mut |_| {})?;
        // The first operation goes out the moment the grant arrives.
        let result = holder.run(command("hold"), &mut std::io::sink(), None)?;
        holder.release().into_result()?;
        Ok::<_, String>(result)
    });
    // Granted in the scheduler, its client still waits for the preparation.
    service.wait_until(|status| status.holders.len() == 1);
    assert!(
        !holder.is_finished(),
        "the grant arrived before its preparation"
    );
    drop(opener);
    assert_eq!(holder.join().unwrap(), Ok(serde_json::json!("released")));
}

/// Opens its gate however the test leaves, so no fake waits for it.
struct OpenOnDrop<'a>(&'a Gate);

impl Drop for OpenOnDrop<'_> {
    fn drop(&mut self) {
        self.0.open();
    }
}

#[test]
fn a_recovery_releases_its_board_before_the_board_is_offered_again() {
    use oer_lab_records::readiness::Readiness;
    let fs = Arc::new(Memory::new());
    let fake = Fake::new();
    let (reports, reported) = mpsc::channel::<Held>();
    let service = open_reporting(
        &fs,
        &fake,
        VirtualTime::new(),
        AfterConfirmation::Reports(reports),
    );
    service.wait_until(ready);
    let Readiness::Ready { generation } = readiness(&service) else {
        panic!("the board is not ready");
    };
    // Every worker reports its recovery once it published its
    // confirmation. The board's first recovery after this one, the first
    // lease's, is held until the test lets it go; every other is let go as
    // it comes.
    let (to_test, held) = mpsc::channel();
    std::thread::spawn(move || {
        let mut to_test = Some(to_test);
        for report in reported {
            if report.recovery.resource == board(A)
                && report.recovery.generation > generation
                && let Some(to_test) = to_test.take()
            {
                let _ = to_test.send(report);
            }
        }
    });

    let mut first = client(&service);
    first.acquire(request("ann"), &mut |_| {}).unwrap();
    assert_eq!(first.release(), Ended::Clean);
    // 1. Its confirmation is out and its worker has not returned.
    let held = held.recv().unwrap();
    // 2. The confirmation ended the lease and the board is granted again.
    let mut second = client(&service);
    second.acquire(request("bob"), &mut |_| {}).unwrap();
    // 3, 4. The next release finds no earlier recovery holding the board.
    let released = second.release();
    drop(held);
    service.wait_until(|status| status.recovering.is_empty());
    assert_eq!(released, Ended::Clean);
    // The end the release heard came with the board's confirmation.
    assert!(ready(&service.status()));
}

#[test]
fn an_unread_operation_never_holds_the_replies_behind_it() {
    let fs = Arc::new(Memory::new());
    let fake = Fake::new();
    let service = open(&fs, &fake);
    service.wait_until(ready);
    let mut holder = client(&service);
    holder.acquire(request("ann"), &mut |_| {}).unwrap();
    // Its output is never read: the release still hears the lease's end.
    let flood = holder.start(command("flood")).unwrap();
    service.wait_until(|status| status.holders.iter().all(|holder| holder.operations == 0));
    assert_eq!(holder.release(), Ended::Clean);
    drop(flood);
}

/// Write `requests` as one connection's frames before the service reads
/// any, attach the connection, and read its replies one by one.
fn connection(service: &Service, requests: &[Request]) -> std::os::unix::net::UnixStream {
    let (mut stream, served) = std::os::unix::net::UnixStream::pair().unwrap();
    for request in requests {
        Frame::message(request).unwrap().write(&mut stream).unwrap();
    }
    service.attach(served).unwrap();
    stream
}

fn reply(stream: &mut std::os::unix::net::UnixStream) -> Reply {
    let Some(Frame::Message(json)) = Frame::read(stream).unwrap() else {
        panic!("no reply");
    };
    serde_json::from_slice(&json).unwrap()
}

#[test]
fn a_hello_s_answer_reaches_its_client_while_a_lease_and_a_recovery_hold_the_service_and_after() {
    // The one threaded test of the hello's wiring; the decision itself is
    // `the_answer_to_a_hello_follows_its_run_protocol_and_what_is_held`.
    // The recovery's confirmation is held back by the test.
    let fs = Arc::new(Memory::new());
    let fake = Fake::new();
    let service = open(&fs, &fake);
    service.wait_until(ready);
    let other_run = || Request::Hello {
        protocol: PROTOCOL,
        client: "cargo stand queue".to_owned(),
        run: Some("other".to_owned()),
    };
    let other_protocol = |run: Option<&str>| Request::Hello {
        protocol: PROTOCOL + 1,
        client: "newer".to_owned(),
        run: run.map(str::to_owned),
    };
    // A lease held: served, naming its owner; never a preemption.
    let mut holder = client(&service);
    holder.acquire(request("ann"), &mut |_| {}).unwrap();
    let mut served = connection(&service, &[other_run()]);
    let Reply::Welcome {
        holder: kept, run, ..
    } = reply(&mut served)
    else {
        panic!("not served while a lease was held");
    };
    assert_eq!((kept.as_deref(), run.as_str()), (Some("ann"), RUN));
    // Its release starts a recovery, whose confirmation waits.
    fake.recovery.close();
    let reopened = OpenOnDrop(&fake.recovery);
    drop(holder);
    service.wait_until(|status| status.holders.is_empty() && !status.recovering.is_empty());
    let recovery = format!("the recovery of {}", board(A));
    let mut served = connection(&service, &[other_run()]);
    let Reply::Welcome { holder: kept, .. } = reply(&mut served) else {
        panic!("not served while the recovery ran");
    };
    assert_eq!(kept, Some(recovery.clone()));
    for run in [Some("other"), None] {
        let mut newer = connection(&service, &[other_protocol(run)]);
        let Reply::Busy {
            holder: waits_for, ..
        } = reply(&mut newer)
        else {
            panic!("not told to wait for the recovery");
        };
        assert_eq!(waits_for, recovery);
    }
    assert!(!service.retired());
    // The recovery confirmed and persisted: the service ends for the next
    // client of another run, answers it, and the connection ends.
    drop(reopened);
    service.wait_until(|status| status.recovering.is_empty());
    assert!(matches!(
        persisted(&fs, &board(A)),
        oer_lab_records::readiness::Readiness::Ready { .. }
    ));
    let mut ending = connection(&service, &[other_run()]);
    assert!(matches!(reply(&mut ending), Reply::Retiring));
    assert!(
        Frame::read(&mut ending).unwrap().is_none(),
        "the connection ends"
    );
    assert!(service.retired());
    // A later client hears that it ends too.
    let mut later = connection(&service, &[other_protocol(None)]);
    assert!(matches!(reply(&mut later), Reply::Retiring));
}

/// The readiness of `resource` in the service's persisted state.
fn persisted(fs: &Memory, resource: &str) -> oer_lab_records::readiness::Readiness {
    let path = std::path::Path::new(ARBITER).join("service.json");
    let state: serde_json::Value = serde_json::from_slice(&fs.read(&path).unwrap()).unwrap();
    serde_json::from_value(state["readiness"][resource].clone()).unwrap()
}

#[test]
fn a_driver_that_ends_without_a_confirmation_leaves_its_board_to_be_returned() {
    use oer_lab_records::readiness::Readiness;
    let fs = Arc::new(Memory::new());
    let fake = Fake::new();
    let service = open(&fs, &fake);
    service.wait_until(ready);
    let mut holder = client(&service);
    holder.acquire(request("ann"), &mut |_| {}).unwrap();
    fake.panics.store(true, Ordering::SeqCst);
    let ended = holder.release();
    // The release hears the board's end, and the board's mark is gone.
    assert_eq!(
        ended,
        Ended::Unavailable(vec![(
            board(A),
            "its recovery's driver ended without a confirmation".to_owned()
        )])
    );
    service.wait_until(|status| status.recovering.is_empty());
    let Readiness::Unavailable { reason, .. } = readiness(&service) else {
        panic!("the board is not unavailable");
    };
    assert_eq!(reason, "its recovery's driver ended without a confirmation");
    // A person returns it, and its next recovery makes it ready.
    fake.panics.store(false, Ordering::SeqCst);
    client(&service).return_resource(&board(A)).unwrap();
    service.wait_until(ready);
}

#[test]
fn a_board_alone_is_granted_and_used_while_the_router_is_unreachable() {
    use oer_lab_records::readiness::{ROUTER, Readiness};
    let fs = Arc::new(Memory::new());
    let fake = Fake::new();
    lock(&fake.unavailable).push(ROUTER.to_owned());
    let service = Service::open(
        RUN.to_owned(),
        oer_lab_arbiter::Arbiter::at(fs.clone(), ARBITER).unwrap(),
        vec![board(A), ROUTER.to_owned()],
        (fake.clone(), Arc::new(fake.holds.clone())),
        Box::new(wall),
        VirtualTime::new(),
        AfterConfirmation::Returns,
    )
    .unwrap();
    service.wait_until(|status| {
        status.resources.iter().all(|(resource, readiness)| {
            matches!(
                (resource.as_str(), readiness),
                (ROUTER, Readiness::Unavailable { .. }) | (_, Readiness::Ready { .. })
            )
        })
    });
    // An image's radio works only on its command: a run that commands none
    // leases the board alone, and the router's unknown emission keeps it
    // waiting for nothing.
    let mut run = client(&service);
    run.acquire(request("ann"), &mut |_| {}).unwrap();
    assert_eq!(
        run.run(command("hold"), &mut std::io::sink(), None)
            .unwrap(),
        serde_json::json!("released")
    );
    assert_eq!(run.release(), Ended::Clean);
}

#[test]
fn a_whole_write_is_refused_for_a_gone_or_slow_client_and_counted_lost() {
    let outbox = Outbox::new();
    let lost = Arc::new(Mutex::new(0));
    let output = Output {
        outbox: outbox.clone(),
        operation: 7,
        lost: lost.clone(),
    };
    assert_eq!(output.try_write(b"pcap"), Ok(()));
    // Three chunks: the first fits beside "pcap", the second is refused
    // and the third is never offered; both count as lost.
    let stream = vec![0u8; OUTPUT_BUDGET + OUTPUT_BUDGET / 4];
    let slow = output.try_write(&stream).unwrap_err();
    assert!(slow.contains("too slowly"), "{slow}");
    assert_eq!(*lock(&lost), (OUTPUT_BUDGET - OUTPUT_BUDGET / 4) as u64);
    outbox.close();
    let gone = output.try_write(b"x").unwrap_err();
    assert!(gone.contains("gone"), "{gone}");
    // Nobody reads any more: nothing more is lost to a reader.
    assert_eq!(*lock(&lost), (OUTPUT_BUDGET - OUTPUT_BUDGET / 4) as u64);
}

#[test]
fn a_readiness_follows_the_output_queued_before_it_and_is_never_dropped() {
    let outbox = Outbox::new();
    let output = Output {
        outbox: outbox.clone(),
        operation: 9,
        lost: Arc::new(Mutex::new(0)),
    };
    assert_eq!(output.try_write(b"pcap"), Ok(()));
    // The output budget full: a readiness still goes, after the bytes.
    let full = vec![0u8; OUTPUT_BUDGET];
    assert!(output.try_write(&full).is_err());
    output.ready();
    let frames: Vec<Frame> = lock(&outbox.queue).frames.drain(..).collect();
    // "pcap", the half of the refused write that fit, then the readiness.
    assert_eq!(frames.len(), 3);
    assert!(matches!(&frames[0], Frame::Data { operation: 9, bytes } if bytes == b"pcap"));
    assert!(
        matches!(&frames[1], Frame::Data { operation: 9, bytes } if bytes.len() == OUTPUT_BUDGET / 2)
    );
    let Frame::Message(json) = &frames[2] else {
        panic!("the readiness is no message");
    };
    let reply: Reply = serde_json::from_slice(json).unwrap();
    assert!(matches!(reply, Reply::Ready { id: 9 }), "{reply:?}");
}

#[test]
fn a_cut_is_reported_with_its_log_its_bytes_and_its_kept_file() {
    let kept = oer_lab_arbiter::journal::Kept {
        path: "state/board.jsonl.torn-at-120-1700000000000".into(),
        bytes: 17,
    };
    assert_eq!(
        cut_report(std::path::Path::new("state/board.jsonl"), &kept),
        "lab-service: state/board.jsonl ended in a torn tail of 17 bytes; it was cut off \
         and kept in state/board.jsonl.torn-at-120-1700000000000"
    );
}

#[test]
fn boards_that_could_not_be_read_refuse_the_inventory_and_the_report() {
    let fs = Arc::new(Memory::new());
    let fake = Fake::new();
    let service = open(&fs, &fake);
    let mut client = client(&service);
    assert_eq!(client.inventory(), Ok(Vec::new()));
    let cause = "the host's serial ports could not be enumerated: no udev";
    *lock(&fake.unread) = Some(cause.to_owned());
    // Never an empty inventory or every board "not attached".
    assert_eq!(client.inventory(), Err(cause.to_owned()));
    assert_eq!(client.report().map(drop), Err(cause.to_owned()));
}

#[test]
fn a_release_the_service_refuses_is_an_unheard_end_with_its_reason() {
    let fs = Arc::new(Memory::new());
    let service = open(&fs, &Fake::new());
    // A connection that holds no lease asks to end one.
    let mut holder = client(&service);
    assert_eq!(
        holder.release(),
        Ended::Unheard("this connection holds no lease".to_owned())
    );
}

#[test]
fn the_answer_to_a_hello_follows_its_run_protocol_and_what_is_held() {
    use super::{Answer, answer};
    let held = || Some("ann".to_owned());
    let busy = Answer::Busy {
        holder: "ann".to_owned(),
    };
    // (protocol, run asked, what the service holds) → answer.
    let table = [
        // The same protocol and run, or any run: served, held or not.
        (
            (PROTOCOL, Some(RUN), held()),
            Answer::Welcome { holder: None },
        ),
        // Another run of this protocol, nothing held: the service ends.
        ((PROTOCOL, Some("other"), None), Answer::Retire),
        // Another run of this protocol, something held: served, naming whose.
        (
            (PROTOCOL, Some("other"), held()),
            Answer::Welcome { holder: held() },
        ),
        // Another protocol with a run to start, nothing held: the service ends.
        ((PROTOCOL + 1, Some("other"), None), Answer::Retire),
        // Another protocol, something held: wait for it, with a run or not.
        ((PROTOCOL + 1, Some("other"), held()), busy),
        // Another protocol without a run, nothing held: it cannot start one.
        (
            (PROTOCOL + 1, None, None),
            Answer::Refuse(format!(
                "this client speaks protocol {}, the service {PROTOCOL}: run `cargo stand \
                 follow` from the client's tree",
                PROTOCOL + 1
            )),
        ),
    ];
    for ((protocol, run, holding), expected) in table {
        assert_eq!(
            answer(protocol, run, RUN, holding.clone()),
            expected,
            "{protocol} {run:?} {holding:?}"
        );
    }
    // The rest of each branch: any run is the same run, and a client
    // without a run of another protocol waits as one with a run.
    assert_eq!(
        answer(PROTOCOL, None, RUN, None),
        Answer::Welcome { holder: None }
    );
    assert_eq!(
        answer(PROTOCOL + 1, None, RUN, held()),
        Answer::Busy {
            holder: "ann".to_owned()
        }
    );
}

/// The board of the tests, as a command that goes past the service names it.
fn mac() -> DeviceId {
    DeviceId::parse(A).unwrap()
}

/// A lent board is held for its lease, whether anything runs on it or not, and through the reset behind it;
/// who goes past the service is refused by the lease's name. Come back, it is free.
#[test]
fn a_lent_board_is_held_until_it_came_back() {
    let (fs, fake) = (Arc::new(Memory::new()), Fake::new());
    let service = open(&fs, &fake);
    service.wait_until(ready);
    drop(fake.holds.hold(&mac(), "a direct command").unwrap());
    let mut client = client(&service);
    client.acquire(request("a"), &mut |_| {}).unwrap();
    let refused = |fake: &Fake| match fake.holds.hold(&mac(), "a direct command") {
        Err(NotHeld::Taken { by }) => by,
        Err(NotHeld::Unknown(why)) => panic!("{why}"),
        Ok(_) => panic!("the board is lent"),
    };
    let by = refused(&fake);
    assert!(
        by.starts_with("lease #") && by.ends_with(" of a: test"),
        "{by}"
    );
    // Its reset takes its time.
    fake.recovery.close();
    client.sever();
    service.wait_until(|status| !status.recovering.is_empty());
    assert_eq!(refused(&fake), by);
    fake.recovery.open();
    service.wait_until(ready);
    drop(fake.holds.hold(&mac(), "a direct command").unwrap());
}

/// A board that a command uses past the service is not lent, by that command's name, and not reset either:
/// it is ready again as that command lets it go.
#[test]
fn a_board_that_is_used_past_the_service_is_neither_lent_nor_reset() {
    let (fs, fake) = (Arc::new(Memory::new()), Fake::new());
    let service = open(&fs, &fake);
    service.wait_until(ready);
    let recoveries = fake.recoveries.load(Ordering::SeqCst);
    let used = fake.holds.hold(&mac(), "`cargo fw monitor`").unwrap();
    let refused = client(&service)
        .acquire(request("a"), &mut |_| {})
        .err()
        .unwrap();
    assert!(refused.contains("`cargo fw monitor`"), "{refused}");
    service.wait_until(ready);
    assert_eq!(fake.recoveries.load(Ordering::SeqCst), recoveries);
    used.release().unwrap();
    client(&service).acquire(request("a"), &mut |_| {}).unwrap();
}
