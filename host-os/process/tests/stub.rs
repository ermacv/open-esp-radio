//! The stub through the public API, with real processes. This test binary
//! routes the stub first in its `main`, as every tool does, so it is the
//! tool, the stub and the runner of the cases; `--piped-role` makes it one
//! of the processes a case needs, a process that marks what it does on
//! pipes the case made. A program that cannot be executed is memory (a
//! memfd). No case creates a file.
//!
//! No wait has a deadline: a wait for a mark is a blocking read, a wait for
//! a process's end its pidfd, opened while the process is known to run (or
//! unreaped), a wait for a stop `waitid` on the case's own child, and a
//! role that must be ended parks until a signal ends it. A fault hangs the
//! case instead of failing it; what bounds a hang is the job's own limit.
//! No check depends on how long anything took.
//!
//! What the cases need of the host beyond Linux with `/proc`: two of them
//! (a start that fails before its handshake, an owner killed before it)
//! count children through `/proc/<pid>/task/<pid>/children`, which needs
//! the kernel's `CONFIG_PROC_CHILDREN`; two take a descriptor with
//! `pidfd_getfd`, of this process itself (an exit sent before the stub
//! died), which needs no permission, and of a stub (an end that crosses the
//! leader's exit), which needs ptrace's attach access to it. The cases run
//! one at a time, so no other case forks while one reads `/proc`.

use oer_host_os_process::{
    Parent, Program, Stream,
    deadline::Deadline,
    ending::{Ending, Left, Outcome},
    grace::{self, Grace},
    owned::Child,
    stub::Role,
};
use rustix::{
    fd::OwnedFd,
    process::{Pid, Signal},
};
use std::{
    ffi::OsString,
    io::Write,
    os::unix::process::ExitStatusExt,
    path::PathBuf,
    process::ExitCode,
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};

fn main() -> Role<ExitCode> {
    oer_host_os_process::route(tool)
}

type Checked = Result<(), String>;

