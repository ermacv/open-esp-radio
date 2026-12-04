//! The stub: the tool's own binary, executed by the path of the running
//! image (`/proc/self/exe`) behind [`ARGUMENT`], which starts a program as
//! the leader of a process group of its own, stays the leader's parent and
//! holds one end of a socket pair whose other end is its owner's.
//!
//! The channel is one `SOCK_SEQPACKET` socket pair, close-on-exec in the
//! tool. The stub's end reaches the stub as its standard input, which
//! `std`'s `Command` puts in place, so no descriptor is ever left
//! inheritable in the tool; the child's standard streams cross the channel
//! with `SCM_RIGHTS`, and the child gets no other descriptor. Each message is
//! one packet:
//!
//! | From | Message | Fields |
//! |---|---|---|
//! | owner | `S` start | the grace; each standard stream's kind; the streams' descriptors |
//! | owner | `E` end | (the answering end: SIGTERM, the grace, SIGKILL, reap) |
//! | owner | `K` kill | (the last resort: SIGKILL, reap) |
//! | stub | `S` started | the leader's pid (the spawn's acceptance point) |
//! | stub | `R` refused | the operating system's error of the failed step |
//! | stub | `X` exited | the leader's status, once it exited by itself |
//! | stub | `D` ended | how the group was ended, and the leader's status |
//! | stub | `F` end failed | the operating system's error, what is left, and the leader's status where its exit was read |
//!
//! The stub serves only a channel its parent made as the stub's own
//! effective user (the pair's peer credentials); on any other it starts
//! nothing and answers nothing.
//!
//! The end of the channel without a message is the owner's death: the stub
//! ends the group with the grace the spawn named. The stub runs in a
//! process group of its own, so neither the terminal's signals nor a signal
//! to the tool's group reach it; it sets no disposition, so none reaches the
//! child; its own standard output and error are `/dev/null`.

use crate::{
    ending::{Left, Unlisted},
    group::{Ended, Group},
    program::{Program, Stream},
};
use rustix::{
    event::{PollFd, PollFlags},
    fd::{AsFd, BorrowedFd, OwnedFd},
    net::{
        AddressFamily, RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, ReturnFlags,
        SendAncillaryBuffer, SendAncillaryMessage, SendFlags, SocketFlags, SocketType,
    },
    process::Pid,
};
use std::{
    ffi::{OsStr, OsString},
    io::{IoSlice, IoSliceMut},
    mem::MaybeUninit,
    os::unix::process::ExitStatusExt,
    process::{ChildStderr, ChildStdin, ChildStdout, ExitCode, ExitStatus, Stdio, Termination},
    time::Duration,
};

/// The hidden argument that makes a routing `main` the stub.
pub const ARGUMENT: &str = "--oer-tools-os-process-stub";

/// Who is a spawned child's parent: the proof a spawn takes. A binary that
/// routes the stub first in `main` ([`route`]) gets one whose children are
/// started by a stub; a test binary, which has no `main` of ours, makes one
/// whose children have the owner itself for their parent
/// ([`Parent::test_owner`]).
#[derive(Clone, Copy, Debug)]
pub struct Parent(Kind);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// A stub of this binary.
    Stub,
    /// The owner itself, only in tests: its children have the answering
    /// end and the last resort, done in its own process, and nothing covers
    /// the owner's own death.
    #[cfg(any(test, feature = "test-support"))]
    Owner,
}

impl Parent {
    /// A test's parent: the owner itself, which runs the answering end and
    /// the last resort in its own process. Nothing covers the test binary's
    /// own death.
    #[cfg(any(test, feature = "test-support"))]
    pub fn test_owner() -> Self {
        Self(Kind::Owner)
    }

    pub(crate) fn kind(self) -> Kind {
        self.0
    }
}

/// Which part this process played: the stub, which has ended, or the tool,
/// with what its body returned. `main` returns it.
pub enum Role<T> {
    Stub(ExitCode),
    Tool(T),
}

impl<T: Termination> Termination for Role<T> {
    fn report(self) -> ExitCode {
        match self {
            Self::Stub(code) => code,
            Self::Tool(tool) => tool.report(),
        }
    }
}

/// The first call of a `main` that spawns: with [`ARGUMENT`] first among
/// this process's arguments it is the stub, and `tool` never runs;
/// otherwise `tool` runs with the proof that this process routes the stub.
pub fn route<T>(tool: impl FnOnce(Parent) -> T) -> Role<T> {
    let mut arguments = std::env::args_os().skip(1);
    match arguments.next() {
        Some(first) if first == ARGUMENT => Role::Stub(serve(arguments.collect())),
        Some(_) | None => Role::Tool(tool(Parent(Kind::Stub))),
    }
}

/// The most descriptors a start carries: the three standard streams.
const MOST_DESCRIPTORS: usize = 3;
/// The start message: its byte, the grace (seconds and nanoseconds) and the
/// three streams' kinds.
const START_SPACE: usize = 1 + 8 + 4 + 3;
/// The longest answer.
const ANSWER_SPACE: usize = 16;

const START: u8 = b'S';
const END: u8 = b'E';
const KILL: u8 = b'K';
const STARTED: u8 = b'S';
const REFUSED: u8 = b'R';
const EXITED: u8 = b'X';
const ENDED: u8 = b'D';
const END_FAILED: u8 = b'F';

/// A stream's kind on the wire: no descriptor (`/dev/null`) or the next
/// descriptor of the message.
const NULL: u8 = 0;
const DESCRIPTOR: u8 = 1;

