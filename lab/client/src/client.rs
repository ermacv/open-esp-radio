//! A client of the service: the connection a command holds its lease by.
//! Dropping it ends the lease the way a lost client does.
//!
//! One reader thread sorts the service's frames: an operation's output,
//! loss reports, input credits and end go to that operation, every other
//! reply to the request waiting for it.

use std::{
    collections::BTreeMap,
    io::{self, Read, Write},
    os::unix::net::UnixStream,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, mpsc},
    time::Duration,
};

use oer_lab_records::{claims::Claim, waiting::Waiting};

use crate::protocol::{
    Frame, INPUT_WINDOW, LeaseRequest, Operation, PROTOCOL, Reply, Request, Status,
};

pub type Result<T> = std::result::Result<T, String>;

/// Output an operation may have waiting for its reader in this client; more
/// is dropped and counted, never waited for, so a slow reader never holds
/// the replies behind it.
pub const ROUTE_BUDGET: usize = 1 << 20;
/// How often a client waiting for its lease looks whether it was cancelled.
const WAIT_POLL: Duration = Duration::from_millis(200);

/// The exit code of a command whose work passed and whose lease's end did
/// not ([`Ended::exit_code`]).
pub const LEASE_END_FAILED: u8 = 3;

/// How a lease's end answered.
#[must_use = "a lease's end that left resources unavailable is reported where a person reads it"]
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Ended {
    /// Every resource's recovery confirmed it ready, or the lease was not
    /// this client's to end (joined, or ended before).
    Clean,
    /// The lease ended with these resources left unavailable, each with
    /// why; the scheduler keeps each one out until a person returns it.
    Unavailable(Vec<(String, String)>),
    /// No end was heard: the service refused the release, or the
    /// connection failed. The service ends a lost client's lease all the
    /// same; what it recovered is not known here.
    Unheard(String),
}

