//! The service: one owner of the stand's queue, its leases and the
//! operations that run on the leased hardware.
//!
//! A lease belongs to the connection that acquired it. When the lease ends
//! (released, revoked, or its connection lost) the service stops its
//! operations and waits until each one has returned; only then do its
//! resources go to their drivers' recovery, and only a confirmed recovery
//! lets the scheduler grant them again. A lost client therefore releases
//! nothing while its hardware work still runs. A board is held
//! ([`oer_board_device::hold`]) from its grant to the end of that recovery, so that a command that goes
//! past the service finds it taken. A client that releases its
//! lease hears the end once every recovery ended, with each resource left
//! unavailable.

use std::{
    collections::{BTreeMap, VecDeque},
    io,
    os::unix::net::UnixStream,
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::SystemTime,
};

use oer_lab_arbiter::{
    HARD_LIMIT, Now, Priority,
    balance::MIN_SLICE,
    journal::{Appended, Kept, Repair, Trim},
    process::ProcessIdentity,
    readiness::{Confirmation, Recovery},
    scheduler::{Due, Queued, Scheduler},
};
use oer_lab_records::{
    claims::{
        Claim, covers, normalize,
        spectrum::{self, Spectrum},
    },
    history::LeaseOutcome,
    waiting::Waiting,
};

use oer_board_device::hold::{Hold, Holds, NotHeld};
use oer_board_identity::DeviceId;
use oer_host_os_clock::{Received, WaitClock};
use oer_host_os_process::lock::Released;

use oer_lab_client::protocol::{
    Frame, HolderStatus, LeaseRequest, Operation, PROTOCOL, Reply, Request, Status,
};

/// Output an operation may have queued for its reader; more is dropped and
/// reported as lost.
const OUTPUT_BUDGET: usize = 1 << 20;
/// Input frames an operation may have pending: the client's window.
const INPUT_DEPTH: usize = oer_lab_client::protocol::INPUT_WINDOW;
/// How long a driver has to confirm a recovery: the longest reset ladder,
/// a hub power cycle with the board's return to USB included.
const RECOVERY_DEADLINE: std::time::Duration = std::time::Duration::from_secs(180);

/// The hardware the service drives: each kind of resource's recovery and
/// every operation.
pub trait Drivers: Send + Sync + 'static {
    /// Bring `recovery`'s resource to an end state its kind declares and
    /// confirm it; within the kind's deadline.
    fn recover(&self, recovery: &Recovery) -> Confirmation;
    /// Make `resource`, just granted to a lease holding `claims`, ready for
    /// it from its end state, such as a board parked with its power off. The
    /// grant reaches its client only after this; an error refuses the lease,
    /// which parks the resource again.
    fn prepare(&self, resource: &str, claims: &[Claim]) -> Result<(), String>;
    /// The boards attached to the host now, each by its port and MAC, or
    /// why they could not be enumerated.
    fn attached(&self) -> Result<Vec<(String, String)>, String>;
    /// The boards attached to the host, with their hub ports, or why they
    /// could not be read.
    fn inventory(&self) -> Result<Vec<oer_lab_client::protocol::AttachedBoard>, String>;
    /// `uhubctl`'s report of the stand's hubs.
    fn hubs(&self) -> Result<String, String>;
    /// The stand's stateful resources as its stand file names them now.
    fn resources(&self) -> Result<Vec<String>, String>;
    /// Run `operation` for a lease holding `claims`. It returns soon after
    /// `io.stop` is set and only once the hardware it touched is no longer
    /// in use.
    fn run(
        &self,
        operation: &Operation,
        claims: &[Claim],
        io: OperationIo,
    ) -> Result<serde_json::Value, String>;
}

/// What an operation exchanges with its client.
pub struct OperationIo {
    pub output: Output,
    /// Input chunks; they end when the client closes the input.
    pub input: Input,
    pub stop: Arc<AtomicBool>,
    /// The owner of the lease the operation runs under, for the journal.
    pub owner: String,
    /// The ranges of the air that the leases held at its start claim, its own among them.
    pub air: Vec<Spectrum>,
}

/// What a lease runs.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Work {
    /// The service makes its resources ready before the client hears of the
    /// grant.
    Preparation,
    /// What connection `connection` asked for, by the number it gave.
    Asked { connection: u64, id: u64 },
}

/// An operation's input from its client. Each chunk taken returns the
/// client one credit to send another.
pub struct Input {
    receiver: mpsc::Receiver<Vec<u8>>,
    outbox: Arc<Outbox>,
    operation: u64,
}

impl Input {
    /// The next chunk, waiting for it; an error once the input ended.
    pub fn recv(&self) -> Result<Vec<u8>, mpsc::RecvError> {
        let chunk = self.receiver.recv();
        if chunk.is_ok() {
            self.outbox.push(&Reply::Credit { id: self.operation });
        }
        chunk
    }

    /// The next chunk, waiting up to `timeout`.
    pub fn recv_timeout(
        &self,
        timeout: std::time::Duration,
    ) -> Result<Vec<u8>, mpsc::RecvTimeoutError> {
        let chunk = self.receiver.recv_timeout(timeout);
        if chunk.is_ok() {
            self.outbox.push(&Reply::Credit { id: self.operation });
        }
        chunk
    }
}

/// An operation's output stream to its client.
pub struct Output {
    outbox: Arc<Outbox>,
    operation: u64,
    lost: Arc<Mutex<u64>>,
}

impl Output {
    /// Queue `bytes` for the client; when the client reads too slowly they
    /// are dropped and counted, never waited for.
    pub fn write(&self, bytes: &[u8]) {
        for chunk in bytes.chunks(oer_lab_client::protocol::MAX_FRAME / 2) {
            let frame = Frame::Data {
                operation: self.operation,
                bytes: chunk.to_vec(),
            };
            if !self.outbox.push_data(frame, chunk.len()) {
                let mut lost = lock(&self.lost);
                *lost = lost.saturating_add(chunk.len() as u64);
            }
        }
    }
}

impl Output {
    /// Tell the client the operation is ready (`Reply::Ready`): in order
    /// with the output queued before it, and never dropped.
    pub fn ready(&self) {
        self.outbox.push(&Reply::Ready { id: self.operation });
    }
}

impl Output {
    /// Queue all of `bytes` for the client, or refuse: a client that is
    /// gone or reads too slowly takes none of the rest. For a stream a gap
    /// would corrupt. A slow reader's refused bytes, from the refused chunk
    /// to the end, are counted as lost; a gone client loses nothing to a
    /// reader, as in `write`.
    pub fn try_write(&self, bytes: &[u8]) -> Result<(), String> {
        let mut sent = 0usize;
        for chunk in bytes.chunks(oer_lab_client::protocol::MAX_FRAME / 2) {
            let frame = Frame::Data {
                operation: self.operation,
                bytes: chunk.to_vec(),
            };
            match self.outbox.push_data_whole(frame, chunk.len()) {
                Ok(()) => sent = sent.saturating_add(chunk.len()),
                Err(Refusal::Gone) => return Err("the client is gone".to_owned()),
                Err(Refusal::Slow) => {
                    let refused = bytes.len().saturating_sub(sent) as u64;
                    let mut lost = lock(&self.lost);
                    *lost = lost.saturating_add(refused);
                    return Err("the client reads the output too slowly".to_owned());
                }
            }
        }
        Ok(())
    }
}

/// Why the outbox refused output a stream needs whole.
#[derive(Debug, PartialEq)]
enum Refusal {
    /// The outbox is closed: nobody reads any more.
    Gone,
    /// The output budget is full: the reader is slow.
    Slow,
}

/// The frames waiting for one connection's writer.
struct Outbox {
    queue: Mutex<Queue>,
    ready: Condvar,
}

#[derive(Default)]
struct Queue {
    frames: VecDeque<Frame>,
    data_bytes: usize,
    closed: bool,
}

