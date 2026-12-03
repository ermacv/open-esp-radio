//! The stub through the public API, with real processes. This test binary
//! routes the stub first in its `main`, as every tool does, so it is the
//! tool, the stub and the runner of the cases; `--role` makes it one of the
//! processes a case needs. No check depends on how long anything took: a
//! wait for a process to publish or to be gone is bounded only so that a
//! fault fails the case instead of hanging it.

use oer_tools_os_process::{
    Parent, Program, Stream,
    deadline::{Bound, Deadline},
    ending::{Ending, Left, Outcome},
    grace::{self, Grace},
    owned::Child,
    stub::Role,
};
use rustix::process::{Pid, Signal};
use std::{
    ffi::{OsStr, OsString},
    io::Write,
    os::unix::process::ExitStatusExt,
    path::{Path, PathBuf},
    process::ExitCode,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

fn main() -> Role<ExitCode> {
    oer_tools_os_process::route(tool)
}

type Checked = Result<(), String>;

/// A case: its name and its check.
type Case = (&'static str, fn(Parent, &Path) -> Checked);

/// A grace that must not pass in a case.
const LONG: Grace = grace::ENDS_A_STAND_SESSION;
/// The bound on a wait for a process to publish something or to be gone.
const PATIENCE: Duration = Duration::from_secs(30);
/// How long a role that must be ended sleeps at most.
const AWHILE: Duration = Duration::from_secs(120);
/// The bytes a printing role writes: more than a pipe holds.
const PRINTED: usize = 1 << 20;
/// The code of a role that exits on SIGTERM.
const ON_TERM: u8 = 7;

fn tool(parent: Parent) -> ExitCode {
    let mut arguments = std::env::args_os().skip(1);
    match arguments.next() {
        Some(first) if first == "--role" => role(parent, arguments.collect()),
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
    let all: [Case; 14] = [
        (
            "a_program_that_does_not_exist_is_refused_as_not_found",
            not_found,
        ),
        (
            "an_owner_killed_before_the_handshake_leaves_no_child",
            owner_before_handshake,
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
            "a_child_that_ignores_sigterm_is_killed_with_its_descendant",
            ignores_sigterm,
        ),
        (
            "a_child_that_exits_while_it_is_signalled_is_answered_within_its_grace",
            exits_on_term,
        ),
        (
            "a_stub_that_dies_first_is_answered_and_nothing_is_signalled",
            stub_dies_first,
        ),
        (
            "the_destructor_kills_the_group_without_the_owner_waiting",
            destructor,
        ),
        ("captured_output_reaches_the_owner_whole", output_whole),
        ("the_reader_ends_when_the_group_ends", reader_ends),
        (
            "a_handed_over_descriptor_reaches_the_child_at_its_number",
            handed_over,
        ),
        (
            "a_child_without_core_dumps_has_a_core_limit_of_zero",
            without_core_dumps,
        ),
    ];
    let mut failed = 0_usize;
    let mut report = String::new();
    for (name, case) in all {
        if !filters.iter().all(|filter| name.contains(filter.as_str())) {
            continue;
        }
        let verdict = match tempfile::tempdir() {
            Ok(directory) => case(parent, directory.path()),
            Err(error) => Err(format!("no directory: {error}")),
        };
        report.push_str(&match &verdict {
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

/// This binary as `role` with `arguments`, as a program of the crate.
fn role_program(role: &str, directory: &Path, arguments: &[&str]) -> Result<Program, String> {
    let mut program = Program::new(this_binary()?);
    program
        .args(["--role", role])
        .arg(directory)
        .args(arguments)
        .stdout(Stream::null())
        .stderr(Stream::null());
    Ok(program)
}

/// This binary as `role` with `arguments`, as a `std` command.
fn role_command(
    role: &str,
    directory: &Path,
    arguments: &[&str],
) -> Result<std::process::Command, String> {
    let mut command = std::process::Command::new(this_binary()?);
    command
        .args(["--role", role])
        .arg(directory)
        .args(arguments)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    Ok(command)
}

/// Write `text` to `name` in `directory` at once.
fn publish(directory: &Path, name: &str, text: &str) -> Checked {
    let temporary = directory.join(format!("{name}.tmp"));
    std::fs::write(&temporary, text)
        .and_then(|()| std::fs::rename(temporary, directory.join(name)))
        .map_err(|error| format!("{name}: {error}"))
}

/// What `name` in `directory` holds, once it is there.
fn published(directory: &Path, name: &str) -> Result<String, String> {
    let path = directory.join(name);
    let bound = Bound::after(Instant::now(), PATIENCE);
    while !path.exists() {
        if bound.has_passed(Instant::now()) {
            return Err(format!("{name} was not published"));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    std::fs::read_to_string(&path).map_err(|error| format!("{name}: {error}"))
}

fn published_pid(directory: &Path, name: &str) -> Result<Pid, String> {
    published(directory, name)?
        .trim()
        .parse::<i32>()
        .ok()
        .and_then(Pid::from_raw)
        .ok_or_else(|| format!("{name} holds no pid"))
}

/// The fields of `/proc/<pid>/stat` after the command's name.
fn stat(pid: Pid) -> Option<Vec<String>> {
    let text = std::fs::read_to_string(format!("/proc/{}/stat", pid.as_raw_nonzero())).ok()?;
    let (_, fields) = text.rsplit_once(')')?;
    Some(fields.split_whitespace().map(str::to_owned).collect())
}

/// Whether `pid` runs: it exists and is not a zombie.
fn alive(pid: Pid) -> bool {
    stat(pid).is_some_and(|fields| fields.first().is_some_and(|state| state != "Z"))
}

/// The parent of `pid`.
fn parent_of(pid: Pid) -> Option<Pid> {
    stat(pid)?
        .get(1)?
        .parse::<i32>()
        .ok()
        .and_then(Pid::from_raw)
}

/// Wait until none of `pids` runs.
fn gone(pids: &[Pid], what: &str) -> Checked {
    let bound = Bound::after(Instant::now(), PATIENCE);
    while pids.iter().any(|pid| alive(*pid)) {
        if bound.has_passed(Instant::now()) {
            return Err(format!("{what} still runs"));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

fn kill(pid: Pid) -> Checked {
    rustix::process::kill_process(pid, Signal::KILL).map_err(|error| format!("kill: {error}"))
}

/// An owner role, a child of this process, killed once it published
/// `ready`; reaped.
fn kill_owner(owner: &mut std::process::Child, directory: &Path, ready: &str) -> Checked {
    published(directory, ready)?;
    kill(Pid::from_child(owner))?;
    owner.wait().map_err(|error| format!("owner: {error}"))?;
    Ok(())
}

fn not_found(parent: Parent, directory: &Path) -> Checked {
    let mut program = Program::new(directory.join("absent"));
    match Child::spawn(parent, &mut program) {
        Ok(_) => Err("a program that does not exist started".to_owned()),
        Err(error) => match error.downcast_ref::<std::io::Error>() {
            Some(error) => check(
                error.kind() == std::io::ErrorKind::NotFound,
                "the refusal is not NotFound",
            ),
            None => Err(format!("the refusal is no io::Error: {error}")),
        },
    }
}

fn owner_before_handshake(_: Parent, directory: &Path) -> Checked {
    let mut owner = role_command("owner-before-handshake", directory, &[])?
        .spawn()
        .map_err(|error| format!("owner: {error}"))?;
    let stub = published_pid(directory, "stub")?;
    kill_owner(&mut owner, directory, "stub")?;
    gone(&[stub], "the stub")?;
    check(
        !directory.join("marked").exists(),
        "the child started without a handshake",
    )
}

/// This process makes the pair and sends a valid start; another process,
/// the stub's parent, starts the stub on the pair's other end.
fn foreign_channel(_: Parent, directory: &Path) -> Checked {
    let (ours, theirs) = rustix::net::socketpair(
        rustix::net::AddressFamily::UNIX,
        rustix::net::SocketType::SEQPACKET,
        rustix::net::SocketFlags::CLOEXEC,
        None,
    )
    .map_err(|error| error.to_string())?;
    let mut command = role_command("starts-a-stub", directory, &[])?;
    command.stdin(std::process::Stdio::from(theirs));
    let mut starter = command
        .spawn()
        .map_err(|error| format!("starter: {error}"))?;
    drop(command);
    // The start a stub accepts, written here byte by byte: no grace, core
    // dumps allowed, the three streams `/dev/null`, nothing handed over.
    let mut start = vec![b'S'];
    start.extend_from_slice(&0_u64.to_le_bytes());
    start.extend_from_slice(&0_u32.to_le_bytes());
    start.extend_from_slice(&[1, 0, 0, 0]);
    rustix::net::send(&ours, &start, rustix::net::SendFlags::NOSIGNAL)
        .map_err(|error| format!("start: {error}"))?;
    let stub = published_pid(directory, "stub")?;
    let ended = published(directory, "stub-ended");
    // Whatever the verdict, this process's end closes and the starter is
    // reaped before the case answers.
    let mut answer = [0_u8; 16];
    let answered =
        rustix::net::recv(&ours, &mut answer, rustix::net::RecvFlags::DONTWAIT).map(|(_, n)| n);
    drop(ours);
    starter
        .wait()
        .map_err(|error| format!("starter: {error}"))?;
    ended?;
    gone(&[stub], "the stub")?;
    // Nothing to read (the starter may still hold its copy) or the end of
    // the channel; an answer is a fault.
    check(
        !matches!(answered, Ok(length) if length > 0),
        "the stub answered on a channel its parent did not make",
    )?;
    check(
        !directory.join("marked").exists(),
        "the stub started its program",
    )
}

fn owner_after_handshake(_: Parent, directory: &Path) -> Checked {
    let mut owner = role_command("owner-after-handshake", directory, &[])?
        .spawn()
        .map_err(|error| format!("owner: {error}"))?;
    let leader = published_pid(directory, "leader")?;
    let descendant = published_pid(directory, "descendant")?;
    kill_owner(&mut owner, directory, "started")?;
    // Both ignore SIGTERM: only the kill after the spawn's short grace ends
    // them.
    gone(&[leader, descendant], "the group")
}

fn owner_during_grace(_: Parent, directory: &Path) -> Checked {
    let mut owner = role_command("owner-during-grace", directory, &[])?
        .spawn()
        .map_err(|error| format!("owner: {error}"))?;
    let leader = published_pid(directory, "leader")?;
    let descendant = published_pid(directory, "descendant")?;
    // The grace has begun once both were told SIGTERM.
    published(directory, "term-leader")?;
    published(directory, "term-descendant")?;
    kill_owner(&mut owner, directory, "term-leader")?;
    publish(directory, "release", "")?;
    gone(&[leader, descendant], "the group")?;
    // Each ended by itself after its release: within the spawn's long
    // grace, not killed when its owner died.
    published(directory, "released-leader")?;
    published(directory, "released-descendant")?;
    Ok(())
}

fn exits_by_itself(parent: Parent, directory: &Path) -> Checked {
    let mut program = role_program("leader", directory, &["exits"])?;
    let mut child =
        Child::spawn_with_grace(parent, &mut program, LONG).map_err(|e| e.to_string())?;
    let descendant = published_pid(directory, "descendant")?;
    match child.wait_or_end(Deadline::never()) {
        Ok(Outcome::Exited(status)) if status.code() == Some(0) => {}
        Ok(_) => return Err("the child's exit was not answered as its own".to_owned()),
        Err(error) => return Err(error.to_string()),
    }
    gone(&[descendant], "the descendant")
}

fn ignores_sigterm(parent: Parent, directory: &Path) -> Checked {
    let mut program = role_program("leader", directory, &["ignores"])?;
    let mut child = Child::spawn_with_grace(parent, &mut program, grace::NOTHING_TO_RELEASE)
        .map_err(|e| e.to_string())?;
    let leader = published_pid(directory, "leader")?;
    let descendant = published_pid(directory, "descendant")?;
    match child.stop() {
        Ok(Ending::Killed { status, grace })
            if status.signal() == Some(libc::SIGKILL) && grace == grace::NOTHING_TO_RELEASE => {}
        Ok(_) => return Err("the stop did not kill after the spawn's grace".to_owned()),
        Err(error) => return Err(error.to_string()),
    }
    gone(&[leader, descendant], "the group")
}

fn exits_on_term(parent: Parent, directory: &Path) -> Checked {
    let mut program = role_program("exits-on-term", directory, &[])?;
    let mut child =
        Child::spawn_with_grace(parent, &mut program, LONG).map_err(|e| e.to_string())?;
    published(directory, "leader")?;
    match child.stop() {
        Ok(Ending::WithinGrace(status)) if status.code() == Some(i32::from(ON_TERM)) => Ok(()),
        Ok(_) => Err("the child's exit on SIGTERM was not answered within the grace".to_owned()),
        Err(error) => Err(error.to_string()),
    }
}

fn stub_dies_first(parent: Parent, directory: &Path) -> Checked {
    let mut program = role_program("leader", directory, &["records"])?;
    let mut child =
        Child::spawn_with_grace(parent, &mut program, LONG).map_err(|e| e.to_string())?;
    let leader = published_pid(directory, "leader")?;
    let descendant = published_pid(directory, "descendant")?;
    let stub = parent_of(leader).ok_or("the leader has no parent")?;
    kill(stub)?;
    let answer = child.stop();
    let ran = alive(leader) && alive(descendant);
    let signalled =
        directory.join("term-leader").exists() || directory.join("term-descendant").exists();
    // The group is this case's to end now.
    rustix::process::kill_process_group(leader, Signal::KILL)
        .map_err(|error| format!("kill: {error}"))?;
    match answer {
        Err(failed) => check(failed.left() == Left::Group, "the failure leaves no group")?,
        Ok(_) => return Err("an end without its stub answered an ending".to_owned()),
    }
    check(ran, "the group did not outlive its stub")?;
    check(!signalled, "an end without its stub signalled the group")?;
    gone(&[leader, descendant], "the group")
}

fn destructor(parent: Parent, directory: &Path) -> Checked {
    let mut program = role_program("leader", directory, &["records"])?;
    let child = Child::spawn_with_grace(parent, &mut program, LONG).map_err(|e| e.to_string())?;
    let leader = published_pid(directory, "leader")?;
    let descendant = published_pid(directory, "descendant")?;
    drop(child);
    gone(&[leader, descendant], "the group")?;
    // Killed at once: no SIGTERM and no grace, which is long.
    check(
        !directory.join("term-leader").exists() && !directory.join("term-descendant").exists(),
        "the destructor signalled SIGTERM",
    )
}

fn output_whole(parent: Parent, directory: &Path) -> Checked {
    let mut program = role_program("prints", directory, &[])?;
    let output =
        oer_tools_os_process::output(parent, &mut program, PATIENCE).map_err(|e| e.to_string())?;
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

fn reader_ends(parent: Parent, directory: &Path) -> Checked {
    let mut program = role_program("prints-and-leaves", directory, &[])?;
    let output =
        oer_tools_os_process::output(parent, &mut program, PATIENCE).map_err(|e| e.to_string())?;
    let descendant = published_pid(directory, "descendant")?;
    check(
        output.stdout == b"left\n",
        "the output is not what was printed",
    )?;
    gone(&[descendant], "the descendant")
}

fn handed_over(parent: Parent, directory: &Path) -> Checked {
    use std::{io::Read, os::fd::AsRawFd};
    let (read, write) = rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC)
        .map_err(|error| error.to_string())?;
    let number = write.as_raw_fd().to_string();
    let mut program = role_program("writes-to", directory, &[number.as_str()])?;
    program.stdout(Stream::piped()).hand_over(write);
    let output = oer_tools_os_process::output(parent, &mut program, PATIENCE)
        .map_err(|error| error.to_string())?;
    check(output.status.success(), "the child could not write to it")?;
    // The program holds this process's copy of the write end.
    drop(program);
    let mut written = String::new();
    std::fs::File::from(read)
        .read_to_string(&mut written)
        .map_err(|error| error.to_string())?;
    check(written == "handed\n", "the child's write did not arrive")
}

fn without_core_dumps(parent: Parent, directory: &Path) -> Checked {
    let core_limit = |program: &mut Program| -> Result<String, String> {
        let output = oer_tools_os_process::output(parent, program, PATIENCE)
            .map_err(|error| error.to_string())?;
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    };
    let mut limited = role_program("core-limit", directory, &[])?;
    limited.without_core_dumps();
    let limited = core_limit(&mut limited)?;
    let mut ordinary = role_program("core-limit", directory, &[])?;
    let ordinary = core_limit(&mut ordinary)?;
    check(limited == "0 0", "the limit is not zero")?;
    check(ordinary != limited, "the limit is zero without being asked")
}

/// The byte a printing role writes at `index`.
fn pattern(index: usize) -> u8 {
    u8::try_from(index % 251).unwrap_or_default()
}

/// The processes the cases need.
fn role(parent: Parent, arguments: Vec<OsString>) -> ExitCode {
    let mut arguments = arguments.into_iter();
    let name = arguments.next().unwrap_or_default();
    let Some(directory) = arguments.next().map(PathBuf::from) else {
        return ExitCode::FAILURE;
    };
    let rest: Vec<OsString> = arguments.collect();
    let first = rest.first().map(OsString::as_os_str);
    let played = match name.to_str() {
        Some("sleeps") => sleeps(),
        Some("marks") => publish(&directory, "marked", "").and_then(|()| sleeps()),
        Some("leader") => leader(&directory, first),
        Some("descendant") => descendant(&directory, first),
        Some("exits-on-term") => return exits_on_term_role(&directory),
        Some("prints") => prints(),
        Some("prints-and-leaves") => prints_and_leaves(&directory),
        Some("writes-to") => writes_to(first),
        Some("core-limit") => core_limit(),
        Some("owner-before-handshake") => owner_before_handshake_role(&directory),
        Some("starts-a-stub") => starts_a_stub_role(&directory),
        Some("owner-after-handshake") => owner_after_handshake_role(parent, &directory),
        Some("owner-during-grace") => owner_during_grace_role(parent, &directory),
        Some(_) | None => Err("no such role".to_owned()),
    };
    match played {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

fn sleeps() -> Checked {
    std::thread::sleep(AWHILE);
    Ok(())
}

/// What a leader or a descendant does on SIGTERM.
#[derive(Clone, Copy, PartialEq, Eq)]
enum OnTerm {
    /// Nothing: it ignores it.
    Ignores,
    /// It writes `term-<who>` and goes on.
    Records,
    /// It writes `term-<who>`, goes on until `release` appears, then
    /// writes `released-<who>` and exits.
    WaitsForRelease,
    /// The default: it dies; and as a leader it exits by itself at once.
    Exits,
}

fn on_term(argument: Option<&OsStr>) -> OnTerm {
    match argument.and_then(OsStr::to_str) {
        Some("ignores") => OnTerm::Ignores,
        Some("records") => OnTerm::Records,
        Some("waits-for-release") => OnTerm::WaitsForRelease,
        Some(_) | None => OnTerm::Exits,
    }
}

/// The flag SIGTERM raises; a handler, so SIGTERM does not end the process.
fn term_flag() -> Result<Arc<AtomicBool>, String> {
    let flag = Arc::new(AtomicBool::new(false));
    signal_hook::flag::register(signal_hook::consts::SIGTERM, Arc::clone(&flag))
        .map_err(|error| error.to_string())?;
    Ok(flag)
}

/// Live as `who` with `behaviour` until killed, released or `AWHILE` passed.
fn live(directory: &Path, who: &str, behaviour: OnTerm) -> Checked {
    let flag = match behaviour {
        OnTerm::Exits => None,
        OnTerm::Ignores | OnTerm::Records | OnTerm::WaitsForRelease => Some(term_flag()?),
    };
    publish(directory, who, &std::process::id().to_string())?;
    let bound = Bound::after(Instant::now(), AWHILE);
    let mut told = false;
    while !bound.has_passed(Instant::now()) {
        let termed = flag
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::SeqCst));
        if termed && !told && matches!(behaviour, OnTerm::Records | OnTerm::WaitsForRelease) {
            publish(directory, &format!("term-{who}"), "")?;
            told = true;
        }
        if told && behaviour == OnTerm::WaitsForRelease && directory.join("release").exists() {
            return publish(directory, &format!("released-{who}"), "");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

/// A leader with one descendant in its group, both behaving as `argument`
/// says. With `exits` the leader exits by itself once its descendant runs.
fn leader(directory: &Path, argument: Option<&OsStr>) -> Checked {
    let behaviour = on_term(argument);
    let name = argument.unwrap_or_default().to_str().unwrap_or_default();
    let mut descendant = role_command("descendant", directory, &[name])?
        .spawn()
        .map_err(|error| error.to_string())?;
    published(directory, "descendant")?;
    let lived = match behaviour {
        OnTerm::Exits => publish(directory, "leader", &std::process::id().to_string()),
        OnTerm::Ignores | OnTerm::Records | OnTerm::WaitsForRelease => {
            live(directory, "leader", behaviour)
        }
    };
    // It runs on: this does not wait for it.
    descendant.try_wait().map_err(|error| error.to_string())?;
    lived
}

fn descendant(directory: &Path, argument: Option<&OsStr>) -> Checked {
    live(directory, "descendant", on_term(argument))
}

/// Exit with [`ON_TERM`] on SIGTERM: the exit happens while the stop
/// signals.
fn exits_on_term_role(directory: &Path) -> ExitCode {
    let Ok(flag) = term_flag() else {
        return ExitCode::FAILURE;
    };
    if publish(directory, "leader", &std::process::id().to_string()).is_err() {
        return ExitCode::FAILURE;
    }
    let bound = Bound::after(Instant::now(), AWHILE);
    while !bound.has_passed(Instant::now()) {
        if flag.load(Ordering::SeqCst) {
            return ExitCode::from(ON_TERM);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    ExitCode::SUCCESS
}

fn prints() -> Checked {
    let bytes: Vec<u8> = (0..PRINTED).map(pattern).collect();
    std::io::stdout()
        .lock()
        .write_all(&bytes)
        .map_err(|error| error.to_string())
}

/// Write a line to the descriptor whose number `argument` names.
fn writes_to(argument: Option<&OsStr>) -> Checked {
    let number = argument.and_then(OsStr::to_str).ok_or("no descriptor")?;
    std::fs::OpenOptions::new()
        .write(true)
        .open(format!("/proc/self/fd/{number}"))
        .and_then(|mut file| file.write_all(b"handed\n"))
        .map_err(|error| error.to_string())
}

/// Print this process's core-file size limits, soft and hard.
fn core_limit() -> Checked {
    let limits = std::fs::read_to_string("/proc/self/limits").map_err(|error| error.to_string())?;
    let line = limits
        .lines()
        .find_map(|line| line.strip_prefix("Max core file size"))
        .ok_or("no core limit")?;
    let values: Vec<&str> = line.split_whitespace().take(2).collect();
    std::io::stdout()
        .lock()
        .write_all(values.join(" ").as_bytes())
        .map_err(|error| error.to_string())
}

/// Print a line and exit, leaving a descendant that holds standard output.
fn prints_and_leaves(directory: &Path) -> Checked {
    let mut command = role_command("descendant", directory, &["exits"])?;
    command.stdout(std::process::Stdio::inherit());
    let mut descendant = command.spawn().map_err(|error| error.to_string())?;
    published(directory, "descendant")?;
    descendant.try_wait().map_err(|error| error.to_string())?;
    std::io::stdout()
        .lock()
        .write_all(b"left\n")
        .map_err(|error| error.to_string())
}

/// An owner that starts a stub of this binary as the crate does and dies
/// before it sends the start: a channel on the stub's standard input,
/// never written.
fn owner_before_handshake_role(directory: &Path) -> Checked {
    let (_ours, theirs) = rustix::net::socketpair(
        rustix::net::AddressFamily::UNIX,
        rustix::net::SocketType::SEQPACKET,
        rustix::net::SocketFlags::CLOEXEC,
        None,
    )
    .map_err(|error| error.to_string())?;
    let mut command = std::process::Command::new("/proc/self/exe");
    command
        .arg(oer_tools_os_process::stub::ARGUMENT)
        .arg(this_binary()?)
        .args(["--role", "marks"])
        .arg(directory)
        .stdin(std::process::Stdio::from(theirs))
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let mut stub = command.spawn().map_err(|error| error.to_string())?;
    drop(command);
    publish(directory, "stub", &stub.id().to_string())?;
    std::thread::sleep(AWHILE);
    stub.wait().map_err(|error| error.to_string())?;
    Ok(())
}

/// The parent of a stub whose channel (this process's standard input) was
/// made by another process: it starts the stub on it and waits for it.
fn starts_a_stub_role(directory: &Path) -> Checked {
    let mut command = std::process::Command::new("/proc/self/exe");
    command
        .arg(oer_tools_os_process::stub::ARGUMENT)
        .arg(this_binary()?)
        .args(["--role", "marks"])
        .arg(directory)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let mut stub = command.spawn().map_err(|error| error.to_string())?;
    publish(directory, "stub", &stub.id().to_string())?;
    stub.wait().map_err(|error| error.to_string())?;
    publish(directory, "stub-ended", "")
}

/// An owner that started a leader whose group ignores SIGTERM, with a short
/// grace, and is killed before it waits.
fn owner_after_handshake_role(parent: Parent, directory: &Path) -> Checked {
    let mut program = role_program("leader", directory, &["ignores"])?;
    let child = Child::spawn_with_grace(parent, &mut program, grace::NOTHING_TO_RELEASE)
        .map_err(|error| error.to_string())?;
    published(directory, "leader")?;
    publish(directory, "started", "")?;
    std::thread::sleep(AWHILE);
    drop(child);
    Ok(())
}

/// An owner that stops a group which waits for its release, with a long
/// grace, and is killed during the grace.
fn owner_during_grace_role(parent: Parent, directory: &Path) -> Checked {
    let mut program = role_program("leader", directory, &["waits-for-release"])?;
    let mut child =
        Child::spawn_with_grace(parent, &mut program, LONG).map_err(|error| error.to_string())?;
    published(directory, "leader")?;
    child.stop().map_err(|error| error.to_string())?;
    Ok(())
}