/// The stub's answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Answer {
    Started(Pid),
    Refused(i32),
    Exited(ExitStatus),
    Ended(Ended),
    EndFailed(i32, Left, Option<ExitStatus>),
}

fn encode_answer(answer: Answer) -> ([u8; ANSWER_SPACE], usize) {
    let mut bytes = [0_u8; ANSWER_SPACE];
    let mut put = Put::new(&mut bytes);
    match answer {
        Answer::Started(pid) => {
            put.u8(STARTED);
            put.i32(pid.as_raw_nonzero().get());
        }
        Answer::Refused(errno) => {
            put.u8(REFUSED);
            put.i32(errno);
        }
        Answer::Exited(status) => {
            put.u8(EXITED);
            put.i32(status.into_raw());
        }
        Answer::Ended(ended) => {
            let (kind, status, unseen) = match ended {
                Ended::ExitedBefore(status) => (0, status, None),
                Ended::WithinGrace(status) => (1, status, None),
                Ended::Killed(status) => (2, status, None),
                Ended::Unseen {
                    status,
                    exited_before,
                    unlisted,
                } => (3, status, Some((exited_before, unlisted))),
            };
            put.u8(ENDED);
            put.u8(kind);
            put.i32(status.into_raw());
            if let Some((exited_before, unlisted)) = unseen {
                put.u8(u8::from(exited_before));
                put.i32(unlisted.errno());
            }
        }
        Answer::EndFailed(errno, left, exited) => {
            put.u8(END_FAILED);
            put.i32(errno);
            put.u8(match left {
                Left::Group => 0,
                Left::Process => 1,
            });
            match exited {
                Some(status) => {
                    put.u8(1);
                    put.i32(status.into_raw());
                }
                None => put.u8(0),
            }
        }
    }
    let length = put.length;
    (bytes, length)
}

fn decode_answer(bytes: &[u8]) -> Option<Answer> {
    let mut take = Take(bytes);
    let answer = match take.u8()? {
        STARTED => Answer::Started(Pid::from_raw(take.i32().filter(|raw| *raw > 0)?)?),
        REFUSED => Answer::Refused(take.i32()?),
        EXITED => Answer::Exited(ExitStatus::from_raw(take.i32()?)),
        ENDED => {
            let kind = take.u8()?;
            let status = ExitStatus::from_raw(take.i32()?);
            Answer::Ended(match kind {
                0 => Ended::ExitedBefore(status),
                1 => Ended::WithinGrace(status),
                2 => Ended::Killed(status),
                3 => Ended::Unseen {
                    status,
                    exited_before: match take.u8()? {
                        0 => false,
                        1 => true,
                        _ => return None,
                    },
                    unlisted: Unlisted::told(take.i32()?),
                },
                _ => return None,
            })
        }
        END_FAILED => {
            let errno = take.i32()?;
            let left = match take.u8()? {
                0 => Left::Group,
                1 => Left::Process,
                _ => return None,
            };
            let exited = match take.u8()? {
                0 => None,
                1 => Some(ExitStatus::from_raw(take.i32()?)),
                _ => return None,
            };
            Answer::EndFailed(errno, left, exited)
        }
        _ => return None,
    };
    take.0.is_empty().then_some(answer)
}

/// Writes fields in order, little-endian, into a buffer the message's
/// longest form fits.
struct Put<'a> {
    bytes: &'a mut [u8],
    length: usize,
}

impl<'a> Put<'a> {
    fn new(bytes: &'a mut [u8]) -> Self {
        Self { bytes, length: 0 }
    }

    fn bytes(&mut self, field: &[u8]) {
        let end = self.length.saturating_add(field.len());
        if let Some(place) = self.bytes.get_mut(self.length..end) {
            place.copy_from_slice(field);
            self.length = end;
        }
    }

    fn u8(&mut self, value: u8) {
        self.bytes(&[value]);
    }

    fn i32(&mut self, value: i32) {
        self.bytes(&value.to_le_bytes());
    }
}

/// Reads fields in order, little-endian.
struct Take<'a>(&'a [u8]);

impl Take<'_> {
    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (field, rest) = self.0.split_first_chunk::<N>()?;
        self.0 = rest;
        Some(*field)
    }

    fn u8(&mut self) -> Option<u8> {
        self.array::<1>().map(|[value]| value)
    }

    fn i32(&mut self) -> Option<i32> {
        self.array().map(i32::from_le_bytes)
    }

    fn u32(&mut self) -> Option<u32> {
        self.array().map(u32::from_le_bytes)
    }

    fn u64(&mut self) -> Option<u64> {
        self.array().map(u64::from_le_bytes)
    }
}

/// The errno of `error`, or `EIO` for an error the operating system did not
/// name.
fn errno(error: &std::io::Error) -> i32 {
    error
        .raw_os_error()
        .unwrap_or_else(|| rustix::io::Errno::IO.raw_os_error())
}

/// Wait until `descriptor` is readable or `timeout` passed (`None`: no
/// timeout); whether it is.
pub(crate) fn readable(
    descriptor: BorrowedFd<'_>,
    timeout: Option<Duration>,
) -> std::io::Result<bool> {
    let timeout = timeout.map(|timeout| {
        rustix::time::Timespec::try_from(timeout).unwrap_or(rustix::time::Timespec {
            tv_sec: i64::MAX,
            tv_nsec: 0,
        })
    });
    loop {
        let mut fds = [PollFd::from_borrowed_fd(descriptor, PollFlags::IN)];
        match rustix::event::poll(&mut fds, timeout.as_ref()) {
            Ok(ready) => return Ok(ready != 0),
            Err(rustix::io::Errno::INTR) => {}
            Err(error) => return Err(error.into()),
        }
    }
}

