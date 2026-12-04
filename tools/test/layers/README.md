# Layer tests

`oer-tools-test-layers` checks the structure rules of
[architecture](../../../docs/architecture.md) and
[repository layout](../../../docs/repository-layout.md) from the workspace
manifests and sources: package names, the unsafe boundary, the sans-IO lint
catalogue, layer roles and their dependencies, protocol isolation, the HAL's
atoms and the hermeticity of test code. Every rule has synthetic cases beside
it. Dependency rules read normal dependencies, including optional,
target-specific, aliased and inherited entries; development dependencies are
outside them but for `tempfile` ([Hermetic tests](#hermetic-tests)), and build
dependencies count only where a rule says so.

## Roles

`tests/layers.rs` lists the role of every package under `chips/`,
`protocols/hil/` and `hil/` (but `hil/probes/`) and of any `hil` leaf (`ROLES`); a
listed role whose package does not exist yet waits in `AWAITED_ROLES`. Other
packages follow their root: protocol leaves (`wire`, `cipher`, `port`,
`model`, `runtime`, otherwise a core; `instrumentation` is an
`ObservationContract`), `protocols/{radio,network}` shared vocabulary,
`portable/{mmio,riscv}` hardware access, `portable/embassy/*` adapters,
other `portable/` support, firmware images and tools.

| Role | Packages | Direct normal dependencies allowed |
| --- | --- | --- |
| `Facts` | `espressif/{facts,efuse}`, `esp32s31/knowledge` | facts, portable, shared vocabulary, wire |
| `Pac` | `esp32s31/pac` | facts, portable, hardware access |
| `Hal` | `esp32s31/hal` | PAC, facts, platform contracts, family hardware drivers (their register ports), portable, hardware access |
| `HardwareDriver` | `espressif/{analog,boot,coex,modem-clock,usb-serial-jtag,watchdog}`, `esp32s31/{boot,crypto,phy}` | HAL, hardware drivers, platform contracts, facts, observation contracts, portable, shared vocabulary, wire, port, cipher |
| `ChipAdapter` | `esp32s31/radio/ieee80211/port` | as a hardware driver, and chip adapters |
| `CoreSidePolicy` | `espressif/ieee80211-policy` | wire, port, cipher, cores, facts, observation contracts, portable, shared vocabulary |
| `PlatformContract` | `espressif/{interrupt-table,platform-port,platform-layout}` | platform contracts, facts, portable, hardware access |
| `Platform` | `espressif/{executor,platform-bootstrap,platform-runtime}`, `esp32s31/{board,layout}` | platform, platform contracts, family hardware drivers, facts, shared vocabulary, portable, hardware access |
| `Composition` | `esp32s31/platform/runtime` | every chip role but PAC and composition, every protocol role, portable, Embassy adapters, hardware access; no HIL |
| `ObservationContract` | `protocols/*/instrumentation` | observation contracts, facts, shared vocabulary, portable, wire, port |
| `HilProtocol` | `protocols/hil/protocol` | portable |
| `HilAgent` | `protocols/hil/agent` | HIL protocol, portable |
| `HilBinding` | `hil/services/{aes,radio-pair,timer-facts}`: the AES service's dictionary and handler over the crypto engine contract, and the pair probes' and the timer probe's dictionaries | HIL protocol and agent, observation contracts, shared vocabulary, wire, port, runtime, portable without `portable/clock` and `portable/time-virtual` (the values of `portable/time`, not its ports) |
| `HilImage` | `hil/images/*` | the application entry (each depends on it), the HIL agent on the entry, HIL bindings, agent and protocol, portable, Embassy adapters |

Roles outside this table keep their own rules. The backend rule holds for
facts, PAC, HAL, drivers, adapters, platform, platform contracts, observation
contracts and protocol models: no normal path, direct or transitive, reaches a
protocol core, runtime or core-side policy. Only `Composition` assembles
runtimes with backends.

`portable/settle`, the one busy-wait a driver may make, is hardware code's: the
chip's HAL, drivers and radio crates, the family's drivers and radio crates, the probes and
`portable/time-virtual` may depend on it, and no other package does, a
protocol package among them.

`a_package_that_must_not_wait_takes_neither_the_clock_nor_the_settle`: no
package for which `must_not_wait` holds (below) has a normal or build
dependency on `oer-portable-clock`, the monotonic clock and timer ports, or
on `oer-portable-settle`; it takes time as values from `oer-portable-time`.
The strict codecs may take those values and nothing else beyond their lists,
and the IEEE 802.11 wire reaches the ports of time by no path.

## Deviation lists

An edge, inclusion or HAL file that the tree still has against a rule is
listed with the change that removes it. A new entry and an entry whose edge
is gone both fail, so every list only shrinks:

- `OUTSIDE_THE_ROLES`: direct edges against the role table;
- `NO_EDGE_ON_AN_IMAGE_OR_PROGRAM`, `FAMILY_BELOW_THE_CHIPS`,
  `PORTABLE_BELOW_THE_PROTOCOLS`: edges onto images and programs, from the
  family onto a chip, from portable support onto a protocol or chip;
- `FIRMWARE_SOURCES_INCLUDED`: `#[path]` inclusions of `firmware/` sources
  from any other root;
- `HAL_SEQUENCES`: HAL files that wait;
- `WAITING_DEVIATIONS`: files of a protocol package that must not wait and
  still does;
- `HAL_DECISIONS`: HAL files and directories that decide, by production
  lines;
- `TRAIT_OBJECTS`: files of library code that hold `dyn`, product code
  with the change that removes it, code no image reaches with why it stays;
- `BOOL_TRAIT_METHODS`: trait methods of `protocols/` and `chips/` that
  answer a bare `bool`, each a predicate of one fact or a decision with its
  package.
- the rules' lists, each counted by file (or by variant) over production
  code, each entry with what removes it, which a package that removes one
  corrects (`t8c_print`, ignored, prints them from the tree):
  - `CLAIMS`: places claimed at run time in the entry
    (`try_take`, `try_init`, `try_uninit`, an option's `take()` answered by
    a refusal);
  - `ERROR_STATES`: error types with a variant that names the caller's
    state (`Already…`, `Not…` of a state, `Running`, `Stopped`, `Closed`,
    `Open`, `Active`);
  - `STATUS_FAILURES`: statuses (`…Step`, `…Phase`, `…State`, `…Progress`,
    `…Poll`, `…Collected`, `…Selection`) with a failure among their
    variants;
  - `DROPPED_RESULTS`: a statement `.ok();`, an `unwrap_or_default()`, an
    `unwrap_or_else(|_| …)`;
  - `NAMED_DISCARDS`: a value bound to one name that begins with `_`
    (`let _name = …;`), unless its initializer ends in `?`. An entry is a
    file and a name with their count, so a rename is a new entry. A binding
    that is correct says what it holds;
  - `KEPT_OUT`: `ManuallyDrop`, `mem::forget`, `Box::leak`, and names
    `Poison…`, `Quarantin…`, `ResetRequired…`, `Unfinished…`;
  - `COMPATIBILITY`: `#[serde(default)]`, `#[serde(alias)]`,
    `#[deprecated]`, a renamed re-export `pub use … as …`;
  - `RAW_REGISTERS`: calls of the PAC's raw conversions outside the PAC
    (`from_bits`, `.bits()`) in the HAL, the radio crates and the platform.
    An accessor of a register or field the model names `WORD_…_OPAQUE` or
    `BITS_…_OPAQUE` is a typed one, not counted: the model lists its opaque
    names itself;
  - `RAW_BYTES`: byte conversions (`from_le_bytes`, `from_be_bytes`,
    `to_le_bytes`, `to_be_bytes`) and indexing of bytes by name in the
    protocol packages, the `wire` crates among them. A lifetime of such a
    name (`&'frame [u8]`) is a type, not an index, and is skipped. It misses
    an index of a slice of bytes named otherwise.

- A state is a sum (`CLAUDE.md`). Clippy's `struct_excessive_bools` and
  `fn_params_excessive_bools` are errors in the whole workspace, at the
  root's `max-struct-bools = 1` and `max-fn-params-bools = 0`; the tools
  (`tools/`) read `tools/clippy.toml`, whose thresholds never fire (255).
  The packages outside the Wi-Fi path not yet clean, by the list
  `DEFERRED_BOOL_LINTS`, each with its two counts (a record) and what
  cleans it, expect the lints at their crate root with that step as the
  reason; the list only shrinks, each package emptied by the step of the
  plan that writes its code last.
  The PAC alone, whose generated setters take a bit's value as a `bool`,
  expects `fn_params_excessive_bools` at its crate root for good; no other
  package has a `bool` parameter. `SILENCED` counts each expectation.
  The Wi-Fi path (`protocols/ieee80211`, every path holding
  `radio/ieee80211`, `oer` and the entries) is never deferred
  (`every_deferred_package_is_a_package_outside_the_wifi_path_and_the_tools`).
  `every_clippy_config_holds_the_rules_thresholds` holds the configuration
  every package reads to its kind, and
  `no_source_allows_or_expects_a_bool_lint` refuses any `allow` of the two,
  and any `expect` but those crate-root ones
  (`may_expect_a_bool_lint`), in production and in tests. Over the protocols, the
  Wi-Fi radio crates, the applications' entries and `oer`, lists that only
  shrink keep what no lint sees:
  - `HIDDEN_FLAGS`: an enum variant's fields, or a struct's, whose types
    mention `bool` without being it (`Option<bool>`, `Cell<bool>`,
    `[bool; N]`, a tuple), two or more, by `file::Struct` or
    `file::Enum::Variant` with their number;
  - `HIDDEN_BOOL_PARAMETERS`: a parameter whose type mentions `bool`
    without being it, by `file::function` with their number;
  - `OPTION_SLOTS`: an `Option` field its own crate takes, replaces,
    inserts into, assigns or borrows `&mut` (`file::Struct.field`, the
    field found by its name in the crate).

- `EXTERNAL_ASYNC_CRATES`: empty.

## IEEE 802.11 foreign dependencies

`ieee80211_protocol_packages_take_no_trace_serialization_or_hil` rejects a
direct normal edge from any package under `protocols/ieee80211/` to
`oer-portable-trace`, `serde`, `postcard`, `postcard-schema` or an `oer-hil-*`
package, resolving `package =` and including optional and target-specific
entries. Development and build edges are outside the rule. Protocol owners
report to a caller-lent `oer-portable-events` sink instead.

## External async crates

`external_embassy_crates_follow_the_role_table` checks direct normal edges
by package name, resolving `package =` and workspace inheritance and
including optional and target-specific entries. Development and build edges
are outside this rule; it does not inspect third-party dependency closures.

| Package | Allowed home or role |
| --- | --- |
| `embassy-futures` | All except wire, cipher, core, core-side policy, facts, PAC and HAL |
| `embassy-sync` | None |
| `embassy-time` | `portable/embassy/time`, `oer` (the executors' clock) |
| `embassy-time-driver` | `chips/family/platform/executor` |
| `trouble-host` | `portable/embassy/trouble`, `firmware/*` |
| `bt-hci` | None |

`protocols_never_use_the_bt_hci_async_controller` scans Rust tokens in all
protocol sources, including tests, for `bt_hci::controller` paths and grouped
imports. Comments and strings do not count. This is a lexical check, not Rust
name resolution.

## Declared dependencies

`tests/declared_dependencies.rs` reads each package under `tools/` and fails
on a dependency its sources of that kind never name: a normal one by the
production modules of the library and the binaries (items under `cfg(test)`
and `cfg(all(test, ...))`, and the files they load, are test code), a
development one by `tests/`, `benches/`, `examples/` or the test code of
`src/`, a build one by the build script. A crate is named by its library
name (`LIBRARY_NAMES` holds the registry packages whose library is not
their name with `-` as `_`) or a renamed dependency by its new name, at the
start of a path, after `use` or in `extern crate`, attributes included;
comments and strings name nothing. No entry is excepted. The scan is
lexical: a local module that shares a crate's name hides the crate, and
`include!` is not followed.

## Hermetic tests

`tests/hermetic_tests.rs` holds the test code of every package under
`tools/` and `hil/`, the workspace's members and the packages it excludes,
to `CLAUDE.md` **Tests** by a lexical scan. Test code is every target under
`tests/` and `benches/` (and `[[test]]`, `[[bench]]` paths), every module
declared under `cfg(test)` or `cfg(all(test, …))` and what it reaches, and
every item under such a `cfg` or under `#[test]` in a production module. A
module under `cfg(any(test, …))` is production code: it is built in
production under the other configuration. Its marks, counted by file:

| Kind | Marks in test code | It misses |
| --- | --- | --- |
| A file the test creates | `tempfile`, `TempDir`, `NamedTempFile`, `CARGO_TARGET_TMPDIR`, `OpenOptions`; `fs::write`, `fs::create_dir`, `fs::create_dir_all`, `fs::copy`, `fs::rename`, `fs::remove_file`, `fs::remove_dir`, `fs::remove_dir_all`, `fs::set_permissions`, `fs::symlink`, `fs::hard_link`, `File::create`, `File::create_new` | A file production code creates for the test that calls it; a function imported by its bare name (`use std::fs::write` is seen at the `use`, `use std::fs::{write}` is not); a path a test only reads (the checkout's committed files) |
| Process-wide state | `set_var`, `remove_var`, `set_current_dir`; a `static` that is `mut`, a lock, a cell, a lazy or an atomic | State production code keeps (a `OnceLock` of the code under test); a child's inherited environment; signal dispositions, the umask and limits |
| Real time | `thread::sleep`, `Instant::now`, `SystemTime::now`, `recv_timeout`, `park_timeout`, `wait_timeout`, `wait_timeout_while` | Real time inside the code under test that a test hands a short `Duration` and expects to expire: the scan sees only a `Duration` argument |
| An external program | `Command::new`, `Program::new`, but where the arguments name the own binary (`env!("CARGO_BIN_EXE_…")`, `current_exe`, `/proc/self/exe`) or the pinned toolchain (`env!("CARGO")`, a `…toolchain…` path); `clap::Command` starts nothing | A program production code starts; the own binary or a toolchain program reached through a variable or a helper is a mark, listed with why it stays |
| The network | `TcpListener`, `TcpStream`, `UdpSocket`, `UnixListener::bind`, `UnixStream::connect`, `UnixDatagram::bind` | The network a called program or production code reaches (a `cargo` without `--offline`); a host name in a string |
| A path for tests in production | `#[cfg(test)]` or `cfg(all(test, …))` on an item that is not a module, `cfg(not(test))` anywhere, `cfg!(test)` | `cfg_attr(test, …)` (the crate root's one lint line); a path chosen by an environment variable read for tests' sake |

`EXCEPTIONS` lists every site the tree still has, by file, mark and count,
with the group of work that removes it or why it stays (the vendor UDP
receiver's link test). A new site, a higher or lower count and an entry
whose site is gone all fail, so the list only shrinks.
`TEMPFILE_DEV_DEPENDENCIES` lists every package under the two roots with
`tempfile` among its development dependencies, a target's included, each
with its step; a production dependency on `tempfile` is a thin line and is
not taken. A module the scan cannot read fails the test.

A refusal that depends on the runner's identity (a `chmod` root ignores) and
an order between tests (a descriptor a fork inherits, a file two tests
share) have no lexical mark. They are held by runs: every test binary as
root and as an unprivileged user (`setpriv --reuid=65534 --regid=65534
--clear-groups`), twice, at the default `--test-threads` and at 1, in the
executor's checks of each change to a test. CI's `host` job runs the tests
once, unprivileged (the runner's user), at the default thread count.

## Terminal-site registry

[`terminal-sites.toml`](terminal-sites.toml) records source sites with their
fault classes and reset owner. `tests/terminal_sites.rs` compares exact sets:
an added site, a missing record, a deleted site and a stale record all fail.
Negative fixtures change calls, remove files, add retained variants, reject
duplicate keys and exercise callback references, aliases and macro bodies.
A regression fixture shifts a site's line and column without changing its key.
The registry is an inventory, not permission to add a panic or reset path.

Each `[sites]` key is `path:item:kind:source-name:ordinal`. `item` is the
enclosing AST path from `crate`, including out-of-line and inline modules,
named items and methods. Inherent implementations use `impl Type`; trait
implementations use `impl Trait for Type`, with type/trait tokens normalized
independently of source whitespace. Named macro definitions use their name;
unnamed macro invocations belong to the enclosing module or named item.
Literal `include!` files inherit the including module's path.
The 1-based `ordinal` counts only sites with the same item, kind and source
name, in AST/token visitation order. Every key includes it, including unique
sites, so appending a repeat preserves existing keys. Inserting or reordering
identical sites requires reviewing their classifications.

For example, `hil/probes/esp32s31-boot-smoke/src/main.rs:crate::run:panic-macro:panic:1`
names the first `panic!` in `run`. Unregistered-site diagnostics show the
current `path:line:column` (1-based) for navigation. Stale keys identify sites
which no longer exist and have no current coordinates.
Each value has `owner` (the owning package's repository path)
and nonempty `classes` (the spellings in the architecture's
[fatal/reset contract](../../../docs/architecture.md#fatal-decisions-and-reset)).
A shared dispatch mechanism can accept several classes. An entry containing
`hardware-impossible` references a bounded `HW_PANIC_SOURCE:` statement in
`[proofs]`; the checker validates the reference, not the hardware
proposition. Every proof is cited in source as `HW_PANIC_SOURCE: <name>` and
every citation names a proof, in both directions, so a search for the marker
lists each hardware-level reset or panic. The
InvalidHart proof is conditional on the stated rev0 model, correct CSR
observation and intact code/data. It proves no radio event ordering.

Reset owners are admitted explicitly: HAL, chip composition, staged runtime,
staged bootstrap, executor, the application entry (`oer`, on the
image's behalf) and the image containing the site. An ordinary driver
or sans-IO source cannot gain an owner merely by adding a registry entry.

The scan starts at library/binary roots below `chips/`, `firmware/`,
`portable/` and `protocols/`, follows out-of-line/inline modules, `#[path]`
and literal `include!` files, and considers target/feature alternatives
together. It skips `cfg(test)`, `cfg(all(test, ...))` and `#[test]` items,
const/static initializers and inline const blocks; `test-support` counts as
production. Generated PAC code and computed/generated includes are outside
the source inventory. It does not execute build scripts.

Site kinds cover:

- `terminal-entry`: synchronous functions/methods returning `!`, including
  image roots and terminal waits; a nonreturning root is not itself a fault.
- `terminal-reference`: references to fatal/reset APIs and named PHY
  reporters, including generic callback values and simple import aliases;
  qualified `fatal::reset`, fault reporters and panic dispatch are included.
- `reset-method`: every image `.reset()` call, including executor failure
  reporters. `[nonterminal]` can contain reviewed parser/frame
  resets which return normally; these use the same stable key format, each
  needs a reason and must still exist.
- `reset-trigger`: HAL system-reset requests and the typed PAC reset strobe
  used by HAL and the isolated facts image.
- `retained-reason`, `retained-code`, `retained-slot`: runtime, PHY
  and HIL reason catalogues, numeric decoder arms (including
  payload subcodes), retained slots and the facts image's `.noinit` slot.
- `terminal-binding`, `panic-handler`: image entry, exception and PHY
  reporter bindings, plus panic handlers in source and macro definitions.
- `panic-macro`, `panic-method`: explicit panic/assertion macros and image
  `unwrap`/`expect` candidates; runtime/bootstrap macro templates also count.

This is a conservative syntax inventory, not Rust name/type resolution or
macro expansion. It scans macro bodies but does not multiply them by their
expansions. Glob imports, arbitrary function-pointer dataflow, implicit
bounds/overflow/division panics, transitive panicking methods and linker/ROM
abort paths require review and the separate image analysis. The registry
does not prove that a site is reachable, that a record commits or survives
a reset, or that its observations justify impossibility. Formatting and
line shifts preserve keys; file moves, enclosing-item changes and changes
to the site itself require reviewed registry updates. Do not
regenerate classifications without checking their cause and owner.

## Scans of production code

Each scan reads the production modules of its packages from their crate
roots, as the HAL scan below does, and compares what it finds with its list:

- `protocol_cores_never_wait_outside_their_tests`: the identifiers `async`,
  `Future`, `Poll`, `Waker` and `Context` in every package under
  `protocols/` whose leaf is not `runtime`, `port`, `model` or `agent`, not
  under `testing/` and not `protocols/radio/port` (`must_not_wait`): the set
  is computed, so a new core is covered when it appears;
  `WAITING_DEVIATIONS` lists the files that still wait.
- `hal_code_that_decides_is_listed_and_only_shrinks`: the production lines
  of each `HAL_DECISIONS` entry, a file or a directory whose production files
  count together; under `radio/ieee80211/dma/` every production file is an
  entry of its own, so no new file joins there.
- `library_code_holds_no_trait_object`: the keyword `dyn` in every package
  under `portable/`, `protocols/`, `chips/`, `hil/images`, `hil/services`
  and in `oer` and `hil/agent`, build scripts aside (`TRAIT_OBJECTS`).
- `contracts_answer_no_bare_yes_or_no`: each method of a `trait` in
  `protocols/` and `chips/` whose return type is `bool`
  (`BOOL_TRAIT_METHODS`). A `Result<bool, _>`, a free function and an
  `impl` are not taken.

## HAL atoms

`hal_production_code_gains_no_waits_or_sequences` scans the production
modules of `oer-chips-esp32s31-hal` from its crate root and counts, per file, the
identifiers `async`, `await`, `Poll`, `Waker`, `poll_fn`, `loop`,
`spin_loop`, `Instant`, `BootWait` and any identifier containing
`deadline`. Each file with markers is listed with its exact count:
`HAL_SEQUENCES` with the module change that removes it
(`HAL_SEQUENCE_REMOVAL`), or `HAL_MARKERS_IN_ATOMS` with what a review found
each marker to be (a terminal halt, a register named for a deadline, a clock
reading, a re-exported driver type). A new file, a higher count, a lower
count and a stale entry all fail.

The scan is lexical and proves no absence of sequences:

- it skips items under `cfg(test)` and `cfg(all(test, ...))` only;
  `test-support` code counts as production;
- it follows `mod` declarations, including `#[path]`, but not `include!` or
  code a build script generates;
- `while` is not a marker, because const functions iterate with it, so a
  polling `while` without a deadline or time type is not found;
- a sequence of writes without a marker is not found, so a fixed vendor
  series and a series that branches on a read value look alike;
- reference counts, membership and first/last-client policy carry no marker.

The rule therefore stops new waiting code in the HAL; which code is an atom
remains a review question ([architecture](../../../docs/architecture.md#layers)).