impl Ended {
    /// The line a person reads about the end; none for a clean one.
    pub fn report(&self) -> Option<String> {
        match self {
            Self::Clean => None,
            Self::Unavailable(unavailable) => Some(format!(
                "the lease ended with {} left unavailable",
                unavailable
                    .iter()
                    .map(|(resource, reason)| format!("{resource} ({reason})"))
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
            Self::Unheard(reason) => Some(format!("the lease's end was not heard: {reason}")),
        }
    }

    /// The command's exit code after work that answered `work`: the work's
    /// own code, unless the work passed (0) and the end was not clean:
    /// then [`LEASE_END_FAILED`].
    pub fn exit_code(&self, work: std::process::ExitCode) -> std::process::ExitCode {
        match self {
            Self::Unavailable(_) | Self::Unheard(_) if work == std::process::ExitCode::SUCCESS => {
                std::process::ExitCode::from(LEASE_END_FAILED)
            }
            Self::Clean | Self::Unavailable(_) | Self::Unheard(_) => work,
        }
    }

    /// The end as a result, for a caller whose work and end fail alike
    /// (a scenario's harness): the report as the error.
    pub fn into_result(self) -> Result<()> {
        match self.report() {
            None => Ok(()),
            Some(report) => Err(report),
        }
    }
}

pub struct Client {
    stream: UnixStream,
    writer: Arc<Mutex<UnixStream>>,
    replies: mpsc::Receiver<Reply>,
    routes: Arc<Mutex<BTreeMap<u64, Route>>>,
    notices: Arc<Mutex<Notices>>,
    next_operation: u64,
    /// The client works under an enclosing command's lease.
    joined: bool,
    /// The lease was released and its end heard.
    released: bool,
    /// The token of the lease this client holds or joined, for the
    /// commands it runs.
    token: Option<String>,
}

/// What the service said about the lease outside the replies.
#[derive(Default)]
struct Notices {
    /// Why the service ended the lease.
    revoked: Option<String>,
    /// Why divisible work should yield.
    yield_reason: Option<String>,
}

/// What an operation's client receives.
#[derive(Debug)]
pub enum Event {
    Output(Vec<u8>),
    /// The operation is ready (`Reply::Ready`), in order with its output.
    Ready,
    /// Output dropped for a slow reader, in bytes.
    Lost(u64),
    Finished(Result<serde_json::Value>),
}

/// A lease the client holds.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Granted {
    pub lease: u64,
    /// Lets a command inside the lease join it.
    pub token: String,
    /// What it holds, the board that was chosen for it among them.
    pub claims: Vec<Claim>,
}

/// What one that waits for a lease hears.
#[derive(Clone, Copy, Debug)]
pub enum Waited<'a> {
    /// What it waits for now: said first, and again whenever that is another.
    For(&'a Waiting),
    /// It waits still: said a few times a second.
    Still,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Where the reader sends an operation's frames.
struct Route {
    events: Arc<RouteQueue>,
    credits: Arc<Credits>,
}

/// What waits for an operation's reader: its output within the budget, the
/// output lost beyond it, and its end, which is never lost.
#[derive(Default)]
struct RouteQueue {
    state: Mutex<RouteState>,
    changed: Condvar,
}

#[derive(Default)]
struct RouteState {
    output: std::collections::VecDeque<Queued>,
    bytes: usize,
    lost: u64,
    finished: Option<Result<serde_json::Value>>,
    /// The service went away before the operation finished.
    closed: bool,
}

/// What waits in an operation's output queue: its bytes, and its
/// readiness in order with them.
enum Queued {
    Bytes(Vec<u8>),
    Ready,
}

impl RouteQueue {
    fn output(&self, bytes: Vec<u8>) {
        let mut state = lock(&self.state);
        if state.bytes.saturating_add(bytes.len()) > ROUTE_BUDGET {
            state.lost = state.lost.saturating_add(bytes.len() as u64);
        } else {
            state.bytes += bytes.len();
            state.output.push_back(Queued::Bytes(bytes));
        }
        self.changed.notify_all();
    }

    /// The operation is ready: never dropped, unlike output.
    fn ready(&self) {
        lock(&self.state).output.push_back(Queued::Ready);
        self.changed.notify_all();
    }

    fn lost(&self, bytes: u64) {
        let mut state = lock(&self.state);
        state.lost = state.lost.saturating_add(bytes);
        self.changed.notify_all();
    }

    fn finish(&self, result: Result<serde_json::Value>) {
        lock(&self.state).finished = Some(result);
        self.changed.notify_all();
    }

    fn close(&self) {
        lock(&self.state).closed = true;
        self.changed.notify_all();
    }

    /// The next event: output and readiness in their order first, then a
    /// loss, then the end.
    fn next(&self) -> Event {
        let mut state = lock(&self.state);
        loop {
            match state.output.pop_front() {
                Some(Queued::Bytes(bytes)) => {
                    state.bytes = state.bytes.saturating_sub(bytes.len());
                    return Event::Output(bytes);
                }
                Some(Queued::Ready) => return Event::Ready,
                None => {}
            }
            if state.lost > 0 {
                return Event::Lost(std::mem::take(&mut state.lost));
            }
            if let Some(result) = state.finished.take() {
                return Event::Finished(result);
            }
            if state.closed {
                return Event::Finished(Err("the LAB service closed the connection".to_owned()));
            }
            state = self
                .changed
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
}

/// The input frames an operation may still be sent, until it finished.
#[derive(Default)]
struct Credits {
    state: Mutex<(usize, bool)>,
    changed: Condvar,
}

impl Credits {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new((INPUT_WINDOW, false)),
            changed: Condvar::new(),
        })
    }

    fn grant(&self) {
        let mut state = lock(&self.state);
        state.0 = state.0.saturating_add(1);
        self.changed.notify_all();
    }

    fn finish(&self) {
        lock(&self.state).1 = true;
        self.changed.notify_all();
    }

    /// Take one credit, waiting for the operation to return one; an error
    /// once it finished.
    fn take(&self) -> Result<()> {
        let mut state = lock(&self.state);
        loop {
            if state.1 {
                return Err("the operation finished".to_owned());
            }
            if state.0 > 0 {
                state.0 -= 1;
                return Ok(());
            }
            state = self
                .changed
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
}

/// How long the service has to answer a hello, and how long until a person hears that it is waited for. The
/// socket is systemd's, which takes a connection while the service is down or starts, so a taken connection
/// says nothing of the service. One that answers that somebody holds the stand has answered.
const GREETING: Duration = Duration::from_secs(20);
const GREETING_SAID: Duration = Duration::from_secs(2);

/// The first thing that `receive` gives within [`GREETING`]; `say` is called once, where it takes longer than
/// [`GREETING_SAID`].
fn first_answer<T>(
    mut receive: impl FnMut(Duration) -> std::result::Result<T, mpsc::RecvTimeoutError>,
    say: impl FnOnce(),
) -> Result<T> {
    let mut answer = receive(GREETING_SAID);
    if matches!(answer, Err(mpsc::RecvTimeoutError::Timeout)) {
        say();
        answer = receive(GREETING.saturating_sub(GREETING_SAID));
    }
    answer.map_err(|why| match why {
        mpsc::RecvTimeoutError::Timeout => format!(
            "the LAB service took the connection and said nothing for {} s",
            GREETING.as_secs()
        ),
        mpsc::RecvTimeoutError::Disconnected => "the LAB service closed the connection".to_owned(),
    })
}

/// How the service answered a hello.
pub enum Greeting {
    /// Served by run `run`; `holder` names whose lease or queue kept a
    /// service of another run from ending.
    Served {
        client: Client,
        run: String,
        holder: Option<String>,
    },
    /// The service ends: the client publishes its run and connects again.
    Retiring,
    /// It serves no client of this kind, and says why.
    Refused(String),
    /// The client's protocol differs and the service of `run` holds a lease
    /// or a queue: the client waits for `holder`.
    Busy {
        protocol: u32,
        run: String,
        holder: String,
    },
}

/// Make what a lease of `claims` needs of the caller's checkout, before the lease is asked for: the laptop's radio
/// works by programs that `cargo stand fixture` builds, or finds that nothing changed. Its programs start under
/// `parent`.
///
/// # Errors
/// It could not be made.
pub fn prepare(parent: oer_host_os_process::Parent, claims: &[Claim]) -> Result<()> {
    if !claims
        .iter()
        .any(|claim| claim.resource == oer_lab_records::readiness::LAPTOP)
    {
        return Ok(());
    }
    ["build-hostapd", "build-udhcpc"]
        .into_iter()
        .try_for_each(|build| {
            oer_host_os_process::run(
                parent,
                oer_host_os_process::Program::new("cargo").args(["stand", "fixture", build]),
            )
            .map_err(|error| format!("`cargo stand fixture {build}` failed: {error}"))
        })
}

/// The outcome of the first `cargo stand follow` this process runs.
static FOLLOWED: std::sync::OnceLock<Result<()>> = std::sync::OnceLock::new();

/// Have the service follow the caller's tree.
fn follow(parent: oer_host_os_process::Parent) -> Result<()> {
    oer_host_os_process::run(
        parent,
        oer_host_os_process::Program::new("cargo").args(["stand", "follow"]),
    )
    .map_err(|error| format!("`cargo stand follow` failed: {error}"))
}

impl Client {
    /// Connect to the service as `client`, once the service follows this
    /// tree: the first connection of the process runs `cargo stand follow`
    /// in it, which ends a service of another run or protocol when it holds
    /// nothing and starts this tree's (`oer-lab-stand`). A command builds for minutes between two connections, and
    /// another tree's service may have come meanwhile: one that does not take this client is followed again, once.
    pub fn open(parent: oer_host_os_process::Parent, client: &str) -> Result<Self> {
        FOLLOWED.get_or_init(|| follow(parent)).clone()?;
        let connect = || Self::connect(Self::stream()?, client);
        connect().or_else(|_| {
            follow(parent)?;
            connect()
        })
    }

    /// A stream to the service's socket.
    pub fn stream() -> Result<UnixStream> {
        let socket = oer_lab_model::paths::socket().map_err(|error| error.to_string())?;
        UnixStream::connect(&socket).map_err(|error| {
            format!(
                "nobody is at the LAB service's socket {}: {error}",
                socket.display()
            )
        })
    }

    /// Greet the service on `stream` as `client` without a run of its own:
    /// served by any run of this protocol; refused otherwise.
    pub fn connect(stream: UnixStream, client: &str) -> Result<Self> {
        match Self::greet(stream, client, None)? {
            Greeting::Served { client, .. } => Ok(client),
            Greeting::Retiring => Err("the LAB service is ending; connect again".to_owned()),
            Greeting::Refused(reason) => Err(reason),
            Greeting::Busy {
                protocol,
                run,
                holder,
            } => Err(format!(
                "the LAB service runs protocol {protocol} (run {run}) for {holder}; this client \
                 speaks {PROTOCOL}: wait for its release"
            )),
        }
    }

    /// Greet the service on `stream` as `client`, asking for run `run`
    /// (`cargo stand`'s own) or for any run of this protocol (`None`).
    pub fn greet(stream: UnixStream, client: &str, run: Option<&str>) -> Result<Greeting> {
        let failed = |error: io::Error| error.to_string();
        let writer = stream.try_clone().map_err(failed)?;
        let mut reader = stream.try_clone().map_err(failed)?;
        let (replies_in, replies) = mpsc::channel();
        let routes = Arc::new(Mutex::new(BTreeMap::<u64, Route>::new()));
        let notices = Arc::new(Mutex::new(Notices::default()));
        let (thread_routes, thread_notices) = (routes.clone(), notices.clone());
        std::thread::spawn(move || {
            while let Ok(Some(frame)) = Frame::read(&mut reader) {
                let reply = match frame {
                    Frame::Data { operation, bytes } => {
                        // Never waited for: the replies behind it go on.
                        let route = lock(&thread_routes)
                            .get(&operation)
                            .map(|route| route.events.clone());
                        if let Some(route) = route {
                            route.output(bytes);
                        }
                        continue;
                    }
                    Frame::Message(json) => match parse(&json) {
                        Ok(reply) => reply,
                        Err(_) => break,
                    },
                };
                match reply {
                    Reply::Lost { id, bytes } => {
                        let route = lock(&thread_routes)
                            .get(&id)
                            .map(|route| route.events.clone());
                        if let Some(route) = route {
                            route.lost(bytes);
                        }
                    }
                    Reply::Ready { id } => {
                        let route = lock(&thread_routes)
                            .get(&id)
                            .map(|route| route.events.clone());
                        if let Some(route) = route {
                            route.ready();
                        }
                    }
                    Reply::Credit { id } => {
                        if let Some(route) = lock(&thread_routes).get(&id) {
                            route.credits.grant();
                        }
                    }
                    Reply::Finished { id, result } => {
                        let route = lock(&thread_routes).remove(&id);
                        if let Some(route) = route {
                            route.credits.finish();
                            route.events.finish(result);
                        }
                    }
                    Reply::Revoked { reason } => lock(&thread_notices).revoked = Some(reason),
                    Reply::Yield { reason } => lock(&thread_notices).yield_reason = Some(reason),
                    reply => {
                        if replies_in.send(reply).is_err() {
                            break;
                        }
                    }
                }
            }
            // The service is gone: every operation and request hears it.
            for (_, route) in std::mem::take(&mut *lock(&thread_routes)) {
                route.credits.finish();
                route.events.close();
            }
        });
        let this = Self {
            stream,
            writer: Arc::new(Mutex::new(writer)),
            replies,
            routes,
            notices,
            next_operation: 1,
            joined: false,
            released: false,
            token: None,
        };
        this.send(&Request::Hello {
            protocol: PROTOCOL,
            client: client.to_owned(),
            run: run.map(str::to_owned),
        })?;
        let greeted = first_answer(
            |wait| this.replies.recv_timeout(wait),
            || eprintln!("stand: the LAB service has not answered yet; it may be starting"),
        )?;
        match greeted {
            Reply::Welcome { run, holder, .. } => Ok(Greeting::Served {
                client: this,
                run,
                holder,
            }),
            Reply::Retiring => Ok(Greeting::Retiring),
            Reply::Busy {
                protocol,
                run,
                holder,
            } => Ok(Greeting::Busy {
                protocol,
                run,
                holder,
            }),
            Reply::Refused { reason } => Ok(Greeting::Refused(reason)),
            other => Err(format!("unexpected reply to hello: {other:?}")),
        }
    }

    /// The token of the lease this client holds or joined: a command it
    /// runs gets it in [`crate::protocol::LEASE_ENV`] to join the lease for
    /// no more than this client holds.
    pub fn token(&self) -> Option<&str> {
        self.token.as_deref()
    }

    /// Why the service ended the lease, if it did.
    pub fn revoked(&self) -> Option<String> {
        lock(&self.notices).revoked.clone()
    }

    /// Why divisible work should release its lease at the next boundary,
    /// if the service asked it to.
    pub fn yield_requested(&self) -> Option<String> {
        lock(&self.notices).yield_reason.clone()
    }

    /// End held lease `lease` for `reason`, on behalf of `by`.
    pub fn preempt(&mut self, lease: u64, by: &str, reason: &str) -> Result<()> {
        self.send(&Request::Preempt {
            lease,
            by: by.to_owned(),
            reason: reason.to_owned(),
        })?;
        match self.reply()? {
            Reply::Begun { .. } => Ok(()),
            Reply::Refused { reason } => Err(reason),
            other => Err(format!("unexpected reply to preempt: {other:?}")),
        }
    }

    /// Queue for a lease and wait for it; `waiting` hears each report, and that it waits still. A
    /// command inside a lease (its token in [`crate::protocol::LEASE_ENV`])
    /// joins that lease instead, for the claims it covers.
    pub fn acquire(
        &mut self,
        lease: LeaseRequest,
        waiting: &mut dyn FnMut(Waited<'_>),
    ) -> Result<Granted> {
        if let Some(token) = std::env::var(crate::protocol::LEASE_ENV)
            .ok()
            .filter(|token| !token.is_empty())
        {
            let granted = self.join(&token, lease.claims, lease.one_of)?;
            self.joined = true;
            return Ok(granted);
        }
        self.send(&Request::Acquire { lease })?;
        loop {
            // A command cancelled while it waits stops waiting: dropping the
            // client takes its request out of the queue.
            let reply = match self.replies.recv_timeout(WAIT_POLL) {
                Ok(reply) => reply,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if oer_host_os_process::cancellation_requested() {
                        return Err("cancelled while waiting for the lease".to_owned());
                    }
                    waiting(Waited::Still);
                    continue;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err("the LAB service closed the connection".to_owned());
                }
            };
            match reply {
                Reply::Waiting { waiting: now, .. } => waiting(Waited::For(&now)),
                Reply::Granted {
                    lease,
                    token,
                    claims,
                } => {
                    self.token = Some(token.clone());
                    return Ok(Granted {
                        lease,
                        token,
                        claims,
                    });
                }
                Reply::Refused { reason } => return Err(reason),
                other => return Err(format!("unexpected reply to acquire: {other:?}")),
            }
        }
    }

    /// Work under the lease `token` names, for `claims` it holds and the one of `one_of` that it holds.
    pub fn join(&mut self, token: &str, claims: Vec<Claim>, one_of: Vec<Claim>) -> Result<Granted> {
        self.send(&Request::Join {
            token: token.to_owned(),
            claims,
            one_of,
        })?;
        match self.reply()? {
            Reply::Granted {
                lease,
                token,
                claims,
            } => {
                self.token = Some(token.clone());
                Ok(Granted {
                    lease,
                    token,
                    claims,
                })
            }
            Reply::Refused { reason } => Err(reason),
            other => Err(format!("unexpected reply to join: {other:?}")),
        }
    }

    /// Finish the lease: the service admits no more operations, waits until
    /// its operations stopped, recovers its resources and reports each.
    /// The answer is the lease's end ([`Ended`]), never an error: the work
    /// done under the lease is the caller's answer, and the end travels
    /// beside it. A joined lease stays with the command that holds it.
    pub fn release(&mut self) -> Ended {
        if self.joined || self.released {
            return Ended::Clean;
        }
        if let Err(error) = self.send(&Request::Release) {
            return Ended::Unheard(error);
        }
        self.released = true;
        self.ended()
    }

    /// Wait until the lease ended and its resources' recoveries ended.
    pub fn ended(&mut self) -> Ended {
        loop {
            match self.reply() {
                Ok(Reply::Ended { unavailable }) if unavailable.is_empty() => return Ended::Clean,
                Ok(Reply::Ended { unavailable }) => return Ended::Unavailable(unavailable),
                Ok(Reply::Refused { reason }) => return Ended::Unheard(reason),
                Ok(_) => {}
                Err(error) => return Ended::Unheard(error),
            }
        }
    }

    pub fn status(&mut self) -> Result<Status> {
        self.send(&Request::Status)?;
        loop {
            if let Reply::Status { status } = self.reply()? {
                return Ok(status);
            }
        }
    }

    /// Send an administration `request` and wait until it was served;
    /// whether it changed anything.
    pub fn administer(&mut self, request: Request) -> Result<bool> {
        self.send(&request)?;
        match self.reply()? {
            Reply::Done { changed } => Ok(changed),
            Reply::Refused { reason } => Err(reason),
            other => Err(format!("unexpected reply: {other:?}")),
        }
    }

    /// The boards attached to the host, as the service finds them.
    pub fn inventory(&mut self) -> Result<Vec<crate::protocol::AttachedBoard>> {
        self.send(&Request::Inventory)?;
        match self.reply()? {
            Reply::Inventory { boards } => Ok(boards),
            Reply::Refused { reason } => Err(reason),
            other => Err(format!("unexpected reply to inventory: {other:?}")),
        }
    }

    /// `uhubctl`'s report of the stand's hubs.
    pub fn hubs(&mut self) -> Result<String> {
        self.send(&Request::Hubs)?;
        match self.reply()? {
            Reply::Hubs { report } => Ok(report),
            Reply::Refused { reason } => Err(reason),
            other => Err(format!("unexpected reply to hubs: {other:?}")),
        }
    }

    /// The stand's full report.
    pub fn report(&mut self) -> Result<oer_lab_records::status::Status> {
        self.send(&Request::Report)?;
        match self.reply()? {
            Reply::Report { status } => Ok(*status),
            Reply::Refused { reason } => Err(reason),
            other => Err(format!("unexpected reply to report: {other:?}")),
        }
    }

    /// Ask the service to recover unavailable `resource` again.
    pub fn return_resource(&mut self, resource: &str) -> Result<()> {
        self.send(&Request::Return {
            resource: resource.to_owned(),
        })?;
        match self.reply()? {
            Reply::Begun { .. } => Ok(()),
            Reply::Refused { reason } => Err(reason),
            other => Err(format!("unexpected reply to return: {other:?}")),
        }
    }

    /// Start `operation` under the lease.
    pub fn start(&mut self, operation: Operation) -> Result<Running> {
        let id = self.next_operation;
        self.next_operation += 1;
        let events = Arc::new(RouteQueue::default());
        let credits = Credits::new();
        lock(&self.routes).insert(
            id,
            Route {
                events: events.clone(),
                credits: credits.clone(),
            },
        );
        if let Err(error) = self.send(&Request::Start { id, operation }) {
            lock(&self.routes).remove(&id);
            return Err(error);
        }
        Ok(Running {
            id,
            events,
            writer: self.writer.clone(),
            credits,
            pending: Vec::new(),
            finished: None,
        })
    }

    /// Run `operation` under the lease: its output goes to `output`, `input`
    /// feeds it until its end. Lost output is reported on `output`, never
    /// hidden.
    pub fn run(
        &mut self,
        operation: Operation,
        output: &mut dyn Write,
        input: Option<Box<dyn Read + Send>>,
    ) -> Result<serde_json::Value> {
        let running = self.start(operation)?;
        if let Some(mut input) = input {
            let feed = running.input();
            std::thread::spawn(move || {
                let mut buffer = vec![0u8; 16 * 1024];
                while let Ok(read) = input.read(&mut buffer) {
                    let Some(chunk) = buffer.get(..read).filter(|chunk| !chunk.is_empty()) else {
                        break;
                    };
                    if feed.send(chunk).is_err() {
                        return;
                    }
                }
                let _ = feed.close();
            });
        }
        running.finish(output)
    }

    /// Send `request` as it is; its reply comes to the next wait.
    #[cfg(feature = "testing")]
    pub fn send_raw(&self, request: &Request) -> Result<()> {
        send(&self.writer, request)
    }

    fn send(&self, request: &Request) -> Result<()> {
        send(&self.writer, request)
    }

    /// The next reply not routed to an operation.
    fn reply(&mut self) -> Result<Reply> {
        self.replies
            .recv()
            .map_err(|_| "the LAB service closed the connection".to_owned())
    }
}

fn send(writer: &Mutex<UnixStream>, request: &Request) -> Result<()> {
    let frame = Frame::message(request).map_err(|error| error.to_string())?;
    frame
        .write(&mut *lock(writer))
        .map_err(|error| format!("the LAB service is unreachable: {error}"))
}

pub(crate) fn parse(json: &[u8]) -> Result<Reply> {
    serde_json::from_slice(json).map_err(|error| format!("unreadable reply: {error}"))
}

impl Client {
    /// Close the connection the way a dying client does: without
    /// releasing its lease.
    #[cfg(feature = "testing")]
    pub fn sever(mut self) {
        self.joined = true;
    }
}

impl Drop for Client {
    /// A client that ends releases its lease; one that dies without this
    /// leaves it abandoned. Either way the service stops its operations
    /// and recovers its resources.
    fn drop(&mut self) {
        if !self.joined && !self.released {
            let _ = self.send(&Request::Release);
        }
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
    }
}

/// An operation the service runs for this client: a duplex stream of its
/// output and input until it finishes.
pub struct Running {
    id: u64,
    events: Arc<RouteQueue>,
    writer: Arc<Mutex<UnixStream>>,
    credits: Arc<Credits>,
    /// Output received but not read yet.
    pending: Vec<u8>,
    finished: Option<Result<serde_json::Value>>,
}

/// The input side of a running operation, for a feeding thread.
pub struct Input {
    id: u64,
    writer: Arc<Mutex<UnixStream>>,
    credits: Arc<Credits>,
}

impl Input {
    /// Send `bytes`, one frame per credit: it waits while the operation
    /// has not taken what was sent before, and fails once it finished.
    pub fn send(&self, bytes: &[u8]) -> Result<()> {
        for chunk in bytes.chunks(crate::protocol::MAX_FRAME / 2) {
            self.credits.take()?;
            Frame::Data {
                operation: self.id,
                bytes: chunk.to_vec(),
            }
            .write(&mut *lock(&self.writer))
            .map_err(|error| format!("the LAB service is unreachable: {error}"))?;
        }
        Ok(())
    }

    /// The input ended.
    pub fn close(&self) -> Result<()> {
        send(&self.writer, &Request::CloseInput { id: self.id })
    }

    /// Ask the service to stop the operation.
    pub fn cancel(&self) -> Result<()> {
        send(&self.writer, &Request::Cancel { id: self.id })
    }
}

impl Running {
    pub fn input(&self) -> Input {
        Input {
            id: self.id,
            writer: self.writer.clone(),
            credits: self.credits.clone(),
        }
    }

    /// Ask the service to stop the operation; its end still follows.
    pub fn cancel(&self) -> Result<()> {
        send(&self.writer, &Request::Cancel { id: self.id })
    }

    /// The next event; an operation whose service went away finished with
    /// that error.
    pub fn event(&mut self) -> Event {
        self.events.next()
    }

    /// Copy the output to `output` until the operation finishes.
    pub fn finish(mut self, output: &mut dyn Write) -> Result<serde_json::Value> {
        output
            .write_all(&self.pending)
            .map_err(|error| error.to_string())?;
        self.pending.clear();
        if let Some(result) = self.finished.take() {
            return result;
        }
        let mut lost = 0u64;
        loop {
            match self.event() {
                Event::Output(bytes) => {
                    output
                        .write_all(&bytes)
                        .map_err(|error| error.to_string())?;
                }
                Event::Ready => {}
                Event::Lost(bytes) => lost = lost.saturating_add(bytes),
                Event::Finished(result) => {
                    if lost > 0 {
                        let _ = writeln!(
                            output,
                            "lab-service: {lost} bytes of output were lost to a slow reader"
                        );
                    }
                    return result;
                }
            }
        }
    }
}

impl Read for Running {
    /// The operation's output; the end of the stream once it finished. Lost
    /// output is an error, never a silent gap.
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        while self.pending.is_empty() {
            if self.finished.is_some() {
                return Ok(0);
            }
            match self.event() {
                Event::Output(bytes) => self.pending = bytes,
                Event::Ready => {}
                Event::Lost(bytes) => {
                    return Err(io::Error::other(format!(
                        "{bytes} bytes of output were lost to a slow reader"
                    )));
                }
                Event::Finished(result) => self.finished = Some(result),
            }
        }
        let count = buffer.len().min(self.pending.len());
        let rest = self.pending.split_off(count);
        buffer
            .get_mut(..count)
            .ok_or_else(|| io::Error::other("short buffer"))?
            .copy_from_slice(&self.pending);
        self.pending = rest;
        Ok(count)
    }
}

impl Write for Running {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.input().send(bytes).map_err(io::Error::other)?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(event: Event) -> Option<Vec<u8>> {
        match event {
            Event::Output(bytes) => Some(bytes),
            _ => None,
        }
    }

    /// What a service that answers behind `waits` waits came to: the answer, how long it was waited for,
    /// and how often a person heard of it.
    fn greeted(waits: usize, end: mpsc::RecvTimeoutError) -> (Result<u8>, Duration, u32) {
        let (mut waited, mut said, mut left) = (Duration::ZERO, 0, waits);
        let answer = first_answer(
            |wait| match left.checked_sub(1) {
                None => Ok(7),
                Some(fewer) => {
                    left = fewer;
                    waited += wait;
                    Err(end)
                }
            },
            || said += 1,
        );
        (answer, waited, said)
    }

    #[test]
    fn a_service_that_says_nothing_is_waited_for_so_long_and_no_longer() {
        use mpsc::RecvTimeoutError::{Disconnected, Timeout};
        assert_eq!(greeted(0, Timeout), (Ok(7), Duration::ZERO, 0));
        assert_eq!(greeted(1, Timeout), (Ok(7), GREETING_SAID, 1));
        let (silent, waited, said) = greeted(2, Timeout);
        assert!(silent.unwrap_err().contains("said nothing for 20 s"));
        assert_eq!((waited, said), (Duration::from_secs(20), 1));
        let (closed, _, said) = greeted(1, Disconnected);
        assert!(closed.unwrap_err().contains("closed the connection"));
        assert_eq!(said, 0);
    }

    #[test]
    fn a_readiness_comes_in_order_with_the_output_and_before_the_end() {
        let queue = RouteQueue::default();
        queue.output(b"header".to_vec());
        queue.ready();
        queue.output(b"frame".to_vec());
        queue.finish(Ok(serde_json::json!({"bytes": 11})));
        assert_eq!(bytes(queue.next()).as_deref(), Some(&b"header"[..]));
        assert!(matches!(queue.next(), Event::Ready));
        assert_eq!(bytes(queue.next()).as_deref(), Some(&b"frame"[..]));
        assert!(matches!(queue.next(), Event::Finished(Ok(_))));
    }

    #[test]
    fn a_readiness_is_never_dropped_with_the_output_beyond_the_budget() {
        let queue = RouteQueue::default();
        queue.output(vec![0; ROUTE_BUDGET]);
        // Beyond the budget: lost, counted.
        queue.output(vec![0; 1]);
        queue.ready();
        queue.finish(Err("cancelled".to_owned()));
        assert_eq!(
            bytes(queue.next()).map(|bytes| bytes.len()),
            Some(ROUTE_BUDGET)
        );
        assert!(matches!(queue.next(), Event::Ready));
        assert!(matches!(queue.next(), Event::Lost(1)));
        assert!(matches!(queue.next(), Event::Finished(Err(_))));
    }

    /// A service of protocol 5, the one whose flash request still named its
    /// way to the board: it refuses another version at the hello, as that
    /// service does, and records every frame the client sent until the
    /// connection ended.
    fn old_service(stream: UnixStream) -> std::thread::JoinHandle<Vec<Request>> {
        std::thread::spawn(move || {
            let mut stream = stream;
            let mut received = Vec::new();
            while let Ok(Some(Frame::Message(json))) = Frame::read(&mut stream) {
                let request: Request = serde_json::from_slice(&json).unwrap();
                if let Request::Hello { protocol, .. } = &request {
                    let reply = if *protocol == 5 {
                        Reply::Welcome {
                            protocol: 5,
                            run: "old".to_owned(),
                            holder: None,
                        }
                    } else {
                        Reply::Refused {
                            reason: format!(
                                "this client speaks protocol {protocol}, the installed service \
                                 5: update the client or reinstall the service (`cargo stand \
                                 install`)"
                            ),
                        }
                    };
                    let refused = matches!(reply, Reply::Refused { .. });
                    Frame::message(&reply).unwrap().write(&mut stream).unwrap();
                    received.push(request);
                    if refused {
                        break;
                    }
                } else {
                    received.push(request);
                }
            }
            received
        })
    }

    #[test]
    fn this_client_is_refused_by_a_service_of_protocol_5_before_any_operation() {
        assert_eq!(PROTOCOL, 36);
        let (client_end, service_end) = UnixStream::pair().unwrap();
        let service = old_service(service_end);
        let error = Client::connect(client_end, "beacon-stamp").err().unwrap();
        assert!(
            error.contains("protocol 36") && error.contains("cargo stand install"),
            "{error}"
        );
        // The hello was the only request: no lease, no operation.
        let received = service.join().unwrap();
        assert_eq!(received.len(), 1);
        assert!(matches!(received[0], Request::Hello { protocol: 36, .. }));
    }

    #[test]
    fn a_lease_s_end_is_reported_beside_the_work_and_chooses_the_code() {
        use std::process::ExitCode;
        let unavailable = Ended::Unavailable(vec![
            ("s31-a".into(), "no boot".into()),
            ("router".into(), "ssh broke".into()),
        ]);
        let unheard = Ended::Unheard("connection reset".into());
        assert_eq!(Ended::Clean.report(), None);
        assert_eq!(
            unavailable.report().as_deref(),
            Some("the lease ended with s31-a (no boot), router (ssh broke) left unavailable")
        );
        assert_eq!(
            unheard.report().as_deref(),
            Some("the lease's end was not heard: connection reset")
        );
        // A clean end keeps every code of the work.
        for work in [0, 1, 2, 130] {
            assert_eq!(
                Ended::Clean.exit_code(ExitCode::from(work)),
                ExitCode::from(work)
            );
        }
        // Work that passed and an end that did not: 3; work that failed
        // keeps its own code.
        for end in [&unavailable, &unheard] {
            assert_eq!(
                end.exit_code(ExitCode::SUCCESS),
                ExitCode::from(LEASE_END_FAILED)
            );
            for work in [1, 2, 130] {
                assert_eq!(end.exit_code(ExitCode::from(work)), ExitCode::from(work));
            }
        }
        assert_eq!(Ended::Clean.into_result(), Ok(()));
        assert_eq!(
            unheard.into_result(),
            Err("the lease's end was not heard: connection reset".to_owned())
        );
    }
}