/// The owner's side of a stub: the stub's process and the owner's end of
/// the channel.
pub(crate) struct Link {
    pub(crate) stub: std::process::Child,
    pub(crate) channel: OwnedFd,
}

/// A started child: its stub and the owner's ends of its pipes.
pub(crate) struct Started {
    pub(crate) link: Link,
    pub(crate) stdin: Option<ChildStdin>,
    pub(crate) stdout: Option<ChildStdout>,
    pub(crate) stderr: Option<ChildStderr>,
}

/// A stream as the stub is told it: the descriptor the child gets, and the
/// owner's end of a pipe.
enum Sent<Own> {
    Null,
    Child(OwnedFd, Option<Own>),
}

/// The descriptor the child gets for `stream`, the tool's own stream
/// `inherited` standing for [`Stream::Inherit`]; for [`Stream::Piped`] the
/// owner's end with it, `reads` saying whether the child reads it.
fn send_stream<Own: From<OwnedFd>>(
    stream: &Stream,
    inherited: BorrowedFd<'_>,
    reads: bool,
) -> std::io::Result<Sent<Own>> {
    Ok(match stream {
        Stream::Null => Sent::Null,
        Stream::Inherit => Sent::Child(inherited.try_clone_to_owned()?, None),
        Stream::Descriptor(descriptor) => Sent::Child(descriptor.try_clone()?, None),
        Stream::Piped => {
            let (read, write) = rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC)?;
            match reads {
                true => Sent::Child(read, Some(Own::from(write))),
                false => Sent::Child(write, Some(Own::from(read))),
            }
        }
    })
}

/// Start `program` through a stub of this binary that ends it with `grace`
/// on its owner's death: the stub's answer "started" is the acceptance
/// point. Before it, a refusal with the operating system's error of the
/// failed step, the stub reaped and no child left running; the one
/// exception is a stub another process killed before it answered, a
/// [`std::io::ErrorKind::BrokenPipe`] refusal after which the program may
/// have started, its group with no owner.
pub(crate) fn start(program: &Program, grace: Duration) -> std::io::Result<Started> {
    let (ours, theirs) = rustix::net::socketpair(
        AddressFamily::UNIX,
        SocketType::SEQPACKET,
        SocketFlags::CLOEXEC,
        None,
    )?;
    let mut arguments: Vec<&OsStr> = vec![OsStr::new(ARGUMENT), program.get_program()];
    arguments.extend(program.get_args());
    let mut command = program.command(OsStr::new("/proc/self/exe"), arguments);
    {
        use std::os::unix::process::CommandExt;
        command
            .stdin(Stdio::from(theirs))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0);
    }
    let stub = command.spawn()?;
    // The command holds this process's copy of the stub's end.
    drop(command);
    let mut link = Link {
        stub,
        channel: ours,
    };
    match link.handshake(program, grace) {
        Ok((stdin, stdout, stderr)) => Ok(Started {
            link,
            stdin,
            stdout,
            stderr,
        }),
        Err(error) => {
            // A stub that has not answered "started" ends without a child
            // once its channel closes.
            let Link { mut stub, channel } = link;
            drop(channel);
            let _ = stub.wait();
            Err(error)
        }
    }
}

type Pipes = (Option<ChildStdin>, Option<ChildStdout>, Option<ChildStderr>);

