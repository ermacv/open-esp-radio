//! The IPC protocol between the service and its clients over one Unix
//! stream socket.
//!
//! Every frame is a big-endian `u32` length of the rest, one kind byte and
//! the payload: a JSON [`Request`] or [`Reply`], or the bytes of an
//! operation's stream (its output from the service, its input from the
//! client) after the operation's big-endian `u64` identity. A frame longer
//! than [`MAX_FRAME`] ends the connection. The first request is
//! [`Request::Hello`], with the client's protocol and, from `cargo stand`,
//! the run of the service its tree publishes. The hello and its three
//! answers keep their bytes across every protocol version (the test
//! `the_hello_and_its_answers_keep_their_bytes`), so that a client and a
//! service of different versions still understand each other's first
//! exchange:
//! - [`Reply::Welcome`]: the client is served, by this run;
//! - [`Reply::Retiring`]: the client asked for another run or protocol and
//!   the service held no lease and no queue: it ends now, and the client
//!   publishes its own run and connects again;
//! - [`Reply::Busy`]: the client's protocol differs and the service holds a
//!   lease or a queue: the client waits for `holder`.
//!
//! An operation's input flows by credit: a client sends at most
//! [`INPUT_WINDOW`] input frames ahead of the operation, and
//! [`Reply::Credit`] returns one for each frame the operation took. Input
//! beyond the window fails the operation.

use std::io::{self, Read, Write};

use oer_lab_records::claims::Claim;
use oer_lab_records::journal::{BoardEventKind, ImageIdentity};
use oer_lab_records::laptop::LaptopOperation;
use oer_lab_records::phone::PhoneOperation;
use oer_lab_records::readiness::Readiness;
use oer_lab_records::router::{CaptureWidth, RouterOperation};
use oer_lab_records::second_router::SecondServe;
use oer_lab_records::waiting::Waiting;
use serde::{Deserialize, Serialize};

/// The protocol version; another one is refused at the hello, before any
/// operation. A change of the service's state schema changes it too, and one of what an
/// operation's request means or its result holds, the manifest of a flashed bundle among it: a service of another tree that is busy goes on
/// serving every client of its protocol.
pub const PROTOCOL: u32 = 37;
/// The token a command runs under: its client joins the lease the token
/// belongs to, for no more than the token allows, instead of queueing.
pub const LEASE_ENV: &str = "OER_LAB_LEASE";
/// The longest a client may keep a hub's port off.
pub const LONGEST_OFF: std::time::Duration = std::time::Duration::from_secs(60);
/// The longest frame either side sends or accepts.
pub const MAX_FRAME: usize = 1 << 20;
/// Input frames a client may send an operation ahead of what it took.
pub const INPUT_WINDOW: usize = 64;

const MESSAGE: u8 = 0;
const DATA: u8 = 1;

/// One frame.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Frame {
    /// A JSON request or reply.
    Message(Vec<u8>),
    /// Bytes of operation `operation`'s stream.
    Data { operation: u64, bytes: Vec<u8> },
}

impl Frame {
    pub fn message(message: &impl Serialize) -> io::Result<Self> {
        Ok(Self::Message(serde_json::to_vec(message)?))
    }

    pub fn write(&self, out: &mut impl Write) -> io::Result<()> {
        let (kind, head, body): (u8, &[u8], &[u8]) = match self {
            Self::Message(json) => (MESSAGE, &[], json),
            Self::Data { operation, bytes } => (DATA, &operation.to_be_bytes(), bytes),
        };
        let length = 1 + head.len() + body.len();
        if length > MAX_FRAME {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("a frame of {length} bytes exceeds {MAX_FRAME}"),
            ));
        }
        let length = u32::try_from(length).map_err(io::Error::other)?;
        let mut frame = Vec::with_capacity(4 + 1 + head.len() + body.len());
        frame.extend_from_slice(&length.to_be_bytes());
        frame.push(kind);
        frame.extend_from_slice(head);
        frame.extend_from_slice(body);
        out.write_all(&frame)?;
        out.flush()
    }

    /// The next frame, `None` at the end of the stream between frames.
    pub fn read(input: &mut impl Read) -> io::Result<Option<Self>> {
        let mut length = [0u8; 4];
        match input.read_exact(&mut length) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
            Err(error) => return Err(error),
        }
        let length = usize::try_from(u32::from_be_bytes(length)).map_err(io::Error::other)?;
        if length == 0 || length > MAX_FRAME {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("a frame of {length} bytes is outside 1..={MAX_FRAME}"),
            ));
        }
        let mut payload = vec![0u8; length];
        input.read_exact(&mut payload)?;
        let Some((&kind, rest)) = payload.split_first() else {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "an empty frame"));
        };
        match kind {
            MESSAGE => Ok(Some(Self::Message(rest.to_vec()))),
            DATA => {
                let Some((operation, bytes)) = rest.split_first_chunk::<8>() else {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "a data frame without its operation",
                    ));
                };
                Ok(Some(Self::Data {
                    operation: u64::from_be_bytes(*operation),
                    bytes: bytes.to_vec(),
                }))
            }
            other => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unknown frame kind {other}"),
            )),
        }
    }
}