/// A case: its name and its check.
type Case = (&'static str, fn(Parent) -> Checked);

/// A grace that must not pass in a case.
const LONG: Grace = grace::RELEASES_ON_SIGTERM.above(Duration::from_secs(55));

/// The bytes a printing role writes: more than a pipe holds.
const PRINTED: usize = 1 << 20;

/// The code of a role that exits on SIGTERM.
const ON_TERM: u8 = 7;

/// The code of a role that fails by itself.
const FAILS_WITH: u8 = 3;

fn tool(parent: Parent) -> ExitCode {
    let mut arguments = std::env::args_os().skip(1);
    match arguments.next() {
        Some(first) if first == "--piped-role" => piped_role(parent, arguments.collect()),
        Some(first) if first == "--direct-role" => direct_role(parent, arguments.collect()),
        first => cases(parent, first.into_iter().chain(arguments).collect()),
    }
}

/// Run every case whose name contains each filter among `arguments`; the
/// options a test runner passes are not filters.
fn cases(parent: Parent, arguments: Vec<OsString>) -> ExitCode {
    let filters: Vec<String> = arguments
        .iter()
        .filter_map(|argument| argument.to_str())
        .filter(|argument| !argument.starts_with('-'))
        .map(str::to_owned)
        .collect();
    let all: [Case; 37] = [
        (
            "a_program_that_does_not_exist_is_refused_as_not_found",
            not_found,
        ),
        (
            "a_stub_on_a_channel_its_parent_did_not_make_starts_nothing",
            foreign_channel,
        ),
        (
            "an_owner_killed_after_the_handshake_has_its_group_ended_with_the_spawns_grace",
            owner_after_handshake,
        ),
        (
            "an_owner_killed_during_a_grace_leaves_the_spawns_grace_to_run",
            owner_during_grace,
        ),
        (
            "a_child_that_exits_by_itself_is_answered_and_its_descendant_ended",
            exits_by_itself,
        ),
        (
            "a_child_that_exits_while_it_is_signalled_is_answered_within_its_grace",
            exits_on_term,
        ),
        ("captured_output_reaches_the_owner_whole", output_whole),
        (
            "an_output_answers_a_failed_status_with_what_was_said",
            output_of_a_failure,
        ),
        (
            "a_childs_own_deadline_ends_a_wait_and_a_capture_without_one",
            own_deadline,
        ),
        (
            "an_owner_killed_before_the_handshake_leaves_no_child",
            owner_before_handshake,
        ),
        (
            "a_child_that_ignores_sigterm_is_killed_with_its_descendant",
            ignores_sigterm,
        ),
        (
            "a_stub_that_dies_first_is_answered_and_nothing_is_signalled",
            stub_dies_first,
        ),
        (
            "the_destructor_kills_the_group_without_the_owner_waiting",
            destructor,
        ),
        ("the_reader_ends_when_the_group_ends", reader_ends),
        (
            "a_start_that_fails_before_its_handshake_leaves_no_child_and_no_stub",
            start_fails_before_handshake,
        ),
        (
            "a_status_read_before_a_failed_end_stays_with_its_failure",
            status_stays_with_failure,
        ),
        (
            "two_ends_answer_the_same_and_a_wait_after_them_answers_it",
            two_ends,
        ),
        (
            "a_stop_and_a_look_after_the_child_exited_by_itself_answer_its_status",
            stop_after_exit,
        ),
        (
            "an_owner_killed_after_its_leader_exited_has_the_descendants_ended",
            owner_after_exit,
        ),
        (
            "a_stub_killed_fails_every_end_without_a_wait",
            stub_killed_ends,
        ),
        (
            "a_stub_killed_during_a_grace_fails_the_end_and_leaves_the_group",
            stub_killed_during_grace,
        ),
        (
            "the_destructor_after_an_answering_end_or_racing_the_exit_returns",
            destructor_after_end,
        ),
        ("piped_standard_input_reaches_the_child", piped_stdin),
        (
            "a_descriptor_stream_is_the_childs_output",
            descriptor_stream,
        ),
        ("an_inherited_stream_is_the_tools_own", inherited_stream),
        (
            "the_child_holds_no_descriptor_of_the_crates",
            no_descriptor_of_ours,
        ),
        (
            "a_program_that_cannot_be_executed_is_refused_as_not_permitted",
            not_permitted,
        ),
        (
            "a_request_longer_than_one_byte_is_no_request",
            request_too_long,
        ),
        ("a_start_longer_than_a_start_is_refused", start_too_long),
        (
            "a_start_with_more_descriptors_than_streams_is_refused",
            start_too_many_descriptors,
        ),
        (
            "a_grace_of_a_second_of_nanoseconds_or_more_is_refused",
            grace_of_no_form,
        ),
        (
            "a_stub_out_of_descriptors_refuses_the_start_with_the_systems_error",
            out_of_descriptors,
        ),
        (
            "a_child_that_exited_before_its_owner_looked_late_is_answered_its_exit",
            exited_before_a_late_look,
        ),
        (
            "a_capture_whose_stub_died_answers_without_waiting_for_the_child",
            capture_without_stub,
        ),
        (
            "an_end_that_crosses_the_leaders_exit_answers_that_it_had_exited",
            end_crosses_exit,
        ),
        (
            "an_exit_the_stub_sent_before_it_died_stays_with_every_failed_end",
            exit_sent_before_stub_died,
        ),
        (
            "a_capture_whose_end_failed_after_the_exit_keeps_what_it_read",
            capture_keeps_output,
        ),
    ];
    let mut failed = 0_usize;
    let mut report = String::new();
    for (name, case) in all {
        if !filters.iter().all(|filter| name.contains(filter.as_str())) {
            continue;
        }
        report.push_str(&match case(parent) {
            Ok(()) => format!("test {name} ... ok\n"),
            Err(why) => {
                failed = failed.saturating_add(1);
                format!("test {name} ... FAILED: {why}\n")
            }
        });
    }
    report.push_str(&format!("stub cases failed: {failed}\n"));
    match (
        failed,
        std::io::stderr().lock().write_all(report.as_bytes()),
    ) {
        (0, Ok(())) => ExitCode::SUCCESS,
        _ => ExitCode::FAILURE,
    }
}

fn check(holds: bool, what: &str) -> Checked {
    match holds {
        true => Ok(()),
        false => Err(what.to_owned()),
    }
}

fn this_binary() -> Result<PathBuf, String> {
    std::env::current_exe().map_err(|error| format!("no current exe: {error}"))
}

/// The fields of `/proc/<pid>/stat` after the command's name.
fn stat(pid: Pid) -> Option<Vec<String>> {
    let text = std::fs::read_to_string(format!("/proc/{}/stat", pid.as_raw_nonzero())).ok()?;
    let (_, fields) = text.rsplit_once(')')?;
    Some(fields.split_whitespace().map(str::to_owned).collect())
}

/// Whether `pid` runs, as an end's listing of a group sees it: it exists
/// and is neither a zombie nor dead.
fn alive(pid: Pid) -> bool {
    stat(pid).is_some_and(|fields| {
        fields
            .first()
            .is_some_and(|state| state != "Z" && state != "X")
    })
}

/// The parent of `pid`.
fn parent_of(pid: Pid) -> Option<Pid> {
    stat(pid)?
        .get(1)?
        .parse::<i32>()
        .ok()
        .and_then(Pid::from_raw)
}

/// A process a case waits for: its pid, and its pidfd, which names that
/// process whatever becomes of the pid; none where the process was already
/// reaped when it was watched.
struct Watched {
    pid: Pid,
    pidfd: Option<OwnedFd>,
}

/// Watch `pid`, a process a mark or its parent's state says runs or is
/// unreaped.
fn watch(pid: Pid) -> Result<Watched, String> {
    match rustix::process::pidfd_open(pid, rustix::process::PidfdFlags::empty()) {
        Ok(pidfd) => Ok(Watched {
            pid,
            pidfd: Some(pidfd),
        }),
        Err(rustix::io::Errno::SRCH) => Ok(Watched { pid, pidfd: None }),
        Err(error) => Err(format!("pidfd of {pid:?}: {error}")),
    }
}

/// Whether `descriptor` is readable: after a wait without a limit, or, with
/// `Look::Now`, at once.
fn readable(descriptor: &impl rustix::fd::AsFd, look: Look) -> Result<bool, String> {
    let timeout = match look {
        Look::Waiting => None,
        Look::Now => Some(rustix::time::Timespec {
            tv_sec: 0,
            tv_nsec: 0,
        }),
    };
    loop {
        let mut fds = [rustix::event::PollFd::new(
            descriptor,
            rustix::event::PollFlags::IN,
        )];
        match rustix::event::poll(&mut fds, timeout.as_ref()) {
            Ok(ready) => return Ok(ready != 0),
            Err(rustix::io::Errno::INTR) => {}
            Err(error) => return Err(format!("poll: {error}")),
        }
    }
}

/// How [`readable`] looks.
#[derive(Clone, Copy)]
enum Look {
    /// Until the descriptor is readable.
    Waiting,
    /// Once, without a wait.
    Now,
}

/// Whether the watched process runs: it has not exited.
fn running(watched: &Watched) -> Result<bool, String> {
    match &watched.pidfd {
        Some(pidfd) => readable(pidfd, Look::Now).map(|exited| !exited),
        None => Ok(false),
    }
}

/// Wait until every one of `watched` has exited.
fn gone(watched: &[&Watched]) -> Checked {
    for watched in watched {
        if let Some(pidfd) = &watched.pidfd {
            readable(pidfd, Look::Waiting)?;
        }
    }
    Ok(())
}

fn kill(pid: Pid) -> Checked {
    rustix::process::kill_process(pid, Signal::KILL).map_err(|error| format!("kill: {error}"))
}

/// Kill the watched process and wait until it has exited.
fn kill_watched(watched: &Watched) -> Checked {
    kill(watched.pid)?;
    gone(&[watched])
}

fn not_found(parent: Parent) -> Checked {
    // No name: `execve` refuses it with ENOENT, and no directory is looked
    // in.
    let mut program = Program::new("");
    match Child::spawn(parent, &mut program) {
        Ok(_) => Err("a program that does not exist started".to_owned()),
        Err(error) => match error.downcast_ref::<std::io::Error>() {
            Some(error) => check(
                error.kind() == std::io::ErrorKind::NotFound,
                &format!("the refusal is {error}"),
            ),
            None => Err(format!("the refusal is no io::Error: {error}")),
        },
    }
}

/// This process makes the pair and sends a valid start, whose program's
/// stdout is a pipe of this case's; another process, the stub's parent,
/// starts the stub on the pair's other end.
fn foreign_channel(_: Parent) -> Checked {
    use rustix::fd::AsFd;
    let (ours, theirs) = rustix::net::socketpair(
        rustix::net::AddressFamily::UNIX,
        rustix::net::SocketType::SEQPACKET,
        rustix::net::SocketFlags::CLOEXEC,
        None,
    )
    .map_err(|error| error.to_string())?;
    let (starter_marks, starter_writes) = pipe()?;
    let mut command = direct_command("starts-a-stub")?;
    command
        .stdin(std::process::Stdio::from(theirs))
        .stdout(std::process::Stdio::from(starter_writes));
    let mut starter = command
        .spawn()
        .map_err(|error| format!("starter: {error}"))?;
    drop(command);
    let (marks, writes) = pipe()?;
    // The start a stub accepts: no grace, the program's stdout the pipe's
    // write end, its stdin and stderr `/dev/null`.
    let sent = send_with(&ours, &start_bytes(0, 0, [0, 1, 0]), &[writes.as_fd()]);
    drop(writes);
    let mut starter_marks = Marks::new(std::fs::File::from(starter_marks));
    // The starter marks the stub's end once it reaped it.
    let ended = starter_marks.pid("stub").and_then(|_| starter_marks.next());
    // Whatever the verdict, this process's end closes and the starter is
    // reaped before the case answers.
    let mut answer = [0_u8; 16];
    let answered =
        rustix::net::recv(&ours, &mut answer, rustix::net::RecvFlags::DONTWAIT).map(|(_, n)| n);
    drop(ours);
    starter
        .wait()
        .map_err(|error| format!("starter: {error}"))?;
    sent?;
    check(
        ended? == "stub-ended",
        "the starter did not see its stub end",
    )?;
    // Nothing to read (the starter may still hold its copy) or the end of
    // the channel; an answer is a fault.
    check(
        !matches!(answered, Ok(length) if length > 0),
        "the stub answered on a channel its parent did not make",
    )?;
    // The stub, the starter and the channel are gone, and a program would
    // hold the pipe.
    nothing_marked(&mut Marks::new(std::fs::File::from(marks)))
}

/// An owner that started a group which ignores SIGTERM, with the shortest
/// grace, is killed once its start was answered: the stub ends the group
/// with the spawn's grace.
fn owner_after_handshake(_: Parent) -> Checked {
    let (marks, writes) = pipe()?;
    let mut command = direct_command("owner-after-handshake")?;
    command.stdout(std::process::Stdio::from(writes));
    let mut owner = command.spawn().map_err(|error| format!("owner: {error}"))?;
    drop(command);
    let mut marks = Marks::new(std::fs::File::from(marks));
    let mut leader = None;
    let mut descendant = None;
    let mut started = false;
    let seen = (|| -> Checked {
        while leader.is_none() || descendant.is_none() || !started {
            let mark = marks.next()?;
            match mark.split_once(' ') {
                Some(("leader", _)) => leader = Some(marked_pid(&mark, "leader")?),
                Some(("descendant", _)) => descendant = Some(marked_pid(&mark, "descendant")?),
                _ if mark == "started" => started = true,
                _ => return Err(format!("not a mark of the owner's: {mark}")),
            }
        }
        Ok(())
    })();
    kill(Pid::from_child(&owner))?;
    owner.wait().map_err(|error| format!("owner: {error}"))?;
    seen?;
    let (Some(leader), Some(descendant)) = (leader, descendant) else {
        return Err("the owner's group did not mark itself".to_owned());
    };
    // Both ignore SIGTERM: only the kill after the spawn's short grace ends
    // them.
    gone(&[&leader, &descendant])
}

/// An owner that stops a group which waits for its release, with a long
/// grace, is killed during the grace; the group, released, ends by itself.
fn owner_during_grace(_: Parent) -> Checked {
    let (leader_marks, leader_writes) = pipe()?;
    let (descendant_marks, descendant_writes) = pipe()?;
    let (released, release) = pipe()?;
    let mut command = direct_command("owner-during-grace")?;
    command
        .stdin(std::process::Stdio::from(released))
        .stdout(std::process::Stdio::from(leader_writes))
        .stderr(std::process::Stdio::from(descendant_writes));
    let mut owner = command.spawn().map_err(|error| format!("owner: {error}"))?;
    drop(command);
    let mut leader_marks = Marks::new(std::fs::File::from(leader_marks));
    let mut descendant_marks = Marks::new(std::fs::File::from(descendant_marks));
    let group = (|| -> Result<(Watched, Watched), String> {
        let leader = watch(leader_marks.pid("leader")?)?;
        let descendant = watch(descendant_marks.pid("descendant")?)?;
        // Both mark SIGTERM now: the owner may stop them.
        signal(Pid::from_child(&owner), Signal::USR1)?;
        // The grace has begun once both were told SIGTERM.
        check(
            leader_marks.next()? == SIGTERM_MARK,
            "the leader marked no SIGTERM",
        )?;
        check(
            descendant_marks.next()? == SIGTERM_MARK,
            "the descendant marked no SIGTERM",
        )?;
        Ok((leader, descendant))
    })();
    kill(Pid::from_child(&owner))?;
    owner.wait().map_err(|error| format!("owner: {error}"))?;
    // The release: the group's stdin ends, this process its one writer.
    drop(release);
    let (leader, descendant) = group?;
    // Each ended by itself after its release: within the spawn's long
    // grace, not killed when its owner died.
    check(
        leader_marks.next()? == "released",
        "the leader was not released",
    )?;
    check(
        descendant_marks.next()? == "released",
        "the descendant was not released",
    )?;
    gone(&[&leader, &descendant])
}

fn exits_by_itself(parent: Parent) -> Checked {
    let (marks, writes) = pipe()?;
    let mut program = piped_program("prints-and-leaves", &[])?;
    program.stderr(Stream::Descriptor(writes));
    let mut child =
        Child::spawn_with_grace(parent, &mut program, LONG).map_err(|e| e.to_string())?;
    drop(program);
    // The leader marks its descendant once the descendant marked itself, and
    // exits; the descendant parks.
    let descendant = watch(Marks::new(std::fs::File::from(marks)).pid("descendant")?)?;
    match child.wait_or_end(Deadline::never()) {
        Ok(Outcome::Exited(status)) if status.code() == Some(0) => {}
        Ok(_) => return Err("the child's exit was not answered as its own".to_owned()),
        Err(error) => return Err(error.to_string()),
    }
    gone(&[&descendant])
}

fn exits_on_term(parent: Parent) -> Checked {
    let (mut child, mut marks, _stderr) = marked_child(parent, "exits-on-term", Stream::null())?;
    marks.pid("leader")?;
    match child.stop() {
        Ok(Ending::WithinGrace(status)) if status.code() == Some(i32::from(ON_TERM)) => Ok(()),
        Ok(_) => Err("the child's exit on SIGTERM was not answered within the grace".to_owned()),
        Err(error) => Err(error.to_string()),
    }
}

/// The span of a wait that never passes: no clock can name it after any
/// start, so [`Deadline::after`] answers never.
const NEVER: Duration = Duration::MAX;

fn output_whole(parent: Parent) -> Checked {
    let mut program = piped_program("prints", &[])?;
    let output =
        oer_host_os_process::output(parent, &mut program, NEVER).map_err(|e| e.to_string())?;
    check(output.status.success(), "the printing child failed")?;
    check(output.stdout.len() == PRINTED, "the output is not whole")?;
    check(
        output
            .stdout
            .iter()
            .enumerate()
            .all(|(index, byte)| *byte == pattern(index)),
        "the output is not what was printed",
    )
}

/// An output does not interpret the exit status: a child that said a line
/// and failed is answered its status and the line.
fn output_of_a_failure(parent: Parent) -> Checked {
    let mut program = piped_program("says-and-fails", &[])?;
    let output =
        oer_host_os_process::output(parent, &mut program, NEVER).map_err(|e| e.to_string())?;
    check(
        output.status.code() == Some(i32::from(FAILS_WITH)),
        &format!("the output answered {:?}", output.status),
    )?;
    check(output.stderr == b"said\n", "the output lost what was said")
}

/// A child whose own deadline (`with_timeout`, here none) has passed: a
/// wait without a deadline of its own ends it as at a passed deadline, and
/// so does a capture.
fn own_deadline(parent: Parent) -> Checked {
    let (child, mut marks, _stderr) = marked_child(parent, "exits-on-term", Stream::null())?;
    let mut child = child.with_timeout(Duration::ZERO);
    marks.pid("leader")?;
    let outcome = child
        .wait_or_end(Deadline::never())
        .map_err(|error| error.to_string())?;
    check(
        matches!(
            outcome,
            Outcome::DeadlinePassed(Ending::WithinGrace(status))
                if status.code() == Some(i32::from(ON_TERM))
        ),
        &format!("the wait answered {outcome:?}"),
    )?;
    let (child, mut marks, _stderr) = marked_child(parent, "exits-on-term", Stream::null())?;
    let child = child.with_timeout(Duration::ZERO);
    marks.pid("leader")?;
    match child.wait_with_output_until(Deadline::never()) {
        Ok(output) => Err(format!("the capture answered {:?}", output.status)),
        Err(error) => check(
            error.is::<oer_host_os_process::owned::DeadlineExceeded>(),
            &format!("the capture failed otherwise: {error}"),
        ),
    }
}

/// The byte a printing role writes at `index`.
fn pattern(index: usize) -> u8 {
    u8::try_from(index % 251).unwrap_or_default()
}

/// Wait for nothing: a parked role ends by a signal.
fn parks() -> ! {
    loop {
        std::thread::park();
    }
}

/// SIGTERM does not end this process: a handler takes it and does nothing.
fn ignore_sigterm() -> Checked {
    signal_hook::flag::register(
        signal_hook::consts::SIGTERM,
        Arc::new(AtomicBool::new(false)),
    )
    .map(drop)
    .map_err(|error| error.to_string())
}

fn prints() -> Checked {
    let bytes: Vec<u8> = (0..PRINTED).map(pattern).collect();
    std::io::stdout()
        .lock()
        .write_all(&bytes)
        .map_err(|error| error.to_string())
}

/// The parent of a stub whose channel (this process's standard input) was
/// made by another process: it starts the stub on it, marks the stub, waits
/// for it and marks its end.
fn starts_a_stub_role() -> Checked {
    let mut command = std::process::Command::new("/proc/self/exe");
    command
        .arg(oer_host_os_process::stub::ARGUMENT)
        .arg(this_binary()?)
        .args(["--piped-role", "marks"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let mut stub = command.spawn().map_err(|error| error.to_string())?;
    mark(&format!("stub {}", stub.id()))?;
    stub.wait().map_err(|error| error.to_string())?;
    mark("stub-ended")
}

/// An owner that started a leader whose group ignores SIGTERM, with the
/// shortest grace, its stdout this process's, marks that the start was
/// answered and lives until it is killed.
fn owner_after_handshake_role(parent: Parent) -> Checked {
    let mut program = piped_program("ignores-sigterm", &[])?;
    program.stdout(Stream::inherit());
    // The child lives until this process is killed.
    let _child = Child::spawn_with_grace(parent, &mut program, grace::NOTHING_TO_RELEASE)
        .map_err(|error| error.to_string())?;
    mark("started")?;
    parks()
}

/// An owner that stops a group which waits for its release, with a long
/// grace, once SIGUSR1 tells it the group marked itself, and is killed
/// during the grace: the group's streams are this process's.
fn owner_during_grace_role(parent: Parent) -> Checked {
    let mut go = signal_byte(signal_hook::consts::SIGUSR1)?;
    let mut program = piped_program("waits-for-release", &[])?;
    program
        .stdin(Stream::inherit())
        .stdout(Stream::inherit())
        .stderr(Stream::inherit());
    let mut child =
        Child::spawn_with_grace(parent, &mut program, LONG).map_err(|error| error.to_string())?;
    read_byte(&mut go)?;
    child.stop().map_err(|error| error.to_string())?;
    Ok(())
}

/// The pid `mark` gives `name`.
fn marked_pid(mark: &str, name: &str) -> Result<Watched, String> {
    let pid = mark
        .strip_prefix(name)
        .and_then(|pid| pid.trim().parse::<i32>().ok())
        .and_then(Pid::from_raw)
        .ok_or_else(|| format!("{mark} names no pid of {name}"))?;
    watch(pid)
}

/// The process group of `pid`.
fn group_of(pid: Pid) -> Option<Pid> {
    stat(pid)?
        .get(2)?
        .parse::<i32>()
        .ok()
        .and_then(Pid::from_raw)
}

fn signal(pid: Pid, signal: Signal) -> Checked {
    rustix::process::kill_process(pid, signal).map_err(|error| format!("signal: {error}"))
}

/// Stop `pid`, a child of this process, and wait until it is stopped: its
/// stop is reported to its parent and left unconsumed (`WNOWAIT`).
fn stop_process(pid: Pid) -> Checked {
    signal(pid, Signal::STOP)?;
    loop {
        match rustix::process::waitid(
            rustix::process::WaitId::Pid(pid),
            rustix::process::WaitIdOptions::STOPPED | rustix::process::WaitIdOptions::NOWAIT,
        ) {
            Ok(Some(status)) if status.stopped() => return Ok(()),
            Ok(_) => return Err("the stopped process reported no stop".to_owned()),
            Err(rustix::io::Errno::INTR) => {}
            Err(error) => return Err(format!("waitid: {error}")),
        }
    }
}

/// Wait until `child`, the one child this process runs through a stub, has
/// exited by itself; its status. Before an end is asked the stub sends
/// nothing but the leader's exit: once the channel holds it, a look
/// answers it.
fn exited(child: &mut Child) -> Result<std::process::ExitStatus, String> {
    readable(&own_channel()?, Look::Waiting)?;
    child
        .try_wait()
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "the stub's message was no exit".to_owned())
}

/// Read `input` to its end on a thread.
fn reader(mut input: impl std::io::Read + Send + 'static) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        drop(input.read_to_end(&mut bytes));
        bytes
    })
}

