//! The answering ends through the public API, with real children, under
//! the test owner: the owner is its children's parent. The test binary
//! plays every process: `role` is a test that does nothing unless [`ROLE`]
//! names a part. No assertion depends on how long anything took: a grace
//! that must pass is spent at once, one that must not is long.

use super::Child;
use crate::{
    Parent, Program, Stream,
    deadline::Deadline,
    ending::{Ending, Outcome},
    grace::{self, Grace},
    group::Group,
    proc::runs,
};
use std::{
    os::unix::process::ExitStatusExt,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, atomic::AtomicBool},
    time::{Duration, Instant},
};

const ROLE: &str = "OER_TOOLS_OS_PROCESS_TEST_ROLE";
const DIRECTORY: &str = "OER_TOOLS_OS_PROCESS_TEST_DIRECTORY";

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

/// This binary running only the `role` test as `role`.
fn this_binary(role: &str, directory: &Path) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(ROLE_ONLY)
        .env(ROLE, role)
        .env(DIRECTORY, directory)
        // A role's own report, a failure among them, is not this test's.
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    command
}

/// [`this_binary`] as a program of this crate.
fn this_program(role: &str, directory: &Path) -> Program {
    let mut program = Program::new(std::env::current_exe().unwrap());
    program
        .args(ROLE_ONLY)
        .env(ROLE, role)
        .env(DIRECTORY, directory)
        .stdout(Stream::null())
        .stderr(Stream::null());
    program
}

/// Write `text` to `name` in `directory` at once, so a reader sees all of it
/// or nothing.
fn publish(directory: &Path, name: &str, text: &str) {
    let temporary = directory.join(format!("{name}.tmp"));
    std::fs::write(&temporary, text).unwrap();
    std::fs::rename(temporary, directory.join(name)).unwrap();
}

/// The pid `name` in `directory` holds, once it is there.
fn published_pid(path: PathBuf) -> u32 {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !path.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    std::fs::read_to_string(&path).unwrap().parse().unwrap()
}

/// SIGTERM does not end this process.
fn ignore_sigterm() {
    signal_hook::flag::register(
        signal_hook::consts::SIGTERM,
        Arc::new(AtomicBool::new(false)),
    )
    .unwrap();
}

/// Whether `pid` has exited and is not yet reaped.
fn is_zombie(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|stat| {
            let (_, fields) = stat.rsplit_once(')')?;
            fields.split_whitespace().next().map(|state| state == "Z")
        })
        .unwrap_or(false)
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
        .stdin(Stream::null())
        .stdout(Stream::piped())
        .stderr(Stream::null());
    program
}

/// This binary as `role`, its streams this process's: a descendant marks
/// on its leader's pipes.
fn descendant_role(role: &str) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args(ROLE_ONLY).env(ROLE, role);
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

impl<R: std::io::Read + std::os::fd::AsFd> Marks<R> {
    fn new(input: R) -> Self {
        Self {
            input,
            held: Vec::new(),
        }
    }

