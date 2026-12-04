//! The answering ends through the public API, with real children, under
//! the test owner: the owner is its children's parent. The test binary
//! plays every process: `role` is a test that does nothing unless [`ROLE`]
//! names a part, in the environment the child is spawned with. A role marks
//! on a pipe the test made; a role that must be ended parks until a signal
//! ends it, and a role this test process started itself is killed when the
//! thread that started it ends ([`DIES_WITH`]): a test that fails leaves no
//! parked child of its own. A descendant a role leaves is not: its leader's
//! end is what the test checks, and a failed test may leave it. A wait for
//! a mark is a blocking read, a wait for a process's end
//! its pidfd, opened while the mark says the process runs. No wait has a
//! deadline: a fault hangs the test, and no assertion depends on how long
//! anything took. A grace that must pass is spent at once, one that must
//! not is long.

use super::Child;
use crate::{
    Parent, Program, Stream,
    deadline::Deadline,
    ending::{Ending, Outcome},
    grace::{self, Grace, tests::SPENT},
    group::Group,
};
use std::{
    os::{fd::OwnedFd, unix::process::ExitStatusExt},
    process::Command,
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};

const ROLE: &str = "OER_TOOLS_OS_PROCESS_TEST_ROLE";

/// The pid of the process that started a role itself: the role asks to be
/// killed when the thread that started it ends, and fails at once where
/// that process had gone before it asked. A descendant a role leaves does
/// not carry it.
const DIES_WITH: &str = "OER_TOOLS_OS_PROCESS_TEST_DIES_WITH";

/// What a role that ends by itself panics with: libtest then exits with
/// [`FAILED`].
const FAILS: &str = "this role ends by itself, as a failed test";
/// The exit code of a test binary whose test failed.
const FAILED: i32 = 101;

/// A grace that must not pass in a test.
const LONG: Grace = grace::ENDS_A_STAND_SESSION;

/// The arguments that run only the `role` test.
const ROLE_ONLY: [&str; 4] = [
    "--exact",
    "owned::tests::role",
    "--nocapture",
    "--test-threads=1",
];

/// This binary running only the `role` test as `role`, as a program of this
/// crate with no stream: a role whose marks nobody reads.
fn this_program(role: &str) -> Program {
    let mut program = Program::new(std::env::current_exe().unwrap());
    program
        .args(ROLE_ONLY)
        .env(ROLE, role)
        .env(DIES_WITH, std::process::id().to_string())
        .stdin(Stream::null())
        .stdout(Stream::null())
        .stderr(Stream::null());
    program
}

/// SIGTERM does not end this process.
fn ignore_sigterm() {
    signal_hook::flag::register(
        signal_hook::consts::SIGTERM,
        Arc::new(AtomicBool::new(false)),
    )
    .unwrap();
}

/// Wait for no time and for nothing: a parked role ends by a signal.
fn park() -> ! {
    loop {
        std::thread::park();
    }
}

/// What starts a line a piped role writes as a mark: libtest prints other
/// lines on the same stream.
const MARK: &str = "mark: ";

/// This binary running only the `role` test as `role`, its marks on its
/// stdout, its SIGTERM marks on its stderr, its stdin the test's: three
/// pipes, no file.
fn this_role(role: &str) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(ROLE_ONLY)
        .env(ROLE, role)
        .env(DIES_WITH, std::process::id().to_string())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    command
}

/// [`this_role`] as a program of this crate, its stdout piped.
fn this_role_program(role: &str) -> Program {
    let mut program = Program::new(std::env::current_exe().unwrap());
    program
        .args(ROLE_ONLY)
        .env(ROLE, role)
        .env(DIES_WITH, std::process::id().to_string())
        .stdin(Stream::null())
        .stdout(Stream::piped())
        .stderr(Stream::null());
    program
}

/// This binary as `role`, its streams this process's: a descendant marks
/// on its leader's pipes, and outlives its leader.
fn descendant_role(role: &str) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(ROLE_ONLY)
        .env(ROLE, role)
        .env_remove(DIES_WITH);
    command
}

/// Write `text` as a mark on this process's stdout, on a line of its own:
/// libtest has begun a line there for the test that runs.
fn mark(text: &str) {
    use std::io::Write as _;
    let mut stdout = std::io::stdout().lock();
    stdout
        .write_all(format!("\n{MARK}{text}\n").as_bytes())
        .unwrap();
    stdout.flush().unwrap();
}

