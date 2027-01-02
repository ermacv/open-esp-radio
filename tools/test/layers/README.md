# Layer tests

`oer-tools-test-layers` checks the structure rules of
[architecture](../../../docs/architecture.md) and
[repository layout](../../../docs/repository-layout.md) from the workspace
manifests and sources: package names, the unsafe boundary, the sans-IO lint
catalogue, layer roles and their dependencies, protocol isolation, and the
root's atoms. Every rule has synthetic cases beside it. A rule whose cases
are trees of files reads through the tree its caller passes, an
`oer-host-os-files` `FileSystem`: the checkout through `Host`, a synthetic
tree through `Memory`, so no case writes a file. Dependency rules read
normal dependencies, including optional, target-specific, aliased and
inherited entries; development dependencies are outside them, and build
dependencies count only where a rule says so.

The committed S31 register model is a subject too: it loads, its policy
loads over it and it renders (`esp32s31_register_model`).

## Roles

A folder is what its code knows, so a package's role follows from its path
(`role`) and is written nowhere else. A path no rule knows has no
role, and `every_package_has_the_role_its_path_says` fails on it. A protocol's leaf says its part (`wire`,
`cipher`, `model`, `runtime`, under `testing/` `conformance` and `radios`, otherwise a core; `contracts/*` a contract, but
for `contracts/lower-mac`, whose role `port` a backend fulfils). A contract holds what one
side installs and the other programs, apart from the codecs and the cores: it takes
`portable/` and no core. Two carry more, whose values they carry: the lower MAC's the
codecs, the security contract, the radio's contracts and the regulatory tables, and the
network's Ethernet contract its two codecs.

| Role | Its path | Direct normal dependencies allowed |
| --- | --- | --- |
| `UnitOrder` | `ip/<vendor>/<unit>/access-order` and `receive-order` | portable |
| `Unit` | `ip/<vendor>/<unit>/block` | portable, hardware access, unit orders. A unit whose type says `space = "byte-registers"` lies beside the SoC: its packages take `portable/` above the unsafe boundary and themselves alone, and the PAC does not take them |
| `UnitDriver` | `ip/<vendor>/<unit>/driver` | portable, hardware access, units; no chip |
| `Facts` | a family's `registers/*`, `starts`, `stage-two` and `memory-map`, a chip's `layout` and `knowledge` | facts, portable, shared vocabulary, wire |
| `Pac` | a chip's `pac` | units, facts, portable, hardware access |
| `ChipBlock` | a chip's `ip/<block>/block` | PAC, facts, portable, hardware access |
| `ChipPlatform` | a chip's `platform` | PAC, units, blocks, facts, platform contracts, portable, hardware access |
| `Root` | a chip's `root` | PAC, a chip's platform, units, blocks, facts, platform contracts, family hardware drivers (their register ports), portable, hardware access, test support (under its `test-support` feature only) |
| `IpDriver` | a chip's `drivers/*` | blocks, units, facts, family hardware drivers, portable, hardware access; no root |
| `HardwareDriver` | a family's `boot`, `drivers/*`, the rest of `radio/**`; a chip's `drivers/radio/clocks` and `drivers/radio/phy` | root, blocks, units, their orders and their drivers, hardware drivers, platform contracts, facts, observation contracts, portable, shared vocabulary, wire, port, cipher, contracts |
| `ChipAdapter` | the rest of a chip's `drivers/radio/**` | as a hardware driver, units, their orders and their drivers, and chip adapters |
| `ChipOperation` | a chip's `sleep` | root, a chip's drivers on blocks, blocks, units and their orders, family hardware drivers, facts, portable, hardware access; no PAC, no radio's driver, no protocol, no platform. A composition, an application's start and an image stand on it, and no radio |
| `CoreSidePolicy` | a family's `radio/<protocol>/policy` | wire, port, cipher, contracts, cores, facts, observation contracts, portable, shared vocabulary |
| `PlatformContract` | a family's `contracts/*` and `interrupt-table` | platform contracts, facts, portable, hardware access |
| `Platform` | a family's `platform/*`, a chip's `board` | platform, platform contracts, family hardware drivers, unit orders, facts, shared vocabulary, portable, hardware access |
| `Composition` | a chip's `composition` | every chip role but PAC, blocks and composition, its operations among them, units' drivers and orders, every protocol role, portable, Embassy adapters, hardware access; no HIL |
| `Application` | `oer`, and a chip's `entry` | as a composition, compositions and entries |
| `ObservationContract` | none today | observation contracts, facts, shared vocabulary, portable, wire, port |
| `HostLink` | `protocols/host-link/*` | portable |
| `HilProtocol` | `protocols/hil/protocol` | host link, portable |
| `HilAgent` | `protocols/hil/agent` | host link, HIL protocol, portable |
| `HilChipAgent` | `hil/agent`, a chip's HIL agent | the composition, the platform and its contracts, host link, HIL agent and protocol, portable, the instructions; the profile service; the chip's composition of its Wi-Fi and the link service, for the record of a radio's own stops |
| `HilBinding` | `hil/services/*` | host link, HIL protocol and agent, observation contracts, shared vocabulary, wire, port, runtime, portable without the contracts a wait stands behind (`portable/time/contracts/*`, `portable/bus/contracts/*`) |
| `HilLibrary` | `hil/echo` | `oer`, HIL bindings, the plan, portable, Embassy adapters. It names no chip |
| `HilPlan` | `hil/plan` | `protocols/network/*`, portable. The HIL library and the tools read it, no image |
| `HilImage` | `hil/images/*` | `oer` (each depends on it), the chip's HIL agent, the images' library, HIL bindings, host link, agent and protocol, portable, Embassy adapters; `<image>-two-harts`, `<image>-small` and `<image>-he` the library of `<image>`, whose other forms they are |
| `Image` | `hil/probes/*`, `examples/*`, a chip's `bootstrap` | its own rules; a probe over an image takes that image's library, and beside `oer` whatever it needs |
| `TestSupport` | a `model` of `portable/` | portable, hardware access, the tests' time |
| `Tool` | the computer's roots, `hil/host/*`, `hil/scenarios/*` | its own rules |