impl Link {
    /// Send the start and read the answer.
    fn handshake(&mut self, program: &Program, grace: Duration) -> std::io::Result<Pipes> {
        let stdin = send_stream::<ChildStdin>(&program.stdin, std::io::stdin().as_fd(), true)?;
        let stdout = send_stream::<ChildStdout>(&program.stdout, std::io::stdout().as_fd(), false)?;
        let stderr = send_stream::<ChildStderr>(&program.stderr, std::io::stderr().as_fd(), false)?;
        let mut message = [0_u8; START_SPACE];
        let mut put = Put::new(&mut message);
        put.u8(START);
        put.bytes(&grace.as_secs().to_le_bytes());
        put.bytes(&grace.subsec_nanos().to_le_bytes());
        let mut descriptors: Vec<BorrowedFd<'_>> = Vec::new();
        for sent in [kind(&stdin), kind(&stdout), kind(&stderr)] {
            match sent {
                Some(descriptor) => {
                    put.u8(DESCRIPTOR);
                    descriptors.push(descriptor);
                }
                None => put.u8(NULL),
            }
        }
        let length = put.length;
        let mut space =
            vec![MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(descriptors.len()))];
        let mut control = SendAncillaryBuffer::new(&mut space);
        if !descriptors.is_empty() && !control.push(SendAncillaryMessage::ScmRights(&descriptors)) {
            return Err(rustix::io::Errno::NOBUFS.into());
        }
        let bytes = message.get(..length).unwrap_or_default();
        rustix::net::sendmsg(
            &self.channel,
            &[IoSlice::new(bytes)],
            &mut control,
            SendFlags::NOSIGNAL,
        )?;
        let answer = self.receive(None).map_err(|error| match error.kind() {
            // Killed by another process, the stub may have started the
            // program before it could answer; its group is then out of reach.
            std::io::ErrorKind::BrokenPipe => std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "the process stub ended before it answered the start: \
                 the program may have started, its group with no owner",
            ),
            _ => error,
        })?;
        match answer {
            Some(Answer::Started(_)) => Ok((owned(stdin), owned(stdout), owned(stderr))),
            Some(Answer::Refused(errno)) => Err(std::io::Error::from_raw_os_error(errno)),
            Some(_) | None => Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "the process stub answered its start with no start",
            )),
        }
    }

    /// The stub's next answer, waiting up to `timeout` (`None`: no
    /// timeout); `None` when none came. The channel's end is the stub's
    /// death: an error. A packet longer than any answer is of no known
    /// form: `length` is its whole length (`MSG_TRUNC`).
    pub(crate) fn receive(&self, timeout: Option<Duration>) -> std::io::Result<Option<Answer>> {
        if !readable(self.channel.as_fd(), timeout)? {
            return Ok(None);
        }
        let mut bytes = [0_u8; ANSWER_SPACE];
        let length = receive_packet(self.channel.as_fd(), &mut bytes)?;
        if length == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "the process stub ended",
            ));
        }
        decode_answer(bytes.get(..length).unwrap_or_default())
            .map(Some)
            .ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "the process stub sent a message of no known form",
                )
            })
    }

    /// Ask the stub for the answering end.
    pub(crate) fn end(&self) -> std::io::Result<()> {
        rustix::net::send(&self.channel, &[END], SendFlags::NOSIGNAL)?;
        Ok(())
    }

    /// The last resort: one write. A failed write means the stub is gone;
    /// its child is not gone with it, and nothing here signals it.
    pub(crate) fn kill(&self) {
        let _ = rustix::net::send(
            &self.channel,
            &[KILL],
            SendFlags::NOSIGNAL | SendFlags::DONTWAIT,
        );
    }

    /// Reap the stub, which exits once it answered an end. A wait for a
    /// child of this process fails only where the child has been reaped
    /// already (`ECHILD`: another wait took it, or this process ignores
    /// SIGCHLD), which leaves no stub to reap; the end it answered stands.
    pub(crate) fn reap(&mut self) {
        let _ = self.stub.wait();
    }
}

fn kind<Own>(sent: &Sent<Own>) -> Option<BorrowedFd<'_>> {
    match sent {
        Sent::Null => None,
        Sent::Child(descriptor, _) => Some(descriptor.as_fd()),
    }
}

fn owned<Own>(sent: Sent<Own>) -> Option<Own> {
    match sent {
        Sent::Null => None,
        Sent::Child(_, own) => own,
    }
}

/// What a start message tells the stub.
struct Start {
    grace: Duration,
    stdin: Option<OwnedFd>,
    stdout: Option<OwnedFd>,
    stderr: Option<OwnedFd>,
}

/// The nanoseconds of a second.
const NANOS_PER_SECOND: u32 = 1_000_000_000;

fn decode_start(bytes: &[u8], mut descriptors: std::vec::IntoIter<OwnedFd>) -> Option<Start> {
    let mut take = Take(bytes);
    if take.u8()? != START {
        return None;
    }
    // A grace as `Duration` holds it: whole seconds, and nanoseconds below
    // one second; nanoseconds of a second or more are of no known form.
    let seconds = take.u64()?;
    let nanoseconds = take
        .u32()
        .filter(|nanoseconds| *nanoseconds < NANOS_PER_SECOND)?;
    let grace =
        Duration::from_secs(seconds).checked_add(Duration::from_nanos(u64::from(nanoseconds)))?;
    let mut stream = |take: &mut Take<'_>| match take.u8() {
        Some(NULL) => Some(None),
        Some(DESCRIPTOR) => descriptors.next().map(Some),
        Some(_) | None => None,
    };
    let stdin = stream(&mut take)?;
    let stdout = stream(&mut take)?;
    let stderr = stream(&mut take)?;
    (take.0.is_empty() && descriptors.next().is_none()).then_some(Start {
        grace,
        stdin,
        stdout,
        stderr,
    })
}

/// Whether `channel` was made by this process's parent, running as this
/// process's effective user: the stub serves no one else.
///
/// The peer credentials of one end of a socket pair (`SO_PEERCRED`) are
/// the process that called `socketpair` and its effective user at that
/// call. So this holds the stub to its owner wherever a privilege changes
/// the user identifier: a caller that starts a binary with more rights
/// (through `sudo`, or a set-user-ID file) with the hidden argument, on a
/// pair the caller made, is refused, because the pair's maker either has
/// another user or is not the stub's parent (`sudo` stays the parent of
/// what it runs).
///
/// It does not establish which program made the pair. A process that made
/// the pair and then became the stub's parent by `exec` keeps its
/// identifier and is still the pair's maker; in this crate's use the maker
/// is the tool itself, which made the pair and then started the stub. Nor
/// does it hold for a privilege that leaves the user identifier as it is
/// (file capabilities).
fn made_by_parent(channel: BorrowedFd<'_>) -> bool {
    let Ok(peer) = rustix::net::sockopt::socket_peercred(channel) else {
        return false;
    };
    serves(
        Ours {
            parent: rustix::process::getppid(),
            user: rustix::process::geteuid(),
        },
        &peer,
    )
}

/// This process's parent and effective user, as [`serves`] weighs them.
#[derive(Clone, Copy)]
struct Ours {
    parent: Option<Pid>,
    user: rustix::process::Uid,
}