/// What a lease is requested for.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct LeaseRequest {
    pub owner: String,
    pub work: String,
    #[serde(default)]
    pub scenarios: Vec<String>,
    #[serde(default)]
    pub run: Option<String>,
    /// None claims the whole stand, unless there is a choice.
    pub claims: Vec<Claim>,
    /// Boards of which the lease takes one beside its claims, whichever comes free first: the service chooses as it
    /// grants.
    #[serde(default)]
    pub one_of: Vec<Claim>,
    /// Stand maintenance and its reason: served first, preempting the
    /// holders it conflicts with.
    #[serde(default)]
    pub maintenance: Option<String>,
    /// Work that can stop at a boundary and queue again: after
    /// `oer_lab_arbiter::balance::MIN_SLICE` it is asked to yield to a
    /// waiter whose owner's balance is higher.
    #[serde(default)]
    pub divisible: bool,
}

/// A request of a client.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "request", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Request {
    /// The first request: the client's protocol, a description of it, and
    /// the run of the service its tree publishes (`cargo stand`'s; none
    /// from a client that cannot publish one). Its bytes never change.
    Hello {
        protocol: u32,
        client: String,
        run: Option<String>,
    },
    /// Queue for a lease; [`Reply::Granted`] follows.
    Acquire { lease: LeaseRequest },
    /// Join the lease `token` belongs to, for `claims` the token allows: a
    /// command inside a lease uses its resources without queueing.
    /// [`Reply::Granted`] carries a token of its own that allows `claims`
    /// only, for the commands it runs in turn.
    Join {
        token: String,
        claims: Vec<Claim>,
        /// Boards of which it is given the one that the lease holds, beside its claims.
        #[serde(default)]
        one_of: Vec<Claim>,
    },
    /// End this connection's lease; [`Reply::Ended`] follows once its
    /// operations stopped and its resources' recoveries ended.
    Release,
    /// Start operation `id` under the lease; [`Reply::Finished`] follows.
    Start { id: u64, operation: Operation },
    /// Stop operation `id`.
    Cancel { id: u64 },
    /// The input of operation `id` ended.
    CloseInput { id: u64 },
    /// The service's state.
    Status,
    /// A person returns an unavailable resource: the service recovers it
    /// again.
    Return { resource: String },
    /// The stand's full report: holders, queue, balances, boards and
    /// recent leases.
    Report,
    /// Take board `mac` (or the stand, `"stand"`) out of service for every
    /// owner but `owner`.
    Maintain {
        mac: String,
        owner: String,
        reason: String,
    },
    /// Return board `mac` (or the stand) to service.
    EndMaintenance { mac: String },
    /// Charge `old`'s balance and history to `new`.
    MergeOwner { old: String, new: String },
    /// Drop `name`'s balance.
    ForgetOwner { name: String },
    /// Journal a flash of board `mac` that a command under a lease made.
    RecordFlash {
        owner: String,
        mac: String,
        image: ImageIdentity,
    },
    /// Journal `event` of board `device` by `owner`.
    Record {
        owner: String,
        device: Option<String>,
        event: BoardEventKind,
    },
    /// End held lease `lease` for `reason`, on behalf of `by`.
    Preempt {
        lease: u64,
        by: String,
        reason: String,
    },
    /// The boards attached to the host, with their hub ports:
    /// [`Reply::Inventory`].
    Inventory,
    /// `uhubctl`'s report of the stand's hubs: [`Reply::Hubs`].
    Hubs,
    /// Read the stand file again, after `cargo stand init` wrote it: new
    /// boards are recovered to their end state before they are granted.
    Reload,
}

