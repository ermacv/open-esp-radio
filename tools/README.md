# Tools

What runs on the developer's machine, by domain; the analyzer of binaries is a
root of its own, [`analysis/`](../analysis/blobray-README.md), and so are the operations on one
attached board, [`board/`](../board/README.md). A domain holds
its libraries and its program; the layout and its rules are
[docs/repository-layout.md](../docs/repository-layout.md).

```text
tools/
  os/         operating-system bindings: processes, serial ports, durable files
  repository/ what a tool knows of this repository: its checkout and Git, the pinned
              toolchain's programs, the command tree every tool prints
  test/       the layer test (names, unsafe boundary), the compile-fail test support and
              the register journal (journal/): memories behind portable/machine/mmio's hooked
              placement, the record, the device models' contract, the comparison of two runs
  chip/       the chip facts' model, its renders and links, and the chips' profiles and stack policy
  pins/       the vendor pins: artifacts/ reads and fetches them, cli/ is `cargo pins`
  regulatory/ `cargo regdb`: the regulatory domains' data against wireless-regdb, and its render
  registers/  the register model and its generation; cli/ is `cargo registers`
  image/      the image pipeline: bundle format, build, checks, stack analysis, ESP-IDF; cli/ is `cargo fw`,
              linker/ the image linker rustc runs
  lab/        the stand: board/ what it adds to a board (its hub port, power, ladder of
              resets), router/ the lab router and its SSH, leases, fixtures, records/ the
              records the stand's programs exchange and store; cli/ is `cargo stand`,
              fixture/ the Linux fixture contract (a library), fixture-helpers/ the
              Linux helper programs, linux-net/ their provider
  hil/        link/ the host end of the HIL core, harness/ a scenario program's run,
              cli/ is `cargo hil` (scenarios: hil/scenarios/)
  vendor/     the ROM and library copies, lineage, provenance and the PHY archive audit; cli/ is
              `cargo vendor-check`, run/ is `cargo vendor-run` (a vendor's functions run
              against our procedures) over journal-run/ (a function of an image
              run on a bus onto a journal), blobray/ is `cargo blobray` (Blobray over pinned
              artifacts), boot-chain/ the SDK's second stage and partition table
```

A program is one package: `main.rs` and its own modules. Code moves into a
library of its domain only when a second program or a library needs it. A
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
`deny.toml` keeps. Licences are not checked.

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
| Read the mutants of a sans-IO pull request | [Mutation testing](#mutation-testing) |

Host package paths are listed in the [workspace inventory](../docs/repository-layout.md#workspace-packages).

## Mutation testing

`cargo-mutants` 27.1.0 changes one operator, value or body at a time and runs
the package's tests against each change. It runs in CI's `mutants` job
(`.github/workflows/ci.yml`) alone; nobody runs it locally.

On a pull request the job takes the diff against the base and, for each
sans-IO crate whose `.rs` files the diff changes, runs
`cargo mutants -p <package> --in-diff` over it. A crate is sans-IO when its
manifest says so, `layer = "sans-io"` in `[package.metadata.open-radio]`
([docs/architecture.md](../docs/architecture.md)); the job reads the key from
`cargo metadata`, as the layer tests read it from the manifests. The HAL and the hardware crates are not
mutated: their host tests are thin. A pull request of tests alone has no
mutant in its diff; a run over code a diff does not touch is started by hand
(`workflow_dispatch` with `mutants-package` and, optionally, `mutants-files`,
globs of its files), and then the host, chip and vendor-run jobs do not run.

It runs in two stages. `.cargo/mutants.toml` makes the first: the library's
tests without the searches over every order of events (`--lib -- --skip
tests::search`: a module's path, so whatever is put into a module named
`search` is skipped) and without the compile-fail cases. A search takes most
of a crate's test time and `cargo mutants` runs the tests for every mutant.
The second stage runs everything (`--no-config`, the lints still capped),
only for what the first missed or timed out (`--iterate` keeps the mutants
already caught). `.cargo/mutants.toml` turns the lints off (`cap_lints`): the
workspace's table denies every warning, and a mutant that only brings one (an
unused value) is tested, not unviable.

A mutant can make a test that collects endless, and the machine's memory is
gone long before the mutant's time is: 4 GiB a process (`ulimit -v`) and one
job bound the run, and an allocation past the limit aborts the test, which
catches the mutant. A mutant's build has 20 minutes (`--build-timeout`). An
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