/// Whether a stub that is `ours` serves the channel `peer` made: its maker
/// is this process's parent, and made it as this process's effective user.
fn serves(ours: Ours, peer: &rustix::net::UCred) -> bool {
    ours.parent == Some(peer.pid) && ours.user == peer.uid
}

/// The stub: read the start, start the child, answer, then serve the
/// owner's end or its death. `arguments` are the program and its
/// arguments.
fn serve(arguments: Vec<OsString>) -> ExitCode {
    let stdin = std::io::stdin();
    if !made_by_parent(stdin.as_fd()) {
        // Not our owner's channel: start nothing, answer nothing.
        return ExitCode::FAILURE;
    }
    let channel = match rustix::io::fcntl_dupfd_cloexec(stdin.as_fd(), 3) {
        Ok(channel) => channel,
        Err(error) => {
            let _ = send_answer(stdin.as_fd(), Answer::Refused(error.raw_os_error()));
            return ExitCode::FAILURE;
        }
    };
    let start = match receive_start(&channel) {
        Ok(start) => start,
        // The owner died before the start: no child, and no one to answer.
        Err(Unstarted::OwnerGone) => return ExitCode::FAILURE,
        Err(Unstarted::Refused(errno)) => {
            let _ = send_answer(channel.as_fd(), Answer::Refused(errno));
            return ExitCode::FAILURE;
        }
    };
    let Some((program, args)) = arguments.split_first() else {
        let _ = send_answer(
            channel.as_fd(),
            Answer::Refused(rustix::io::Errno::PROTO.raw_os_error()),
        );
        return ExitCode::FAILURE;
    };
    let grace = start.grace;
    let mut group = match launch(program, args, start) {
        Ok(group) => group,
        Err(error) => {
            let _ = send_answer(channel.as_fd(), Answer::Refused(errno(&error)));
            return ExitCode::FAILURE;
        }
    };
    let _ = send_answer(channel.as_fd(), Answer::Started(group.pid()));
    let (request, leader) = watch(&mut Served {
        channel: &channel,
        group: &group,
    });
    let exited = match leader {
        Leader::Exited(status) => Some(status),
        Leader::Running | Leader::Held | Leader::Unread => None,
    };
    match request {
        Request::End => {
            let answer = match group.end(exited, grace) {
                Ok(ended) => Answer::Ended(ended),
                Err(failed) => Answer::EndFailed(failed.errno(), failed.left(), failed.exited()),
            };
            let _ = send_answer(channel.as_fd(), answer);
        }
        Request::Kill => {
            let _ = group.kill();
        }
        Request::OwnerGone => {
            let _ = group.end(exited, grace);
        }
    }
    ExitCode::SUCCESS
}

/// What the stub's loop asks of its leader and its owner.
trait Watched {
    /// The next event, waiting as `wake` says.
    fn next_event(&mut self, wake: Wake) -> Event;
    /// The leader's exit, read without reaping it.
    fn leader_exit(&mut self) -> std::io::Result<Option<ExitStatus>>;
    /// Tell the owner the leader exited by itself.
    fn exited(&mut self, status: ExitStatus);
}

/// The stub's loop until the owner's request: the leader's exit is read
/// each time its parent is woken for it and told the owner once; the
/// request, and what is then known of the leader.
fn watch(watched: &mut impl Watched) -> (Request, Leader) {
    let mut leader = Leader::Running;
    loop {
        match watched.next_event(wake(leader)) {
            Event::LeaderExited => {
                leader = match watched.leader_exit() {
                    Ok(Some(status)) => {
                        watched.exited(status);
                        Leader::Exited(status)
                    }
                    // SOURCE: pidfd_open(2): the pidfd is readable once the
                    // task is a zombie; ptrace(2), "Real parent": its exit is
                    // reported to the real parent only after the tracer
                    // consumed it. So a pidfd that answers while `waitid`
                    // reads no exit is a leader a tracer holds: read it again
                    // after a while instead of waiting on the pidfd.
                    Ok(None) => Leader::Held,
                    // The pidfd answered without an exit to read: the end
                    // reads it again.
                    Err(_) => Leader::Unread,
                }
            }
            Event::Request(request) => return (request, leader),
        }
    }
}

/// The stub's side of its channel and its group, as its loop asks them.
struct Served<'a> {
    channel: &'a OwnedFd,
    group: &'a Group,
}

impl Watched for Served<'_> {
    fn next_event(&mut self, wake: Wake) -> Event {
        next_event(self.channel, self.group, wake)
    }

    fn leader_exit(&mut self) -> std::io::Result<Option<ExitStatus>> {
        self.group.leader_exit()
    }

    fn exited(&mut self, status: ExitStatus) {
        let _ = send_answer(self.channel.as_fd(), Answer::Exited(status));
    }
}

/// What the stub's loop waits on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wake {
    /// The owner's message or the leader's pidfd.
    ChannelOrLeader,
    /// The owner's message, or [`HELD`] passed: then the leader is read
    /// again. Its pidfd is not watched: it stays readable.
    ChannelOrHeld,
    /// The owner's message alone.
    Channel,
}

/// What the loop waits on with the leader in `leader`.
fn wake(leader: Leader) -> Wake {
    match leader {
        Leader::Running => Wake::ChannelOrLeader,
        Leader::Held => Wake::ChannelOrHeld,
        Leader::Exited(_) | Leader::Unread => Wake::Channel,
    }
}

