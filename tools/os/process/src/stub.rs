//! The stub: the tool's own binary, executed by the path of the running
//! image (`/proc/self/exe`) behind [`ARGUMENT`], which starts a program as
//! the leader of a process group of its own, stays the leader's parent and
//! holds one end of a socket pair whose other end is its owner's.
//!
//! The channel is one `SOCK_SEQPACKET` socket pair, close-on-exec in the
//! tool. The stub's end reaches the stub as its standard input, which
//! `std`'s `Command` puts in place, so no descriptor is ever left
//! inheritable in the tool; every other descriptor the child gets (its
//! standard streams and the ones handed over) crosses the channel with
//! `SCM_RIGHTS`. Each message is one packet:
//!
//! | From | Message | Fields |
//! |---|---|---|
//! | owner | `S` start | the grace; whether core dumps are allowed; each standard stream's kind; the numbers of the handed-over descriptors; the descriptors |
//! | owner | `E` end | (the answering end: SIGTERM, the grace, SIGKILL, reap) |
//! | owner | `K` kill | (the last resort: SIGKILL, reap) |
//! | stub | `S` started | the leader's pid (the spawn's acceptance point) |
//! | stub | `R` refused | the operating system's error of the failed step |
//! | stub | `X` exited | the leader's status, once it exited by itself |
//! | stub | `D` ended | how the group was ended, and the leader's status |
//! | stub | `F` end failed | the operating system's error and what is left |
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
    ending::Left,
    group::{Ended, Group},
    program::{CoreDumps, Program, Stream},
};
use rustix::{
    event::{PollFd, PollFlags},
    fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd},
    net::{
        AddressFamily, RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, SendAncillaryBuffer,
        SendAncillaryMessage, SendFlags, SocketFlags, SocketType,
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

/// The most descriptors one message carries (the kernel's `SCM_MAX_FD`).
const MOST_DESCRIPTORS: usize = 253;
/// The longest start message: its fixed fields and a number for each
/// handed-over descriptor.
const START_SPACE: usize = 2048;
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
    EndFailed(i32, Left),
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
            let (kind, status) = match ended {
                Ended::ExitedBefore(status) => (0, status),
                Ended::WithinGrace(status) => (1, status),
                Ended::Killed(status) => (2, status),
            };
            put.u8(ENDED);
            put.u8(kind);
            put.i32(status.into_raw());
        }
        Answer::EndFailed(errno, left) => {
            put.u8(END_FAILED);
            put.i32(errno);
            put.u8(match left {
                Left::Group => 0,
                Left::Process => 1,
            });
        }
    }
    let length = put.length;
    (bytes, length)
}