impl Outbox {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            queue: Mutex::new(Queue::default()),
            ready: Condvar::new(),
        })
    }

    /// Queue a reply; replies are few per lease and operation, so they are
    /// never dropped.
    fn push(&self, reply: &Reply) {
        let Ok(frame) = Frame::message(reply) else {
            return;
        };
        let mut queue = lock(&self.queue);
        if !queue.closed {
            queue.frames.push_back(frame);
            self.ready.notify_all();
        }
    }

    /// Queue output within the budget; false when it was dropped.
    fn push_data(&self, frame: Frame, length: usize) -> bool {
        let mut queue = lock(&self.queue);
        if queue.closed {
            // Nobody reads any more: nothing is lost to a reader.
            return true;
        }
        if queue.data_bytes.saturating_add(length) > OUTPUT_BUDGET {
            return false;
        }
        queue.data_bytes += length;
        queue.frames.push_back(frame);
        self.ready.notify_all();
        true
    }

    /// Queue output within the budget, or say why not: a closed outbox
    /// has no reader, a full one a slow reader.
    fn push_data_whole(&self, frame: Frame, length: usize) -> Result<(), Refusal> {
        let mut queue = lock(&self.queue);
        if queue.closed {
            return Err(Refusal::Gone);
        }
        if queue.data_bytes.saturating_add(length) > OUTPUT_BUDGET {
            return Err(Refusal::Slow);
        }
        queue.data_bytes += length;
        queue.frames.push_back(frame);
        self.ready.notify_all();
        Ok(())
    }

    fn close(&self) {
        lock(&self.queue).closed = true;
        self.ready.notify_all();
    }

    /// Write queued frames to `stream` until the outbox closes and drains.
    fn drain(&self, mut stream: UnixStream) {
        loop {
            let frame = {
                let mut queue = lock(&self.queue);
                loop {
                    if let Some(frame) = queue.frames.pop_front() {
                        if let Frame::Data { bytes, .. } = &frame {
                            queue.data_bytes = queue.data_bytes.saturating_sub(bytes.len());
                        }
                        break Some(frame);
                    }
                    if queue.closed {
                        break None;
                    }
                    queue = self
                        .ready
                        .wait(queue)
                        .unwrap_or_else(PoisonError::into_inner);
                }
            };
            let Some(frame) = frame else {
                let _ = stream.shutdown(std::net::Shutdown::Write);
                return;
            };
            if frame.write(&mut stream).is_err() {
                // The client is gone: its reader sees the end too.
                let _ = stream.shutdown(std::net::Shutdown::Both);
                self.close();
                return;
            }
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The service's wall clock: what its records name a moment by, which a
/// person reads beside the host's other records. It measures nothing.
pub type Clock = Box<dyn Fn() -> SystemTime + Send + Sync>;

/// A running service.
#[derive(Clone)]
pub struct Service {
    shared: Arc<Shared>,
}

struct Shared {
    inner: Mutex<Inner>,
    changed: Condvar,
    drivers: Arc<dyn Drivers>,
    /// Where a board that is lent is held.
    holds: Arc<dyn Holds>,
    clock: Clock,
    /// The persisted scheduler state.
    state_path: PathBuf,
    /// The lease history.
    history_path: PathBuf,
    /// The directory of the stand's records, and its stand file.
    arbiter: oer_lab_arbiter::Arbiter,
    /// The run of the service this process is (`cargo stand`'s run
    /// directory), which a client's hello asks for.
    run: String,
    /// The time a lease is held and charged in, and a recovery's wait for
    /// its confirmation is bounded by: a monotonic span, which a change of the
    /// wall clock neither cuts nor stretches, and which a test moves itself.
    wait_clock: Arc<dyn WaitClock>,
    /// What a recovery's worker does once it published its confirmation.
    after_confirmation: AfterConfirmation,
}

/// What a recovery's worker does once it published its confirmation,
/// before it returns. The service's caller chooses it at
/// [`Service::open`].
pub enum AfterConfirmation {
    /// The worker returns at once.
    Returns,
    /// The worker sends its recovery to the receiver in a [`Held`] and
    /// returns once the receiver let the `Held` go (or is gone itself), so
    /// the receiver orders its own work against the worker's return.
    Reports(mpsc::Sender<Held>),
}

/// A recovery whose confirmation is published and whose worker waits, until
/// this value is let go, before it returns.
pub struct Held {
    /// The recovery the worker confirmed.
    pub recovery: Recovery,
    /// The worker waits on this channel's other end, which hears nothing
    /// but its close.
    _release: mpsc::SyncSender<std::convert::Infallible>,
}

struct Inner {
    scheduler: Scheduler,
    /// The connection waiting for each ticket, and whether its work is
    /// divisible.
    tickets: BTreeMap<u64, (u64, bool)>,
    /// What each waiting ticket's client was last told that it waits for.
    told: BTreeMap<u64, Waiting>,
    /// The owner and reason of each waiting maintenance ticket.
    maintenance: BTreeMap<u64, (String, String)>,
    leases: BTreeMap<u64, Lease>,
    /// Each connection's outbox and its client's process.
    connections: BTreeMap<u64, Arc<Outbox>>,
    clients: BTreeMap<u64, ProcessIdentity>,
    /// Resources whose driver still runs a recovery, also one past its
    /// deadline: nothing else touches them until it returns.
    recovering: std::collections::BTreeSet<String>,
    /// The boards that are lent or being recovered, each held against a command that goes past the service.
    held: BTreeMap<String, Hold>,
    /// Released leases whose client waits for their resources' recoveries.
    closing: BTreeMap<u64, Closing>,
    next_connection: u64,
    next_token: u64,
    mode: Mode,
}

/// Whether the service grants.
enum Mode {
    Serving,
    /// No more grants and no more clients: a client of another run or
    /// protocol found the service holding nothing, and it ends once its
    /// answer is written (`flushed`), for the client's own run to start.
    Retiring {
        flushed: bool,
    },
}

/// What a hello came to.
enum Greeted {
    Served,
    /// Refused, or told to wait: the connection ends.
    Ended,
    /// The service retires: its reader writes the answer.
    Retiring,
}

/// What the service answers a client's hello.
#[derive(Debug, Eq, PartialEq)]
enum Answer {
    /// Served by this run; `holder` kept a service of another run from
    /// ending.
    Welcome {
        holder: Option<String>,
    },
    /// End, for the client's own run.
    Retire,
    /// Wait for `holder`: the protocols differ.
    Busy {
        holder: String,
    },
    Refuse(String),
}

/// The answer to a hello of `protocol` asking for `run` (any run of the
/// protocol when `None`), from the service of run `own` that holds what
/// `holding` names, or nothing. A service ends only holding nothing, and
/// only for a client that brings a run of its own to start.
fn answer(protocol: u32, run: Option<&str>, own: &str, holding: Option<String>) -> Answer {
    let same_run = run.is_none_or(|run| run == own);
    match (protocol == PROTOCOL, same_run, run.is_some(), holding) {
        (true, true, _, _) => Answer::Welcome { holder: None },
        (true, false, _, None) | (false, _, true, None) => Answer::Retire,
        (true, false, _, Some(holder)) => Answer::Welcome {
            holder: Some(holder),
        },
        (false, _, _, Some(holder)) => Answer::Busy { holder },
        (false, _, false, None) => Answer::Refuse(format!(
            "this client speaks protocol {protocol}, the service {PROTOCOL}: run `cargo stand \
             follow` from the client's tree"
        )),
    }
}

/// What the service holds that keeps it from ending: a lease's owner, a
/// maintenance or queued request, a recovery (also one past its deadline,
/// which still uses what the next run would); none when idle.
fn holding(inner: &Inner) -> Option<String> {
    if let Some(lease) = inner.leases.values().next() {
        return Some(lease.owner.clone());
    }
    if let Some((owner, _)) = inner.maintenance.values().next() {
        return Some(owner.clone());
    }
    if !inner.tickets.is_empty() {
        return Some(format!("{} queued request(s)", inner.tickets.len()));
    }
    if let Some(resource) = inner.recovering.iter().next() {
        return Some(format!("the recovery of {resource}"));
    }
    match inner.mode {
        Mode::Serving => None,
        Mode::Retiring { .. } => Some("its own end".to_owned()),
    }
}

struct Lease {
    connection: u64,
    token: String,
    owner: String,
    work: String,
    claims: Vec<Claim>,
    divisible: bool,
    /// Whether it was asked to yield.
    yield_asked: bool,
    /// Why it ends, once it ends.
    ending: Option<LeaseOutcome>,
    /// The connections of commands that joined it, each with the claims
    /// it joined for: its operations hold no more.
    joined: BTreeMap<u64, Vec<Claim>>,
    /// The tokens joined clients got, each with the claims it allows.
    delegated: BTreeMap<String, Vec<Claim>>,
    operations: BTreeMap<Work, Running>,
}

struct Running {
    stop: Arc<AtomicBool>,
    input: Option<mpsc::SyncSender<Vec<u8>>>,
    /// The client sent input beyond its window: the operation was stopped.
    overrun: Arc<AtomicBool>,
}

/// A lease whose recoveries still run, for the client that released it.
struct Closing {
    connection: u64,
    /// The resources whose recovery has not ended.
    waiting: std::collections::BTreeSet<String>,
    /// Each resource left unavailable, with why.
    unavailable: Vec<(String, String)>,
}

impl Service {
    /// Resume the service whose state lives in `arbiter`'s directory, for
    /// the stand's stateful resources `stand`: leases it held end as
    /// abandoned, and every resource left without a confirmed end state is
    /// recovered before it is granted. A board that is lent is held in `holds`. `clock` is its wall time, which its
    /// records name; `wait_clock` measures its leases and bounds its waits for
    /// recoveries, and
    /// `after_confirmation` is what each recovery's worker does once it
    /// published its confirmation.
    pub fn open(
        run: String,
        arbiter: oer_lab_arbiter::Arbiter,
        stand: Vec<String>,
        (drivers, holds): (Arc<dyn Drivers>, Arc<dyn Holds>),
        clock: Clock,
        wait_clock: Arc<dyn WaitClock>,
        after_confirmation: AfterConfirmation,
    ) -> oer_lab_arbiter::Result<Self> {
        let state_path = arbiter.state_path();
        let history_path = arbiter.history_path();
        let fs = arbiter.fs();
        let (scheduler, resumed) = Scheduler::open(
            fs,
            &state_path,
            stand,
            Now {
                run: wait_clock.now(),
                wall: clock(),
            },
        )?;
        scheduler.save(fs, &state_path)?;
        for record in &resumed.abandoned {
            oer_lab_arbiter::history::append(fs, &history_path, record)?;
        }
        let service = Self {
            shared: Arc::new(Shared {
                inner: Mutex::new(Inner {
                    scheduler,
                    tickets: BTreeMap::new(),
                    told: BTreeMap::new(),
                    maintenance: BTreeMap::new(),
                    leases: BTreeMap::new(),
                    connections: BTreeMap::new(),
                    clients: BTreeMap::new(),
                    recovering: Default::default(),
                    held: BTreeMap::new(),
                    closing: BTreeMap::new(),
                    next_connection: 1,
                    mode: Mode::Serving,
                    next_token: 1,
                }),
                changed: Condvar::new(),
                drivers,
                holds,
                clock,
                state_path,
                history_path,
                arbiter,
                run,
                wait_clock,
                after_confirmation,
            }),
        };
        {
            let mut inner = lock(&service.shared.inner);
            for recovery in resumed.recoveries {
                service.spawn_recovery(&mut inner, recovery, None);
            }
        }
        Ok(service)
    }

    /// Serve every client `listener` accepts, until it fails.
    pub fn serve(&self, listener: std::os::unix::net::UnixListener) -> io::Result<()> {
        let ticker = self.clone();
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(std::time::Duration::from_secs(1));
                ticker.tick();
            }
        });
        for stream in listener.incoming() {
            self.attach(stream?)?;
        }
        Ok(())
    }

    /// A client connection to this service in the same process.
    pub fn connect(&self) -> io::Result<UnixStream> {
        let (client, served) = UnixStream::pair()?;
        self.attach(served)?;
        Ok(client)
    }

    fn attach(&self, stream: UnixStream) -> io::Result<()> {
        let writer = stream.try_clone()?;
        let outbox = Outbox::new();
        let client = rustix::net::sockopt::socket_peercred(&stream)
            .ok()
            .and_then(|credentials| {
                ProcessIdentity::of(u32::try_from(credentials.pid.as_raw_nonzero().get()).ok()?)
            });
        let id = {
            let mut inner = lock(&self.shared.inner);
            let id = inner.next_connection;
            inner.next_connection += 1;
            inner.connections.insert(id, outbox.clone());
            if let Some(client) = client {
                inner.clients.insert(id, client);
            }
            id
        };
        let drain = outbox.clone();
        std::thread::spawn(move || drain.drain(writer));
        let service = self.clone();
        std::thread::spawn(move || service.read(id, stream, &outbox));
        Ok(())
    }

    /// Whether the service ended for another run: its last answer is
    /// written, and its process ends.
    pub fn retired(&self) -> bool {
        matches!(
            lock(&self.shared.inner).mode,
            Mode::Retiring { flushed: true }
        )
    }

    /// The service's state.
    pub fn status(&self) -> Status {
        status(&lock(&self.shared.inner))
    }

    /// Block until `done` holds for the service's state.
    pub fn wait_until(&self, done: impl Fn(&Status) -> bool) {
        let mut inner = lock(&self.shared.inner);
        while !done(&status(&inner)) {
            inner = self
                .shared
                .changed
                .wait(inner)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Read connection `id`'s requests until it ends, then let go of what
    /// it held.
    fn read(&self, id: u64, mut stream: UnixStream, outbox: &Outbox) {
        let mut greeted = false;
        while let Ok(Some(frame)) = Frame::read(&mut stream) {
            match frame {
                Frame::Data { operation, bytes } => {
                    // Input beyond the client's window fails the operation:
                    // the client did not wait for its credit.
                    let inner = lock(&self.shared.inner);
                    if let Some(running) = running(&inner, id, operation)
                        && let Some(input) = &running.input
                        && let Err(mpsc::TrySendError::Full(_)) = input.try_send(bytes)
                    {
                        running.overrun.store(true, Ordering::SeqCst);
                        running.stop.store(true, Ordering::SeqCst);
                    }
                }
                Frame::Message(json) => {
                    let request = match serde_json::from_slice::<Request>(&json) {
                        Ok(request) => request,
                        Err(error) => {
                            outbox.push(&Reply::Refused {
                                reason: format!("unreadable request: {error}"),
                            });
                            break;
                        }
                    };
                    if !greeted {
                        let Request::Hello { protocol, run, .. } = request else {
                            outbox.push(&Reply::Refused {
                                reason: "the first request must be hello".to_owned(),
                            });
                            break;
                        };
                        match self.greet(protocol, run.as_deref(), outbox) {
                            Greeted::Served => {
                                greeted = true;
                                continue;
                            }
                            Greeted::Ended => break,
                            Greeted::Retiring => {
                                // The answer goes out before the service is
                                // retired, and the connection ends after:
                                // its client sees the end only once the
                                // service's process may end.
                                if let Ok(frame) = Frame::message(&Reply::Retiring) {
                                    let _ = frame.write(&mut stream);
                                }
                                lock(&self.shared.inner).mode = Mode::Retiring { flushed: true };
                                self.shared.changed.notify_all();
                                break;
                            }
                        }
                    }
                    self.handle(id, request, outbox);
                }
            }
        }
        self.disconnected(id);
        outbox.close();
    }

    /// Answer a hello of `protocol` asking for `run` on `outbox`, but the
    /// answer of a service that retires, which its reader writes itself.
    fn greet(&self, protocol: u32, run: Option<&str>, outbox: &Outbox) -> Greeted {
        let own = self.shared.run.clone();
        let mut inner = lock(&self.shared.inner);
        if let Mode::Retiring { .. } = inner.mode {
            // Already ending: every later client hears so, and connects
            // again once the socket started the next run.
            outbox.push(&Reply::Retiring);
            return Greeted::Ended;
        }
        match answer(protocol, run, &own, holding(&inner)) {
            Answer::Welcome { holder } => {
                outbox.push(&Reply::Welcome {
                    protocol: PROTOCOL,
                    run: own,
                    holder,
                });
                Greeted::Served
            }
            Answer::Busy { holder } => {
                outbox.push(&Reply::Busy {
                    protocol: PROTOCOL,
                    run: own,
                    holder,
                });
                Greeted::Ended
            }
            Answer::Refuse(reason) => {
                outbox.push(&Reply::Refused { reason });
                Greeted::Ended
            }
            Answer::Retire => {
                // Nothing is granted from here on.
                inner.mode = Mode::Retiring { flushed: false };
                Greeted::Retiring
            }
        }
    }

    /// This moment on the service's two clocks.
    fn now(&self) -> Now {
        Now {
            run: self.shared.wait_clock.now(),
            wall: (self.shared.clock)(),
        }
    }

    /// Serve one request of connection `connection`.
    fn handle(&self, connection: u64, request: Request, outbox: &Outbox) {
        match request {
            Request::Hello { .. } => outbox.push(&Reply::Refused {
                reason: "hello was already sent".to_owned(),
            }),
            Request::Acquire { lease } => self.acquire(connection, lease, outbox),
            Request::Join {
                token,
                claims,
                one_of,
            } => self.join(connection, &token, (&claims, &one_of), outbox),
            Request::Release => {
                let mut inner = lock(&self.shared.inner);
                match own_lease(&inner, connection) {
                    Some(lease) => self.end(&mut inner, lease, LeaseOutcome::Released, None),
                    None => outbox.push(&Reply::Refused {
                        reason: "this connection holds no lease".to_owned(),
                    }),
                }
            }
            Request::Start { id, operation } => self.start(connection, id, operation, outbox),
            Request::Cancel { id } => {
                if let Some(running) = running(&lock(&self.shared.inner), connection, id) {
                    running.stop.store(true, Ordering::SeqCst);
                }
            }
            Request::CloseInput { id } => {
                let mut inner = lock(&self.shared.inner);
                if let Some(running) = running_mut(&mut inner, connection, id) {
                    running.input = None;
                }
            }
            Request::Status => outbox.push(&Reply::Status {
                status: self.status(),
            }),
            Request::Inventory => match self.shared.drivers.inventory() {
                Ok(boards) => outbox.push(&Reply::Inventory { boards }),
                Err(reason) => outbox.push(&Reply::Refused { reason }),
            },
            Request::Hubs => match self.shared.drivers.hubs() {
                Ok(report) => outbox.push(&Reply::Hubs { report }),
                Err(reason) => outbox.push(&Reply::Refused { reason }),
            },
            Request::Reload => match self.shared.drivers.resources() {
                Ok(resources) => {
                    let mut inner = lock(&self.shared.inner);
                    let recoveries = inner.scheduler.set_stand(resources);
                    let changed = !recoveries.is_empty();
                    self.persist(&inner);
                    for recovery in recoveries {
                        self.spawn_recovery(&mut inner, recovery, None);
                    }
                    self.pump(&mut inner);
                    outbox.push(&Reply::Done { changed });
                }
                Err(reason) => outbox.push(&Reply::Refused { reason }),
            },
            Request::Report => {
                let mut inner = lock(&self.shared.inner);
                // Boards that could not be enumerated are not reported as
                // not attached: the report is refused.
                let attached = match self.shared.drivers.attached() {
                    Ok(attached) => attached,
                    Err(reason) => {
                        outbox.push(&Reply::Refused { reason });
                        return;
                    }
                };
                let now = self.now();
                inner.scheduler.settle(now);
                match self
                    .shared
                    .arbiter
                    .status(&inner.scheduler, &attached, now.wall)
                {
                    Ok(status) => outbox.push(&Reply::Report {
                        status: Box::new(status),
                    }),
                    Err(error) => outbox.push(&Reply::Refused {
                        reason: error.to_string(),
                    }),
                }
            }
            Request::Maintain { mac, owner, reason } => {
                let mut inner = lock(&self.shared.inner);
                inner
                    .scheduler
                    .set_maintenance(oer_lab_records::maintenance::Maintenance {
                        mac,
                        owner,
                        reason,
                        since: self.now().wall,
                        unknown: Default::default(),
                    });
                let changed = self.persist(&inner);
                outbox.push(&Reply::Done { changed });
            }
            Request::EndMaintenance { mac } => {
                let mut inner = lock(&self.shared.inner);
                let changed = inner.scheduler.clear_maintenance(&mac);
                self.persist(&inner);
                self.pump(&mut inner);
                outbox.push(&Reply::Done { changed });
            }
            Request::MergeOwner { old, new } => {
                let mut inner = lock(&self.shared.inner);
                inner.scheduler.merge_owner(&old, &new);
                self.persist(&inner);
                match oer_lab_arbiter::history::rename_owner(
                    self.shared.arbiter.fs(),
                    &self.shared.history_path,
                    &old,
                    &new,
                ) {
                    Ok(()) => outbox.push(&Reply::Done { changed: true }),
                    Err(error) => outbox.push(&Reply::Refused {
                        reason: error.to_string(),
                    }),
                }
            }
            Request::ForgetOwner { name } => {
                let mut inner = lock(&self.shared.inner);
                let changed = inner.scheduler.forget_owner(&name);
                self.persist(&inner);
                outbox.push(&Reply::Done { changed });
            }
            Request::RecordFlash { owner, mac, image } => {
                let recorded = oer_board_identity::DeviceId::parse(&mac)
                    .map_err(|error| error.to_string())
                    .and_then(|mac| {
                        let journal = self.shared.arbiter.journal();
                        report_appended(
                            journal.path(),
                            journal
                                .record_flash(owner, &mac, &image)
                                .map_err(|error| error.to_string())?,
                        );
                        // The flash went past the board's crate: no receipt
                        // of an earlier write tells what the board runs.
                        oer_board_device::image::Store::open(self.shared.arbiter.shared_fs())
                            .and_then(|store| store.void(&mac))
                            .map_err(|error| error.to_string())
                    });
                match recorded {
                    Ok(()) => outbox.push(&Reply::Done { changed: true }),
                    Err(reason) => outbox.push(&Reply::Refused { reason }),
                }
            }
            Request::Record {
                owner,
                device,
                event,
            } => {
                let journal = self.shared.arbiter.journal();
                match journal.record_by(owner, device, event) {
                    Ok(appended) => {
                        report_appended(journal.path(), appended);
                        outbox.push(&Reply::Done { changed: true });
                    }
                    Err(error) => outbox.push(&Reply::Refused {
                        reason: error.to_string(),
                    }),
                }
            }
            Request::Preempt { lease, by, reason } => {
                let mut inner = lock(&self.shared.inner);
                let now = self.now();
                match inner.scheduler.preempt(lease, &by, &reason, now) {
                    Ok(()) => {
                        self.end(
                            &mut inner,
                            lease,
                            LeaseOutcome::PreemptedOnRequest,
                            Some(format!("preempted by {by}: {reason}")),
                        );
                        outbox.push(&Reply::Begun {
                            message: format!("lease #{lease} is being stopped"),
                        });
                    }
                    Err(error) => outbox.push(&Reply::Refused {
                        reason: error.to_string(),
                    }),
                }
            }
            Request::Return { resource } => {
                let recovery = {
                    let mut inner = lock(&self.shared.inner);
                    if inner.recovering.contains(&resource) {
                        outbox.push(&Reply::Refused {
                            reason: format!(
                                "{resource}'s last recovery still runs; return it once it ended"
                            ),
                        });
                        return;
                    }
                    inner.scheduler.release(&resource)
                };
                match recovery {
                    Some(recovery) => {
                        let mut inner = lock(&self.shared.inner);
                        self.persist(&inner);
                        self.spawn_recovery(&mut inner, recovery, None);
                        outbox.push(&Reply::Begun {
                            message: format!("{resource} is being recovered"),
                        });
                    }
                    None => outbox.push(&Reply::Refused {
                        reason: format!("{resource} is not unavailable"),
                    }),
                }
            }
        }
    }

    fn acquire(&self, connection: u64, request: LeaseRequest, outbox: &Outbox) {
        let mut inner = lock(&self.shared.inner);
        let busy = inner
            .tickets
            .values()
            .any(|(holder, _)| *holder == connection)
            || own_lease(&inner, connection).is_some();
        if busy {
            outbox.push(&Reply::Refused {
                reason: "this connection already waits for or holds a lease".to_owned(),
            });
            return;
        }
        if let Some(refusal) = refuse_unreadable(&request.claims) {
            outbox.push(&refusal);
            return;
        }
        if let Some(refusal) = refuse_choice(
            &inner.scheduler.resources(),
            (&request.claims, &request.one_of),
        ) {
            outbox.push(&refusal);
            return;
        }
        // A tool that acts on a board now is told at once; a run waits.
        let claims = match request.one_of.is_empty() {
            true => oer_lab_records::claims::normalize(&request.claims),
            false => request.claims.clone(),
        };
        if request.scenarios.is_empty()
            && request.maintenance.is_none()
            && let Some(refusal) = oer_lab_arbiter::maintenance::refuses_every(
                inner.scheduler.maintenance(),
                &request.owner,
                (&claims, &request.one_of),
            )
        {
            outbox.push(&Reply::Refused { reason: refusal });
            return;
        }
        let maintenance = request
            .maintenance
            .clone()
            .map(|reason| (request.owner.clone(), reason));
        let divisible = request.divisible;
        let history =
            oer_lab_arbiter::history::read(self.shared.arbiter.fs(), &self.shared.history_path)
                .unwrap_or_default();
        let estimate = oer_lab_arbiter::estimate(&request.work, &request.scenarios, &history).0;
        let client = inner
            .clients
            .get(&connection)
            .copied()
            .unwrap_or(ProcessIdentity {
                pid: 0,
                start_ticks: 0,
            });
        let ticket = inner.scheduler.enqueue(
            Queued {
                owner: request.owner,
                work: request.work,
                scenarios: request.scenarios,
                run: request.run,
                claims: request.claims,
                one_of: request.one_of,
                priority: if request.maintenance.is_some() {
                    Priority::Maintenance
                } else {
                    Priority::Ordinary
                },
                estimate,
                client,
            },
            self.now().wall,
        );
        inner.tickets.insert(ticket, (connection, divisible));
        if let Some(maintenance) = maintenance {
            inner.maintenance.insert(ticket, maintenance);
        }
        self.pump(&mut inner);
    }

    /// Join the lease `token` belongs to for `claims`, which the token
    /// must allow, and the one of `one_of` that it allows, where any is asked for; the joined client gets a token of
    /// its own allowing these only, so each level of delegation narrows.
    fn join(
        &self,
        connection: u64,
        token: &str,
        (claims, one_of): (&[Claim], &[Claim]),
        outbox: &Outbox,
    ) {
        if let Some(refusal) = refuse_unreadable(claims) {
            outbox.push(&refusal);
            return;
        }
        let mut inner = lock(&self.shared.inner);
        let found = inner.leases.iter_mut().find_map(|(id, lease)| {
            if lease.ending.is_some() {
                return None;
            }
            let allowed = if lease.token == token {
                lease.claims.clone()
            } else {
                lease.delegated.get(token)?.clone()
            };
            Some((*id, lease, allowed))
        });
        let Some((id, lease, allowed)) = found else {
            outbox.push(&Reply::Refused {
                reason: "the token names no lease that is still held".to_owned(),
            });
            return;
        };
        let chosen = one_of
            .iter()
            .find(|choice| covers(&allowed, std::slice::from_ref(choice)));
        if !one_of.is_empty() && chosen.is_none() {
            outbox.push(&Reply::Refused {
                reason: "the lease this command runs in holds no board that it takes".to_owned(),
            });
            return;
        }
        let claims = normalize(&claims.iter().chain(chosen).cloned().collect::<Vec<_>>());
        if !covers(&allowed, &claims) {
            outbox.push(&Reply::Refused {
                reason: "the token does not allow what this command claims".to_owned(),
            });
            return;
        }
        let child = format!("{}-{}", lease.token, lease.delegated.len() + 1);
        lease.delegated.insert(child.clone(), claims.clone());
        lease.joined.insert(connection, claims.clone());
        outbox.push(&Reply::Granted {
            lease: id,
            token: child,
            claims,
        });
    }

    fn start(&self, connection: u64, id: u64, operation: Operation, outbox: &Outbox) {
        let mut inner = lock(&self.shared.inner);
        let Some((lease_id, claims)) = serving_lease(&inner, connection) else {
            outbox.push(&Reply::Finished {
                id,
                result: Err("this connection holds no lease".to_owned()),
            });
            return;
        };
        let Some(outbox) = inner.connections.get(&connection).cloned() else {
            return;
        };
        let air = inner
            .leases
            .values()
            .filter(|lease| lease.ending.is_none())
            .flat_map(|lease| spectrum::ranges(&lease.claims))
            .collect();
        let Some(lease) = inner.leases.get_mut(&lease_id) else {
            return;
        };
        let preparing = lease.operations.contains_key(&Work::Preparation);
        let work = Work::Asked { connection, id };
        if lease.ending.is_some() || preparing || lease.operations.contains_key(&work) {
            outbox.push(&Reply::Finished {
                id,
                result: Err(
                    "the lease is being prepared or ending, or the operation exists".to_owned(),
                ),
            });
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let overrun = Arc::new(AtomicBool::new(false));
        let (input, receiver) = mpsc::sync_channel(INPUT_DEPTH);
        let owner = lease.owner.clone();
        lease.operations.insert(
            work,
            Running {
                stop: stop.clone(),
                input: Some(input),
                overrun: overrun.clone(),
            },
        );
        drop(inner);
        self.shared.changed.notify_all();
        let service = self.clone();
        let lost = Arc::new(Mutex::new(0));
        let io = OperationIo {
            output: Output {
                outbox: outbox.clone(),
                operation: id,
                lost: lost.clone(),
            },
            input: Input {
                receiver,
                outbox: outbox.clone(),
                operation: id,
            },
            stop,
            owner,
            air,
        };
        std::thread::spawn(move || {
            let mut result = service.shared.drivers.run(&operation, &claims, io);
            if overrun.load(Ordering::SeqCst) {
                result = Err(format!(
                    "the client sent input beyond its window of {INPUT_DEPTH} frames; the \
                     operation was stopped"
                ));
            }
            if let Err(error) = &result {
                eprintln!("lab-service: lease #{lease_id}: an operation failed: {error}");
            }
            let lost = *lock(&lost);
            if lost > 0 {
                outbox.push(&Reply::Lost { id, bytes: lost });
            }
            outbox.push(&Reply::Finished { id, result });
            service.finished(lease_id, work);
        });
    }

    /// `work` under `lease` returned.
    fn finished(&self, lease: u64, work: Work) {
        let mut inner = lock(&self.shared.inner);
        if let Some(held) = inner.leases.get_mut(&lease) {
            held.operations.remove(&work);
        }
        self.settle(&mut inner, lease);
    }

    /// An operation of lease `lease` left it: an ending lease without
    /// operations is released.
    fn settle(&self, inner: &mut Inner, lease: u64) {
        if let Some(held) = inner.leases.get(&lease)
            && let Some(outcome) = held.ending
            && held.operations.is_empty()
        {
            self.release(inner, lease, outcome);
        }
        self.shared.changed.notify_all();
    }

    /// Connection `connection` ended: its ticket leaves the queue, its
    /// lease ends, and the operations it started under another lease stop.
    fn disconnected(&self, connection: u64) {
        let mut inner = lock(&self.shared.inner);
        inner.connections.remove(&connection);
        inner.clients.remove(&connection);
        let tickets = inner
            .tickets
            .iter()
            .filter(|(_, (holder, _))| *holder == connection)
            .map(|(ticket, _)| *ticket)
            .collect::<Vec<_>>();
        for ticket in tickets {
            inner.tickets.remove(&ticket);
            inner.maintenance.remove(&ticket);
            inner.scheduler.leave(ticket);
        }
        if let Some(lease) = own_lease(&inner, connection) {
            self.end(&mut inner, lease, LeaseOutcome::Abandoned, None);
        }
        inner
            .closing
            .retain(|_, closing| closing.connection != connection);
        for lease in inner.leases.values_mut() {
            lease.joined.remove(&connection);
            for (work, running) in &mut lease.operations {
                if matches!(work, Work::Asked { connection: asker, .. } if *asker == connection) {
                    running.stop.store(true, Ordering::SeqCst);
                    running.input = None;
                }
            }
        }
        self.persist(&inner);
        self.pump(&mut inner);
    }

    /// End lease `lease` with `outcome`; `revoked` tells its client why the
    /// service ended it. Its operations stop first.
    fn end(&self, inner: &mut Inner, lease: u64, outcome: LeaseOutcome, revoked: Option<String>) {
        let Some(held) = inner.leases.get_mut(&lease) else {
            return;
        };
        if held.ending.is_some() {
            return;
        }
        held.ending = Some(outcome);
        for running in held.operations.values_mut() {
            running.stop.store(true, Ordering::SeqCst);
            running.input = None;
        }
        let connection = held.connection;
        let idle = held.operations.is_empty();
        if let (Some(reason), Some(outbox)) = (revoked, inner.connections.get(&connection)) {
            outbox.push(&Reply::Revoked { reason });
        }
        if idle {
            self.release(inner, lease, outcome);
        }
        self.shared.changed.notify_all();
    }

    /// Lease `lease`'s operations all returned: end it in the scheduler and
    /// recover its resources.
    fn release(&self, inner: &mut Inner, lease: u64, outcome: LeaseOutcome) {
        let Some(held) = inner.leases.remove(&lease) else {
            return;
        };
        let Some(ended) = inner.scheduler.end(lease, outcome, self.now()) else {
            return;
        };
        self.persist(inner);
        if let Err(error) = oer_lab_arbiter::history::append(
            self.shared.arbiter.fs(),
            &self.shared.history_path,
            &ended.record,
        ) {
            eprintln!("lab-service: cannot record lease #{lease}: {error}");
        }
        inner.closing.insert(
            lease,
            Closing {
                connection: held.connection,
                waiting: ended
                    .recoveries
                    .iter()
                    .map(|recovery| recovery.resource.clone())
                    .collect(),
                unavailable: Vec::new(),
            },
        );
        for recovery in ended.recoveries {
            self.spawn_recovery(inner, recovery, Some(lease));
        }
        self.closed(inner, lease, None);
        self.pump(inner);
    }

    /// The recovery of `resource` that lease `lease` left ended, leaving it
    /// unavailable for `unavailable`: once every one ended, the lease's
    /// client hears it.
    fn closed(&self, inner: &mut Inner, lease: u64, ended: Option<(&str, Option<String>)>) {
        let Some(closing) = inner.closing.get_mut(&lease) else {
            return;
        };
        if let Some((resource, unavailable)) = ended {
            closing.waiting.remove(resource);
            if let Some(reason) = unavailable {
                closing.unavailable.push((resource.to_owned(), reason));
            }
        }
        if !closing.waiting.is_empty() {
            return;
        }
        let Some(closing) = inner.closing.remove(&lease) else {
            return;
        };
        if let Some(outbox) = inner.connections.get(&closing.connection) {
            outbox.push(&Reply::Ended {
                unavailable: closing.unavailable,
            });
        }
    }

    /// Run `recovery` by its driver, for the lease `lease` that left it.
    /// Its mark in `recovering` stays while the driver runs, also past the
    /// deadline: nothing else touches the resource until the driver
    /// returns. The driver's thread removes the mark and applies the
    /// confirmation under one lock, so the resource is never ready, and so
    /// granted and released again, while this recovery still holds it, and
    /// a drain hears the end only after the confirmation's persist: once
    /// it is persisted when the write succeeds. A failed write is reported
    /// on standard error, and the drain is answered all the same. A driver
    /// past the deadline leaves the resource unavailable.
    fn spawn_recovery(&self, inner: &mut Inner, recovery: Recovery, lease: Option<u64>) {
        if inner.recovering.contains(&recovery.resource) {
            // The running recovery's result is stale; a person returns the
            // resource once it ends.
            if let Some(lease) = lease {
                self.closed(
                    inner,
                    lease,
                    Some((
                        &recovery.resource,
                        Some("its earlier recovery still runs".to_owned()),
                    )),
                );
            }
            return;
        }
        inner.recovering.insert(recovery.resource.clone());
        // The driver's thread holds the sender: its end closes the mailbox.
        let (driving, returned) = oer_host_os_clock::mailbox::<std::convert::Infallible>();
        let driver = self.clone();
        let running = recovery.clone();
        std::thread::spawn(move || {
            // A driver that panics confirms nothing: its resource is left
            // unavailable for that, and its mark goes, so a person can
            // return it.
            let confirmation = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                match driver.held(&running.resource, "the LAB service, which resets it") {
                    Ok(()) => driver.shared.drivers.recover(&running),
                    // Somebody goes past the service: the board is not the service's to reset, and is what
                    // that one leaves. The next lease finds it held, or free.
                    Err(why) => {
                        eprintln!("lab-service: {} is left as it is: {why}", running.resource);
                        Confirmation::Ready
                    }
                }
            }))
            .unwrap_or_else(|_| Confirmation::Unavailable {
                reason: "its recovery's driver ended without a confirmation".to_owned(),
                emission: oer_lab_records::readiness::Emission::Unknown,
            });
            {
                let mut inner = lock(&driver.shared.inner);
                driver.recovered(&mut inner, &running, lease, confirmation);
            }
            drop(driving);
            driver.published(running);
        });
        let service = self.clone();
        std::thread::spawn(move || {
            let clock = &*service.shared.wait_clock;
            let deadline = clock
                .now()
                .saturating_add(oer_host_os_clock::span(RECOVERY_DEADLINE));
            match returned.receive(clock, deadline) {
                Received::Message(never) => match never {},
                // The driver returned in time and applied its confirmation.
                Received::Closed => {}
                Received::Deadline => {
                    let mut inner = lock(&service.shared.inner);
                    service.overdue(&mut inner, &recovery, lease);
                }
            }
        });
    }

    /// The driver of `recovery` returned `confirmation`: its mark goes, and
    /// the confirmation ends its part of `lease` unless the deadline came
    /// first and left the resource unavailable.
    fn recovered(
        &self,
        inner: &mut Inner,
        recovery: &Recovery,
        lease: Option<u64>,
        confirmation: Confirmation,
    ) {
        inner.recovering.remove(&recovery.resource);
        // Before anybody hears that it is ready.
        if let Some(hold) = inner.held.remove(&recovery.resource)
            && let Err(error) = hold.release()
        {
            eprintln!("lab-service: {} is held still: {error}", recovery.resource);
        }
        self.confirmed(inner, recovery, lease, confirmation);
        self.shared.changed.notify_all();
        self.pump(inner);
    }

    /// The driver of `recovery` did not return within the deadline: its
    /// resource is left unavailable and its part of `lease` ends, unless
    /// the driver returned first. The mark stays until the driver returns.
    fn overdue(&self, inner: &mut Inner, recovery: &Recovery, lease: Option<u64>) {
        self.confirmed(
            inner,
            recovery,
            lease,
            Confirmation::Unavailable {
                reason: format!(
                    "its recovery did not finish within {}",
                    oer_lab_records::status::format_duration(RECOVERY_DEADLINE)
                ),
                emission: oer_lab_records::readiness::Emission::Unknown,
            },
        );
        self.pump(inner);
    }

    /// Apply `confirmation` of `recovery`, persisting it before anything
    /// else hears it (a failed write is reported, and not retried), and end
    /// its part of `lease`. Only the first of the
    /// driver's return and the deadline confirms: the scheduler takes one
    /// confirmation of a generation, and refuses the other.
    fn confirmed(
        &self,
        inner: &mut Inner,
        recovery: &Recovery,
        lease: Option<u64>,
        confirmation: Confirmation,
    ) {
        let unavailable = match &confirmation {
            Confirmation::Ready => None,
            Confirmation::Unavailable { reason, .. } => Some(reason.clone()),
        };
        if !inner.scheduler.confirm(recovery, confirmation) {
            return;
        }
        self.persist(inner);
        if let Some(lease) = lease {
            self.closed(inner, lease, Some((&recovery.resource, unavailable)));
        }
    }

    /// A recovery worker's step once it published its confirmation of
    /// `recovery`, before it returns.
    fn published(&self, recovery: Recovery) {
        let AfterConfirmation::Reports(reports) = &self.shared.after_confirmation else {
            return;
        };
        let (release, released) = mpsc::sync_channel(0);
        // A receiver that is gone hears no report and holds no worker: the
        // worker returns.
        if reports
            .send(Held {
                recovery,
                _release: release,
            })
            .is_ok()
        {
            // Nothing is ever sent: the receive returns when the `Held` is
            // let go.
            let Err(mpsc::RecvError) = released.recv();
        }
    }

    /// Grant what can be granted and tell the waiting clients.
    fn pump(&self, inner: &mut Inner) {
        let now = self.now();
        if let Mode::Retiring { .. } = inner.mode {
            return;
        }
        let mut next_token = inner.next_token;
        let named = oer_lab_records::moments::millis::of(now.wall);
        let granted = inner.scheduler.grant(now, &mut || {
            next_token += 1;
            format!("{named:x}-{next_token:x}")
        });
        inner.next_token = next_token;
        if !granted.is_empty() && !self.persist(inner) {
            // A grant the service could not record would be forgotten by a
            // restart: it is refused, and its resources recovered.
            for grant in granted {
                if let Some((connection, _)) = inner.tickets.remove(&grant.lease)
                    && let Some(outbox) = inner.connections.get(&connection)
                {
                    outbox.push(&Reply::Refused {
                        reason: "the LAB service cannot record its state".to_owned(),
                    });
                }
                if let Some(ended) = inner
                    .scheduler
                    .end(grant.lease, LeaseOutcome::Abandoned, now)
                {
                    for recovery in ended.recoveries {
                        self.spawn_recovery(inner, recovery, None);
                    }
                }
            }
            self.shared.changed.notify_all();
            return;
        }
        for grant in granted {
            inner.maintenance.remove(&grant.lease);
            let Some((connection, divisible)) = inner.tickets.remove(&grant.lease) else {
                continue;
            };
            let Some(holder) = inner
                .scheduler
                .holder(grant.lease)
                .map(|holder| (holder.0.to_owned(), holder.1.to_owned(), holder.2.to_vec()))
            else {
                continue;
            };
            inner.leases.insert(
                grant.lease,
                Lease {
                    connection,
                    token: grant.token.clone(),
                    owner: holder.0,
                    work: holder.1,
                    claims: holder.2,
                    divisible,
                    yield_asked: false,
                    ending: None,
                    joined: Default::default(),
                    delegated: BTreeMap::new(),
                    operations: BTreeMap::new(),
                },
            );
            if !inner.connections.contains_key(&connection) {
                // The client left between its grant and this notice.
                self.end(inner, grant.lease, LeaseOutcome::Abandoned, None);
                continue;
            }
            self.prepare(inner, grant.lease, connection, grant.token, grant.resources);
        }
        // A waiting maintenance request preempts every holder it conflicts with.
        for (lease, ticket) in inner.scheduler.maintenance_conflicts() {
            let Some((by, reason)) = inner.maintenance.get(&ticket).cloned() else {
                continue;
            };
            if inner.scheduler.preempt(lease, &by, &reason, now).is_ok() {
                self.end(
                    inner,
                    lease,
                    LeaseOutcome::PreemptedOnRequest,
                    Some(format!("stand maintenance by {by}: {reason}")),
                );
            }
        }
        self.tell(inner);
        self.shared.changed.notify_all();
    }

    /// Tell each client whose request waits what it waits for, and again whenever that is another.
    fn tell(&self, inner: &mut Inner) {
        let Inner {
            tickets,
            told,
            scheduler,
            connections,
            ..
        } = inner;
        told.retain(|ticket, _| tickets.contains_key(ticket));
        if tickets.is_empty() {
            return;
        }
        // A name is for the reader alone: without the stand file a board is its MAC.
        let stand = self.shared.arbiter.stand().ok();
        let name = |resource: &str| {
            let mac = resource.strip_prefix("board:");
            let id = mac.and_then(|mac| stand.as_ref()?.board_by_mac(mac));
            id.map_or_else(
                || mac.unwrap_or(resource).to_owned(),
                |board| board.id.clone(),
            )
        };
        for (ticket, (connection, _)) in &*tickets {
            let Some(waiting) = scheduler.waits_for(*ticket, &name) else {
                continue;
            };
            let known = told
                .get(ticket)
                .is_some_and(|told| told.is_for_the_same(&waiting));
            if waiting.waits.is_empty() || known {
                continue;
            }
            if let Some(outbox) = connections.get(connection) {
                outbox.push(&Reply::Waiting {
                    ticket: *ticket,
                    waiting: waiting.clone(),
                });
            }
            told.insert(*ticket, waiting);
        }
    }

    /// Hold `resource`, if it is a board that is not held yet, for `by`: from here to the end of its recovery
    /// nobody goes past the service to it.
    fn held(&self, resource: &str, by: &str) -> std::result::Result<(), NotHeld> {
        let Some(mac) = resource.strip_prefix("board:") else {
            return Ok(());
        };
        let mut inner = lock(&self.shared.inner);
        if inner.held.contains_key(resource) {
            return Ok(());
        }
        let mac = DeviceId::parse(mac).map_err(NotHeld::Unknown)?;
        let hold = self.shared.holds.hold(&mac, by)?;
        inner.held.insert(resource.to_owned(), hold);
        Ok(())
    }

    /// Make the resources lease `lease` was just granted ready for it, then
    /// tell its client. Until then the preparation is the lease's
    /// operation: an ending lease waits for it. A resource that could not be
    /// prepared is left unavailable and the lease is refused.
    fn prepare(
        &self,
        inner: &mut Inner,
        lease: u64,
        connection: u64,
        token: String,
        resources: Vec<(String, u64)>,
    ) {
        let Some(held) = inner.leases.get_mut(&lease) else {
            return;
        };
        let claims = held.claims.clone();
        let by = format!("lease #{lease} of {}: {}", held.owner, held.work);
        let stop = Arc::new(AtomicBool::new(false));
        held.operations.insert(
            Work::Preparation,
            Running {
                stop: stop.clone(),
                input: None,
                overrun: Arc::new(AtomicBool::new(false)),
            },
        );
        let service = self.clone();
        std::thread::spawn(move || {
            let failed = resources.iter().find_map(|(resource, _)| {
                if stop.load(Ordering::SeqCst) {
                    return None;
                }
                if let Err(why) = service.held(resource, &by) {
                    return Some((resource.clone(), why.to_string()));
                }
                service
                    .shared
                    .drivers
                    .prepare(resource, &claims)
                    .err()
                    .map(|reason| (resource.clone(), reason))
            });
            let mut inner = lock(&service.shared.inner);
            let outbox = inner.connections.get(&connection).cloned();
            // The preparation leaves the lease's operations before the
            // client hears anything: its first operation is never refused
            // as early.
            if let Some(held) = inner.leases.get_mut(&lease) {
                held.operations.remove(&Work::Preparation);
            }
            match failed {
                None => {
                    if let Some(outbox) = outbox
                        && inner
                            .leases
                            .get(&lease)
                            .is_some_and(|held| held.ending.is_none())
                    {
                        outbox.push(&Reply::Granted {
                            lease,
                            token,
                            claims,
                        });
                    }
                }
                // The lease's end parks the resource again; the client
                // hears why its lease was refused.
                Some((resource, reason)) => {
                    if let Some(outbox) = outbox {
                        outbox.push(&Reply::Refused {
                            reason: format!("{resource} could not be made ready: {reason}"),
                        });
                    }
                    service.end(&mut inner, lease, LeaseOutcome::Abandoned, None);
                }
            }
            service.settle(&mut inner, lease);
        });
    }

    /// End the leases at the hard limit and ask divisible work held for its
    /// slice to yield to a waiter with a higher balance.
    pub fn tick(&self) {
        let mut inner = lock(&self.shared.inner);
        let now = self.now();
        for (lease, due) in inner.scheduler.due(now, MIN_SLICE, HARD_LIMIT) {
            match due {
                Due::HardLimit => self.end(
                    &mut inner,
                    lease,
                    LeaseOutcome::HardLimit,
                    Some(format!(
                        "the lease reached the hard limit of {}",
                        oer_lab_records::status::format_duration(HARD_LIMIT)
                    )),
                ),
                Due::Yield { waiter, balance } => {
                    let Some(held) = inner.leases.get_mut(&lease) else {
                        continue;
                    };
                    if !held.divisible || held.yield_asked || held.ending.is_some() {
                        continue;
                    }
                    held.yield_asked = true;
                    let connection = held.connection;
                    if let Some(outbox) = inner.connections.get(&connection) {
                        outbox.push(&Reply::Yield {
                            reason: format!("{waiter} waits with a higher balance ({balance})"),
                        });
                    }
                }
            }
        }
        self.persist(&inner);
        self.shared.changed.notify_all();
    }

    /// Persist the scheduler state; false, reported, when it failed.
    fn persist(&self, inner: &Inner) -> bool {
        match inner
            .scheduler
            .save(self.shared.arbiter.fs(), &self.shared.state_path)
        {
            Ok(()) => true,
            Err(error) => {
                eprintln!("lab-service: cannot persist its state: {error}");
                false
            }
        }
    }
}