/// What the stub knows of the leader's exit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Leader {
    /// Watched: its pidfd wakes the stub.
    Running,
    /// Its pidfd answered, but a tracer holds its exit: read again after
    /// [`HELD`].
    Held,
    /// It exited by itself, and the owner was told.
    Exited(ExitStatus),
    /// Its pidfd answered without an exit to read; the end reads it again.
    Unread,
}

/// How long the stub waits before it reads again the exit of a leader a
/// tracer holds: nothing wakes the stub when the tracer lets it go but a
/// SIGCHLD, for which the stub sets no disposition.
const HELD: rustix::time::Timespec = rustix::time::Timespec {
    tv_sec: 0,
    tv_nsec: 100_000_000,
};

/// What the stub's loop waits for.
#[derive(Debug, PartialEq, Eq)]
enum Event {
    LeaderExited,
    Request(Request),
}

#[derive(Debug, PartialEq, Eq)]
enum Request {
    End,
    Kill,
    /// The channel ended without a request, or carried what no owner sends.
    OwnerGone,
}

/// Wait until one of `fds` is ready or `timeout` passed; how many are.
fn wait_for(
    fds: &mut [PollFd<'_>],
    timeout: Option<&rustix::time::Timespec>,
) -> rustix::io::Result<usize> {
    loop {
        match rustix::event::poll(fds, timeout) {
            Err(rustix::io::Errno::INTR) => {}
            ready => return ready,
        }
    }
}

/// The next event, waiting as `wake` says: the owner's message, the
/// leader's pidfd, or the end of [`HELD`]. The owner's message is read
/// first: an end reads the leader's exit before it signals.
fn next_event(channel: &OwnedFd, group: &Group, wake: Wake) -> Event {
    loop {
        let (channel_ready, leader_ready) = match wake {
            Wake::ChannelOrLeader => {
                let mut fds = [
                    PollFd::new(channel, PollFlags::IN),
                    PollFd::from_borrowed_fd(group.pidfd(), PollFlags::IN),
                ];
                if wait_for(&mut fds, None).is_err() {
                    return Event::Request(Request::OwnerGone);
                }
                let [channel_ready, leader_ready] = fds.map(|fd| !fd.revents().is_empty());
                (channel_ready, leader_ready)
            }
            Wake::ChannelOrHeld | Wake::Channel => {
                let timeout = match wake {
                    Wake::ChannelOrHeld => Some(&HELD),
                    Wake::ChannelOrLeader | Wake::Channel => None,
                };
                let mut fds = [PollFd::new(channel, PollFlags::IN)];
                if wait_for(&mut fds, timeout).is_err() {
                    return Event::Request(Request::OwnerGone);
                }
                let [channel_ready] = fds.map(|fd| !fd.revents().is_empty());
                // A held leader is read again once the wait has passed.
                (channel_ready, wake == Wake::ChannelOrHeld)
            }
        };
        if channel_ready {
            return Event::Request(request(channel));
        }
        if leader_ready {
            return Event::LeaderExited;
        }
    }
}

/// The owner's request: one packet of one byte (`MSG_TRUNC` gives the
/// packet's whole length).
fn request(channel: &OwnedFd) -> Request {
    let mut byte = [0_u8; 1];
    match receive_packet(channel.as_fd(), &mut byte) {
        Ok(1) if byte == [END] => Request::End,
        Ok(1) if byte == [KILL] => Request::Kill,
        // The end of the channel, or what no owner sends.
        Ok(_) | Err(_) => Request::OwnerGone,
    }
}

/// The next packet on `channel`, into `bytes`: its whole length
/// (`MSG_TRUNC`), 0 at the channel's end. SOURCE: Linux
/// `net/unix/af_unix.c` `unix_release_sock`: a peer that closes its end
/// with a packet of ours unread (the leader's exit before a destructor's
/// kill; a request the stub never read) sets `ECONNRESET` on this end, and
/// `net/core/datagram.c` `__skb_try_recv_datagram` reports it before the
/// queue, once (`sock_error` clears it). What the peer sent before it
/// closed is read after the reset.
fn receive_packet(channel: BorrowedFd<'_>, bytes: &mut [u8]) -> rustix::io::Result<usize> {
    let mut reset = Reset::Unreported;
    loop {
        match rustix::net::recv(channel, &mut *bytes, RecvFlags::TRUNC) {
            Ok((_, length)) => return Ok(length),
            Err(rustix::io::Errno::INTR) => {}
            Err(rustix::io::Errno::CONNRESET) if reset == Reset::Unreported => {
                reset = Reset::Reported;
            }
            Err(error) => return Err(error),
        }
    }
}

/// Whether [`receive_packet`] was told of the channel's reset.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reset {
    Unreported,
    Reported,
}

fn send_answer(channel: BorrowedFd<'_>, answer: Answer) -> std::io::Result<()> {
    let (bytes, length) = encode_answer(answer);
    rustix::net::send(
        channel,
        bytes.get(..length).unwrap_or_default(),
        SendFlags::NOSIGNAL,
    )?;
    Ok(())
}

/// Why the stub starts nothing.
enum Unstarted {
    /// The channel ended before a start: the owner is gone.
    OwnerGone,
    /// A start the stub cannot serve, with the error it answers.
    Refused(i32),
}