/// The operating system's error of `error`, where it is one.
fn errno_of(error: &(dyn std::error::Error + 'static)) -> Option<i32> {
    error
        .downcast_ref::<std::io::Error>()
        .and_then(std::io::Error::raw_os_error)
}

/// The device and inode of `descriptor`'s file.
fn identity(descriptor: impl rustix::fd::AsFd) -> Result<String, String> {
    let stat = rustix::fs::fstat(descriptor).map_err(|error| error.to_string())?;
    Ok(format!("{} {}", stat.st_dev, stat.st_ino))
}

/// The descriptors of this process from 3 on, each with its target,
/// leaving out the one that lists them.
fn descriptors() -> Result<Vec<(i32, PathBuf)>, String> {
    let mut listed = Vec::new();
    for entry in std::fs::read_dir("/proc/self/fd").map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let Some(number) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse().ok())
        else {
            continue;
        };
        // The listing's own descriptor is gone once it is read.
        let Ok(target) = std::fs::read_link(entry.path()) else {
            continue;
        };
        if number >= 3 && !target.starts_with("/proc/") {
            listed.push((number, target));
        }
    }
    listed.sort();
    Ok(listed)
}

/// Whether this process's descriptor `number` is left to a child: its
/// `flags` in `/proc/self/fdinfo` carry no `O_CLOEXEC`.
fn inheritable_descriptor(number: i32) -> bool {
    std::fs::read_to_string(format!("/proc/self/fdinfo/{number}"))
        .ok()
        .and_then(|info| {
            info.lines()
                .find_map(|line| line.strip_prefix("flags:"))
                .and_then(|flags| i32::from_str_radix(flags.trim(), 8).ok())
        })
        .is_some_and(|flags| flags & libc::O_CLOEXEC == 0)
}

/// A start of `grace` (seconds and nanoseconds, as the wire holds them)
/// with the streams' `kinds` (0: `/dev/null`, 1: the next descriptor).
fn start_bytes(seconds: u64, nanoseconds: u32, kinds: [u8; 3]) -> Vec<u8> {
    let mut start = vec![b'S'];
    start.extend_from_slice(&seconds.to_le_bytes());
    start.extend_from_slice(&nanoseconds.to_le_bytes());
    start.extend_from_slice(&kinds);
    start
}

/// Send `bytes` with `descriptors` on `channel`.
fn send_with(
    channel: &rustix::fd::OwnedFd,
    bytes: &[u8],
    descriptors: &[rustix::fd::BorrowedFd<'_>],
) -> Checked {
    let mut space =
        vec![std::mem::MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(descriptors.len()))];
    let mut control = rustix::net::SendAncillaryBuffer::new(&mut space);
    if !descriptors.is_empty()
        && !control.push(rustix::net::SendAncillaryMessage::ScmRights(descriptors))
    {
        return Err("no room for the descriptors".to_owned());
    }
    rustix::net::sendmsg(
        channel,
        &[std::io::IoSlice::new(bytes)],
        &mut control,
        rustix::net::SendFlags::NOSIGNAL,
    )
    .map(drop)
    .map_err(|error| format!("send: {error}"))
}

/// The stub's next answer on `channel`: its bytes, or none at the
/// channel's end.
fn raw_answer(channel: &rustix::fd::OwnedFd) -> Result<Option<Vec<u8>>, String> {
    let mut bytes = [0_u8; 64];
    let length = match rustix::net::recv(channel, &mut bytes, rustix::net::RecvFlags::empty()) {
        Ok((_, length)) => length,
        // A stub that left with the start unread: the end, without an answer.
        Err(rustix::io::Errno::CONNRESET) => 0,
        Err(error) => return Err(error.to_string()),
    };
    Ok(match length {
        0 => None,
        _ => Some(bytes.get(..length).unwrap_or_default().to_vec()),
    })
}

/// A refusal's bytes: `R` and the operating system's error.
fn refusal(errno: i32) -> Vec<u8> {
    let mut bytes = vec![b'R'];
    bytes.extend_from_slice(&errno.to_le_bytes());
    bytes
}

/// The limit on descriptor numbers that leaves this process room for
/// `count` more descriptors and no more: one past the number the
/// `count`th of them takes. A new descriptor takes the lowest number this
/// process does not hold (`open(2)`), so the numbers are found by taking
/// them, as copies of standard input, and given back when the copies
/// close. A descriptor the process holds above the limit stays open and
/// leaves no room; how many the process holds is no part of it, since
/// the limit bounds numbers, not a count (`getrlimit(2)`,
/// `RLIMIT_NOFILE`).
fn room_for(count: usize) -> Result<u64, String> {
    let mut taken = Vec::new();
    for _ in 0..count {
        taken.push(
            rustix::io::fcntl_dupfd_cloexec(std::io::stdin(), 0)
                .map_err(|error| format!("a free number: {error}"))?,
        );
    }
    let last = taken
        .last()
        .map(rustix::fd::AsRawFd::as_raw_fd)
        .ok_or("no number was taken")?;
    u64::try_from(last)
        .map_err(|error| error.to_string())?
        .checked_add(1)
        .ok_or_else(|| "no limit past the last number".to_owned())
}

/// How many children this process has.
fn children() -> Result<usize, String> {
    let pid = std::process::id();
    std::fs::read_to_string(format!("/proc/{pid}/task/{pid}/children"))
        .map(|children| children.split_whitespace().count())
        .map_err(|error| error.to_string())
}

/// The children of `pid`'s main thread.
fn children_of(pid: Pid) -> Vec<Pid> {
    let pid = pid.as_raw_nonzero();
    std::fs::read_to_string(format!("/proc/{pid}/task/{pid}/children"))
        .unwrap_or_default()
        .split_whitespace()
        .filter_map(|child| child.parse().ok().and_then(Pid::from_raw))
        .collect()
}

/// Copy standard input to standard output.
fn echoes() -> Checked {
    std::io::copy(&mut std::io::stdin().lock(), &mut std::io::stdout().lock())
        .map(drop)
        .map_err(|error| error.to_string())
}

/// Print this process's descriptors from 3 on, one a line.
fn lists_descriptors() -> Checked {
    let mut printed = String::new();
    for (number, target) in descriptors()? {
        printed.push_str(&format!("{number} {}\n", target.display()));
    }
    std::io::stdout()
        .lock()
        .write_all(printed.as_bytes())
        .map_err(|error| error.to_string())
}

/// What starts a mark's line.
const MARK: &str = "mark: ";

/// The unit a SIGTERM handler writes (`signal_hook`'s pipe), as
/// [`Marks::next`] answers it.
const SIGTERM_MARK: &str = "SIGTERM";

/// A pipe: its read end and its write end.
fn pipe() -> Result<(rustix::fd::OwnedFd, rustix::fd::OwnedFd), String> {
    rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC)
        .map_err(|error| format!("pipe: {error}"))
}

/// This binary as the piped role `role` with `arguments`, as a program of
/// the crate.
fn piped_program(role: &str, arguments: &[&str]) -> Result<Program, String> {
    let mut program = Program::new(this_binary()?);
    program
        .args(["--piped-role", role])
        .args(arguments)
        .stdin(Stream::null())
        .stdout(Stream::null())
        .stderr(Stream::null());
    Ok(program)
}

/// This binary as the piped role `role`, as a `std` command, its marks on
/// a pipe this process reads.
fn piped_command(role: &str) -> Result<std::process::Command, String> {
    let mut command = std::process::Command::new(this_binary()?);
    command
        .args(["--piped-role", role])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    Ok(command)
}

/// [`piped_command`] for a process this process starts itself and that
/// waits or parks until it is ended: it is killed when the thread that
/// started it ends, so a case that fails, or a runner that is killed,
/// leaves none of them. A group's leader or descendant does not take it: a
/// stub or a leader is its parent, and its end is what a case checks.
fn direct_command(role: &str) -> Result<std::process::Command, String> {
    let mut command = std::process::Command::new(this_binary()?);
    command
        .args(["--direct-role", &std::process::id().to_string(), role])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    Ok(command)
}