/// A range of the air that cannot be read orders its lease against no other: it is refused here.
fn refuse_unreadable(claims: &[Claim]) -> Option<Reply> {
    spectrum::unreadable(claims).map(|claim| Reply::Refused {
        reason: format!("`{}` names no range of the air", claim.resource),
    })
}

/// Refuse a choice of anything but whole boards of the stand's `resources`, or of one that is claimed already.
fn refuse_choice(
    resources: &[(String, oer_lab_records::readiness::Readiness)],
    (claims, one_of): (&[Claim], &[Claim]),
) -> Option<Reply> {
    let is_a_choice = |claim: &Claim| {
        claim.mode == oer_lab_records::claims::Mode::Exclusive
            && claim.resource.starts_with("board:")
            && resources.iter().any(|(name, _)| *name == claim.resource)
            && !covers(claims, std::slice::from_ref(claim))
    };
    one_of
        .iter()
        .find(|claim| !is_a_choice(claim))
        .map(|claim| Reply::Refused {
            reason: format!("`{}` is no board that is left to choose", claim.resource),
        })
}

/// Running operation `id` of connection `connection`.
fn running(inner: &Inner, connection: u64, id: u64) -> Option<&Running> {
    inner
        .leases
        .values()
        .find_map(|lease| lease.operations.get(&Work::Asked { connection, id }))
}