## Roots and folders

What knows less is used by what knows more, never the reverse:

- `a_package_uses_its_own_root_and_those_before_it`: the order is `ROOTS`,
  the chip's roots first, so no code of a chip uses the computer's; that of
  `hil/`, which stands late, is held by its roles
  (`no_product_package_reaches_a_host_tool`);
- `no_folders_of_one_level_use_one_another_in_a_circle`: at every level.
  Cargo refuses a circle of packages and sees none of folders;
- `the_computers_system_takes_portable_alone` and
  `the_analyzer_takes_only_the_analyzer_and_portable`, by every edge;
  `a_board_needs_no_laboratory` and
  `what_an_image_is_made_with_stands_below_every_program` too, the second
  with the two edges of one test into a chip's code;
- `a_package_s_tests_keep_the_order_of_the_roots`: a test that joins two
  packages lies with the one that knows more. The runner of compile-fail
  cases, which knows no package, is taken by every root's tests;
- `a_chip_s_bootstrap_is_the_package_the_image_s_maker_names`: the maker
  names it by the chip's id alone.

A recipe (`[build-dependencies]`) is a relation of its own: it runs on the
computer while a crate of the chip is built, and
`a_recipe_names_what_an_image_is_made_with_and_opens_nothing_outside` judges
it.

Roles outside this table keep their own rules. The backend rule holds for
facts, PAC, root, drivers, adapters, platform, platform contracts, observation
contracts and protocol models: no normal path, direct or transitive, reaches a
protocol core, runtime or core-side policy. Only `Composition` assembles
runtimes with backends.

`portable/time/contracts/settle`, the one busy-wait a driver may make, is hardware code's: a
unit's block and driver, a chip's root, blocks, drivers and models, the family's `boot`, drivers and radio
crates, the probes and `portable/time/model` may depend on it, and so may a host
tool (role `Tool`), which lends a settle counter to the hardware code it runs on
the host (`tools/vendor/run`) and reaches no image; no other package does, a
protocol package among them.

`a_package_that_must_not_wait_takes_neither_the_clock_nor_the_settle`: no
package for which `must_not_wait` holds (below) has a normal or build
dependency on a contract of `portable/time` or `portable/bus` (the monotonic
clock with its timers, the settle, a command port), behind which a wait
stands; it takes time as values from `oer-portable-time-values`.
The strict codecs may take those values and nothing else beyond their lists,
and the IEEE 802.11 wire reaches the ports of time by no path.