/// A role [`direct_command`] started: ask to be killed when the thread that
/// started it ends, then play it; a parent that had gone before the ask
/// ends it at once.
fn direct_role(parent: Parent, arguments: Vec<OsString>) -> ExitCode {
    let mut arguments = arguments.into_iter();
    let starter = arguments
        .next()
        .and_then(|starter| starter.to_str()?.parse::<i32>().ok());
    let asked = rustix::process::set_parent_process_death_signal(Some(Signal::KILL)).is_ok();
    match (starter, asked) {
        (Some(starter), true) if Pid::as_raw(rustix::process::getppid()) == starter => {
            piped_role(parent, arguments.collect())
        }
        _ => ExitCode::FAILURE,
    }
}

/// Write `text` as a mark on `output`, in one write.
fn mark_on(mut output: impl Write, text: &str) -> Checked {
    output
        .write_all(format!("{MARK}{text}\n").as_bytes())
        .map_err(|error| format!("mark: {error}"))
}

/// Write `text` as a mark on this process's stdout.
fn mark(text: &str) -> Checked {
    mark_on(std::io::stdout().lock(), text)
}

/// Write a byte on this process's stdout when SIGTERM is delivered: the
/// signal's mark, made by its handler. SIGTERM no longer ends the process.
fn mark_sigterm() -> Checked {
    use rustix::fd::AsFd;
    let stdout = std::io::stdout()
        .as_fd()
        .try_clone_to_owned()
        .map_err(|error| error.to_string())?;
    signal_hook::low_level::pipe::register(signal_hook::consts::SIGTERM, stdout)
        .map(drop)
        .map_err(|error| error.to_string())
}

/// What [`Marks::next`] answers at the marks' end, every writer gone.
const ENDED: &str = "the marks ended";

/// The marks a role writes on a pipe: whole lines and handlers' bytes, each
/// in one write.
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

    /// The next mark, [`SIGTERM_MARK`] for a handler's byte, read until it
    /// comes; at the marks' end the error [`ENDED`].
    fn next(&mut self) -> Result<String, String> {
        loop {
            if self.held.first() == Some(&b'X') {
                self.held.remove(0);
                return Ok(SIGTERM_MARK.to_owned());
            }
            if let Some(end) = self.held.iter().position(|byte| *byte == b'\n') {
                let line: Vec<u8> = self.held.drain(..=end).collect();
                let line = String::from_utf8_lossy(&line).trim_end().to_owned();
                return line
                    .strip_prefix(MARK)
                    .map(str::to_owned)
                    .ok_or_else(|| format!("not a mark: {line}"));
            }
            let mut chunk = [0_u8; 512];
            let length = self
                .input
                .read(&mut chunk)
                .map_err(|error| format!("marks: {error}"))?;
            if length == 0 {
                return Err(ENDED.to_owned());
            }
            self.held.extend(chunk.iter().take(length));
        }
    }

    /// The pid the next mark gives `name`.
    fn pid(&mut self, name: &str) -> Result<Pid, String> {
        let mark = self.next()?;
        mark.strip_prefix(name)
            .and_then(|pid| pid.trim().parse::<i32>().ok())
            .and_then(Pid::from_raw)
            .ok_or_else(|| format!("{mark} names no pid of {name}"))
    }

    /// The marks' end, every writer gone; a mark that came first is an
    /// error that names it.
    fn end(&mut self) -> Checked {
        match self.next() {
            Err(why) if why == ENDED => Ok(()),
            Err(why) => Err(why),
            Ok(mark) => Err(format!("{mark} came before the marks' end")),
        }
    }
}

/// That no program marked itself (`marked <pid>`) on `marks` before every
/// writer was gone; a program that did is killed.
fn nothing_marked<R: std::io::Read>(marks: &mut Marks<R>) -> Checked {
    let ended = marks.end();
    if let Err(why) = &ended {
        let marked = why
            .strip_prefix("marked ")
            .and_then(|rest| rest.split_whitespace().next())
            .and_then(|pid| pid.parse::<i32>().ok())
            .and_then(Pid::from_raw);
        if let Some(pid) = marked {
            kill(pid).unwrap_or_default();
        }
    }
    ended.map_err(|why| format!("the stub started its program: {why}"))
}

/// The pid the mark of `name` gives among the marks a role wrote on a
/// stream that was captured.
fn pid_in(bytes: &[u8], name: &str) -> Result<Pid, String> {
    let text = String::from_utf8_lossy(bytes);
    text.lines()
        .find_map(|line| line.strip_prefix(MARK)?.strip_prefix(name))
        .and_then(|pid| pid.trim().parse::<i32>().ok())
        .and_then(Pid::from_raw)
        .ok_or_else(|| format!("no mark gives the pid of {name}: {text}"))
}

/// A child, and the marks on its stdout and on its stderr.
type Marked = (Child, Marks<std::fs::File>, Marks<std::fs::File>);

/// `role` as a child of `parent` with a long grace and `stdin`, its stdout
/// and its stderr a pipe each, which this process reads.
fn marked_child(parent: Parent, role: &str, stdin: Stream) -> Result<Marked, String> {
    let (stdout_marks, stdout_writes) = pipe()?;
    let (stderr_marks, stderr_writes) = pipe()?;
    let mut program = piped_program(role, &[])?;
    program
        .stdin(stdin)
        .stdout(Stream::Descriptor(stdout_writes))
        .stderr(Stream::Descriptor(stderr_writes));
    let child = Child::spawn_with_grace(parent, &mut program, LONG).map_err(|e| e.to_string())?;
    // The write ends are the child's alone now: the marks end with it.
    drop(program);
    Ok((
        child,
        Marks::new(std::fs::File::from(stdout_marks)),
        Marks::new(std::fs::File::from(stderr_marks)),
    ))
}

/// A stopped process, resumed when this goes, on every path.
struct Stopped(Pid);

impl Stopped {
    fn stop(pid: Pid) -> Result<Self, String> {
        let stopped = Self(pid);
        stop_process(pid)?;
        Ok(stopped)
    }
}

impl Drop for Stopped {
    fn drop(&mut self) {
        rustix::process::kill_process(self.0, Signal::CONT).unwrap_or_default();
    }
}

/// The processes the piped cases need.
fn piped_role(parent: Parent, arguments: Vec<OsString>) -> ExitCode {
    let name = arguments.into_iter().next().unwrap_or_default();
    let me = std::process::id();
    let played = match name.to_str() {
        Some("leader-marking-sigterm") => leader_marking_sigterm(),
        Some("marks-sigterm") => mark_sigterm()
            .and_then(|()| mark(&format!("descendant {me}")))
            .and_then(|()| answer_probes(None))
            .and_then(|()| -> Checked { parks() }),
        Some("leaves-one-marking-sigterm") => leaves_one_marking_sigterm(),
        Some("marks") => mark(&format!("marked {me}")).and_then(|()| -> Checked { parks() }),
        Some("marks-on-stderr") => mark_on(std::io::stderr().lock(), &format!("descendant {me}"))
            .and_then(|()| -> Checked { parks() }),
        Some("ignores-sigterm") => ignores_sigterm_role(),
        Some("ignores-sigterm-alone") => ignore_sigterm()
            .and_then(|()| mark(&format!("descendant {me}")))
            .and_then(|()| -> Checked { parks() }),
        Some("waits-for-release") => waits_for_release_role(),
        Some("waits-for-release-alone") => mark_sigterm()
            .and_then(|()| mark(&format!("descendant {me}")))
            .and_then(|()| released()),
        Some("starts-a-stub") => starts_a_stub_role(),
        Some("owner-after-handshake") => owner_after_handshake_role(parent),
        Some("owner-during-grace") => owner_during_grace_role(parent),
        Some("exits-on-term") => return exits_on_term_piped(),
        Some("marks-and-exits") => marks_and_exits(),
        Some("says-and-fails") => {
            return match std::io::stderr().lock().write_all(b"said\n") {
                Ok(()) => ExitCode::from(FAILS_WITH),
                Err(_) => ExitCode::FAILURE,
            };
        }
        Some("exits-on-release") => exits_on_release_piped(),
        Some("prints") => prints(),
        Some("prints-and-leaves") => prints_and_leaves(),
        Some("echoes") => echoes(),
        Some("lists-descriptors") => lists_descriptors(),
        Some("describes-stdout") => identity(std::io::stdout())
            .and_then(|ours| mark_on(std::io::stderr().lock(), &format!("stdout {ours}"))),
        Some("start-fails-before-handshake") => start_fails_before_handshake_role(parent),
        Some("owner-before-handshake") => owner_before_handshake_role(parent),
        Some("reaps-a-killed-owner") => reaps_a_killed_owner_role(),
        Some("owner-after-exit") => owner_after_exit_role(parent),
        Some("starts-out-of-descriptors") => starts_out_of_descriptors_role(),
        Some("cancelled-after-a-sent-exit") => cancelled_after_a_sent_exit_role(parent),
        Some(_) | None => Err("no such role".to_owned()),
    };
    match played {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

/// Answer each byte on stdin with the mark `probed`, after handing the byte
/// to `next`; return at stdin's end. A role is one thread: a SIGTERM sent
/// before the byte was written is delivered before the read returns the
/// byte, so its handler's mark comes before `probed`.
fn answer_probes(mut next: Option<std::fs::File>) -> Checked {
    let mut byte = [0_u8; 1];
    loop {
        match std::io::Read::read(&mut std::io::stdin(), &mut byte) {
            Ok(0) => return Ok(()),
            Ok(_) => {
                if let Some(next) = next.as_mut() {
                    next.write_all(&byte)
                        .map_err(|error| format!("probe: {error}"))?;
                }
                mark("probed")?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error.to_string()),
        }
    }
}

/// The role `marks-sigterm` as this process's descendant: its stdout this
/// process's stderr, its stdin `probes`.
fn marking_descendant(probes: std::process::Stdio) -> Result<std::process::Child, String> {
    use rustix::fd::AsFd;
    let stderr = std::io::stderr()
        .as_fd()
        .try_clone_to_owned()
        .map_err(|error| error.to_string())?;
    let mut command = piped_command("marks-sigterm")?;
    command
        .stdin(probes)
        .stdout(std::process::Stdio::from(stderr));
    command.spawn().map_err(|error| error.to_string())
}

/// A leader that marks SIGTERM on its stdout, with a descendant that marks
/// it on the leader's stderr: one pipe each. Each answers a probe on its
/// stdin, the leader handing its probe to the descendant first.
fn leader_marking_sigterm() -> Checked {
    mark_sigterm()?;
    let (probes, probe) = pipe()?;
    let mut descendant = marking_descendant(std::process::Stdio::from(probes))?;
    mark(&format!("leader {}", std::process::id()))?;
    // It runs on: this does not wait for it.
    descendant.try_wait().map_err(|error| error.to_string())?;
    answer_probes(Some(std::fs::File::from(probe)))?;
    parks()
}

/// A leader that ignores SIGTERM, with a descendant that ignores it too,
/// both marked on this process's stdout; both park.
fn ignores_sigterm_role() -> Checked {
    ignore_sigterm()?;
    let mut command = piped_command("ignores-sigterm-alone")?;
    command.stdout(std::process::Stdio::inherit());
    let mut descendant = command.spawn().map_err(|error| error.to_string())?;
    mark(&format!("leader {}", std::process::id()))?;
    // It runs on: this does not wait for it.
    descendant.try_wait().map_err(|error| error.to_string())?;
    parks()
}

/// A leader that marks SIGTERM on its stdout, with a descendant that marks
/// it on the leader's stderr; each goes on until its stdin ends, marks
/// `released` and exits.
fn waits_for_release_role() -> Checked {
    mark_sigterm()?;
    use rustix::fd::AsFd;
    let stderr = std::io::stderr()
        .as_fd()
        .try_clone_to_owned()
        .map_err(|error| error.to_string())?;
    let mut command = piped_command("waits-for-release-alone")?;
    command
        .stdin(std::process::Stdio::inherit())
        .stdout(std::process::Stdio::from(stderr));
    let mut descendant = command.spawn().map_err(|error| error.to_string())?;
    mark(&format!("leader {}", std::process::id()))?;
    // It runs on: this does not wait for it.
    descendant.try_wait().map_err(|error| error.to_string())?;
    released()
}

/// Read stdin to its end, then mark `released`.
fn released() -> Checked {
    let mut rest = Vec::new();
    loop {
        match std::io::Read::read_to_end(&mut std::io::stdin(), &mut rest) {
            Ok(_) => return mark("released"),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error.to_string()),
        }
    }
}

/// A leader that leaves a descendant marking SIGTERM on the leader's
/// stderr, marks itself on its stdout and exits by itself.
fn leaves_one_marking_sigterm() -> Checked {
    let mut descendant = marking_descendant(std::process::Stdio::null())?;
    mark(&format!("leader {}", std::process::id()))?;
    // It runs on: this does not wait for it.
    descendant.try_wait().map_err(|error| error.to_string())?;
    Ok(())
}

/// Mark this process as `leader`, and exit with [`ON_TERM`] on SIGTERM:
/// the exit happens while the stop signals. The handler writes a byte on a
/// pipe this process reads.
fn exits_on_term_piped() -> ExitCode {
    match signal_byte(signal_hook::consts::SIGTERM).and_then(|mut term| {
        mark(&format!("leader {}", std::process::id()))?;
        read_byte(&mut term)
    }) {
        Ok(()) => ExitCode::from(ON_TERM),
        Err(_) => ExitCode::FAILURE,
    }
}

/// The read end of a pipe on which `signal`'s handler writes a byte: the
/// signal no longer ends the process.
fn signal_byte(signal: i32) -> Result<std::fs::File, String> {
    let (read, write) = pipe()?;
    signal_hook::low_level::pipe::register(signal, write).map_err(|error| error.to_string())?;
    Ok(std::fs::File::from(read))
}

/// Read one byte of `input`, waiting until it comes.
fn read_byte(input: &mut impl std::io::Read) -> Checked {
    let mut byte = [0_u8; 1];
    loop {
        match input.read(&mut byte) {
            Ok(1) => return Ok(()),
            Ok(_) => return Err("the pipe ended".to_owned()),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error.to_string()),
        }
    }
}