/// Write a byte on this process's stderr when SIGTERM is delivered: the
/// signal's mark, made by the handler.
fn mark_sigterm() {
    use std::os::fd::AsFd as _;
    let stderr = std::io::stderr().as_fd().try_clone_to_owned().unwrap();
    signal_hook::low_level::pipe::register(signal_hook::consts::SIGTERM, stderr).unwrap();
}

/// The marks a role writes on a pipe.
struct Marks<R> {
    input: R,
    held: Vec<u8>,
}

impl<R: std::io::Read> Marks<R> {
    fn new(input: R) -> Self {
        Self {
            input,
            held: Vec::new(),
        }
    }

    /// The next mark, read until it comes.
    fn next(&mut self) -> String {
        loop {
            while let Some(end) = self.held.iter().position(|byte| *byte == b'\n') {
                let line: Vec<u8> = self.held.drain(..=end).collect();
                let line = String::from_utf8(line).unwrap();
                if let Some(mark) = line.trim_end().strip_prefix(MARK) {
                    return mark.to_owned();
                }
            }
            let mut chunk = [0_u8; 512];
            let length = self.input.read(&mut chunk).unwrap();
            assert!(length > 0, "the pipe ended before a mark");
            self.held.extend_from_slice(&chunk[..length]);
        }
    }

    /// The pids the next marks name for `names`, in whatever order they
    /// came.
    fn pids<const N: usize>(&mut self, names: [&str; N]) -> [u32; N] {
        let mut pids = [0_u32; N];
        for _ in 0..N {
            let mark = self.next();
            let (name, pid) = mark.split_once(' ').unwrap();
            let index = names.iter().position(|known| *known == name).unwrap();
            pids[index] = pid.parse().unwrap();
        }
        pids
    }
}

/// The pidfd of `pid`, which a mark says runs: it names that process
/// whatever happens to the pid after.
fn pidfd(pid: u32) -> OwnedFd {
    let pid = rustix::process::Pid::from_raw(i32::try_from(pid).unwrap()).unwrap();
    rustix::process::pidfd_open(pid, rustix::process::PidfdFlags::empty()).unwrap()
}

/// Wait until the process of `pidfd` has exited.
fn ended(pidfd: &OwnedFd) {
    use std::os::fd::AsFd as _;
    assert!(crate::stub::readable(pidfd.as_fd(), None).unwrap());
}

/// Whether the process of `pidfd` has exited, looked at without a wait.
fn gone(pidfd: &OwnedFd) -> bool {
    use std::os::fd::AsFd as _;
    crate::stub::readable(pidfd.as_fd(), Some(Duration::ZERO)).unwrap()
}

/// Whether `pid` runs as an end sees its group's members: its state in
/// `/proc` is neither a zombie's nor a dead process's. A process whose main
/// thread has exited while its other threads still end runs no more here,
/// though its pidfd is not yet readable.
fn runs(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|stat| {
            let (_, fields) = stat.rsplit_once(')')?;
            fields
                .split_whitespace()
                .next()
                .map(|state| state != "Z" && state != "X")
        })
        .unwrap_or(false)
}

/// Wait for the byte a SIGTERM handler wrote on `term`.
fn signalled(term: &mut impl std::io::Read) {
    let mut byte = [0_u8; 1];
    assert_eq!(term.read(&mut byte).unwrap(), 1, "the pipe ended unmarked");
}