/// Work on the leased resources, run by the service's drivers. A board is
/// named as the stand file names it (its id, or its MAC) and must be among
/// the lease's claims.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "operation", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Operation {
    /// Write the image bundle in directory `bundle` into `board` over USB
    /// and start it, unless `skip_carried` and the board already runs it; the flash
    /// is journaled as `image` by `owner`. Result: `{written, receipt}`.
    Flash {
        board: String,
        bundle: String,
        image: ImageIdentity,
        owner: String,
        skip_carried: bool,
    },
    /// Write the image bundle in directory `bundle` into `board` over USB,
    /// leaving the chip in its ROM loader; then open `board`'s console and
    /// start the image by the console's reset, the only reset: no writer
    /// reset runs before it. The flash is journaled as `image` by `owner`
    /// once it started. The operation holds the board's port from the write
    /// until the client cancels it and streams the console as its output
    /// from before the start's reset. The first bytes are what the port
    /// still held just before that reset (drained right before its edge;
    /// bytes in flight may follow the drain), then the boot from the ROM
    /// banner on, while the chip's USB Serial/JTAG stays enumerated across
    /// the reset. `Reply::Ready` follows the reset's edge, in order with the
    /// stream. Output the client reads too slowly is dropped and counted
    /// (`Reply::Lost`). Result: `{written, receipt}`. Every failure after
    /// the write (the start, its confirmation, the journal, the console)
    /// is an error naming its stage, what was reached and the receipt.
    FlashConsole {
        board: String,
        bundle: String,
        image: ImageIdentity,
        owner: String,
    },
    /// Reset `board` through `path`, or through the first reset its stand
    /// file lists when none. Result: the ROM's reset line.
    Reset {
        board: String,
        path: Option<oer_lab_model::rom::ResetPath>,
    },
    /// Examine `board` by its JTAG without a reset and without a power
    /// cycle, for a board that stopped answering: each hart's `pc`,
    /// `mcause`, `mepc` and `mtval`, or why it could not be read, and the
    /// code of its reset cause. The chip runs on after it. Result:
    /// `{harts: [{target, registers: {NAME: value or null}} or {target,
    /// unexamined}], reset_cause: code or null}`.
    Examine { board: String },
    /// `board`'s console as the operation's stream, opened without a reset,
    /// or with a reset into its application when `reset`, until the client
    /// cancels it. With `reset`, `Reply::Ready` follows the reset's edge,
    /// in order with the stream: every byte after it was read after the
    /// edge (bytes in flight at the edge may still be the earlier boot's).
    Console { board: String, reset: bool },
    /// Read `board`'s console for `watch_ms` without a reset. Result: the
    /// text.
    ReadConsole { board: String, watch_ms: u64 },
    /// Power `board` off and on at its hub port, watching it leave and
    /// return. Result: how long it took to return.
    PowerCycle { board: String },
    /// A power cycle with the chip's reset cause read after it, proving the
    /// port cuts the board's power.
    ProvePowerLoss { board: String },
    /// An operation on the lab router; the lease must hold the router.
    Router { request: RouterOperation },
    /// An operation on the laptop's Wi-Fi radio; the lease must hold the laptop.
    Laptop { request: LaptopOperation },
    /// The observer listens as the router does ([`RouterOperation::MonitorCapture`]) and beside a serving router; the
    /// lease must hold it. It hears no HE frame. Output and result: the router's.
    ///
    /// It shows that a frame was sent, and never that none was: of the frames of 40 MHz that were acknowledged it heard
    /// 95 of a hundred of the router's and 86 of the station's, where the laptop heard 97 and more than 99; and 95 of a
    /// hundred RTS of the router's, by the router's own count.
    ///
    /// SOURCE: the stand, 2026-12-30, run `station-1798652893141890978`.
    Observe {
        channel: u8,
        width: CaptureWidth,
        octets: u16,
    },
    /// The second router, which observes the air else, is an access point until the client stops it; the lease must hold the
    /// observer, the router and the air. `Reply::Ready` once it serves. Result: `SecondServed`.
    SecondRouter { request: SecondServe },
    /// What it says of that network and of each of its stations, beside the operation that serves it; the lease must hold
    /// the observer. Result: `SecondState`.
    SecondState,
    /// An operation on the lab's phone; the lease must hold the phone.
    Phone { request: PhoneOperation },
    /// Probe the equipment the stand reaches over SSH (the lab router, the
    /// air observer). The lease must hold the router. Result: the
    /// `oer_lab_router::fixtures::Fixture` list.
    ProbeRouter,
    /// The chip of every board attached to the host, its ROM asked when no
    /// earlier answer is known; the lease must hold the whole stand.
    /// Result: a list of `{mac, chip}`, the chip a chip profile's id.
    Detect,
    /// Where `board` is attached and what its flash holds. Result:
    /// `{port, image}`, both text.
    Describe { board: String },
    /// Switch port `port` of hub `hub` (stand-file ids) off for `off_secs`,
    /// then on: a person sees which button it is. From a second to
    /// [`LONGEST_OFF`]. The lease must hold the port
    /// (`hub-port:LOCATION:PORT`).
    HubPort {
        hub: String,
        port: oer_lab_model::hubs::PortNumber,
        off_secs: u64,
    },
}