/// Mark this process as `leader` on stdout, say a line on stderr and exit
/// with success.
fn marks_and_exits() -> Checked {
    mark(&format!("leader {}", std::process::id()))?;
    std::io::stderr()
        .lock()
        .write_all(b"said\n")
        .map_err(|error| error.to_string())
}

/// Mark this process as `leader`, then exit with success once a byte (or
/// the end) comes on stdin.
fn exits_on_release_piped() -> Checked {
    mark(&format!("leader {}", std::process::id()))?;
    let mut byte = [0_u8; 1];
    std::io::Read::read(&mut std::io::stdin(), &mut byte)
        .map(drop)
        .map_err(|error| error.to_string())
}

/// Print a line and exit, leaving a descendant that holds stdout and has
/// marked itself on this process's stderr.
fn prints_and_leaves() -> Checked {
    let mut command = piped_command("marks-on-stderr")?;
    command
        .stdout(std::process::Stdio::inherit())
        .stderr(std::process::Stdio::piped());
    let mut descendant = command.spawn().map_err(|error| error.to_string())?;
    let marked = match descendant.stderr.take() {
        Some(theirs) => Marks::new(theirs).next(),
        None => Err("the descendant has no stderr".to_owned()),
    };
    // It runs on: this does not wait for it.
    descendant.try_wait().map_err(|error| error.to_string())?;
    mark_on(std::io::stderr().lock(), &marked?)?;
    std::io::stdout()
        .lock()
        .write_all(b"left\n")
        .map_err(|error| error.to_string())
}

/// An owner whose start fails before its handshake: with room for the
/// stub's channel and nothing more, the pipe of the program's last stream
/// cannot be made. It marks the refusal and the children it has left; the
/// program, had it started, would mark itself on this process's stdout.
fn start_fails_before_handshake_role(parent: Parent) -> Checked {
    let mut program = piped_program("marks", &[])?;
    program
        .stdin(Stream::piped())
        .stdout(Stream::inherit())
        .stderr(Stream::piped());
    // Room for four descriptors: the channel's two ends and the two
    // `/dev/null`s of the stub's spawn; after the spawn, the channel, the
    // first pipe and a copy of standard output. The second pipe finds no
    // room. The role is one thread, so nothing takes a number between
    // here and the spawn.
    let held = held_descriptors()?;
    let room = room_for(4)?;
    let limit = rustix::process::getrlimit(rustix::process::Resource::Nofile);
    rustix::process::setrlimit(
        rustix::process::Resource::Nofile,
        rustix::process::Rlimit {
            current: Some(room),
            maximum: limit.maximum,
        },
    )
    .map_err(|error| error.to_string())?;
    let answer = match Child::spawn(parent, &mut program) {
        Ok(_) => "started".to_owned(),
        Err(error) => format!("refused {}", errno_of(&*error).unwrap_or(0)),
    };
    rustix::process::setrlimit(rustix::process::Resource::Nofile, limit).unwrap_or_default();
    let children = children()?;
    mark(&format!(
        "verdict {answer} children {children} holding {held} limit {room}"
    ))
}

/// The descriptors this process holds, each with what it names.
fn held_descriptors() -> Result<String, String> {
    let mut held = Vec::new();
    for entry in std::fs::read_dir("/proc/self/fd").map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let named = std::fs::read_link(entry.path())
            .map(|target| target.display().to_string())
            .unwrap_or_else(|error| error.to_string());
        held.push(format!("{}={named}", entry.file_name().to_string_lossy()));
    }
    Ok(held.join(" "))
}

/// An owner that starts `marks` through the crate, with the shortest
/// grace, its stdout this process's, and lives until it is killed.
fn owner_before_handshake_role(parent: Parent) -> Checked {
    let mut program = piped_program("marks", &[])?;
    program.stdout(Stream::inherit());
    // The child lives until this process is killed.
    let _child = Child::spawn_with_grace(parent, &mut program, grace::NOTHING_TO_RELEASE)
        .map_err(|error| error.to_string())?;
    parks()
}

/// A reaper of orphans (`PR_SET_CHILD_SUBREAPER`) that starts the owner
/// role on its own stdout, kills it as soon as its stub exists, reaps the
/// stub, which is then its child, and marks the stub's exit code and how
/// many of the owner's descendants it is left with.
fn reaps_a_killed_owner_role() -> Checked {
    rustix::process::set_child_subreaper(rustix::process::getpid().into())
        .map_err(|error| format!("subreaper: {error}"))?;
    let mut command = direct_command("owner-before-handshake")?;
    command.stdout(std::process::Stdio::inherit());
    let mut owner = command.spawn().map_err(|error| format!("owner: {error}"))?;
    let owner_pid = Pid::from_child(&owner);
    // No event tells this process that its child has started a child: it
    // looks again at once, giving the processor up between looks, until
    // the stub exists or the owner has exited without one.
    let stub = loop {
        if let Some(stub) = children_of(owner_pid).first() {
            break *stub;
        }
        if owner
            .try_wait()
            .map_err(|error| format!("owner: {error}"))?
            .is_some()
        {
            return Err("the owner exited without a stub".to_owned());
        }
        std::thread::yield_now();
    };
    kill(owner_pid)?;
    owner.wait().map_err(|error| format!("owner: {error}"))?;
    let exited = rustix::process::waitpid(Some(stub), rustix::process::WaitOptions::empty())
        .map_err(|error| format!("the stub: {error}"))?
        .and_then(|(_, status)| status.exit_status())
        .ok_or("the stub did not exit")?;
    let left = children_of(rustix::process::getpid()).len();
    mark(&format!("verdict stub exited {exited} children {left}"))
}

/// An owner whose leader exits by itself and leaves a descendant that
/// marks SIGTERM on the owner's stderr; it marks `exited` on its stdout
/// once it saw the exit, and is killed before it ends the group.
fn owner_after_exit_role(parent: Parent) -> Checked {
    let mut program = piped_program("leaves-one-marking-sigterm", &[])?;
    program.stderr(Stream::inherit());
    let mut child = Child::spawn_with_grace(parent, &mut program, grace::NOTHING_TO_RELEASE)
        .map_err(|error| error.to_string())?;
    exited(&mut child)?;
    mark("exited")?;
    // The child lives until this process is killed.
    parks()
}

/// A stub of this binary started by this process on a pair this process
/// made, its program this binary as the piped role `role`: this process is
/// its parent and its channel's maker, so it is served. Standard output
/// and error are this process's, so that the spawn opens no descriptor.
fn raw_stub(role: &str) -> Result<(rustix::fd::OwnedFd, std::process::Child), String> {
    use std::os::unix::process::CommandExt;
    let (ours, theirs) = rustix::net::socketpair(
        rustix::net::AddressFamily::UNIX,
        rustix::net::SocketType::SEQPACKET,
        rustix::net::SocketFlags::CLOEXEC,
        None,
    )
    .map_err(|error| error.to_string())?;
    let mut command = std::process::Command::new("/proc/self/exe");
    command
        .arg(oer_host_os_process::stub::ARGUMENT)
        .arg(this_binary()?)
        .args(["--piped-role", role])
        .stdin(std::process::Stdio::from(theirs))
        .process_group(0);
    let stub = command.spawn().map_err(|error| error.to_string())?;
    drop(command);
    Ok((ours, stub))
}

/// Send `start` to a raw stub of `marks` with `descriptors` copies of a
/// pipe's write end, where its program would mark itself; the stub's
/// answer, once the stub ended and the pipe showed that nothing marked.
fn refused_start(start: &[u8], descriptors: usize) -> Result<Option<Vec<u8>>, String> {
    use rustix::fd::AsFd;
    let (marks, writes) = pipe()?;
    let (ours, mut stub) = raw_stub("marks")?;
    let sent = send_with(&ours, start, &vec![writes.as_fd(); descriptors]);
    drop(writes);
    let answer = sent.and_then(|()| raw_answer(&ours));
    drop(ours);
    stub.wait().map_err(|error| format!("stub: {error}"))?;
    nothing_marked(&mut Marks::new(std::fs::File::from(marks)))?;
    answer
}

/// A raw stub whose descriptor limit leaves room for its channel and one
/// received descriptor, sent a start that carries three: this process's
/// stdout each, where its program would mark itself. It marks the answer.
fn starts_out_of_descriptors_role() -> Checked {
    let limit = rustix::process::getrlimit(rustix::process::Resource::Nofile);
    // The stub holds its three standard streams and its channel's copy
    // (fds 0 to 3) when the start arrives; one more fits.
    rustix::process::setrlimit(
        rustix::process::Resource::Nofile,
        rustix::process::Rlimit {
            current: Some(5),
            maximum: limit.maximum,
        },
    )
    .map_err(|error| error.to_string())?;
    let started = raw_stub("marks");
    rustix::process::setrlimit(rustix::process::Resource::Nofile, limit).unwrap_or_default();
    let (ours, mut stub) = started?;
    let stdout = std::io::stdout();
    let stdout = rustix::fd::AsFd::as_fd(&stdout);
    let answer = send_with(
        &ours,
        &start_bytes(0, 0, [1, 1, 1]),
        &[stdout, stdout, stdout],
    )
    .and_then(|()| raw_answer(&ours));
    drop(ours);
    stub.wait().map_err(|error| format!("stub: {error}"))?;
    mark(&format!("answer {:?}", answer?))
}