/// Play `role`.
fn play(role: &str) {
    let me = std::process::id();
    match role {
        "parks" => {
            mark(&format!("parked {me}"));
            park()
        }
        "fails" => {
            mark(&format!("failing {me}"));
            panic!("{FAILS}")
        }
        "fails-leaving-a-descendant" => {
            // It parks, marked on this process's stdout, and is left.
            let mut descendant = descendant_role("parks").spawn().unwrap();
            // It runs on: this does not wait for it.
            drop(descendant.try_wait());
            panic!("{FAILS}");
        }
        "ignores-sigterm" => {
            ignore_sigterm();
            let mut descendant = descendant_role("ignores-sigterm-alone").spawn().unwrap();
            // It runs on: this does not wait for it.
            drop(descendant.try_wait());
            mark(&format!("leader {me}"));
            park()
        }
        "ignores-sigterm-alone" => {
            ignore_sigterm();
            mark(&format!("descendant {me}"));
            park()
        }
        "leaves-one-released-on-sigterm" => {
            let mut descendant = descendant_role("released-on-sigterm").spawn().unwrap();
            // It runs on: this does not wait for it.
            drop(descendant.try_wait());
            mark(&format!("leader {me}"));
            park()
        }
        "released-on-sigterm" => {
            mark_sigterm();
            mark(&format!("descendant {me}"));
            // Released by a byte on stdin, or by its end.
            let mut byte = [0_u8; 1];
            drop(std::io::Read::read(&mut std::io::stdin(), &mut byte));
            mark("released");
        }
        "leaves-one-ignoring-sigterm" => {
            let mut descendant = descendant_role("ignores-sigterm-alone").spawn().unwrap();
            // It runs on: this does not wait for it.
            drop(descendant.try_wait());
            mark(&format!("leader {me}"));
            park()
        }
        "tool" => {
            let _signals = crate::install_signal_handlers().unwrap();
            let mut child = Child::spawn_with_grace(
                Parent::test_owner(),
                &mut this_role_program("parks"),
                LONG,
            )
            .unwrap();
            Marks::new(child.take_stdout().unwrap()).pids(["parked"]);
            mark("started");
            match child.wait_or_end(Deadline::never()) {
                Ok(Outcome::Cancelled(Ending::WithinGrace(status))) => mark(&format!(
                    "cancelled within its grace by {:?}",
                    status.signal()
                )),
                other => mark(&format!("unexpected {other:?}")),
            }
        }
        "tool-after-exit" => {
            let _signals = crate::install_signal_handlers().unwrap();
            let (cancel, cancelled) = std::sync::mpsc::channel();
            let _cancelled = crate::notify_on_cancel(move || {
                let _ = cancel.send(());
            });
            let mut child = Child::spawn_with_grace(
                Parent::test_owner(),
                &mut this_role_program("fails"),
                LONG,
            )
            .unwrap();
            let [leader] = Marks::new(child.take_stdout().unwrap()).pids(["failing"]);
            // The child has exited by itself, unreaped (its owner has not
            // looked: its pid is its own), before its owner first looks;
            // then the tool is cancelled.
            ended(&pidfd(leader));
            mark("exited");
            cancelled.recv().unwrap();
            match child.wait_or_end(Deadline::never()) {
                Ok(Outcome::Exited(status)) => mark(&format!("exited with {:?}", status.code())),
                other => mark(&format!("unexpected {other:?}")),
            }
        }
        other => panic!("unknown role {other}"),
    }
}

#[test]
fn role() {
    if let Some(role) = std::env::var_os(ROLE) {
        if let Some(parent) = std::env::var_os(DIES_WITH) {
            dies_with(parent.to_str().unwrap().parse().unwrap());
        }
        play(role.to_str().unwrap());
    }
}

/// Be killed when the thread of `parent` that started this process ends;
/// a parent that had gone before the ask is this process's end too.
fn dies_with(parent: i32) {
    rustix::process::set_parent_process_death_signal(Some(rustix::process::Signal::KILL)).unwrap();
    assert_eq!(
        rustix::process::Pid::as_raw(rustix::process::getppid()),
        parent,
        "the parent had gone"
    );
}

#[test]
fn a_child_that_exits_by_itself_is_answered_and_its_descendant_ended() {
    let mut child = Child::spawn_with_grace(
        Parent::test_owner(),
        &mut this_role_program("fails-leaving-a-descendant"),
        LONG,
    )
    .unwrap();
    let [pid] = Marks::new(child.take_stdout().unwrap()).pids(["parked"]);
    let descendant = pidfd(pid);
    let outcome = child.wait_or_end(Deadline::never()).unwrap();
    assert!(
        matches!(outcome, Outcome::Exited(status) if status.code() == Some(FAILED)),
        "{outcome:?}"
    );
    // The end saw the group gone, as this look does; the descendant (a test
    // binary, whose test runs on a thread of its own) then ends whole.
    assert!(!runs(pid), "the descendant outlived the wait");
    ended(&descendant);
}

