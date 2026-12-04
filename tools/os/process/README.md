# Host process ownership

`oer-tools-os-process` supplies the process lifecycle shared by repository commands and
other host tools. It owns direct commands and their ordinary Unix process-group
descendants. Callers own workload policy, arguments, evidence and resource limits.

Install signal handlers once at the application boundary. SIGINT, SIGTERM and
SIGHUP set cancellation; new work is rejected and existing waits terminate their
owned process group. `check_cancelled` and `sleep` integrate non-process loops.

An owned child (`owned::Child`) leads a process group of its own, and its
parent is ours: a **stub**, the tool's own binary executed by the path of
the running image (`/proc/self/exe`) behind the hidden argument
`stub::ARGUMENT`. The stub starts the program, stays the leader's parent and
holds one end of a `SOCK_SEQPACKET` socket pair whose other end is the
owner's (the messages are listed in `src/stub.rs`). The stub's end reaches it
as its standard input, which `std`'s `Command` puts in place; the child's
standard streams cross the channel with `SCM_RIGHTS`, so nothing runs between `fork` and `exec` in the tool but what
`std` does, and no descriptor is left inheritable there. The stub runs in a
process group of its own (neither the terminal's signals nor a signal to the
tool's group reach it), sets no signal disposition and prints nothing. It
serves only a channel its parent made as the stub's own effective user (the
pair's `SO_PEERCRED`); on any other it starts nothing and answers nothing, so
a binary that runs with more rights than its caller does not become "run
any program with my rights" for whoever starts it with the hidden argument.
This holds where a privilege changes the user identifier (`sudo`, a
set-user-ID file), not where it leaves it (file capabilities).

The stub is started with the program's environment and directory, so what
is meant for the program reaches the tool's own binary first: a variable of
the dynamic loader (`LD_PRELOAD`, `LD_LIBRARY_PATH`) applies to the stub as
well, and a cleared environment is the stub's too. No program of this
repository sets such a variable; one that does would load it into the stub
before its program.

A program is a `Program`, which holds what `std`'s `Command` holds as values
the crate can read: arguments, environment (`env_clear` included),
directory and the three `Stream`s. The child gets its three standard
streams and no other descriptor of the crate's. No code between `fork`
and `exec` can be given to a spawn of this crate, and what
a child is set up with is what the stub is told. The spawn's acceptance point
is the stub's answer "started": before it a refusal with the operating
system's error of the failed step (a program that is not found is
`io::ErrorKind::NotFound`) and no child left running. A stub that another
process kills before it answers is the one exception: the refusal is
`io::ErrorKind::BrokenPipe` ("the process stub ended before it answered the
start"), and the program may have started; the owner never learned its
group's identifier, and the group runs with no owner. A process that
ignores SIGCHLD (a disposition whoever started it set, which `exec` keeps)
starts no child, owned or foreground: the spawn is refused with
`owned::SigchldIgnored`, since the kernel would reap the child at its exit:
a stub could neither read the leader's exit nor keep the group's identifier
while it ends the group, and a foreground child's `terminate` could signal a
pid another process holds by then. What the crate reads is the ignored
disposition (`SigIgn` in `/proc/self/status`); a SIGCHLD handler installed
with `SA_NOCLDWAIT`, which reaps the same way, is not seen. A stub never has
one (`exec` resets a handled signal); a tool that installs one for itself
loses its foreground children's and, under the test owner, its leaders'
exits. After the acceptance point, the child ends by exactly one of three
ends:

- **The answering end**, an explicit call that answers what happened.
  `wait_or_end(deadline)` waits for the child's own exit, woken by the
  stub's channel, and answers an `ending::Outcome`: it exited by itself,
  with its status; the deadline passed and the group was ended (a
  deadline that has already passed, `Deadline::passed()`, ends it now and
  answers as a passed deadline does); the tool
  was cancelled and the group was ended. An exit that happened is the
  outcome: a leader that had exited by itself before the deadline's or the
  cancellation's end found it (however late its owner first looked) is
  answered as exited, and `wait_until` and the captures answer its status
  and its output. `stop()` ends the group now and
  answers an `ending::Ending`: the leader had already exited by itself; the
  group was gone within the grace; the grace passed and the group was
  killed; or the group's members could not be listed when the grace reached
  its bound (`Ending::Unseen`, with the last listing's error, `Unlisted`).
  A listing of `/proc` that fails does not cut the grace short: the leader
  is still watched through its pidfd and the bound is time, so the grace
  runs to its bound unless a later listing sees the group gone, and the
  group is then killed and the leader reaped. Each carries the leader's
  status, and a second stop answers what the first did. The stub does the
  end: SIGTERM, the grace, SIGKILL while the leader is unreaped (`waitid`
  with `WNOWAIT`, so the group's identifier stays the child's), then it
  reaps the leader. `try_wait` observes the same way; after it answers, the
  owner still calls `stop`. An end that cannot be done answers
  `ending::EndFailed`, with the operating system's error and what is known
  to be left; a stub that died first is such an end (`Left::Group`: the
  group may be left running), and nothing is signalled. `EndFailed` keeps
  the leader's status where its exit by itself was read before the end
  failed (`EndFailed::exited`), an exit the stub sent before it died among
  them: the end takes what the channel holds before it asks.
- **The last resort**, the destructor: one write telling the stub "kill",
  and no wait. The stub sends SIGKILL to the group and reaps, the leader's
  exit it sent and the owner never read among the cases: the channel's
  reset that closing over an unread answer causes is reported once, and
  the stub reads the kill after it (the owner reads an exit the stub sent
  past the same reset). When the stub has died, the write finds the channel closed and the destructor does
  nothing else. Nothing reaps a stub after the last resort or after it
  died: it stays a zombie until the tool exits. A tool that lives long
  holds one such zombie against its user's process limit for each child
  it dropped without an answering end and for each end that failed
  without the stub's answer (`EndFailed` of a stub that died first, or of
  a channel that failed); an end the stub answered, a failure among them,
  reaps it. In the lab service that is: a capture through `output` (the
  board's power and OpenOCD commands, the arbiter's notification) whose end
  failed that way or whose output reader could not start, the router's SSH
  `output` whose capture failed that way, and a router SSH stream or
  monitor whose `stop` failed that way before it was dropped; every other
  end of theirs reaps its stub.
- **The owner's death**: the stub reads the end of its channel without
  having been told anything, and ends the group with the spawn's grace.

`wait`, `wait_until`, `wait_with_output_until`, `run`, `capture`, `output`
and `Program::supervised_output` are built on `wait_or_end` and answer a
status or an error: a passed deadline is `owned::DeadlineExceeded`, a
cancellation `Cancelled`, and a failed end the boxed `ending::EndFailed`
(from `wait`, `wait_until` and `run`), which the caller downcasts to read
`EndFailed::exited`. A capture (`wait_with_output_until`, `capture`,
`output`, `supervised_output`) answers a failed end as `CaptureFailed`: the
`EndFailed`, and what each reader had read when it was abandoned
(`StreamRead`: the bytes, and why the reader stopped where its stream had
not ended). An answered exit whose stream was not read to its end is
`OutputCut`: the status, beside both streams' `StreamRead`. A passed
deadline or a cancellation is answered without the output.
`Child::wait_with_output_or_end` answers the wait's own `Outcome` or
`EndFailed` beside what was read of both streams (`Captured`), whatever
the wait answered. A wait that did not answer the child's exit abandons the
readers, which read without waiting what their pipes still hold, in a
bounded number of reads, and answer at once: where those end before the
stream's end (a pipe a privileged holder made larger, a writer that still
runs), `stopped` says so. After an answered exit the readers read the
streams to their ends.