/// An owner that starts its child with the crate's own start is killed as
/// soon as its stub exists, before it read "started": the stub either
/// starts nothing (no start yet, or its parent is no longer the channel's
/// maker) or had the start (it starts the program and ends its group on
/// the owner's death). Either way nothing is left running.
fn owner_before_handshake(_: Parent) -> Checked {
    let (marks, writes) = pipe()?;
    let mut command = direct_command("reaps-a-killed-owner")?;
    command.stdout(std::process::Stdio::from(writes));
    let mut reaper = command
        .spawn()
        .map_err(|error| format!("reaper: {error}"))?;
    drop(command);
    let mut marks = Marks::new(std::fs::File::from(marks));
    // A program that started marked itself before the verdict: its stub
    // ended it before the stub exited and was reaped.
    let mut marked = Vec::new();
    let verdict = loop {
        match marks.next() {
            Ok(mark) if mark.starts_with("marked ") => match marked_pid(&mark, "marked") {
                Ok(program) => marked.push(program),
                Err(why) => break Err(why),
            },
            Ok(mark) => break Ok(mark),
            Err(why) => break Err(why),
        }
    };
    reaper.wait().map_err(|error| format!("reaper: {error}"))?;
    let verdict = verdict?;
    // Before its start, or its parent no longer the channel's maker: the
    // stub started nothing; with the start, it ended its group.
    check(
        verdict == "verdict stub exited 1 children 0"
            || verdict == "verdict stub exited 0 children 0",
        &format!("the stub left: {verdict}"),
    )?;
    gone(&marked.iter().collect::<Vec<_>>())
}

fn stub_dies_first(parent: Parent) -> Checked {
    let (mut child, mut leader_marks, mut descendant_marks) =
        marked_child(parent, "leader-marking-sigterm", Stream::piped())?;
    let mut probe = child.stdin.take().ok_or("no stdin")?;
    let leader = watch(leader_marks.pid("leader")?)?;
    let descendant = watch(descendant_marks.pid("descendant")?)?;
    let stub = watch(parent_of(leader.pid).ok_or("the leader has no parent")?)?;
    kill_watched(&stub)?;
    let answer = child.stop();
    let ran = running(&leader)? && running(&descendant)?;
    // A SIGTERM the end sent was delivered to each role before it read the
    // probe: its mark comes before `probed`.
    let probed = (|| -> Result<(String, String), String> {
        probe
            .write_all(b"p")
            .map_err(|error| format!("probe: {error}"))?;
        Ok((leader_marks.next()?, descendant_marks.next()?))
    })();
    // The group is this case's to end now.
    rustix::process::kill_process_group(leader.pid, Signal::KILL)
        .map_err(|error| format!("kill: {error}"))?;
    let (leader_saw, descendant_saw) = probed?;
    match answer {
        Err(failed) => check(failed.left() == Left::Group, "the failure leaves no group")?,
        Ok(_) => return Err("an end without its stub answered an ending".to_owned()),
    }
    check(ran, "the group did not outlive its stub")?;
    check(
        leader_saw == "probed" && descendant_saw == "probed",
        &format!(
            "an end without its stub signalled the group: the leader marked {leader_saw}, \
             the descendant {descendant_saw}"
        ),
    )?;
    gone(&[&leader, &descendant])
}

fn destructor(parent: Parent) -> Checked {
    let (child, mut leader_marks, mut descendant_marks) =
        marked_child(parent, "leader-marking-sigterm", Stream::null())?;
    let leader = watch(leader_marks.pid("leader")?)?;
    let descendant = watch(descendant_marks.pid("descendant")?)?;
    let stub = parent_of(leader.pid).ok_or("the leader has no parent")?;
    // A stopped stub reads nothing: a drop that waited for it would not
    // return, and the case would hang.
    let stopped = Stopped::stop(stub)?;
    drop(child);
    let ran = running(&leader)? && running(&descendant)?;
    drop(stopped);
    check(ran, "the group was gone before its stub read the kill")?;
    gone(&[&leader, &descendant])?;
    // Killed at once: no SIGTERM and no grace, which is long. Every writer
    // is gone, so each role's marks end, without a SIGTERM's.
    leader_marks
        .end()
        .map_err(|why| format!("the destructor signalled the leader: {why}"))?;
    descendant_marks
        .end()
        .map_err(|why| format!("the destructor signalled the descendant: {why}"))
}

fn reader_ends(parent: Parent) -> Checked {
    let mut program = piped_program("prints-and-leaves", &[])?;
    let output =
        oer_host_os_process::output(parent, &mut program, NEVER).map_err(|e| e.to_string())?;
    // The capture holds the descendant's mark on stderr. The capture's end
    // ended the group: the descendant no longer runs (it may be reaped, its
    // pid free, so it is looked at once and not waited for).
    let descendant = pid_in(&output.stderr, "descendant")?;
    check(
        output.stdout == b"left\n",
        "the output is not what was printed",
    )?;
    check(!alive(descendant), "the descendant outlived the capture")?;
    // The same group, its members ended by this case while its stub still
    // runs: the reader ends then, unless the stub kept a copy of the pipe.
    let (marks, writes) = pipe()?;
    let mut program = piped_program("prints-and-leaves", &[])?;
    program
        .stdout(Stream::piped())
        .stderr(Stream::Descriptor(writes));
    let mut child = Child::spawn(parent, &mut program).map_err(|e| e.to_string())?;
    drop(program);
    let stdout = child.take_stdout().ok_or("no stdout")?;
    let reader = reader(stdout);
    let descendant = watch(Marks::new(std::fs::File::from(marks)).pid("descendant")?)?;
    exited(&mut child)?;
    // The leader is unreaped: its identifier is the group's, and its
    // parent the stub.
    let leader = group_of(descendant.pid).ok_or("the descendant has no group")?;
    let stub = watch(parent_of(leader).ok_or("the leader has no parent")?)?;
    rustix::process::kill_process_group(leader, Signal::KILL)
        .map_err(|error| format!("kill: {error}"))?;
    gone(&[&descendant])?;
    // The reader ends while the stub runs, unless the stub kept a copy of
    // the pipe: then the case hangs here.
    let read = reader.join().map_err(|_| "the reader panicked")?;
    let stub_ran = running(&stub)?;
    child.stop().map_err(|error| error.to_string())?;
    check(
        read == b"left\n",
        "the reader did not read what was printed",
    )?;
    check(stub_ran, "the stub was gone before the reader ended")
}

fn start_fails_before_handshake(_: Parent) -> Checked {
    let (marks, writes) = pipe()?;
    let mut command = direct_command("start-fails-before-handshake")?;
    command.stdout(std::process::Stdio::from(writes));
    let mut owner = command.spawn().map_err(|error| format!("owner: {error}"))?;
    drop(command);
    let mut marks = Marks::new(std::fs::File::from(marks));
    let verdict = marks.next();
    owner.wait().map_err(|error| format!("owner: {error}"))?;
    let verdict = verdict?;
    check(
        verdict.starts_with(&format!(
            "verdict refused {} children 0 holding ",
            libc::EMFILE
        )),
        &format!("the start answered {verdict}"),
    )?;
    // The owner is gone, and a program would hold its stdout.
    nothing_marked(&mut marks)
}

fn status_stays_with_failure(parent: Parent) -> Checked {
    let (mut child, mut leader_marks, mut descendant_marks) =
        marked_child(parent, "leaves-one-marking-sigterm", Stream::null())?;
    let leader = leader_marks.pid("leader")?;
    let descendant = watch(descendant_marks.pid("descendant")?)?;
    let status = exited(&mut child)?;
    // The leader is unreaped: its parent is the stub.
    let stub = watch(parent_of(leader).ok_or("the leader has no parent")?)?;
    kill_watched(&stub)?;
    let waited = child.wait_or_end(Deadline::never());
    let stopped = child.stop();
    rustix::process::kill_process_group(leader, Signal::KILL).unwrap_or_default();
    gone(&[&descendant])?;
    for answer in [waited.map(drop), stopped.map(drop)] {
        match answer {
            Ok(()) => return Err("an end without its stub answered".to_owned()),
            Err(failed) => check(
                failed.exited() == Some(status) && failed.left() == Left::Group,
                &format!("the failure lost the status: {failed}"),
            )?,
        }
    }
    check(
        status.code() == Some(0),
        "the leader did not exit by itself",
    )
}

fn two_ends(parent: Parent) -> Checked {
    let (mut child, mut marks, _stderr) = marked_child(parent, "exits-on-term", Stream::null())?;
    marks.pid("leader")?;
    let first = child.stop().map_err(|error| error.to_string())?;
    let second = child.stop().map_err(|error| error.to_string())?;
    let waited = child
        .wait_or_end(Deadline::never())
        .map_err(|error| error.to_string())?;
    let looked = child.try_wait().map_err(|error| error.to_string())?;
    check(
        matches!(first, Ending::WithinGrace(status) if status.code() == Some(i32::from(ON_TERM))),
        &format!("the first end answered {first:?}"),
    )?;
    check(second == first, "the second end answered otherwise")?;
    check(
        waited == Outcome::EndedBefore(first),
        "the wait after the ends answered otherwise",
    )?;
    check(
        looked == Some(first.status()),
        "the look after the ends answered otherwise",
    )
}

fn stop_after_exit(parent: Parent) -> Checked {
    let (mut child, mut marks, _stderr) =
        marked_child(parent, "exits-on-release", Stream::piped())?;
    marks.pid("leader")?;
    // The release: the leader's stdin ends.
    drop(child.stdin.take());
    let status = exited(&mut child)?;
    let ending = child.stop().map_err(|error| error.to_string())?;
    let looked = child.try_wait().map_err(|error| error.to_string())?;
    check(status.code() == Some(0), "the child did not exit by itself")?;
    check(
        ending == Ending::ExitedBefore(status),
        &format!("the stop answered {ending:?}"),
    )?;
    check(
        looked == Some(status),
        "the look after the stop answered otherwise",
    )
}

fn owner_after_exit(_: Parent) -> Checked {
    let (owner_marks, owner_writes) = pipe()?;
    let (descendant_marks, descendant_writes) = pipe()?;
    let mut command = direct_command("owner-after-exit")?;
    command
        .stdout(std::process::Stdio::from(owner_writes))
        .stderr(std::process::Stdio::from(descendant_writes));
    let mut owner = command.spawn().map_err(|error| format!("owner: {error}"))?;
    drop(command);
    let mut descendant_marks = Marks::new(std::fs::File::from(descendant_marks));
    let descendant = descendant_marks.pid("descendant").and_then(watch);
    let exited = Marks::new(std::fs::File::from(owner_marks)).next();
    kill(Pid::from_child(&owner))?;
    owner.wait().map_err(|error| format!("owner: {error}"))?;
    let descendant = descendant?;
    check(exited? == "exited", "the owner did not see the exit")?;
    // The stub ends what is left: SIGTERM first, then, the spawn's short
    // grace spent, SIGKILL.
    check(
        descendant_marks.next()? == SIGTERM_MARK,
        "the descendant marked no SIGTERM",
    )?;
    gone(&[&descendant])
}