fn running_mut(inner: &mut Inner, connection: u64, id: u64) -> Option<&mut Running> {
    inner
        .leases
        .values_mut()
        .find_map(|lease| lease.operations.get_mut(&Work::Asked { connection, id }))
}

/// The lease connection `connection` acquired.
fn own_lease(inner: &Inner, connection: u64) -> Option<u64> {
    inner
        .leases
        .iter()
        .find(|(_, lease)| lease.connection == connection && lease.ending.is_none())
        .map(|(id, _)| *id)
}

/// The lease connection `connection` works under and the claims it holds
/// there: its own lease, or the one it joined for the claims it joined for.
fn serving_lease(inner: &Inner, connection: u64) -> Option<(u64, Vec<Claim>)> {
    inner.leases.iter().find_map(|(id, lease)| {
        if lease.ending.is_some() {
            return None;
        }
        if lease.connection == connection {
            return Some((*id, lease.claims.clone()));
        }
        lease
            .joined
            .get(&connection)
            .map(|claims| (*id, claims.clone()))
    })
}

fn status(inner: &Inner) -> Status {
    Status {
        holders: inner
            .leases
            .iter()
            .map(|(lease, held)| HolderStatus {
                lease: *lease,
                owner: held.owner.clone(),
                work: held.work.clone(),
                ending: held.ending.is_some(),
                operations: held
                    .operations
                    .keys()
                    .filter(|work| **work != Work::Preparation)
                    .count(),
            })
            .collect(),
        waiting: inner.tickets.keys().copied().collect(),
        recovering: inner.recovering.iter().cloned().collect(),
        resources: inner.scheduler.resources(),
    }
}