## Test support

`TestSupport` is the role of a host library that a product package builds
only for tests: the register journal's record, memories and comparison
(`portable/machine/model`). `test_support_is_reached_only_by_tests` reads every
member's manifest:

- only the models of units and blocks (`ip/<vendor>/<unit>/model`,
  `soc/<vendor>/<soc>/ip/<block>/model`, `soc/<vendor>/<soc>/testing/models`) and the host tools have a normal edge to a
  `TestSupport` package. A product package has it for its own tests alone, as a dev-dependency; an
  optional edge is refused too. A host tool reaches no image and takes
  the edge plainly (`analysis/journal-run`, whose bus records a
  run onto the journal, and `tools/vendor/run`, which runs our procedure
  and the vendor's over the blocks' models);
- outside the host tools (role `Tool`), the test-support packages
  (role `TestSupport`) and the radios of a test (`protocols/<protocol>/testing/radios`), a dependency's `test-support` feature is enabled
  only by a dev-dependency or by the package's own `test-support` feature:
  no normal or build dependency entry, inherited ones included, takes it,
  no other feature enables it, and no `default` contains `test-support`.
  Both kinds are built for the host alone; the tools that take a
  dependency's `test-support` are `build/registers/model-rendered` (a
  build-dependency), `analysis/journal-run` (`portable/machine/mmio`'s, the
  hook its bus calls) and `tools/vendor/run` (the root's and
  `portable/machine/mmio`'s), and `portable/machine/model` takes `portable/machine/mmio`'s,
  the hooked placement. `the_hals_host_constructors_are_reached_only_by_tests`
  passes over the host tools for the same reason.

A test over registers holds no place and no value of the journal's record as a number:
`an_access_of_the_journal_has_its_numbers_for_the_vendors_comparison_alone` finds an access taken with its numbers
(`Access::with_numbers`) outside the journal, `analysis/journal-run` and `tools/vendor/run`, and
`a_place_in_a_block_is_its_registers_generated_name` a literal in `offset!` or `Offset::new` under `ip/` and `soc/`.
A literal index of a host's words (`words[0x10 / 4]`) is seen by review alone.

`no_product_package_reaches_a_host_tool`: a package whose role is not
`Tool` has no normal dependency on one of role `Tool` (the host's roots and
`hil/scenarios/*`), so what a host tool takes reaches no product package;
`the_tool_rule_refuses_an_edge_from_a_product_and_takes_one_between_tools`
holds the refused edges (from a chip package, a portable package, test
support and an example) and the accepted ones (between tools).

So no image and no library build of a product package reaches test
support. `a_test_support_edge_or_feature_outside_tests_is_refused` holds
the refused manifests: a required edge, an edge from another package, an
edge another feature names, a dependency taken with `test-support` (direct,
target-specific and inherited), a feature that enables a dependency's
`test-support`, and a `default` that contains it; and the same dependency entry
accepted from a tool and from a test-support package but refused from a
product package, a plain edge to test support among them.

`smoltcp_is_the_peer_of_the_networks_tests_alone`: one package asks smoltcp,
`protocols/network/testing/model`, among its dev-dependencies, at one version
and without its default features: it is the second reading of the standards
that our TCP is checked against.

## Where a rule lies

`tests/layers/` is one program, a file for each family of rules: `names`, `boundary` (the packages
that hold `unsafe`, and Miri), `sans_io`, `units`, `roles`, `edges`, `protocols`, `waits`, `images`,
`test_support`, `atoms`, `state`, `bans`, `lints` and `debts`. `tree` and `source` read the workspace
for all of them. Any other rule with a reader of its own is a file of `tests/`.

A row of a list of debt names the request that ends it (`764/4`: its task and its own name), or
says behind `correct: ` why it stays (`the_rule_lists_name_their_removers`).

## Deviation lists

An edge, inclusion or file of the root that the tree still has against a rule is
listed with the change that removes it. A new entry and an entry whose edge
is gone both fail, so every list only shrinks:

- `OUTSIDE_THE_ROLES`: direct edges against the role table;
- `NO_EDGE_ON_AN_IMAGE_OR_PROGRAM`, `FAMILY_BELOW_THE_CHIPS`,
  `PORTABLE_BELOW_THE_PROTOCOLS`: edges onto images and programs, from the
  family onto a chip, from portable support onto a protocol or chip;
- `FIRMWARE_SOURCES_INCLUDED`: `#[path]` inclusions of an image's sources
  (`hil/images`, `hil/probes`, `examples`) from any other root;
- `WAITING_DEVIATIONS`: files of a protocol package that must not wait and
  still does;
- `ROOT_DECISIONS`: files and directories of the root that decide, by production
  lines;
- `OUTSIDE_MIRI`: the packages below the unsafe boundary whose tests CI does
  not run under Miri, each with why (`print_the_packages_miri_runs`, ignored,
  prints the others for the job);
- `PARTLY_UNDER_MIRI`: a package below the boundary of which it runs some
  modules' tests alone, with why; they are those that hold `unsafe`;
- `TRAIT_OBJECTS`: files of library code that hold `dyn`, product code
  with the change that removes it, code no image reaches with why it stays;
- `BOOL_TRAIT_METHODS`: trait methods of `protocols/` and `soc/` that
  answer a bare `bool`, each a predicate of one fact or a decision with its
  package.
- the rules' lists, each counted by file (or by variant) over production
  code, each entry with what removes it, which a package that removes one
  corrects:
  - `CLAIMS`: what is handed out once and asked for at run time, in `soc/` and
    the probes (`try_take`, `try_init`, `try_uninit`, a `take()` answered by a
    refusal, a cell's `set(…)` or `install(…)` answered by one);
  - `ERROR_STATES`: error types with a variant that names the caller's
    state (`Already…`, `Not…` of a state, `Running`, `Stopped`, `Closed`,
    `Open`, `Active`);
  - `STATUS_FAILURES`: statuses (`…Step`, `…Phase`, `…State`, `…Progress`,
    `…Poll`, `…Collected`, `…Selection`) with a failure among their
    variants;
  - `DROPPED_RESULTS`: a statement `.ok();`, an `unwrap_or_default()`, an
    `unwrap_or_else(|_| …)`, a refusal let go in an arm (`Err(_) => {}`), in a
    pattern (`let (Ok(()) | Err(_)) = …;`) or by
    `if let Err(refused) = … { drop(refused) }`;
  - `NAMED_DISCARDS`: a value bound to one name that begins with `_`
    (`let _name = …;`), unless its initializer ends in `?`. An entry is a
    file and a name with their count, so a rename is a new entry. A binding
    that is correct says what it holds;
  - `KEPT_OUT`: `ManuallyDrop`, `mem::forget`, `Box::leak`, and names
    `Poison…`, `Quarantin…`, `ResetRequired…`, `Unfinished…`. It knows words: a
    quarantine by meaning has none of them and is found by reading;
  - `COMPATIBILITY`: `#[serde(default)]`, `#[serde(alias)]`,
    `#[deprecated]`, a renamed re-export `pub use … as …`;
  - `RAW_BYTES`: byte conversions (`from_le_bytes`, `from_be_bytes`,
    `to_le_bytes`, `to_be_bytes`) and indexing of bytes by name in the
    protocol packages, the `wire` crates among them. A lifetime of such a
    name (`&'frame [u8]`) is a type, not an index, and is skipped. It misses
    an index of a slice of bytes named otherwise.

- A state is a sum (`CLAUDE.md`). Clippy's `struct_excessive_bools` and
  `fn_params_excessive_bools` are errors in an image's code, at
  `max-struct-bools = 1` and `max-fn-params-bools = 0`.
  The PAC alone, whose generated value forms of a one-bit field
  (`assign_`, `retain_…_if`, `with_…_assigned`, `store_assign_`) take the
  bit's value as a `bool` (a literal has the pair without an argument),
  expects `fn_params_excessive_bools` at its crate root for good; no other
  package has a `bool` parameter.
  The Wi-Fi path (`protocols/ieee80211`, every path holding
  `radio/ieee80211`, `oer` and the entries) is never deferred
  (`every_deferred_package_is_a_package_outside_the_wifi_path_and_the_tools`).
  `the_clippy_configuration_holds_the_rules_thresholds` holds the two
  numbers, and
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
  - `OPTION_ROWS`: a field that holds options in a row, an array, a slice or a
    `Vec` of them, over all of `soc/` and the probes too. Each is judged: a table by a key, a
    list behind whose end nothing stands or a set of so many members may stay
    with that word, and one that depends on the field beside it names the
    request that makes them one enum. This list grows by a judgement.

- `EXTERNAL_ASYNC_CRATES`: empty.

## IEEE 802.11 foreign dependencies

`ieee80211_protocol_packages_take_no_trace_serialization_hil_or_network_codec` rejects a
direct normal edge from any package under `protocols/ieee80211/` to
`oer-portable-records-contracts-observer`, `oer-portable-records-trace`, `serde`, `postcard`, `postcard-schema` or an `oer-hil-*`
package, resolving `package =` and including optional and target-specific
entries. Development and build edges are outside the rule. Protocol owners
report to a caller-lent `oer-portable-records-contracts-events` sink instead.

## External async crates

`external_embassy_crates_follow_the_role_table` checks direct normal edges
by package name, resolving `package =` and workspace inheritance and
including optional and target-specific entries. Development and build edges
are outside this rule; it does not inspect third-party dependency closures.

| Package | Allowed home or role |
| --- | --- |
| `embassy-futures` | All except wire, cipher, core, core-side policy, facts, PAC and root |
| `embassy-sync` | None |
| `embassy-time`, `embassy-time-driver` | None |
| `bt-hci` | None |

`protocols_never_use_the_bt_hci_async_controller` scans Rust tokens in all
protocol sources, including tests, for `bt_hci::controller` paths and grouped
imports. Comments and strings do not count. This is a lexical check, not Rust
name resolution.

## ROM declarations

`tests/rom_declarations.rs` reads the foreign C functions our code declares
in the chip's roots and `hil` (a `#[link_name]` counts as the name) and fails
on every one: no link provides a ROM symbol. A declared symbol that one of our `global_asm!` blocks makes global, by a
literal `.global <name>` or `.globl <name>` line, is our own and no ROM
function: a symbol made global inside an assembler macro is not seen.

## Declared dependencies

`tests/declared_dependencies.rs` reads each package of the host's roots and the
models of `portable/`, which stand in for a thing in a test, and fails on a
dependency its sources of that kind never name: a normal one by the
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

## Links of the pages

`links.rs` `every_relative_link_of_a_page_leads_somewhere` reads every `.md` of
the tree but those under `target/`: a relative link, inline or by reference,
leads to a file or a folder, and an anchor of a page to one of its headings, by
the name the web gives it. A link in a fenced block is code and no link. No
compiler reads a page, so a move that leaves one behind is found here.

## Records

`records.rs` `a_record_that_one_unit_cites_lies_with_the_unit`: a record of a
chip's `registers/evidence/` that the files of one unit cite and no other file
is the unit's, and lies in its `facts/sources.toml`.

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

For example, `hil/probes/esp32s31-hart-1/src/main.rs:crate::run:panic-macro:panic:1`
names the first `panic!` in `run`. Unregistered-site diagnostics show the
current `path:line:column` (1-based) for navigation. Stale keys identify sites
which no longer exist and have no current coordinates.
Each value has `owner` (the owning package's repository path) and says one of two things:

- **It decides an end**, and names its cause in nonempty `classes` (the spellings in the
  architecture's [fatal/reset contract](../../../docs/architecture.md#fatal-decisions-and-reset)).
  A class our own software causes is a debt: `leaves` says by which request it goes. Any other says
  in `stays` why it does not, a name of the registry's `[stays]`; a site of both says both. The
  panic's handler and what binds it stay by `language`, with the class `rust-panic` alone and no
  request: the compiler asks for a handler. A panic itself is never kept so.
- **It passes an end on**, whoever decided it: `stays = "mechanism"`, with no class, no request and no
  proof. Only the platform's packages and a chip's bootstrap, which own the reset, have such a site.
  One whose function names a class of the record or a reason of a named fault decides, and fails as a
  mechanism.

A name of `[stays]` that nobody uses fails. An entry containing
`hardware-impossible` references a bounded `HW_PANIC_SOURCE:` statement in
`[proofs]`; the checker validates the reference, not the hardware
proposition. Every proof is cited in source as `HW_PANIC_SOURCE: <name>` and
every citation names a proof, in both directions, so a search for the marker
lists each hardware-level reset or panic. The
InvalidHart proof is conditional on the stated rev0 model, correct CSR
observation and intact code/data. It proves no radio event ordering.

Reset owners are admitted explicitly: the chip's platform, chip composition, staged runtime,
staged bootstrap, executor and the image containing the site. An ordinary driver
or sans-IO source cannot gain an owner merely by adding a registry entry.

The scan starts at library/binary roots below the chip's roots (`portable/`,
`ip/`, `protocols/`, `soc/`, `oer/`, `examples/`) and `hil/`, follows out-of-line/inline modules, `#[path]`
and literal `include!` files, and considers target/feature alternatives
together. It skips `cfg(test)`, `cfg(all(test, ...))` and `#[test]` items,
const/static initializers and inline const blocks; `test-support` counts as
production. Generated PAC code and computed/generated includes are outside
the source inventory. It does not execute build scripts.

Site kinds cover:

- `terminal-entry`: synchronous functions/methods returning `!`, but those that
  run for good: such a one stops in a loop nothing breaks, or in the `run` of
  one, and names no reset, no panic and no mask of the hart's interrupts. A
  loop that only waits is a halt, and so an end.
- `terminal-reference`: references to fatal/reset APIs and named PHY
  reporters, including generic callback values and simple import aliases;
  qualified `fatal::reset`, fault reporters and panic dispatch are included.
- `reset-method`: every `.reset()` call of an image and of the platform's
  packages, including executor failure reporters. `[nonterminal]` can contain reviewed parser/frame
  resets which return normally; these use the same stable key format, each
  needs a reason and must still exist.
- `reset-trigger`: the platform's system-reset requests and the typed PAC reset strobe
  used by it and the isolated facts image.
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
roots, as the root scan below does, and compares what it finds with its list:

- `protocol_cores_never_wait_outside_their_tests`: the identifiers `async`,
  `Future`, `Poll`, `Waker` and `Context` in every package under
  `protocols/` whose leaf is not `runtime`, `model` or `agent`, not under
  `testing/` and none of the three contracts whose methods are woken
  (`CONTRACTS_THAT_WAKE`; `must_not_wait`): the set
  is computed, so a new core is covered when it appears;
  `WAITING_DEVIATIONS` lists the files that still wait.
- `root_code_that_decides_is_listed_and_only_shrinks`: the production lines
  of each `ROOT_DECISIONS` entry, a file or a directory whose production files
  count together; under `radio/ieee80211/dma/`, whose files the MAC's unit has,
  every production file would be an entry of its own, so none comes back.
- `library_code_holds_no_trait_object`: the keyword `dyn` in every package
  under `portable/`, `protocols/`, `soc/`, `hil/images`, `hil/services`
  and in `oer` and `hil/agent`, build scripts aside (`TRAIT_OBJECTS`).
- `contracts_answer_no_bare_yes_or_no`: each method of a `trait` in
  `protocols/` and `soc/` whose return type is `bool`
  (`BOOL_TRAIT_METHODS`). A `Result<bool, _>`, a free function and an
  `impl` are not taken.
- `an_operation_of_the_radio_is_written_over_its_places`: each function of the
  root and of the radio's drivers that names the chip's places alone, by
  `ChipPlaces` or by a type whose places are left out (`CHIP_ALONE`). Such a
  function does not run over a journal, and no other test would tell. The
  listed ones hand on a partition and access no register. A name brought in by
  a glob, a type inside a body and a function made by a macro are not seen.

## Atoms of the root and the platform

`the_root_and_the_platform_gain_no_waits_or_sequences` scans the production
modules of `oer-soc-espressif-esp32s31-root` and `oer-soc-espressif-esp32s31-platform` from their crate roots and counts, per file, the
identifiers `async`, `await`, `Poll`, `Waker`, `poll_fn`, `loop`,
`spin_loop`, `Instant`, `BootWait` and any identifier containing
`deadline`. Each file with markers is listed with its exact count in
`MARKERS_IN_ATOMS`, with what a review found
each marker to be (a terminal halt, a scope that awaits its caller's body and waits for
nothing itself). A new file, a higher count, a lower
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

The rule therefore stops new waiting code in the root; which code is an atom
remains a review question ([architecture](../../../docs/architecture.md#layers)).