fn stub_killed_ends(parent: Parent) -> Checked {
    let (mut child, mut leader_marks, mut descendant_marks) =
        marked_child(parent, "leader-marking-sigterm", Stream::null())?;
    let leader = watch(leader_marks.pid("leader")?)?;
    let descendant = watch(descendant_marks.pid("descendant")?)?;
    let stub = watch(parent_of(leader.pid).ok_or("the leader has no parent")?)?;
    kill_watched(&stub)?;
    let waited = child.wait_or_end(Deadline::never()).map(drop);
    let first = child.stop().map(drop);
    let second = child.stop().map(drop);
    drop(child);
    let ran = running(&leader)? && running(&descendant)?;
    rustix::process::kill_process_group(leader.pid, Signal::KILL)
        .map_err(|error| format!("kill: {error}"))?;
    gone(&[&leader, &descendant])?;
    for answer in [waited, first, second] {
        match answer {
            Ok(()) => return Err("an end without its stub answered".to_owned()),
            Err(failed) => check(failed.left() == Left::Group, "the failure leaves no group")?,
        }
    }
    check(ran, "the group did not outlive its stub")
}

fn stub_killed_during_grace(parent: Parent) -> Checked {
    let (mut child, mut leader_marks, mut descendant_marks) =
        marked_child(parent, "leader-marking-sigterm", Stream::null())?;
    let leader = watch(leader_marks.pid("leader")?)?;
    let descendant = watch(descendant_marks.pid("descendant")?)?;
    let stub = parent_of(leader.pid).ok_or("the leader has no parent")?;
    // The stub is killed once the leader marked the SIGTERM of the end.
    let killer = std::thread::spawn(move || -> Checked {
        check(
            leader_marks.next()? == SIGTERM_MARK,
            "the leader marked no SIGTERM",
        )?;
        kill(stub)
    });
    let answer = child.stop();
    killer.join().map_err(|_| "the killer panicked")??;
    let ran = running(&leader)? && running(&descendant)?;
    rustix::process::kill_process_group(leader.pid, Signal::KILL)
        .map_err(|error| format!("kill: {error}"))?;
    gone(&[&leader, &descendant])?;
    match answer {
        Err(failed) => check(failed.left() == Left::Group, "the failure leaves no group")?,
        Ok(ending) => return Err(format!("an end whose stub died answered {ending:?}")),
    }
    check(ran, "the group did not outlive its stub")
}

fn destructor_after_end(parent: Parent) -> Checked {
    let (mut child, mut marks, _stderr) = marked_child(parent, "exits-on-term", Stream::null())?;
    let leader = watch(marks.pid("leader")?)?;
    child.stop().map_err(|error| error.to_string())?;
    drop(child);
    gone(&[&leader])?;
    // A child that exits at once, dropped while it may be exiting; its
    // descendant parks until it is ended.
    let (child, _leader_marks, mut descendant_marks) =
        marked_child(parent, "leaves-one-marking-sigterm", Stream::null())?;
    let descendant = watch(descendant_marks.pid("descendant")?)?;
    drop(child);
    gone(&[&descendant])
}

fn piped_stdin(parent: Parent) -> Checked {
    let mut program = piped_program("echoes", &[])?;
    program.stdin(Stream::piped()).stdout(Stream::piped());
    let mut child = Child::spawn(parent, &mut program).map_err(|e| e.to_string())?;
    let mut stdin = child.stdin.take().ok_or("no stdin")?;
    let stdout = child.take_stdout().ok_or("no stdout")?;
    let read = reader(stdout);
    let sent: Vec<u8> = (0..PRINTED).map(pattern).collect();
    stdin.write_all(&sent).map_err(|error| error.to_string())?;
    drop(stdin);
    let echoed = read.join().map_err(|_| "the reader panicked")?;
    let status = child.wait().map_err(|error| error.to_string())?;
    check(status.success(), "the echoing child failed")?;
    check(echoed == sent, "the child did not read what was written")
}

fn descriptor_stream(parent: Parent) -> Checked {
    let (printed, prints) = pipe()?;
    let mut program = piped_program("prints", &[])?;
    program.stdout(Stream::Descriptor(prints));
    let mut child = Child::spawn(parent, &mut program).map_err(|e| e.to_string())?;
    // The write end is the child's alone now: the pipe ends with it.
    drop(program);
    let read = reader(std::fs::File::from(printed));
    let status = child.wait().map_err(|e| e.to_string())?;
    let printed = read.join().map_err(|_| "the reader panicked")?;
    check(status.success(), "the printing child failed")?;
    check(
        printed.len() == PRINTED
            && printed
                .iter()
                .enumerate()
                .all(|(index, byte)| *byte == pattern(index)),
        "the pipe does not hold what was printed",
    )
}

fn inherited_stream(parent: Parent) -> Checked {
    let (marks, writes) = pipe()?;
    let mut program = piped_program("describes-stdout", &[])?;
    program
        .stdout(Stream::inherit())
        .stderr(Stream::Descriptor(writes));
    let status = Child::spawn(parent, &mut program)
        .and_then(|mut child| child.wait())
        .map_err(|e| e.to_string())?;
    drop(program);
    let theirs = Marks::new(std::fs::File::from(marks)).next()?;
    let ours = identity(std::io::stdout())?;
    check(status.success(), "the describing child failed")?;
    check(
        theirs == format!("stdout {ours}"),
        "the child's standard output is not the tool's",
    )
}

fn no_descriptor_of_ours(parent: Parent) -> Checked {
    let mut program = piped_program("lists-descriptors", &[])?;
    let output =
        oer_host_os_process::output(parent, &mut program, NEVER).map_err(|e| e.to_string())?;
    check(output.status.success(), "the listing child failed")?;
    let theirs = String::from_utf8(output.stdout).map_err(|error| error.to_string())?;
    // What the child may hold beyond its standard streams: what this
    // process leaves inheritable, which is not the crate's.
    let inheritable: Vec<String> = descriptors()?
        .into_iter()
        .filter(|(number, _)| inheritable_descriptor(*number))
        .map(|(number, target)| format!("{number} {}", target.display()))
        .collect();
    for line in theirs.lines() {
        check(
            inheritable.iter().any(|ours| ours == line),
            &format!("the child holds {line}, which this process does not leave it"),
        )?;
    }
    Ok(())
}

/// A program that cannot be executed: memory without the execute bits (a
/// memfd), reached through this process's descriptor in `/proc`, which
/// the stub, another process, opens as the program.
fn not_permitted(parent: Parent) -> Checked {
    use std::os::fd::AsRawFd;
    let memory = rustix::fs::memfd_create("not-executable", rustix::fs::MemfdFlags::CLOEXEC)
        .map_err(|error| format!("memfd: {error}"))?;
    rustix::fs::fchmod(&memory, rustix::fs::Mode::from_raw_mode(0o644))
        .map_err(|error| format!("fchmod: {error}"))?;
    let path = format!("/proc/{}/fd/{}", std::process::id(), memory.as_raw_fd());
    match Child::spawn(parent, &mut Program::new(path)) {
        Ok(_) => Err("a program that cannot be executed started".to_owned()),
        Err(error) => match error.downcast_ref::<std::io::Error>() {
            Some(error) => check(
                error.kind() == std::io::ErrorKind::PermissionDenied,
                &format!("the refusal is {error}"),
            ),
            None => Err(format!("the refusal is no io::Error: {error}")),
        },
    }
}

fn request_too_long(_: Parent) -> Checked {
    use rustix::fd::AsFd;
    let (marks, writes) = pipe()?;
    let (ours, mut stub) = raw_stub("marks")?;
    let checked = (|| -> Result<(Watched, Option<Vec<u8>>), String> {
        send_with(&ours, &start_bytes(0, 0, [0, 1, 0]), &[writes.as_fd()])?;
        let started = raw_answer(&ours)?;
        check(
            started.as_ref().and_then(|answer| answer.first()) == Some(&b'S'),
            "the start was not answered started",
        )?;
        let marked = watch(Marks::new(std::fs::File::from(marks)).pid("marked")?)?;
        rustix::net::send(&ours, b"EX", rustix::net::SendFlags::NOSIGNAL)
            .map_err(|error| format!("send: {error}"))?;
        // What no owner sends ends the group as the owner's death does:
        // with the grace, here none, and no answer.
        Ok((marked, raw_answer(&ours)?))
    })();
    drop(writes);
    drop(ours);
    stub.wait().map_err(|error| format!("stub: {error}"))?;
    match checked? {
        (marked, None) => gone(&[&marked]),
        (_, Some(answer)) => Err(format!("a request of two bytes was answered {answer:?}")),
    }
}

fn start_too_long(_: Parent) -> Checked {
    let mut start = start_bytes(0, 0, [0, 1, 0]);
    start.push(0);
    let answer = refused_start(&start, 1)?;
    check(
        answer == Some(refusal(libc::EMSGSIZE)),
        &format!("a long start was answered {answer:?}"),
    )
}

fn start_too_many_descriptors(_: Parent) -> Checked {
    let answer = refused_start(&start_bytes(0, 0, [1, 1, 1]), 4)?;
    check(
        answer == Some(refusal(libc::EPROTO)),
        &format!("a start with four descriptors was answered {answer:?}"),
    )
}

fn grace_of_no_form(_: Parent) -> Checked {
    let answer = refused_start(&start_bytes(u64::MAX, 1_000_000_000, [0, 1, 0]), 1)?;
    check(
        answer == Some(refusal(libc::EPROTO)),
        &format!("a grace of no form was answered {answer:?}"),
    )
}

fn out_of_descriptors(_: Parent) -> Checked {
    let (marks, writes) = pipe()?;
    let mut command = direct_command("starts-out-of-descriptors")?;
    command.stdout(std::process::Stdio::from(writes));
    let mut sender = command
        .spawn()
        .map_err(|error| format!("sender: {error}"))?;
    drop(command);
    let mut marks = Marks::new(std::fs::File::from(marks));
    let answer = marks.next();
    sender.wait().map_err(|error| format!("sender: {error}"))?;
    let answer = answer?;
    check(
        answer == format!("answer {:?}", Some(refusal(libc::EMFILE))),
        &format!("a stub out of descriptors answered {answer}"),
    )?;
    // The sender and its stub are gone, and a program would hold the
    // sender's stdout.
    nothing_marked(&mut marks)
}

/// A child that marked itself, said a line and exited by itself before its
/// owner first looked, looked at with a deadline that has passed (the
/// wait's own, or the child's, `with_timeout`): every wait answers its
/// exit, and a capture keeps its output.
fn exited_before_a_late_look(parent: Parent) -> Checked {
    let spawn = || -> Result<Child, String> {
        let (marks, writes) = pipe()?;
        let mut program = piped_program("marks-and-exits", &[])?;
        program
            .stdout(Stream::Descriptor(writes))
            .stderr(Stream::piped());
        let child =
            Child::spawn_with_grace(parent, &mut program, LONG).map_err(|e| e.to_string())?;
        drop(program);
        // Exited and unreaped: its stub reaps it only at the end, so its pid
        // is its own when it is watched.
        let leader = watch(Marks::new(std::fs::File::from(marks)).pid("leader")?)?;
        gone(&[&leader])?;
        Ok(child)
    };
    let output = spawn()?
        .wait_with_output_until(Deadline::passed())
        .map_err(|error| format!("the capture: {error}"))?;
    check(output.status.success(), "the captured child failed")?;
    check(output.stderr == b"said\n", "the capture lost the output")?;
    let outcome = spawn()?
        .with_timeout(Duration::ZERO)
        .wait_or_end(Deadline::never())
        .map_err(|error| error.to_string())?;
    check(
        matches!(outcome, Outcome::Exited(status) if status.success()),
        &format!("the late wait answered {outcome:?}"),
    )?;
    let status = spawn()?
        .wait_until(Deadline::passed())
        .map_err(|error| format!("the late wait: {error}"))?;
    check(status.success(), "the late wait answered a failure")
}

