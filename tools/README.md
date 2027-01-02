# Tools

What knows several roots at once, by domain. The computer's roots before it
know one thing each: [`host-os/`](../host-os/README.md) this computer's system,
[`analysis/`](../analysis/blobray-README.md) binaries,
[`build/`](../build/README.md) how an image is made,
[`board/`](../board/README.md) one plugged board,
[`lab/`](../lab/README.md) a laboratory, and `hil/host/` how a scenario runs
([hil](../hil/README.md)). A domain holds
its libraries and its program; the layout and its rules are
[docs/repository-layout.md](../docs/repository-layout.md), and what this page
says of a tool holds for all of them.

```text
tools/
  fw/         `cargo fw`: build, check and compare an image, write it to a board, run it
  test/       the layer test (names, roots, unsafe boundary), the runner of the
              compile-fail cases, and `cargo passes`: what a pass of the data engine
              costs in instructions
  interop/    `cargo interop`: our roles against hostapd and wpa_supplicant over simulated
              radios of this computer's kernel
  lint/       `cargo lint`: Clippy over the three lists: all code and all tests, all code
              without its tests, an image's code alone
  vendor/     the ROM and library copies, provenance and the PHY archive audit; cli/ is
              `cargo vendor-check`, run/ is `cargo vendor-run` (a vendor's functions run
              against our procedures), blobray/ is `cargo blobray` (Blobray over pinned
              artifacts)
```

A program is one package: `main.rs` and its own modules. Code moves into a
library of its domain when a second program or a library needs it, or when it
knows less than its program does and so lies in an earlier root. A
program called by name (the image linker, which rustc runs) keeps that name
with `[[bin]] name`. The aliases in `.cargo/config.toml` run the programs.

A tool is a small, fast program that does its work; it is not built to
survive a crash of its host. It writes a file plainly, in place: no
write-ahead log, no temporary file renamed over the old one, no sync of a
file or a directory, and no repair of a torn last line. A file lock or a
lease coordinates processes and stays. What a run killed midway leaves, the
next run writes again or refuses with what a person must do. A rename stays
only where a reader must never see a part: a running executable. An existing
durability mechanism in a tool is debt to remove, never a precedent to
repeat.

A tool takes a registry crate as `<name> = { workspace = true }`, with its
own `features` and `optional` beside it; the root manifest's
`[workspace.dependencies]` states the crate once, under "The host tools'
shared dependencies.", as an ordinary requirement of the locked version, or
an exact one with its reason. `espflash` alone is stated by its two tools,
as an ordinary requirement, because the layer test
`the_workspace_has_no_esp_dependencies` keeps `esp*` crates out of the root
manifest; any other version is updated by `cargo update -p <name>` and that
one line of the table, and the lock is committed with it.

## Dependency check

[`deny.toml`](../deny.toml) states what the whole workspace may depend on:
every advisory and yanked version is an error unless ignored with what
removes it, each duplicate version is listed with who asks it, and crates
come from crates.io alone. CI runs it as the `dependencies` job, beside
`host`: what it reads changes outside the repository (a yanked version, a
new advisory), so its failure ends that job red and leaves the lint and
the tests running. Locally:

```sh
cargo install cargo-deny --locked --version 0.22.3 --root <dir>
<dir>/bin/cargo-deny check -D warnings advisories bans sources
```

`-D warnings` turns a stale entry of `deny.toml`'s lists into an error. The
advisory database is fetched into `$CARGO_HOME/advisory-dbs`, the default
`deny.toml` keeps.

## Choose a task

| Task | Entry point |
| --- | --- |
| Analyze a captured binary or vendor library | [Blobray](../analysis/blobray-README.md) |
| Edit or generate the register model | [Register generation](../build/registers/generate/README.md) |
| Build, inspect or run an application image | [`cargo fw`](fw/README.md) |
| Inspect the image artifact format | [Image bundle](../build/image/bundle/README.md) |
| Audit a source-only PHY archive | [PHY archive audit](vendor/cli/PHY_ARCHIVE.md) |
| Fetch pinned vendor inputs | [Pins library](../build/pins/artifacts/README.md), `cargo pins` |
| Share the stand: queue, leases, boards | [Arbiter](../lab/arbiter/README.md), [a board of the stand](../lab/board/STAND.md), `cargo stand --help` |
| Read or change a record of the stand (a claim, a journal event, the status, a router operation) | [Lab records](../lab/records/README.md) |
| Run a HIL scenario | [`cargo hil`](../hil/host/cli/README.md), [scenarios](../hil/README.md) |
| Install Linux fixture software | [Fixture contract](../lab/fixture/README.md) |
| Read the mutants of a pull request | [Mutation testing](#mutation-testing) |

## Mutation testing

`cargo-mutants` 27.1.0 changes one operator, value or body at a time and runs
the package's tests against each change. It runs in CI's `mutants` job
(`.github/workflows/ci.yml`) alone; nobody runs it locally.

On a pull request the job takes the diff against the base and runs
`cargo mutants -p <package> --in-diff` over it for each crate whose `.rs` files
the diff changes and whose manifest says one of two things:

- it is sans-IO, `layer = "sans-io"` in `[package.metadata.open-radio]`
  ([docs/architecture.md](../docs/architecture.md));
- its code is tested on the register journal, `oer-portable-machine-model` among its
  development dependencies: the root, the units' blocks, the drivers, the PHY.

The job reads both from `cargo metadata`, so there is no list to keep. A pull request of
tests alone has no mutant in its diff; a run over code a diff does not touch is started by hand
(`workflow_dispatch` with `mutants-package` and, optionally, `mutants-files`,
globs of its files), and then the host, chip and vendor-run jobs do not run.

It runs in two stages. `.cargo/mutants.toml` makes the first: the library's
tests without the searches over every order of events (`--lib -- --skip
tests::search`: a module's path, so whatever is put into a module named
`search` is skipped) and without the compile-fail cases. A search takes most
of a crate's test time and `cargo mutants` runs the tests for every mutant.
The second stage runs everything (`--no-config --cap-lints=true`), only for what the first
missed or timed out (`--iterate` keeps the mutants already caught). `.cargo/mutants.toml` turns the lints off (`cap_lints`): the
workspace's table denies every warning, and a mutant that only brings one (an
unused value) is tested, not unviable.

A mutant can make a test that collects endless, and the machine's memory is
gone long before the mutant's time is: 4 GiB a process (`ulimit -v`) and one
job bound the run, and an allocation past the limit aborts the test, which
catches the mutant. A mutant's build has 20 minutes (`--build-timeout`), and all the
runs of a job five hours: a move of code puts every moved line into the diff, and a
mutant of the root costs the root's build. A run that the time ended is reported so, with
how many of its mutants were tried. An
allocation failure of the compiler, in an `unviable` log, is a mutant not
tested.

The job's summary gives, for each package, the mutants caught, missed,
unviable and timed out, both stages' exit codes and the wall time, and the
missed ones by file and line; its artifact `mutants` holds the `mutants.out`
of each stage and the diff. A missed mutant fails nothing: the job is a
report, never a gate, and fails only where a run could not be made (an exit
of `cargo mutants` other than 0, 2 for missed or 3 for timed out). An
executor answers each missed mutant in its next pull request of that code: a
test added, the code removed, or equivalent with its reason. The list does
not see an order of events, so it does not replace a crate's search or its
hand-made mutants.

A crate whose slow tests are not in a module named `search` gets its own
line in `.cargo/mutants.toml` when it has such tests; today it is the
engine's (`oer-protocols-ieee80211-core-datapath`) alone. A crate's ordinary
`cargo test` stays within 30 s.