    /// The next mark; a test that waits 30 s for it fails.
    fn next(&mut self) -> String {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            while let Some(end) = self.held.iter().position(|byte| *byte == b'\n') {
                let line: Vec<u8> = self.held.drain(..=end).collect();
                let line = String::from_utf8(line).unwrap();
                if let Some(mark) = line.trim_end().strip_prefix(MARK) {
                    return mark.to_owned();
                }
            }
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(
                crate::stub::readable(self.input.as_fd(), Some(left)).unwrap(),
                "no mark within 30 s"
            );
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

/// Wait for the byte a SIGTERM handler wrote on `term`; a test that waits
/// 30 s for it fails.
fn signalled(term: &mut (impl std::io::Read + std::os::fd::AsFd)) {
    assert!(
        crate::stub::readable(term.as_fd(), Some(Duration::from_secs(30))).unwrap(),
        "no SIGTERM was marked within 30 s"
    );
    let mut byte = [0_u8; 1];
    assert_eq!(term.read(&mut byte).unwrap(), 1, "the pipe ended unmarked");
}

/// Wait until `pid` no longer runs; a test that waits 30 s for it fails.
fn ended(pid: u32, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while runs(pid) {
        assert!(Instant::now() < deadline, "{what} still runs");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The roles that mark on pipes and create no file; whether `role` is one.
fn piped_role(role: &str) -> bool {
    let me = std::process::id();
    match role {
        "leaves-one-released-on-sigterm" => {
            let mut descendant = descendant_role("released-on-sigterm").spawn().unwrap();
            mark(&format!("leader {me}"));
            std::thread::sleep(Duration::from_secs(120));
            // It runs on: this does not wait for it.
            drop(descendant.try_wait());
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
            let mut descendant = descendant_role("ignores-sigterm-saying").spawn().unwrap();
            mark(&format!("leader {me}"));
            std::thread::sleep(Duration::from_secs(120));
            // It runs on: this does not wait for it.
            drop(descendant.try_wait());
        }
        "ignores-sigterm-saying" => {
            ignore_sigterm();
            mark(&format!("descendant {me}"));
            std::thread::sleep(Duration::from_secs(120));
        }
        "fails-saying" => {
            mark(&format!("failing {me}"));
            panic!("{FAILS}")
        }
        "tool-after-exit" => {
            let _signals = crate::install_signal_handlers().unwrap();
            let mut child = Child::spawn_with_grace(
                Parent::test_owner(),
                &mut this_role_program("fails-saying"),
                LONG,
            )
            .unwrap();
            let [leader] = Marks::new(child.take_stdout().unwrap()).pids(["failing"]);
            // The child has exited by itself, unreaped, before its owner
            // first looks; then the tool is cancelled.
            let deadline = Instant::now() + Duration::from_secs(30);
            while !is_zombie(leader) {
                assert!(Instant::now() < deadline, "the child did not exit");
                std::thread::sleep(Duration::from_millis(20));
            }
            mark("exited");
            while crate::check_cancelled().is_ok() {
                assert!(Instant::now() < deadline, "the tool was not cancelled");
                std::thread::sleep(Duration::from_millis(20));
            }
            match child.wait_or_end(Deadline::never()) {
                Ok(Outcome::Exited(status)) => mark(&format!("exited with {:?}", status.code())),
                other => mark(&format!("unexpected {other:?}")),
            }
        }
        _ => return false,
    }
    true
}

#[test]
fn role() {
    let Some(role) = std::env::var_os(ROLE) else {
        return;
    };
    if piped_role(role.to_str().unwrap()) {
        return;
    }
    let directory = PathBuf::from(std::env::var_os(DIRECTORY).unwrap());
    let me = std::process::id().to_string();
    match role.to_str().unwrap() {
        "sleeps" => {
            publish(&directory, "sleeper", &me);
            std::thread::sleep(Duration::from_secs(120));
        }
        "fails" => {
            publish(&directory, "failing", &me);
            panic!("{FAILS}")
        }
        "fails-leaving-a-descendant" => {
            let mut descendant = this_binary("sleeps", &directory).spawn().unwrap();
            published_pid(directory.join("sleeper"));
            publish(&directory, "descendant", &descendant.id().to_string());
            // It runs: this does not wait, and the descendant is left.
            let _ = descendant.try_wait();
            panic!("{FAILS}");
        }
        "ignores-sigterm" => {
            ignore_sigterm();
            let mut descendant = this_binary("ignores-sigterm-alone", &directory)
                .spawn()
                .unwrap();
            published_pid(directory.join("descendant"));
            publish(&directory, "leader", &me);
            std::thread::sleep(Duration::from_secs(120));
            let _ = descendant.wait();
        }
        "ignores-sigterm-alone" => {
            ignore_sigterm();
            publish(&directory, "descendant", &me);
            std::thread::sleep(Duration::from_secs(120));
        }
        "tool" => {
            let _signals = crate::install_signal_handlers().unwrap();
            let mut child = Child::spawn_with_grace(
                Parent::test_owner(),
                &mut this_program("sleeps", &directory),
                LONG,
            )
            .unwrap();
            let answer = match child.wait_or_end(Deadline::never()) {
                Ok(Outcome::Cancelled(Ending::WithinGrace(status))) => {
                    format!("cancelled within its grace by {:?}", status.signal())
                }
                other => format!("unexpected {other:?}"),
            };
            publish(&directory, "answer", &answer);
        }
        other => panic!("unknown role {other}"),
    }
}

#[test]
fn a_child_that_exits_by_itself_is_answered_and_its_descendant_ended() {
    let directory = tempfile::tempdir().unwrap();
    let mut child = Child::spawn_with_grace(
        Parent::test_owner(),
        &mut this_program("fails-leaving-a-descendant", directory.path()),
        LONG,
    )
    .unwrap();
    let outcome = child.wait_or_end(Deadline::never()).unwrap();
    assert!(
        matches!(outcome, Outcome::Exited(status) if status.code() == Some(FAILED)),
        "{outcome:?}"
    );
    let descendant = published_pid(directory.path().join("descendant"));
    assert!(!runs(descendant), "the descendant outlived the wait");
}

#[test]
fn a_passed_deadline_ends_the_child_on_sigterm_within_its_grace() {
    let directory = tempfile::tempdir().unwrap();
    let mut child = Child::spawn_with_grace(
        Parent::test_owner(),
        &mut this_program("sleeps", directory.path()),
        LONG,
    )
    .unwrap();
    let passed = Deadline::after(Instant::now(), Duration::ZERO);
    let outcome = child.wait_or_end(passed).unwrap();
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
    let directory = tempfile::tempdir().unwrap();
    let mut child = Child::spawn_with_grace(
        Parent::test_owner(),
        &mut this_program("ignores-sigterm", directory.path()),
        grace::SPENT,
    )
    .unwrap();
    let leader = published_pid(directory.path().join("leader"));
    let descendant = published_pid(directory.path().join("descendant"));
    let ending = child.stop().unwrap();
    assert!(
        matches!(
            ending,
            Ending::Killed { status, grace }
                if status.signal() == Some(libc::SIGKILL) && grace == grace::SPENT
        ),
        "{ending:?}"
    );
    assert!(!runs(leader), "the leader outlived the stop");
    assert!(!runs(descendant), "the descendant outlived the stop");
}

#[test]
fn a_stop_ends_a_running_child_within_its_grace_and_a_second_answers_the_same() {
    let directory = tempfile::tempdir().unwrap();
    let mut child = Child::spawn_with_grace(
        Parent::test_owner(),
        &mut this_program("sleeps", directory.path()),
        LONG,
    )
    .unwrap();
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
    let directory = tempfile::tempdir().unwrap();
    let mut child = Child::spawn_with_grace(
        Parent::test_owner(),
        &mut this_program("fails", directory.path()),
        LONG,
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    let exited = loop {
        match child.try_wait().unwrap() {
            Some(status) => break status,
            None if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            None => panic!("the child did not exit"),
        }
    };
    assert_eq!(exited.code(), Some(FAILED));
    assert_eq!(child.stop().unwrap(), Ending::ExitedBefore(exited));
}

#[test]
fn a_cancelled_tool_ends_its_child_and_answers_cancelled() {
    let directory = tempfile::tempdir().unwrap();
    let mut tool = this_binary("tool", directory.path()).spawn().unwrap();
    published_pid(directory.path().join("sleeper"));
    rustix::process::kill_process(
        rustix::process::Pid::from_child(&tool),
        rustix::process::Signal::TERM,
    )
    .unwrap();
    assert!(tool.wait().unwrap().success());
    assert_eq!(
        std::fs::read_to_string(directory.path().join("answer")).unwrap(),
        format!("cancelled within its grace by {:?}", Some(libc::SIGTERM))
    );
}

#[test]
fn a_listing_that_fails_during_the_grace_keeps_the_grace() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let mut group = Group::start(&mut this_role("leaves-one-released-on-sigterm")).unwrap();
    let mut marks = Marks::new(group.leader().stdout.take().unwrap());
    let mut term = group.leader().stderr.take().unwrap();
    let mut release = group.leader().stdin.take().unwrap();
    let [_, descendant] = marks.pids(["leader", "descendant"]);
    let released = AtomicBool::new(false);
    let failed = AtomicUsize::new(0);
    let (listing_failed, a_listing_failed) = std::sync::mpsc::channel();
    let answer = std::thread::scope(|scope| {
        // The leader ends on SIGTERM; its descendant marks it and ends only
        // once released, which this thread does once a listing has failed.
        let released = &released;
        let releaser = scope.spawn(move || {
            signalled(&mut term);
            a_listing_failed
                .recv_timeout(Duration::from_secs(30))
                .unwrap();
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
    ended(descendant, "the released descendant");
}

#[test]
fn a_listing_that_fails_to_the_graces_bound_is_answered_with_the_kill() {
    let mut group = Group::start(&mut this_role("leaves-one-ignoring-sigterm")).unwrap();
    let [_, descendant] =
        Marks::new(group.leader().stdout.take().unwrap()).pids(["leader", "descendant"]);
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
    ended(descendant, "the descendant");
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

#[test]
fn an_end_the_stub_answered_is_the_answer_and_nothing_follows_it() {
    use rustix::net::{RecvFlags, SendFlags};
    // A stub, unreaped until the end reaps it: this binary listing no test.
    // That reap answers nothing (`Link::reap` returns `()`), so no failure
    // of it can change the answer.
    let stub = Command::new(std::env::current_exe().unwrap())
        .args(["--list", "--exact", "no test has this name"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let (ours, theirs) = rustix::net::socketpair(
        rustix::net::AddressFamily::UNIX,
        rustix::net::SocketType::SEQPACKET,
        rustix::net::SocketFlags::CLOEXEC,
        None,
    )
    .unwrap();
    // The stub answers the end it is asked: ended within the grace.
    let status = std::process::ExitStatus::from_raw(libc::SIGTERM);
    let answerer = std::thread::spawn(move || {
        let mut byte = [0_u8; 4];
        let (_, length) = rustix::net::recv(&theirs, &mut byte, RecvFlags::empty()).unwrap();
        let mut answer = vec![b'D', 1];
        answer.extend_from_slice(&status.into_raw().to_le_bytes());
        rustix::net::send(&theirs, &answer, SendFlags::NOSIGNAL).unwrap();
        ((length, byte[0]), theirs)
    });
    let mut child = Child {
        stdin: None,
        stdout: None,
        stderr: None,
        interruptible: true,
        deadline: Deadline::never(),
        parent: super::Parentage::Stub(crate::stub::Link {
            stub,
            channel: ours,
        }),
        life: super::Life::Running,
        grace: LONG,
    };
    assert_eq!(child.stop().unwrap(), Ending::WithinGrace(status));
    assert_eq!(child.try_wait().unwrap(), Some(status));
    // The end reaped the stub: `std` holds the status its wait read.
    match &mut child.parent {
        super::Parentage::Stub(link) => assert!(link.stub.try_wait().unwrap().is_some()),
        super::Parentage::Owner(_) => panic!("no stub"),
    }
    drop(child);
    // The stub was asked the end, and nothing after it: the destructor of
    // an ended child writes no kill.
    let (asked, theirs) = answerer.join().unwrap();
    assert_eq!(asked, (1, b'E'));
    let mut byte = [0_u8; 4];
    let after = rustix::net::recv(&theirs, &mut byte, RecvFlags::DONTWAIT)
        .unwrap()
        .1;
    assert_eq!(after, 0, "a write after the end");
}