A spawn takes a `Parent`, the proof that the process routes the stub. The
call that routes it is the first of a `main` that spawns:

```rust
fn main() -> oer_tools_os_process::stub::Role<std::process::ExitCode> {
    oer_tools_os_process::route(|parent| tool(parent))
}
```

With the hidden argument the process is the stub and the tool's body never
runs; otherwise the body gets the `Parent`. A test binary has no `main` of
ours: under the `test-support` feature (turned on by other packages under
`[dev-dependencies]`, by no product build) `Parent::test_owner()` gives the
owner itself for its children's parent. The answering end and the last
resort then run in the test's own process (the code that ends a group is
the one the stub runs) and nothing covers the test binary's own death. The
crate's own stub
tests are `tests/stub.rs`, a test with `harness = false` whose `main`
routes the stub first.

A tool B that a tool A starts starts its own children through its own
stub, in groups of their own. When A's end reaches SIGKILL (B's grace
passed, or A dropped B), A is answered `Killed` while B's stubs only then
read their owner's death and begin their children's SIGTERM and grace: B's
children outlive A's answer by up to their own grace and the kill's settle
of a second. The same holds whenever a tool leaves without its
destructors. What reuses a board or a port right after `Ending::Killed`
can meet them. The tools of this repository that nest:

| A | B (A's grace for it) | B's children (their grace) |
|---|---|---|
| `cargo stand lease -- …` | the lease's command, e.g. `cargo hil run` (`RUNS_A_SESSION_ENDER`, 65 s) | `cargo hil`'s Cargo and scenario (`ENDS_A_STAND_SESSION`, 60 s) |
| `cargo hil run` | Cargo running the scenario's harness, one group (`ENDS_A_STAND_SESSION`, 60 s) | the harness's own children: image builds' Cargo, `git` (`NOTHING_TO_RELEASE`, 1 s) |
| `cargo stand lease -- cargo fw …` | Cargo running the image pipeline, one group (`RUNS_A_SESSION_ENDER`, 65 s) | the pipeline's Cargo builds (`NOTHING_TO_RELEASE`, 1 s), their compilers and build scripts in each build's group |

On a terminal, `cargo stand lease` runs its command as a
`foreground::Child` instead, with the same grace: no stub, and its
`terminate` signals the command alone, SIGTERM and after 65 s SIGKILL. The
command's own children in groups of their own are then ended as above
(through their stubs: by the command's answering end within its grace, or
at its SIGKILL by their owner's death); a process the command started in
its own process group without this crate is not signalled at all.

A child's grace is a fact of the program it runs: its spawn names a rung of
`grace`, and its ends take none. The rungs are const items, each made from
the one beneath it with a margin, so a tool's grace is at least that of the
tool it runs: `NOTHING_TO_RELEASE` (1 s, `spawn`'s), `RELEASES_ON_SIGTERM`
(5 s), `ENDS_A_STAND_SESSION` (60 s) and `RUNS_A_SESSION_ENDER` (65 s).

A child that needs the terminal (`foreground::Child`) keeps the tool for
its parent: it stays in the tool's process group, the terminal's foreground
job, reads the terminal, and while it runs Ctrl-C is its own, so SIGINT
cancels nothing in the parent; SIGTERM and SIGHUP still do. Its spawn takes
a `Program`, and a piped stream is closed at the spawn. `terminate`
stops the child alone (SIGTERM, then SIGKILL after the grace its spawn
named) and answers the same `Ending`; what it started is its own to end. No
stub covers the tool's death for it.

Every program a tool of this repository starts in production code is
started by the stub, with these exceptions, each named at its site:

- `exec`, which replaces the process and makes no child: the fixture
  launcher's two (`tools/lab/fixture/src/launcher.rs`: the installed
  launcher, then the helper that keeps the lease) and the pass-through
  compiler of `tools/image/large-values`;
- a program that needs the terminal, a `foreground::Child`: `sudo` running
  the fixture installer (`tools/lab/cli/src/fixture_install.rs`), polled to
  its end without a bound and without reading cancellation;
- a program whose parent is Cargo: the build script of
  `tools/image/large-values` asks the compiler for its sysroot;
- test code: the tests' own commands and `tools/test/ui-cases`, a harness
  only tests reach, whose owner is the test binary;
- the HIL scenarios outside the workspace (`hil/scenarios/wifi-access-point`,
  `sdk-station`, `wifi-load`), which start `ip`, `ping`, `wpa_cli` and
  `sudo` with `std`'s `Command`.

`Program::supervised_output` is a bounded output probe.
Captured stdout and stderr are drained concurrently. Background captures should
set `Child::with_timeout` from the workload duration; waiting later does not
restart that lifetime. `run` preserves the caller's unlimited runtime, with
bounded shutdown.
`exit_code` maps a child's status to the code a wrapper exits with: the
child's own code, or `128 + signal` for one a signal ended.

`cleanup` temporarily permits restoration despite cancellation. Its 30-second
budget is shared by nested cleanup scopes and limits subprocesses started there.
Leaving the scope restores cancellation, including during unwinding. Arbitrary
blocking code inside a closure is not forcibly interrupted.

Two more jobs have their one owner here:

- `lock`: `FileLock`, the one advisory file lock (`flock`), `Shared` or
  `Exclusive`, taken at once (`try_acquire`), blocking (`acquire`) or
  polling cancellably (`wait`, `wait_any`), downgraded from exclusive to
  shared in place (`downgrade`; nothing upgrades), and ended by `release`,
  which answers the unlock's failure; the destructor is the last resort and
  prints nothing. Every acquisition names what moves its directory
  (`Moved`). A lock file on NFS or SMB is refused before the first request
  (`fstatfs`), and a granted lock whose file no longer has its name
  (`fstat`'s link count, `lstat` of the path) is taken again from the path,
  three starts at most, or refused for a file the caller opened. The
  refusals are `LockError`'s. Every advisory file lock of the host tools
  goes through it. The lock asks the names of the file system (a path's
  file, and whether a file still holds its path's name) through a private
  seam: the host's file system is its one line held by no test, and the
  tests pass a model of names whose files are memfds of the test, so the
  locks and their conflicts are the kernel's.
- `proc`: a live process's start time (`start_ticks`) from Linux `/proc`,
  which tells a recycled PID from the process that held it; the crate also
  reads there whether a process other than a leader still runs in its
  group.

The crate requires Linux with `/proc` mounted: the stub is executed as
`/proc/self/exe`, and a group's members are read there. Without `/proc` a
spawn is refused with `io::ErrorKind::NotFound`, the same kind as a program
that is not found.

The implementation supports Unix process groups. Processes that create
another group or session, and processes on a remote SSH host, need their own
lifecycle owner. The tests use real processes, this crate's own test
binaries in roles, to exercise signals, pipe capacity, deadlines and
daemon cleanup. They create no file: a role marks what it does on pipes
the test made, a test waits for a process's end on its pidfd and for a
mark by a blocking read, and no wait has a deadline, so a fault hangs a
test instead of failing it. A role that must be ended parks until a
signal ends it; one the test process started itself is also killed when
the thread that started it ends (`PR_SET_PDEATHSIG`), so a test that fails
leaves none, while a descendant a role leaves, whose end the test checks,
may be left by a failed test. No test measures time: a grace that must
pass is spent at once, one that must not is long, and the owner's own
polls and settles while it ends a group are the code under test. One
answer rests on them: a group whose every listing fails, with a grace
spent at once, is answered `Unseen` only where the leader's exit is seen
within the 1 s settle after the kill, and `Killed` on a host too loaded
for that.

```console
cargo test -p oer-tools-os-process
```