fn decode_answer(bytes: &[u8]) -> Option<Answer> {
    let mut take = Take(bytes);
    let answer = match take.u8()? {
        STARTED => Answer::Started(Pid::from_raw(take.i32()?)?),
        REFUSED => Answer::Refused(take.i32()?),
        EXITED => Answer::Exited(ExitStatus::from_raw(take.i32()?)),
        ENDED => {
            let kind = take.u8()?;
            let status = ExitStatus::from_raw(take.i32()?);
            Answer::Ended(match kind {
                0 => Ended::ExitedBefore(status),
                1 => Ended::WithinGrace(status),
                2 => Ended::Killed(status),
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
            Answer::EndFailed(errno, left)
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
    stub: std::process::Child,
    channel: OwnedFd,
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
/// failed step, the stub reaped and no child left running.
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
        put.u8(match program.core_dumps {
            CoreDumps::Allowed => 1,
            CoreDumps::None => 0,
        });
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
        for handed in &program.handed_over {
            put.i32(handed.as_raw_fd());
            descriptors.push(handed.as_fd());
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
        match self.receive(None)? {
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
    /// death: an error.
    pub(crate) fn receive(&self, timeout: Option<Duration>) -> std::io::Result<Option<Answer>> {
        if !readable(self.channel.as_fd(), timeout)? {
            return Ok(None);
        }
        let mut bytes = [0_u8; ANSWER_SPACE];
        let length = loop {
            match rustix::net::recv(&self.channel, &mut bytes, RecvFlags::empty()) {
                Ok((_, length)) => break length,
                Err(rustix::io::Errno::INTR) => {}
                Err(error) => return Err(error.into()),
            }
        };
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

    /// The last resort: one write. A failed write means the stub is gone,
    /// and its child with it.
    pub(crate) fn kill(&self) {
        let _ = rustix::net::send(
            &self.channel,
            &[KILL],
            SendFlags::NOSIGNAL | SendFlags::DONTWAIT,
        );
    }

    /// Reap the stub, which exits once it answered an end.
    pub(crate) fn reap(&mut self) -> std::io::Result<()> {
        self.stub.wait().map(drop)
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
    core_dumps: CoreDumps,
    stdin: Option<OwnedFd>,
    stdout: Option<OwnedFd>,
    stderr: Option<OwnedFd>,
    /// Each handed-over descriptor with the number the child gets it at.
    handed_over: Vec<(i32, OwnedFd)>,
}

fn decode_start(bytes: &[u8], mut descriptors: std::vec::IntoIter<OwnedFd>) -> Option<Start> {
    let mut take = Take(bytes);
    if take.u8()? != START {
        return None;
    }
    let grace = Duration::new(take.u64()?, take.u32()?);
    let core_dumps = match take.u8()? {
        1 => CoreDumps::Allowed,
        0 => CoreDumps::None,
        _ => return None,
    };
    let mut stream = |take: &mut Take<'_>| match take.u8() {
        Some(NULL) => Some(None),
        Some(DESCRIPTOR) => descriptors.next().map(Some),
        Some(_) | None => None,
    };
    let stdin = stream(&mut take)?;
    let stdout = stream(&mut take)?;
    let stderr = stream(&mut take)?;
    let mut handed_over = Vec::new();
    while !take.0.is_empty() {
        handed_over.push((take.i32()?, descriptors.next()?));
    }
    descriptors.next().is_none().then_some(Start {
        grace,
        core_dumps,
        stdin,
        stdout,
        stderr,
        handed_over,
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
fn made_by_parent(channel: &OwnedFd) -> bool {
    let Ok(peer) = rustix::net::sockopt::socket_peercred(channel) else {
        return false;
    };
    rustix::process::getppid() == Some(peer.pid) && rustix::process::geteuid() == peer.uid
}

/// The stub: read the start, start the child, answer, then serve the
/// owner's end or its death. `arguments` are the program and its
/// arguments.
fn serve(arguments: Vec<OsString>) -> ExitCode {
    let Ok(channel) = rustix::io::fcntl_dupfd_cloexec(std::io::stdin().as_fd(), 3) else {
        return ExitCode::FAILURE;
    };
    if !made_by_parent(&channel) {
        // Not our owner's channel: start nothing, answer nothing.
        return ExitCode::FAILURE;
    }
    let Some((program, args)) = arguments.split_first() else {
        return ExitCode::FAILURE;
    };
    let Some(start) = receive_start(&channel) else {
        // The owner died before the start, or sent none: no child.
        return ExitCode::FAILURE;
    };
    let grace = start.grace;
    let (channel, mut group) = match launch(channel, program, args, start) {
        Ok(launched) => launched,
        Err((channel, error)) => {
            let _ = send_answer(&channel, Answer::Refused(errno(&error)));
            return ExitCode::FAILURE;
        }
    };
    let _ = send_answer(&channel, Answer::Started(group.pid()));
    let mut leader = Leader::Running;
    let request = loop {
        match next_event(&channel, &group, leader) {
            Event::LeaderExited => {
                leader = match group.leader_exit() {
                    Ok(Some(status)) => {
                        let _ = send_answer(&channel, Answer::Exited(status));
                        Leader::Exited(status)
                    }
                    Ok(None) => Leader::Running,
                    // The pidfd answered without an exit to read: the end
                    // reads it again.
                    Err(_) => Leader::Unread,
                }
            }
            Event::Request(request) => break request,
        }
    };
    let exited = match leader {
        Leader::Exited(status) => Some(status),
        Leader::Running | Leader::Unread => None,
    };
    match request {
        Request::End => {
            let answer = match group.end(exited, grace) {
                Ok(ended) => Answer::Ended(ended),
                Err(failed) => Answer::EndFailed(failed.errno(), failed.left()),
            };
            let _ = send_answer(&channel, answer);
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

/// What the stub knows of the leader's exit.
#[derive(Clone, Copy)]
enum Leader {
    /// Watched: its pidfd wakes the stub.
    Running,
    /// It exited by itself, and the owner was told.
    Exited(ExitStatus),
    /// Its pidfd answered without an exit to read; the end reads it again.
    Unread,
}

/// What the stub's loop waits for.
enum Event {
    LeaderExited,
    Request(Request),
}

enum Request {
    End,
    Kill,
    /// The channel ended without a request.
    OwnerGone,
}

/// The next event: the leader's exit (watched until it was seen) or the
/// owner's message, woken by either descriptor.
fn next_event(channel: &OwnedFd, group: &Group, leader: Leader) -> Event {
    loop {
        let mut fds = [
            PollFd::new(channel, PollFlags::IN),
            PollFd::from_borrowed_fd(group.pidfd(), PollFlags::IN),
        ];
        let watched = match leader {
            Leader::Running => fds.get_mut(..),
            Leader::Exited(_) | Leader::Unread => fds.get_mut(..1),
        };
        let Some(watched) = watched else {
            return Event::Request(Request::OwnerGone);
        };
        match rustix::event::poll(watched, None) {
            Ok(_) => {}
            Err(rustix::io::Errno::INTR) => continue,
            Err(_) => return Event::Request(Request::OwnerGone),
        }
        let [channel_ready, leader_ready] = fds.map(|fd| !fd.revents().is_empty());
        if channel_ready {
            let mut byte = [0_u8; 1];
            return Event::Request(
                match rustix::net::recv(channel, &mut byte, RecvFlags::empty()) {
                    Ok((_, 1)) if byte == [END] => Request::End,
                    Ok((_, 1)) if byte == [KILL] => Request::Kill,
                    Err(rustix::io::Errno::INTR) => continue,
                    // The end of the channel, or what no owner sends.
                    Ok(_) | Err(_) => Request::OwnerGone,
                },
            );
        }
        if leader_ready && matches!(leader, Leader::Running) {
            return Event::LeaderExited;
        }
    }
}

fn send_answer(channel: &OwnedFd, answer: Answer) -> std::io::Result<()> {
    let (bytes, length) = encode_answer(answer);
    rustix::net::send(
        channel,
        bytes.get(..length).unwrap_or_default(),
        SendFlags::NOSIGNAL,
    )?;
    Ok(())
}

/// The start message, with its descriptors close-on-exec in the stub.
fn receive_start(channel: &OwnedFd) -> Option<Start> {
    let mut bytes = [0_u8; START_SPACE];
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(MOST_DESCRIPTORS))];
    let mut control = RecvAncillaryBuffer::new(&mut space);
    let received = loop {
        match rustix::net::recvmsg(
            channel,
            &mut [IoSliceMut::new(&mut bytes)],
            &mut control,
            RecvFlags::CMSG_CLOEXEC,
        ) {
            Ok(received) => break received,
            Err(rustix::io::Errno::INTR) => {}
            Err(_) => return None,
        }
    };
    let mut descriptors = Vec::new();
    for message in control.drain() {
        if let RecvAncillaryMessage::ScmRights(fds) = message {
            descriptors.extend(fds);
        }
    }
    decode_start(bytes.get(..received.bytes)?, descriptors.into_iter())
}

/// Put the handed-over descriptors at their numbers, without close-on-exec,
/// set the core limit, and start the child as the leader of its group.
/// Every other descriptor of the stub, the channel first, moves above every
/// number the child gets, so that no number is taken when its descriptor is
/// put there.
fn launch(
    channel: OwnedFd,
    program: &OsStr,
    args: &[OsString],
    start: Start,
) -> Result<(OwnedFd, Group), (OwnedFd, std::io::Error)> {
    let floor = start
        .handed_over
        .iter()
        .map(|(number, _)| number.saturating_add(1))
        .fold(3, i32::max);
    let channel = match rustix::io::fcntl_dupfd_cloexec(&channel, floor) {
        Ok(lifted) => {
            drop(channel);
            lifted
        }
        Err(error) => return Err((channel, error.into())),
    };
    match place_and_start(floor, program, args, start) {
        Ok(group) => Ok((channel, group)),
        Err(error) => Err((channel, error)),
    }
}

/// `descriptor` moved to `floor` or above.
fn lift(descriptor: OwnedFd, floor: i32) -> std::io::Result<OwnedFd> {
    Ok(rustix::io::fcntl_dupfd_cloexec(&descriptor, floor)?)
}

fn place_and_start(
    floor: i32,
    program: &OsStr,
    args: &[OsString],
    start: Start,
) -> std::io::Result<Group> {
    let lift_stream =
        |descriptor: Option<OwnedFd>| descriptor.map(|fd| lift(fd, floor)).transpose();
    let stdin = lift_stream(start.stdin)?;
    let stdout = lift_stream(start.stdout)?;
    let stderr = lift_stream(start.stderr)?;
    let mut lifted = Vec::new();
    for (number, descriptor) in start.handed_over {
        if number < 3 {
            return Err(rustix::io::Errno::BADF.into());
        }
        lifted.push((number, lift(descriptor, floor)?));
    }
    let mut placed = Vec::new();
    for (number, descriptor) in lifted {
        let at = rustix::io::fcntl_dupfd_cloexec(&descriptor, number)?;
        if at.as_raw_fd() != number {
            return Err(rustix::io::Errno::BADF.into());
        }
        rustix::io::fcntl_setfd(&at, rustix::io::FdFlags::empty())?;
        placed.push(at);
    }
    if let CoreDumps::None = start.core_dumps {
        rustix::process::setrlimit(
            rustix::process::Resource::Core,
            rustix::process::Rlimit {
                current: Some(0),
                maximum: Some(0),
            },
        )?;
    }
    let stream = |descriptor: Option<OwnedFd>| descriptor.map_or_else(Stdio::null, Stdio::from);
    let mut command = std::process::Command::new(program);
    command
        .args(args)
        .stdin(stream(stdin))
        .stdout(stream(stdout))
        .stderr(stream(stderr));
    let group = Group::start(&mut command);
    // The stub keeps no copy of what the child got: a reader of the child's
    // output ends with the group.
    drop(command);
    drop(placed);
    group
}