/// Report on the service's standard error a torn tail that a write to the
/// board journal at `log` cut off and kept beside it. The tail is an
/// earlier writer's record, not the client's, so no answer carries it.
pub(crate) fn report_cut(log: &std::path::Path, repair: Repair) {
    match repair {
        Repair::Clean => {}
        Repair::Cut(kept) => eprintln!("{}", cut_report(log, &kept)),
    }
}

/// Report on the service's standard error what an append to the board
/// journal at `log` found beside the event it wrote: a torn tail it cut
/// ([`report_cut`]), the trim after it (its cut, or its failure) and a
/// release of the journal's lock that failed after the event was written.
pub(crate) fn report_appended(log: &std::path::Path, appended: Appended) {
    report_cut(log, appended.repair);
    match appended.trim {
        Trim::NotNeeded => {}
        Trim::Done(repair) => report_cut(log, repair),
        Trim::Failed(error) => eprintln!(
            "lab-service: the event is appended to {}; its trim failed and it keeps its size: \
             {error}",
            log.display()
        ),
    }
    if let Released::NotUnlocked(error) = appended.released {
        eprintln!(
            "lab-service: the event is appended to {}; its lock was not released: {error}",
            log.display()
        );
    }
}

/// The line that reports the cut of `log`'s torn tail into `kept`.
fn cut_report(log: &std::path::Path, kept: &Kept) -> String {
    format!(
        "lab-service: {} ended in a torn tail of {} bytes; it was cut off and kept in {}",
        log.display(),
        kept.bytes,
        kept.path.display()
    )
}

#[cfg(test)]
mod tests;
