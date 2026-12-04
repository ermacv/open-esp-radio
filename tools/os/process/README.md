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

A program is a `Program`, which holds what `std`'s `Command` holds as values
the crate can read: arguments, environment (`env_clear` included),
directory and the three `Stream`s. The child gets its three standard
streams and no other descriptor of the crate's. No code between `fork`
and `exec` can be given to a spawn of this crate, and what
a child is set up with is what the stub is told. The spawn's acceptance point
is the stub's answer "started": before it a refusal with the operating
system's error of the failed step (a program that is not found is
`io::ErrorKind::NotFound`) and no child left running. After it, the child
ends by exactly one of three ends:

- **The answering end**, an explicit call that answers what happened.
  `wait_or_end(deadline)` waits for the child's own exit, woken by the
  stub's channel, and answers an `ending::Outcome`: it exited by itself,
  with its status; the deadline passed and the group was ended; the tool
  was cancelled and the group was ended. `stop()` ends the group now and
  answers an `ending::Ending`: the leader had already exited by itself; the
  group was gone within the grace; or the grace passed and the group was
  killed. Each carries the leader's status, and a second stop answers what
  the first did. The stub does the end: SIGTERM, the grace, SIGKILL while
  the leader is unreaped (`waitid` with `WNOWAIT`, so the group's identifier
  stays the child's), then it reaps the leader. `try_wait` observes the
  same way; after it answers, the owner still calls `stop`. An end that
  cannot be done answers `ending::EndFailed`, with the operating system's
  error and what is known to be left; a stub that died first is such an
  end (`Left::Group`: the group may be left running), and nothing is
  signalled.
- **The last resort**, the destructor: one write telling the stub "kill",
  and no wait. The stub sends SIGKILL to the group and reaps. When the stub
  has died, the write finds the channel closed and the destructor does
  nothing else. Nothing reaps a stub after the last resort or after it
  died: it stays a zombie until the tool exits.
- **The owner's death**: the stub reads the end of its channel without
  having been told anything, and ends the group with the spawn's grace.

`wait`, `wait_until`, `wait_with_output_until`, `run`, `capture`, `output`
and `Program::supervised_output` are built on `wait_or_end` and answer a
status or an error.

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
  goes through it.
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
lifecycle owner. Integration tests use real processes to exercise signals,
pipe capacity, deadlines and daemon cleanup.

```console
cargo test -p oer-tools-os-process
```