/// The start message, with its descriptors close-on-exec in the stub. A
/// message longer than a start is `EMSGSIZE`; one of no known form
/// `EPROTO`. A start whose descriptors the kernel did not all install
/// (`MSG_CTRUNC`: the space holds every descriptor a start carries, so the
/// stub had no room for one, and the kernel does not say why) is the error
/// of allocating one more descriptor while those it did install are held,
/// `EMFILE` or `ENFILE`; where that allocation succeeds, `EPROTO`.
fn receive_start(channel: &OwnedFd) -> Result<Start, Unstarted> {
    let mut bytes = [0_u8; START_SPACE];
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(MOST_DESCRIPTORS))];
    let mut control = RecvAncillaryBuffer::new(&mut space);
    let received = loop {
        match rustix::net::recvmsg(
            channel,
            &mut [IoSliceMut::new(&mut bytes)],
            &mut control,
            RecvFlags::CMSG_CLOEXEC | RecvFlags::TRUNC,
        ) {
            Ok(received) => break received,
            Err(rustix::io::Errno::INTR) => {}
            Err(error) => return Err(Unstarted::Refused(error.raw_os_error())),
        }
    };
    let mut descriptors = Vec::new();
    for message in control.drain() {
        if let RecvAncillaryMessage::ScmRights(fds) = message {
            descriptors.extend(fds);
        }
    }
    if received.flags.contains(ReturnFlags::CTRUNC) {
        let errno = match rustix::io::fcntl_dupfd_cloexec(channel, 0) {
            Ok(_) => rustix::io::Errno::PROTO,
            Err(error) => error,
        };
        return Err(Unstarted::Refused(errno.raw_os_error()));
    }
    if received.bytes == 0 && descriptors.is_empty() {
        return Err(Unstarted::OwnerGone);
    }
    if received.flags.contains(ReturnFlags::TRUNC) || received.bytes > START_SPACE {
        return Err(Unstarted::Refused(
            rustix::io::Errno::MSGSIZE.raw_os_error(),
        ));
    }
    bytes
        .get(..received.bytes)
        .and_then(|bytes| decode_start(bytes, descriptors.into_iter()))
        .ok_or(Unstarted::Refused(rustix::io::Errno::PROTO.raw_os_error()))
}

