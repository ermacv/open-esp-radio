# Stack analysis fixtures

Each directory holds a program and `fixture.elf`, the pinned toolchain's
build of it for RV32 (`riscv32imafc-unknown-none-elf`): the inputs of the
stack analysis' unit tests. `catalog.rs` names every fixture with its build,
its sources and the debug sections it keeps; the unit tests read a fixture
by name (`fixture` in `../src/tests.rs`, through `include_bytes!`).

A Rust program is compiled by the pinned rustc from its standard input,
`no_std`, edition 2024, with `-Z emit-stack-sizes`, debug information and
`panic=abort`, and linked by its LLD with `--emit-relocs`, the entry
`_start` and `keep` kept. A library fixture compiles `shared.rs` as an rlib
first and links `main.rs` against it, both at opt-level `s` with four
codegen units. An IR fixture is compiled by the pinned `llc` with its frame
records and linked by the pinned LLD. The build directory and the
toolchain's sysroot are remapped to `/build` and `/sysroot`, so no path of
the machine that built a fixture is in it.

`fixture.elf` is that build with the relocations of its debug sections
removed and with only the debug sections its tests read: every other one
is removed by the pinned `llvm-objcopy`. A row whose tests read no debug
information keeps none. A row whose outcome (a refusal, an absence, an
untyped function) would also follow from missing debug information keeps
what the row it varies keeps, so that the outcome is the one the row
names: `audit-global-marker-8` as `audit-global`, `executor-unmarked` as
`executor-marked`, `second-vtable-keep` as `second-vtable-keep-other`,
`writable-vtable` and `writable-vtable-second` as `waker`,
`untyped-clone-heading` and `untyped-row` as `typed-and-untyped-vtables`,
and `writer-compressed` as `writer`.

| Fixture | Sources | Build | Debug sections kept (`.debug_*`) |
|---|---|---|---|
| `audit-global` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `loc` |
| `audit-global-addend` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `loc` |
| `audit-global-marker-8` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `loc` |
| `audit-global-signature-cast` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `loc` |
| `audit-global-unknown-write` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `loc`, `ranges` |
| `audit-merged-symbols` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `loc` |
| `audit-missing-parameter-type` | `main.rs` | program, opt-level s | `abbrev`, `info` |
| `audit-program` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `loc`, `str` |
| `clone-outside-vtable-function` | `main.rs` | program, opt-level s, linked with `--undefined=keep_clone` | `abbrev`, `info`, `line`, `ranges`, `str` |
| `clone-outside-vtable-pointer` | `main.rs` | program, opt-level s, linked with `--undefined=keep_clone` | `abbrev`, `info`, `line`, `ranges`, `str` |
| `dynamic-frame` | `main.ll` | LLVM IR, entry `dynamic` | none |
| `executor-inlined` | `shared.rs`, `main.rs` | library `oer_chips_family_platform_executor` at debuginfo 2, and the program | `abbrev`, `info`, `line`, `ranges`, `str` |
| `executor-marked` | `shared.rs`, `main.rs` | library `oer_chips_family_platform_executor` at debuginfo 2, and the program | `abbrev`, `info`, `line`, `ranges`, `str` |
| `executor-renamed` | `shared.rs`, `main.rs` | library `oer_chips_family_platform_executor` at debuginfo 2, and the program | `abbrev`, `info`, `line`, `ranges`, `str` |
| `executor-taken` | `shared.rs`, `main.rs` | library `oer_chips_family_platform_executor` at debuginfo 2, and the program | `abbrev`, `info`, `line`, `ranges`, `str` |
| `executor-unmarked` | `shared.rs`, `main.rs` | library `oer_chips_family_platform_executor` at debuginfo 2, and the program | `abbrev`, `info`, `line`, `ranges`, `str` |
| `extracted-wake-two-tails` | `main.rs` | program, opt-level 3 | `abbrev`, `info`, `line`, `loc`, `ranges`, `str` |
| `hook` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `ranges` |
| `hook-exposed-callee` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `ranges` |
| `limited-library` | `shared.rs`, `main.rs` | library `shared` at debuginfo limited, and the program | `abbrev`, `info`, `line` |
| `merged` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line` |
| `merged-two-vtables` | `main.rs` | program, opt-level s, linked with `--undefined=keep_other` | `abbrev`, `info`, `line`, `loc`, `ranges`, `str` |
| `pcrel-another-use` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `loc` |
| `pcrel-bypass-low` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `loc` |
| `pcrel-bypass-store` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `loc` |
| `pcrel-dead-value` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `loc` |
| `pcrel-label-identity` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `loc` |
| `pcrel-marker-8` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `loc` |
| `pcrel-moved-base` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `loc` |
| `pcrel-overwritten` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `loc` |
| `pcrel-program` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `loc` |
| `pcrel-store-low` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `loc` |
| `pcrel-unknown-store` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `loc` |
| `pre-823-merged-slots` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `loc`, `ranges`, `str` |
| `realigned-frame` | `main.rs` | program, opt-level s | none |
| `second-vtable-keep` | `main.rs` | program, opt-level s, linked with `--undefined=keep` | `abbrev`, `info`, `line`, `ranges`, `str` |
| `second-vtable-keep-other` | `main.rs` | program, opt-level s, linked with `--undefined=keep_other` | `abbrev`, `info`, `line`, `ranges`, `str` |
| `shared-library` | `shared.rs`, `main.rs` | library `shared` at debuginfo 2, and the program | `abbrev`, `info`, `line`, `ranges` |
| `tail-merged-wakes` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `loc`, `str` |
| `typed-and-untyped-vtables` | `shared.rs`, `main.rs` | library `shared` at debuginfo line-tables-only, and the program | `abbrev`, `info`, `line`, `ranges`, `str` |
| `untyped-clone-heading` | `shared.rs`, `main.rs` | library `shared` at debuginfo line-tables-only, and the program | `abbrev`, `info`, `line`, `ranges`, `str` |
| `untyped-row` | `shared.rs`, `main.rs` | library `shared` at debuginfo line-tables-only, and the program | `abbrev`, `info`, `line`, `ranges`, `str` |
| `vtable-without-layout` | `main.rs` | program, opt-level s, linked with `--undefined=keep_slot` | `abbrev`, `info`, `line`, `ranges`, `str` |
| `waker` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `ranges`, `str` |
| `writable-vtable` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `ranges`, `str` |
| `writable-vtable-second` | `main.rs` | program, opt-level s, linked with `--undefined=keep_other` | `abbrev`, `info`, `line`, `ranges`, `str` |
| `writer` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `str` |
| `writer-compressed` | `main.rs` | program, opt-level s, linked with `--compress-debug-sections=zlib` | `abbrev`, `info`, `line`, `str` |

`every_fixture_is_the_pinned_toolchains_build_of_its_sources` in
`../tests/fixtures.rs` rebuilds every fixture from its sources, each into
its own build directory, and compares the result with `fixture.elf`, byte
for byte. Its programs read their sources on standard input and write only
their output there. A change to a source, to the build or to the kept
sections fails that test.

To renew a fixture, run the test, and once it has failed on the mismatch,
run the `cp` line it prints for that fixture from the checkout's root; it
copies the one file `fixture.elf` of the fixture's build directory under
`<target>/tmp/stack-fixtures/` over the committed one (`<target>` is the Cargo
target directory, `target` unless `CARGO_TARGET_DIR` moves it):

```sh
cargo test -p oer-tools-image-stack --test fixtures
cp <target>/tmp/stack-fixtures/<fixture>/fixture.elf \
  tools/image/stack/fixtures/<fixture>/fixture.elf
```
