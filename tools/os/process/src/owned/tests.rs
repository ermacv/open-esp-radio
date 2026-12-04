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

#[test]
fn role() {
    let Some(role) = std::env::var_os(ROLE) else {
        return;
    };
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
        "leaves-one-ignoring-sigterm" => {
            let mut descendant = this_binary("ignores-sigterm-alone", &directory)
                .spawn()
                .unwrap();
            published_pid(directory.join("descendant"));
            publish(&directory, "leader", &me);
            std::thread::sleep(Duration::from_secs(120));
            let _ = descendant.wait();
        }
        "exits" => {}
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
        "tool-after-exit" => {
            let _signals = crate::install_signal_handlers().unwrap();
            let mut child = Child::spawn_with_grace(
                Parent::test_owner(),
                &mut this_program("fails", &directory),
                LONG,
            )
            .unwrap();
            // The child has exited by itself, unreaped, before its owner
            // first looks; then the tool is cancelled.
            let leader = published_pid(directory.join("failing"));
            while !is_zombie(leader) {
                std::thread::sleep(Duration::from_millis(20));
            }
            publish(&directory, "exited", "");
            while crate::check_cancelled().is_ok() {
                std::thread::sleep(Duration::from_millis(20));
            }
            let answer = match child.wait_or_end(Deadline::never()) {
                Ok(Outcome::Exited(status)) => format!("exited with {:?}", status.code()),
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
fn a_listing_that_fails_during_the_grace_still_kills_the_group() {
    let directory = tempfile::tempdir().unwrap();
    let mut group = Group::start(&mut this_binary(
        "leaves-one-ignoring-sigterm",
        directory.path(),
    ))
    .unwrap();
    let leader = published_pid(directory.path().join("leader"));
    let descendant = published_pid(directory.path().join("descendant"));
    let listed = std::sync::atomic::AtomicBool::new(false);
    let failed = group
        .end_listing(None, LONG.duration(), |_| {
            listed.store(true, std::sync::atomic::Ordering::SeqCst);
            Err(std::io::Error::other("the members cannot be listed"))
        })
        .unwrap_err();
    assert_eq!(failed.left(), crate::ending::Left::Group);
    // The leader ends on SIGTERM, so the end lists the group; its descendant
    // ignores SIGTERM: only the SIGKILL ends it, and the grace is long.
    assert!(
        listed.load(std::sync::atomic::Ordering::SeqCst),
        "nothing was listed"
    );
    let deadline = Instant::now() + Duration::from_secs(30);
    while (runs(leader) || runs(descendant)) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!runs(leader), "the leader outlived the failed end");
    assert!(!runs(descendant), "the descendant outlived the failed end");
    // The leader was left unreaped, as the failure says.
    group.kill().unwrap();
}

#[test]
fn a_tool_cancelled_after_its_child_exited_by_itself_is_answered_the_exit() {
    let directory = tempfile::tempdir().unwrap();
    let mut tool = this_binary("tool-after-exit", directory.path())
        .spawn()
        .unwrap();
    let exited = directory.path().join("exited");
    let deadline = Instant::now() + Duration::from_secs(30);
    while !exited.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    rustix::process::kill_process(
        rustix::process::Pid::from_child(&tool),
        rustix::process::Signal::TERM,
    )
    .unwrap();
    assert!(tool.wait().unwrap().success());
    assert_eq!(
        std::fs::read_to_string(directory.path().join("answer")).unwrap(),
        format!("exited with {:?}", Some(FAILED))
    );
}

/// The signals a process ignores, as its `/proc` status gives them.
fn ignoring(mask: &str) -> crate::proc::IgnoredSignals {
    crate::proc::IgnoredSignals::read(&format!("SigBlk:\t0\nSigIgn:\t{mask}\nSigCgt:\t0\n"))
        .unwrap()
}

#[test]
fn a_process_that_ignores_sigchld_starts_nothing() {
    let directory = tempfile::tempdir().unwrap();
    let sigchld = ignoring("0000000000010000");
    // A program that is not there: a start that was tried answers
    // `NotFound`, so `SigchldIgnored` shows none was.
    let absent = || Program::new(directory.path().join("absent"));
    let refused = Child::spawn_ignoring(Parent::test_owner(), &mut absent(), LONG, sigchld)
        .err()
        .unwrap();
    assert!(refused.is::<super::SigchldIgnored>(), "{refused}");
    let tried = Child::spawn_ignoring(
        Parent::test_owner(),
        &mut absent(),
        LONG,
        ignoring("0000000000000000"),
    )
    .err()
    .unwrap();
    assert_eq!(
        tried
            .downcast_ref::<std::io::Error>()
            .map(std::io::Error::kind),
        Some(std::io::ErrorKind::NotFound),
        "{tried}"
    );
    // Other signals ignored (SIGHUP, SIGPIPE) start the program.
    let mut child = Child::spawn_ignoring(
        Parent::test_owner(),
        &mut this_program("sleeps", directory.path()),
        LONG,
        ignoring("0000000000001001"),
    )
    .unwrap();
    published_pid(directory.path().join("sleeper"));
    assert!(matches!(child.stop().unwrap(), Ending::WithinGrace(_)));
}

#[test]
fn an_end_the_stub_answered_stands_when_its_reap_fails() {
    use rustix::net::{RecvFlags, SendFlags};
    let directory = tempfile::tempdir().unwrap();
    // A stub that another wait has already reaped: its reap fails (ECHILD).
    let stub = this_binary("exits", directory.path()).spawn().unwrap();
    rustix::process::waitpid(
        Some(rustix::process::Pid::from_child(&stub)),
        rustix::process::WaitOptions::empty(),
    )
    .unwrap();
    let (ours, theirs) = rustix::net::socketpair(
        rustix::net::AddressFamily::UNIX,
        rustix::net::SocketType::SEQPACKET,
        rustix::net::SocketFlags::CLOEXEC,
        None,
    )
    .unwrap();
    // Its answer, ended within the grace, is already in the channel.
    let status = std::process::ExitStatus::from_raw(libc::SIGTERM);
    let mut answer = vec![b'D', 1];
    answer.extend_from_slice(&status.into_raw().to_le_bytes());
    rustix::net::send(&theirs, &answer, SendFlags::NOSIGNAL).unwrap();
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
    drop(child);
    // The stub was asked the end, and nothing after it: the destructor of
    // an ended child writes no kill.
    let mut byte = [0_u8; 4];
    let read = |byte: &mut [u8; 4]| {
        rustix::net::recv(&theirs, byte, RecvFlags::DONTWAIT)
            .unwrap()
            .1
    };
    assert_eq!((read(&mut byte), byte[0]), (1, b'E'));
    assert_eq!(read(&mut byte), 0, "a write after the end");
}