/// Start the child as the leader of its group, with the streams the start
/// carried and no other descriptor of the stub: every descriptor the stub
/// holds but these is close-on-exec.
fn launch(program: &OsStr, args: &[OsString], start: Start) -> std::io::Result<Group> {
    let stream = |descriptor: Option<OwnedFd>| descriptor.map_or_else(Stdio::null, Stdio::from);
    let mut command = std::process::Command::new(program);
    command
        .args(args)
        .stdin(stream(start.stdin))
        .stdout(stream(start.stdout))
        .stderr(stream(start.stderr));
    let group = Group::start(&mut command);
    // The stub keeps no copy of what the child got: a reader of the child's
    // output ends with the group.
    drop(command);
    group
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kill_the_owner_sent_before_it_closed_with_an_answer_unread_is_read() {
        use std::os::unix::process::ExitStatusExt as _;
        let (owner, stub) = rustix::net::socketpair(
            AddressFamily::UNIX,
            SocketType::SEQPACKET,
            SocketFlags::CLOEXEC,
            None,
        )
        .unwrap();
        // The leader's exit, which the owner never reads.
        send_answer(stub.as_fd(), Answer::Exited(ExitStatus::from_raw(0))).unwrap();
        rustix::net::send(&owner, &[KILL], SendFlags::NOSIGNAL).unwrap();
        drop(owner);
        assert_eq!(request(&stub), Request::Kill);
        assert_eq!(request(&stub), Request::OwnerGone);
    }

    #[test]
    fn an_exit_the_stub_sent_before_it_died_with_a_request_unread_is_read() {
        use std::os::unix::process::ExitStatusExt as _;
        let (owner, stub) = rustix::net::socketpair(
            AddressFamily::UNIX,
            SocketType::SEQPACKET,
            SocketFlags::CLOEXEC,
            None,
        )
        .unwrap();
        send_answer(stub.as_fd(), Answer::Exited(ExitStatus::from_raw(0))).unwrap();
        // The end the stub never reads.
        rustix::net::send(&owner, &[END], SendFlags::NOSIGNAL).unwrap();
        drop(stub);
        let mut bytes = [0_u8; ANSWER_SPACE];
        let length = receive_packet(owner.as_fd(), &mut bytes).unwrap();
        assert_eq!(
            decode_answer(&bytes[..length]),
            Some(Answer::Exited(ExitStatus::from_raw(0)))
        );
        assert_eq!(receive_packet(owner.as_fd(), &mut bytes), Ok(0));
    }

    #[test]
    fn a_stub_serves_only_a_channel_its_parent_made_as_its_user() {
        use rustix::process::{Gid, Uid};
        let parent = Pid::from_raw(4242).unwrap();
        let other = Pid::from_raw(4243).unwrap();
        let user = Uid::from_raw(1000);
        let peer = |pid, uid| rustix::net::UCred {
            pid,
            uid,
            gid: Gid::from_raw(1000),
        };
        let ours = Ours {
            parent: Some(parent),
            user,
        };
        assert!(serves(ours, &peer(parent, user)));
        // Made by another process, as this user.
        assert!(!serves(ours, &peer(other, user)));
        // Made by the parent, as another user: a privilege between them.
        assert!(!serves(ours, &peer(parent, Uid::ROOT)));
        assert!(!serves(ours, &peer(parent, Uid::from_raw(65_534))));
        // A stub with no parent left serves no one.
        let orphan = Ours { parent: None, user };
        assert!(!serves(orphan, &peer(parent, user)));
    }

    #[test]
    fn a_started_answer_names_a_positive_pid() {
        for raw in [-1_i32, 0, i32::MIN] {
            let mut bytes = vec![STARTED];
            bytes.extend_from_slice(&raw.to_le_bytes());
            assert_eq!(decode_answer(&bytes), None, "{raw}");
        }
        let mut bytes = vec![STARTED];
        bytes.extend_from_slice(&7_i32.to_le_bytes());
        assert_eq!(
            decode_answer(&bytes),
            Some(Answer::Started(Pid::from_raw(7).unwrap()))
        );
    }

    #[test]
    fn an_end_failed_answer_carries_the_status_it_read() {
        let exited = ExitStatus::from_raw(3 << 8);
        for answer in [
            Answer::EndFailed(libc::ECHILD, Left::Group, None),
            Answer::EndFailed(libc::EIO, Left::Process, Some(exited)),
        ] {
            let (bytes, length) = encode_answer(answer);
            assert_eq!(decode_answer(&bytes[..length]), Some(answer));
        }
    }

    #[test]
    fn an_unseen_end_carries_the_listings_error_and_the_leaders_exit() {
        let killed = ExitStatus::from_raw(libc::SIGKILL);
        for exited_before in [false, true] {
            let answer = Answer::Ended(Ended::Unseen {
                status: killed,
                exited_before,
                unlisted: Unlisted::told(libc::EMFILE),
            });
            let (bytes, length) = encode_answer(answer);
            assert_eq!(decode_answer(&bytes[..length]), Some(answer));
        }
        // A flag of no known form.
        let (mut bytes, length) = encode_answer(Answer::Ended(Ended::Unseen {
            status: killed,
            exited_before: true,
            unlisted: Unlisted::told(libc::EMFILE),
        }));
        bytes[6] = 2;
        assert_eq!(decode_answer(&bytes[..length]), None);
    }

    /// A leader a tracer holds for `held` reads, then exits with
    /// `status`; the owner asks the end once it was told.
    struct Traced {
        held: usize,
        status: ExitStatus,
        reads: usize,
        wakes: Vec<Wake>,
        told: Vec<ExitStatus>,
    }

    impl Watched for Traced {
        fn next_event(&mut self, wake: Wake) -> Event {
            self.wakes.push(wake);
            match wake {
                // The pidfd answers at once, and so does every held wait.
                Wake::ChannelOrLeader | Wake::ChannelOrHeld => Event::LeaderExited,
                Wake::Channel => Event::Request(Request::End),
            }
        }

        fn leader_exit(&mut self) -> std::io::Result<Option<ExitStatus>> {
            self.reads += 1;
            Ok((self.reads > self.held).then_some(self.status))
        }

        fn exited(&mut self, status: ExitStatus) {
            self.told.push(status);
        }
    }

    #[test]
    fn a_leader_a_tracer_holds_is_read_again_until_its_exit() {
        let status = ExitStatus::from_raw(5 << 8);
        let mut traced = Traced {
            held: 3,
            status,
            reads: 0,
            wakes: Vec::new(),
            told: Vec::new(),
        };
        let (request, leader) = watch(&mut traced);
        assert_eq!((request, leader), (Request::End, Leader::Exited(status)));
        assert_eq!(traced.reads, 4, "one read a wake, three held and the exit");
        assert_eq!(traced.told, [status], "told once, of the exit");
        // Woken by the pidfd once; after a held read, never by it again
        // (it stays readable), only by the channel or the held wait.
        assert_eq!(
            traced.wakes,
            [
                Wake::ChannelOrLeader,
                Wake::ChannelOrHeld,
                Wake::ChannelOrHeld,
                Wake::ChannelOrHeld,
                Wake::Channel,
            ]
        );
    }

    #[test]
    fn a_leader_whose_exit_cannot_be_read_is_left_to_the_end() {
        struct Unreadable(Vec<Wake>);
        impl Watched for Unreadable {
            fn next_event(&mut self, wake: Wake) -> Event {
                self.0.push(wake);
                match wake {
                    Wake::ChannelOrLeader | Wake::ChannelOrHeld => Event::LeaderExited,
                    Wake::Channel => Event::Request(Request::Kill),
                }
            }
            fn leader_exit(&mut self) -> std::io::Result<Option<ExitStatus>> {
                Err(std::io::Error::from_raw_os_error(libc::ECHILD))
            }
            fn exited(&mut self, _: ExitStatus) {
                panic!("an unread exit was told");
            }
        }
        let mut unreadable = Unreadable(Vec::new());
        assert_eq!(watch(&mut unreadable), (Request::Kill, Leader::Unread));
        assert_eq!(unreadable.0, [Wake::ChannelOrLeader, Wake::Channel]);
    }

    #[test]
    fn a_grace_is_decoded_only_in_the_form_a_duration_holds() {
        let start = |seconds: u64, nanoseconds: u32| {
            let mut bytes = vec![START];
            bytes.extend_from_slice(&seconds.to_le_bytes());
            bytes.extend_from_slice(&nanoseconds.to_le_bytes());
            bytes.extend_from_slice(&[NULL, NULL, NULL]);
            decode_start(&bytes, Vec::new().into_iter()).map(|start| start.grace)
        };
        assert_eq!(
            start(u64::MAX, 999_999_999),
            Some(Duration::new(u64::MAX, 999_999_999))
        );
        assert_eq!(start(u64::MAX, 1_000_000_000), None);
        assert_eq!(start(0, u32::MAX), None);
    }
}