#[test]
fn a_passed_deadline_ends_the_child_on_sigterm_within_its_grace() {
    let mut child =
        Child::spawn_with_grace(Parent::test_owner(), &mut this_program("parks"), LONG).unwrap();
    let outcome = child.wait_or_end(Deadline::passed()).unwrap();
    assert!(
        matches!(
            outcome,
            Outcome::DeadlinePassed(Ending::WithinGrace(status))
                if status.signal() == Some(libc::SIGTERM)
        ),
        "{outcome:?}"
    );
}

#[test]
fn a_child_that_ignores_sigterm_is_killed_with_its_descendant_once_its_grace_is_spent() {
    let mut child = Child::spawn_with_grace(
        Parent::test_owner(),
        &mut this_role_program("ignores-sigterm"),
        SPENT,
    )
    .unwrap();
    let [leader, descendant] =
        Marks::new(child.take_stdout().unwrap()).pids(["leader", "descendant"]);
    let (leader, descendant) = (pidfd(leader), pidfd(descendant));
    let ending = child.stop().unwrap();
    assert!(
        matches!(
            ending,
            Ending::Killed { status, grace }
                if status.signal() == Some(libc::SIGKILL) && grace == SPENT
        ),
        "{ending:?}"
    );
    // The SIGKILL ends both; the end does not wait for the descendant
    // beyond its settle, so this does.
    assert!(gone(&leader), "the leader outlived the stop");
    ended(&descendant);
}

#[test]
fn a_stop_ends_a_running_child_within_its_grace_and_a_second_answers_the_same() {
    let mut child =
        Child::spawn_with_grace(Parent::test_owner(), &mut this_program("parks"), LONG).unwrap();
    let first = child.stop().unwrap();
    assert!(
        matches!(first, Ending::WithinGrace(status) if status.signal() == Some(libc::SIGTERM)),
        "{first:?}"
    );
    assert_eq!(child.stop().unwrap(), first);
    assert_eq!(child.try_wait().unwrap(), Some(first.status()));
    assert_eq!(
        child.wait_or_end(Deadline::never()).unwrap(),
        Outcome::EndedBefore(first)
    );
}

#[test]
fn a_stop_after_the_child_exited_by_itself_answers_its_status() {
    let mut child =
        Child::spawn_with_grace(Parent::test_owner(), &mut this_role_program("fails"), LONG)
            .unwrap();
    let [failing] = Marks::new(child.take_stdout().unwrap()).pids(["failing"]);
    // Unreaped until its owner looks: its pid is its own.
    ended(&pidfd(failing));
    let exited = child.try_wait().unwrap().unwrap();
    assert_eq!(exited.code(), Some(FAILED));
    assert_eq!(child.stop().unwrap(), Ending::ExitedBefore(exited));
}

#[test]
fn a_cancelled_tool_ends_its_child_and_answers_cancelled() {
    let mut tool = this_role("tool").spawn().unwrap();
    let mut marks = Marks::new(tool.stdout.take().unwrap());
    assert_eq!(marks.next(), "started");
    rustix::process::kill_process(
        rustix::process::Pid::from_child(&tool),
        rustix::process::Signal::TERM,
    )
    .unwrap();
    assert_eq!(
        marks.next(),
        format!("cancelled within its grace by {:?}", Some(libc::SIGTERM))
    );
    assert!(tool.wait().unwrap().success());
}

#[test]
fn a_listing_that_fails_during_the_grace_keeps_the_grace() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let mut group = Group::start(&mut this_role("leaves-one-released-on-sigterm")).unwrap();
    let mut marks = Marks::new(group.leader().stdout.take().unwrap());
    let mut term = group.leader().stderr.take().unwrap();
    let mut release = group.leader().stdin.take().unwrap();
    let [_, descendant] = marks.pids(["leader", "descendant"]);
    let descendant = pidfd(descendant);
    let released = AtomicBool::new(false);
    let failed = AtomicUsize::new(0);
    let (listing_failed, a_listing_failed) = std::sync::mpsc::channel();
    let answer = std::thread::scope(|scope| {
        // The leader ends on SIGTERM; its descendant marks it and ends only
        // once released, which this thread does once a listing has failed.
        let released = &released;
        let releaser = scope.spawn(move || {
            signalled(&mut term);
            a_listing_failed.recv().unwrap();
            std::io::Write::write_all(&mut release, b"r").unwrap();
            assert_eq!(marks.next(), "released");
            released.store(true, Ordering::SeqCst);
        });
        let answer = group.end_listing(None, LONG.duration(), |leader| {
            match released.load(Ordering::SeqCst) {
                true => crate::proc::group_has_others(leader),
                false => {
                    failed.fetch_add(1, Ordering::SeqCst);
                    listing_failed.send(()).unwrap_or_default();
                    Err(std::io::Error::from_raw_os_error(libc::EMFILE))
                }
            }
        });
        releaser.join().unwrap();
        answer
    });
    assert!(failed.load(Ordering::SeqCst) > 0, "no listing failed");
    assert!(
        matches!(
            answer,
            Ok(crate::group::Ended::WithinGrace(status)) if status.signal() == Some(libc::SIGTERM)
        ),
        "{answer:?}"
    );
    ended(&descendant);
}