fn ignores_sigterm(parent: Parent) -> Checked {
    // Each marks SIGTERM in its handler, on a pipe of its own; neither
    // ends on it. The spawn's grace is only the bound that ends the case.
    let (leader_marks, leader_writes) = pipe()?;
    let (descendant_marks, descendant_writes) = pipe()?;
    let mut program = piped_program("leader-marking-sigterm", &[])?;
    program
        .stdout(Stream::Descriptor(leader_writes))
        .stderr(Stream::Descriptor(descendant_writes));
    let mut child = Child::spawn_with_grace(parent, &mut program, grace::RELEASES_ON_SIGTERM)
        .map_err(|e| e.to_string())?;
    drop(program);
    let mut leader_marks = Marks::new(std::fs::File::from(leader_marks));
    let mut descendant_marks = Marks::new(std::fs::File::from(descendant_marks));
    let leader = watch(leader_marks.pid("leader")?)?;
    let descendant = watch(descendant_marks.pid("descendant")?)?;
    let stopped = child.stop();
    gone(&[&leader, &descendant])?;
    // Each handler marked SIGTERM, which came before the SIGKILL.
    check(
        leader_marks.next()? == SIGTERM_MARK,
        "the leader marked no SIGTERM",
    )?;
    check(
        descendant_marks.next()? == SIGTERM_MARK,
        "the descendant marked no SIGTERM",
    )?;
    match stopped {
        Ok(Ending::Killed { status, grace })
            if status.signal() == Some(libc::SIGKILL) && grace == grace::RELEASES_ON_SIGTERM =>
        {
            Ok(())
        }
        Ok(ending) => Err(format!("the stop answered {ending:?}")),
        Err(error) => Err(error.to_string()),
    }
}

fn capture_without_stub(parent: Parent) -> Checked {
    // The leader marks on a pipe of the case's; its descendant holds the
    // captured stderr: a capture that waited for the group would wait for
    // it.
    let (marks, writes) = pipe()?;
    let mut program = piped_program("leader-marking-sigterm", &[])?;
    program
        .stdout(Stream::Descriptor(writes))
        .stderr(Stream::piped());
    let child = Child::spawn_with_grace(parent, &mut program, LONG).map_err(|e| e.to_string())?;
    drop(program);
    let leader = Marks::new(std::fs::File::from(marks)).pid("leader")?;
    let stub = parent_of(leader).ok_or("the leader has no parent")?;
    // The stub dies while the capture starts; a capture that waited for the
    // group its stub left would hang the case.
    let killer = std::thread::spawn(move || kill(stub));
    let output = child.wait_with_output_until(Deadline::never());
    let killed = killer.join().map_err(|_| "the killer panicked")?;
    rustix::process::kill_process_group(leader, Signal::KILL).unwrap_or_default();
    killed?;
    match output {
        Ok(_) => Err("a capture without its stub answered an output".to_owned()),
        Err(error) => match error.downcast_ref::<oer_host_os_process::CaptureFailed>() {
            // The descendant still holds stderr: the reader stopped before
            // its end, and says so.
            Some(failed) => check(
                failed.end_failed().left() == Left::Group
                    && failed.end_failed().exited().is_none()
                    && failed.stderr().stopped.is_some(),
                &format!("the capture failed otherwise: {failed}"),
            ),
            None => Err(format!("the capture failed otherwise: {error}")),
        },
    }
}

/// This process's end of the channel of the one stub it runs: the one
/// sequenced-packet socket it holds whose pair it made itself
/// (`SO_PEERCRED`), taken from this process through its own pidfd, which
/// needs no permission beyond the process's own.
fn own_channel() -> Result<rustix::fd::OwnedFd, String> {
    let me = rustix::process::getpid();
    let pidfd = rustix::process::pidfd_open(me, rustix::process::PidfdFlags::empty())
        .map_err(|error| format!("pidfd: {error}"))?;
    let mut found = Vec::new();
    for (number, target) in descriptors()? {
        if !target.to_string_lossy().starts_with("socket:") {
            continue;
        }
        let socket =
            rustix::process::pidfd_getfd(&pidfd, number, rustix::process::PidfdGetfdFlags::empty())
                .map_err(|error| format!("descriptor {number}: {error}"))?;
        let channel = rustix::net::sockopt::socket_type(&socket)
            == Ok(rustix::net::SocketType::SEQPACKET)
            && rustix::net::sockopt::socket_peercred(&socket).is_ok_and(|peer| peer.pid == me);
        if channel {
            found.push(socket);
        }
    }
    match <[_; 1]>::try_from(found) {
        Ok([channel]) => Ok(channel),
        Err(found) => Err(format!("{} channels instead of one", found.len())),
    }
}

/// A child whose leader exited by itself after saying a line on its
/// captured stderr, whose stub sent that exit and was then killed: the
/// exit lies in the channel, unread by the owner.
fn exit_sent_then_stub_killed(parent: Parent) -> Result<Child, String> {
    let (marks, writes) = pipe()?;
    let mut program = piped_program("marks-and-exits", &[])?;
    program
        .stdout(Stream::Descriptor(writes))
        .stderr(Stream::piped());
    let child = Child::spawn_with_grace(parent, &mut program, LONG).map_err(|e| e.to_string())?;
    drop(program);
    let leader = Marks::new(std::fs::File::from(marks)).pid("leader")?;
    // The leader runs or is unreaped: its parent is the stub.
    let stub = watch(parent_of(leader).ok_or("the leader has no parent")?)?;
    // Before an end is asked the stub sends nothing but the leader's exit.
    readable(&own_channel()?, Look::Waiting)?;
    kill_watched(&stub)?;
    Ok(child)
}

/// What a failed end tells of the leader's exit.
fn told_exit(answer: Result<(), oer_host_os_process::ending::EndFailed>) -> String {
    match answer {
        Ok(()) => "answered".to_owned(),
        Err(failed) => format!(
            "failed, leaving {:?}, exited {:?}",
            failed.left(),
            failed.exited().map(|status| status.code())
        ),
    }
}

/// What every end of a child whose exit was sent, but not read, before its
/// stub died tells.
const TOLD_EXIT: &str = "failed, leaving Group, exited Some(Some(0))";

fn exit_sent_before_stub_died(parent: Parent) -> Checked {
    type End = fn(&mut Child) -> Result<(), oer_host_os_process::ending::EndFailed>;
    let ends: [(&str, End); 2] = [
        ("stop", |child| child.stop().map(drop)),
        ("deadline", |child| {
            child.wait_or_end(Deadline::passed()).map(drop)
        }),
    ];
    for (name, end) in ends {
        let mut child = exit_sent_then_stub_killed(parent)?;
        let first = told_exit(end(&mut child));
        let again = told_exit(child.stop().map(drop));
        check(first == TOLD_EXIT, &format!("the {name} {first}"))?;
        check(
            again == TOLD_EXIT,
            &format!("a stop after the {name} {again}"),
        )?;
    }
    let mut tool = direct_command("cancelled-after-a-sent-exit")?
        .spawn()
        .map_err(|error| format!("tool: {error}"))?;
    let answer = Marks::new(tool.stdout.take().ok_or("the tool has no stdout")?).next();
    let status = tool.wait().map_err(|error| format!("tool: {error}"))?;
    let answer = answer?;
    check(status.success(), "the cancelled tool failed")?;
    check(answer == TOLD_EXIT, &format!("the cancellation {answer}"))
}

/// A tool whose child's exit its stub sent before it was killed, cancelled
/// before the tool looked: it marks what its wait told.
fn cancelled_after_a_sent_exit_role(parent: Parent) -> Checked {
    let _signals =
        oer_host_os_process::install_signal_handlers().map_err(|error| error.to_string())?;
    let (cancel, cancelled) = std::sync::mpsc::channel();
    let _cancelled = oer_host_os_process::notify_on_cancel(move || {
        cancel.send(()).unwrap_or_default();
    });
    let mut child = exit_sent_then_stub_killed(parent)?;
    signal(rustix::process::getpid(), Signal::TERM)?;
    cancelled
        .recv()
        .map_err(|_| "the cancellation was not told".to_owned())?;
    mark(&told_exit(child.wait_or_end(Deadline::never()).map(drop)))
}

fn capture_keeps_output(parent: Parent) -> Checked {
    let child = exit_sent_then_stub_killed(parent)?;
    match child.wait_with_output_until(Deadline::never()) {
        Ok(_) => Err("a capture without its stub answered an output".to_owned()),
        Err(error) => match error.downcast_ref::<oer_host_os_process::CaptureFailed>() {
            // The leader and its stub are gone: the reader read stderr to
            // its end.
            Some(failed) => check(
                failed.end_failed().exited().map(|status| status.code()) == Some(Some(0))
                    && failed.stderr().bytes == b"said\n"
                    && failed.stderr().stopped.is_none(),
                &format!(
                    "the capture lost what it read: {failed}, stderr {:?}",
                    failed.stderr()
                ),
            ),
            None => Err(format!("the capture failed otherwise: {error}")),
        },
    }
}

/// The leader's exit and the end cross: the stub is stopped while the
/// leader exits, and resumed once the end is in its channel.
///
/// Taking the stub's channel (`pidfd_getfd`) needs ptrace's attach access
/// to the stub (`PTRACE_MODE_ATTACH_REALCREDS`): the stub is this
/// process's child, which Yama's `ptrace_scope` 0 and 1 allow, 2 only with
/// `CAP_SYS_PTRACE`, and 3 never; a seccomp profile may refuse the call.
fn end_crosses_exit(parent: Parent) -> Checked {
    let (marks, writes) = pipe()?;
    let mut program = piped_program("exits-on-release", &[])?;
    program
        .stdin(Stream::piped())
        .stdout(Stream::Descriptor(writes));
    let mut child =
        Child::spawn_with_grace(parent, &mut program, LONG).map_err(|e| e.to_string())?;
    drop(program);
    let leader = watch(Marks::new(std::fs::File::from(marks)).pid("leader")?)?;
    let stub = parent_of(leader.pid).ok_or("the leader has no parent")?;
    let stub_pidfd = rustix::process::pidfd_open(stub, rustix::process::PidfdFlags::empty())
        .map_err(|error| format!("pidfd: {error}"))?;
    // The stub's channel: its standard input.
    let channel =
        rustix::process::pidfd_getfd(&stub_pidfd, 0, rustix::process::PidfdGetfdFlags::empty())
            .map_err(|error| format!("the stub's channel: {error}"))?;
    let stopped = Stopped::stop(stub)?;
    // The release: the leader's stdin ends. The stopped stub does not reap
    // it.
    drop(child.stdin.take());
    gone(&[&leader])?;
    // The stub resumes once the end is in its channel: it then sees the
    // leader's exit and the request at once.
    let resumer = std::thread::spawn(move || {
        let crossed = readable(&channel, Look::Waiting);
        drop(stopped);
        crossed
    });
    let answer = child.stop();
    let crossed = resumer.join().map_err(|_| "the resumer panicked")??;
    check(crossed, "the end did not reach the stopped stub")?;
    match answer {
        Ok(Ending::ExitedBefore(status)) if status.code() == Some(0) => Ok(()),
        Ok(ending) => Err(format!("the crossing end answered {ending:?}")),
        Err(error) => Err(error.to_string()),
    }
}