/// A reply or notice of the service.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "reply", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Reply {
    /// The client is served by run `run`; `holder` names whose lease or
    /// queue kept a service of another run from ending.
    Welcome {
        protocol: u32,
        run: String,
        holder: Option<String>,
    },
    /// The service ends: it held no lease and no queue, and the client asked
    /// for another run or protocol. Its bytes never change.
    Retiring,
    /// The client's protocol differs and the service of `run` holds a lease
    /// or a queue: the client waits for `holder`. Its bytes never change.
    Busy {
        protocol: u32,
        run: String,
        holder: String,
    },
    /// The request is refused; after a refused `Hello` the connection ends.
    Refused {
        reason: String,
    },
    /// The service took up what was asked and does it after this answer:
    /// a lease's end, a resource's recovery.
    Begun {
        message: String,
    },
    /// The lease request waits as ticket `ticket`: for whom, and for which command. Said again when that is
    /// another; never said of a request that is granted at once.
    Waiting {
        ticket: u64,
        waiting: Waiting,
    },
    /// The lease is granted, or joined. `token` lets the commands this
    /// client runs join it, for what this client holds.
    Granted {
        lease: u64,
        token: String,
        /// What it holds, the board that was chosen for it among them.
        claims: Vec<Claim>,
    },
    /// The service ended the lease for `reason`; its operations are being
    /// stopped.
    Revoked {
        reason: String,
    },
    /// Divisible work should release the lease at its next boundary and
    /// queue again, for `reason`.
    Yield {
        reason: String,
    },
    /// The lease ended: its operations stopped and its resources'
    /// recoveries ended. `unavailable` names each resource no end state was
    /// confirmed for, with why.
    Ended {
        unavailable: Vec<(String, String)>,
    },
    /// Operation `id` took one input frame: the client may send one more.
    Credit {
        id: u64,
    },
    /// Operation `id` finished.
    Finished {
        id: u64,
        result: Result<serde_json::Value, String>,
    },
    /// `bytes` of operation `id`'s output were dropped for a slow reader.
    Lost {
        id: u64,
        bytes: u64,
    },
    /// Operation `id` is ready: what it streams from now on is what it was
    /// asked for (a monitor capture listens; a console's reset edge has
    /// passed). Sent apart from the output, in order with it, at most once;
    /// an operation without a readiness of its own never sends it.
    Ready {
        id: u64,
    },
    Status {
        status: Status,
    },
    Report {
        status: Box<oer_lab_records::status::Status>,
    },
    /// The request was served; `changed` when it changed anything.
    Done {
        changed: bool,
    },
    Inventory {
        boards: Vec<AttachedBoard>,
    },
    /// `uhubctl`'s report, as it printed it (`oer_lab_model::hubs::parse`).
    Hubs {
        report: String,
    },
}

/// A board attached to the host, as the service finds it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct AttachedBoard {
    /// Its stand-file id, when the stand file names it.
    pub id: Option<String>,
    pub mac: String,
    /// Its USB location.
    pub location: String,
    pub tty: Option<String>,
    /// The hub port it hangs on, `HUB:PORT`.
    pub hub_port: Option<String>,
    /// Whether the stand may power-cycle it, or why not.
    pub power: Result<(), String>,
    /// What the stand file says of it that the host contradicts.
    pub warning: Option<String>,
}

/// The service's state, which `Client::status` reads and the service's
/// tests wait for; `cargo stand queue` reads the report instead.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Status {
    pub holders: Vec<HolderStatus>,
    pub waiting: Vec<u64>,
    /// Resources whose driver runs a recovery.
    pub recovering: Vec<String>,
    pub resources: Vec<(String, Readiness)>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct HolderStatus {
    pub lease: u64,
    pub owner: String,
    pub work: String,
    /// The lease ended and its operations are being stopped.
    pub ending: bool,
    /// Its running operations.
    pub operations: usize,
}

#[cfg(test)]
mod tests;