#[test]
fn a_listing_that_fails_to_the_graces_bound_is_answered_with_the_kill() {
    let mut group = Group::start(&mut this_role("leaves-one-ignoring-sigterm")).unwrap();
    let [_, descendant] =
        Marks::new(group.leader().stdout.take().unwrap()).pids(["leader", "descendant"]);
    let descendant = pidfd(descendant);
    // A grace that is spent at once, and no listing that succeeds.
    let answer = group
        .end_listing(None, Duration::ZERO, |_| {
            Err(std::io::Error::from_raw_os_error(libc::EMFILE))
        })
        .unwrap();
    match answer {
        crate::group::Ended::Unseen {
            status,
            exited_before: false,
            unlisted,
        } => {
            assert_eq!(unlisted.errno(), libc::EMFILE);
            assert!(status.signal().is_some(), "{status:?}");
        }
        other => panic!("{other:?}"),
    }
    // Only the SIGKILL ends the descendant, which ignores SIGTERM.
    ended(&descendant);
}

#[test]
fn a_tool_cancelled_after_its_child_exited_by_itself_is_answered_the_exit() {
    let mut tool = this_role("tool-after-exit").spawn().unwrap();
    let mut marks = Marks::new(tool.stdout.take().unwrap());
    assert_eq!(marks.next(), "exited");
    rustix::process::kill_process(
        rustix::process::Pid::from_child(&tool),
        rustix::process::Signal::TERM,
    )
    .unwrap();
    assert_eq!(marks.next(), format!("exited with {:?}", Some(FAILED)));
    assert!(tool.wait().unwrap().success());
}

/// The signals a process ignores, as its `/proc` status gives them.
fn ignoring(mask: &str) -> crate::proc::IgnoredSignals {
    crate::proc::IgnoredSignals::read(&format!("SigBlk:\t0\nSigIgn:\t{mask}\nSigCgt:\t0\n"))
        .unwrap()
}

#[test]
fn a_process_that_ignores_sigchld_starts_nothing() {
    use std::io::Read as _;
    // This test binary listing no test: it prints its count on `stdout`,
    // the write end of a pipe, and exits.
    let lister = |stdout: std::os::fd::OwnedFd| {
        let mut program = Program::new(std::env::current_exe().unwrap());
        program
            .args(["--list", "--exact", "no test has this name"])
            .stdin(Stream::null())
            .stdout(Stream::Descriptor(stdout))
            .stderr(Stream::null());
        program
    };
    // What the read end gets to its end, the pipe's every writer gone.
    let printed = |read: std::os::fd::OwnedFd| {
        let mut bytes = Vec::new();
        std::fs::File::from(read).read_to_end(&mut bytes).unwrap();
        bytes
    };
    let (read, write) = rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC).unwrap();
    let mut program = lister(write);
    let refused = Child::spawn_ignoring(
        Parent::test_owner(),
        &mut program,
        LONG,
        ignoring("0000000000010000"),
    )
    .err()
    .unwrap();
    drop(program);
    assert!(refused.is::<super::SigchldIgnored>(), "{refused}");
    assert_eq!(printed(read), b"", "the refused program ran");
    // Other signals ignored (SIGHUP, SIGPIPE) start it.
    let (read, write) = rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC).unwrap();
    let mut program = lister(write);
    let mut child = Child::spawn_ignoring(
        Parent::test_owner(),
        &mut program,
        LONG,
        ignoring("0000000000001001"),
    )
    .unwrap();
    drop(program);
    assert!(
        !printed(read).is_empty(),
        "the started program printed nothing"
    );
    assert!(child.wait().unwrap().success());
}
