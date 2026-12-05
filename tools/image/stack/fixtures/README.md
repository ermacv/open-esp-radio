# Stack analysis fixtures

Each directory holds a program and `fixture.elf`, the pinned toolchain's
build of it for RV32 (`riscv32imafc-unknown-none-elf`): the inputs of the
stack analysis' unit tests. `catalog.rs` names every fixture with its build
and its sources; the unit tests read a fixture
by name (`fixture` in `../src/tests.rs`, through `include_bytes!`).

A Rust program is compiled by the pinned rustc from its standard input,
`no_std`, edition 2024, with `-Z emit-stack-sizes`, debug information and
`panic=abort`, and linked by its LLD with `--emit-relocs`, the entry
`_start` and `keep` kept. A library fixture compiles `shared.rs` as an rlib
first and links `main.rs` against it, both at opt-level `s` with four
codegen units. An IR fixture is compiled by the pinned `llc` with its frame
records and linked by the pinned LLD. The checkout, the build directory and
the toolchain's sysroot are remapped to `/checkout`, `/build` and
`/sysroot`, so no path of the machine that built a fixture is in it.

`fixture.elf` is that build with the relocations of its debug sections
removed and with every debug section the analysis reads: each one gimli's
`Dwarf` loads (`.debug_abbrev`, `.debug_info`, `.debug_str`, `.debug_line`,
`.debug_loc`, `.debug_ranges` and their DWARF 5 counterparts) but
`.debug_aranges`, which no code of this repository reads (addr2line finds
the same units from their own ranges). `.debug_frame` is read by nothing:
frames come from `.stack_sizes`. Every fixture that carries DWARF keeps
`.debug_str`, so its names are known. For each kept section, a mutation
that hides it from the loaders of `oer-tools-analysis-elf` fails tests on
these fixtures; hiding `.debug_aranges` changes no result.

A program that writes or copies memory links `memset` or `memcpy` from the
toolchain's `compiler_builtins` (Apache-2.0 or MIT), with that crate's debug
information: the rows marked in the last column. Their bytes follow the
pinned toolchain's `compiler_builtins` build, which the rebuild below pins
with the rest.

| Fixture | Sources | Build | Debug sections (`.debug_*`) | `compiler_builtins` |
|---|---|---|---|---|
| `audit-global` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `loc`, `ranges`, `str` | no |
| `audit-global-addend` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `loc`, `ranges`, `str` | no |
| `audit-global-marker-8` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `loc`, `ranges`, `str` | no |
| `audit-global-signature-cast` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `loc`, `ranges`, `str` | no |
| `audit-global-unknown-write` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `loc`, `ranges`, `str` | no |
| `audit-merged-symbols` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `loc`, `ranges`, `str` | no |
| `audit-missing-parameter-type` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `loc`, `ranges`, `str` | no |
| `audit-program` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `loc`, `ranges`, `str` | no |
| `clone-outside-vtable-function` | `main.rs` | program, opt-level s, linked with `--undefined=keep_clone` | `abbrev`, `info`, `line`, `loc`, `ranges`, `str` | yes |
| `clone-outside-vtable-pointer` | `main.rs` | program, opt-level s, linked with `--undefined=keep_clone` | `abbrev`, `info`, `line`, `loc`, `ranges`, `str` | yes |
| `dynamic-frame` | `main.ll` | LLVM IR, entry `dynamic` | none (no debug information) | no |
| `executor-inlined` | `shared.rs`, `main.rs` | library `oer_chips_family_platform_executor` at debuginfo 2, and the program | `abbrev`, `info`, `line`, `loc`, `ranges`, `str` | yes |
| `executor-marked` | `shared.rs`, `main.rs` | library `oer_chips_family_platform_executor` at debuginfo 2, and the program | `abbrev`, `info`, `line`, `ranges`, `str` | yes |
| `executor-renamed` | `shared.rs`, `main.rs` | library `oer_chips_family_platform_executor` at debuginfo 2, and the program | `abbrev`, `info`, `line`, `ranges`, `str` | yes |
| `executor-taken` | `shared.rs`, `main.rs` | library `oer_chips_family_platform_executor` at debuginfo 2, and the program | `abbrev`, `info`, `line`, `loc`, `ranges`, `str` | yes |
| `executor-unmarked` | `shared.rs`, `main.rs` | library `oer_chips_family_platform_executor` at debuginfo 2, and the program | `abbrev`, `info`, `line`, `ranges`, `str` | yes |
| `extracted-wake-two-tails` | `main.rs` | program, opt-level 3 | `abbrev`, `info`, `line`, `loc`, `ranges`, `str` | no |
| `hook` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `loc`, `ranges`, `str` | no |
| `hook-exposed-callee` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `loc`, `ranges`, `str` | no |
| `limited-library` | `shared.rs`, `main.rs` | library `shared` at debuginfo limited, and the program | `abbrev`, `info`, `line`, `loc`, `ranges`, `str` | no |
| `merged` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `loc`, `ranges`, `str` | no |
| `merged-two-vtables` | `main.rs` | program, opt-level s, linked with `--undefined=keep_other` | `abbrev`, `info`, `line`, `loc`, `ranges`, `str` | yes |
| `pcrel-another-use` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `loc`, `ranges`, `str` | no |
| `pcrel-bypass-low` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `loc`, `ranges`, `str` | no |
| `pcrel-bypass-store` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `loc`, `ranges`, `str` | no |
| `pcrel-dead-value` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `loc`, `ranges`, `str` | no |
| `pcrel-label-identity` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `loc`, `ranges`, `str` | no |
| `pcrel-marker-8` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `loc`, `ranges`, `str` | no |
| `pcrel-moved-base` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `loc`, `ranges`, `str` | no |
| `pcrel-overwritten` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `loc`, `ranges`, `str` | no |
| `pcrel-program` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `loc`, `ranges`, `str` | no |
| `pcrel-store-low` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `loc`, `ranges`, `str` | no |
| `pcrel-unknown-store` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `loc`, `ranges`, `str` | no |
| `pre-823-merged-slots` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `loc`, `ranges`, `str` | yes |
| `realigned-frame` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `loc`, `ranges`, `str` | yes |
| `second-vtable-keep` | `main.rs` | program, opt-level s, linked with `--undefined=keep` | `abbrev`, `info`, `line`, `loc`, `ranges`, `str` | yes |
| `second-vtable-keep-other` | `main.rs` | program, opt-level s, linked with `--undefined=keep_other` | `abbrev`, `info`, `line`, `loc`, `ranges`, `str` | yes |
| `shared-library` | `shared.rs`, `main.rs` | library `shared` at debuginfo 2, and the program | `abbrev`, `info`, `line`, `loc`, `ranges`, `str` | no |
| `tail-merged-wakes` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `loc`, `ranges`, `str` | no |
| `typed-and-untyped-vtables` | `shared.rs`, `main.rs` | library `shared` at debuginfo line-tables-only, and the program | `abbrev`, `info`, `line`, `loc`, `ranges`, `str` | yes |
| `untyped-clone-heading` | `shared.rs`, `main.rs` | library `shared` at debuginfo line-tables-only, and the program | `abbrev`, `info`, `line`, `loc`, `ranges`, `str` | no |
| `untyped-row` | `shared.rs`, `main.rs` | library `shared` at debuginfo line-tables-only, and the program | `abbrev`, `info`, `line`, `loc`, `ranges`, `str` | no |
| `vtable-without-layout` | `main.rs` | program, opt-level s, linked with `--undefined=keep_slot` | `abbrev`, `info`, `line`, `loc`, `ranges`, `str` | yes |
| `waker` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `loc`, `ranges`, `str` | yes |
| `writable-vtable` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `loc`, `ranges`, `str` | yes |
| `writable-vtable-second` | `main.rs` | program, opt-level s, linked with `--undefined=keep_other` | `abbrev`, `info`, `line`, `loc`, `ranges`, `str` | yes |
| `writer` | `main.rs` | program, opt-level s | `abbrev`, `info`, `line`, `ranges`, `str` | no |
| `writer-compressed` | `main.rs` | program, opt-level s, linked with `--compress-debug-sections=zlib` | `abbrev`, `info`, `line`, `ranges`, `str` | no |

`every_fixture_is_the_pinned_toolchains_build_of_its_sources` in
`../tests/fixtures.rs` rebuilds every fixture from its sources, each into
its own directory of the build `stack-fixtures-<pid>` of the test process,
and compares the result with `fixture.elf`, byte for byte. A fixture with a
compressed section (`SHF_COMPRESSED`, `writer-compressed`) is compared
decompressed, because deflate output depends on the host's zlib, which the
pinned LLD loads from the system (classic zlib and zlib-ng deflate the same
sections to different bytes): its ELF header but the section header table's
offset, its program headers, its sections' names, types, flags, addresses,
links, alignments and order, every uncompressed section's bytes, and each
compressed section's compression header and decompressed bytes. Every
program starts at the checkout's root, so `rust-toolchain.toml` pins rustc
as it pins Cargo's. The paths of lld, llvm-objcopy and llc come from the sysroot
rustc prints when the test asks it in its own working directory, so they
are the pinned toolchain's when the test runs under Cargo, and only then.
rustc and llc read their sources on standard
input; each program writes only its output, which a later program of the
same fixture's build may read (the rlib, the object, the linked ELF). A
change to a source, to the build or to the kept sections fails that test.
A passing run removes its build directory; a failing one keeps it.

To renew a fixture, run the test from the checkout, and once it has failed
on the mismatch, run the `cp` line it prints for that fixture from the
checkout's root; it copies the one file `fixture.elf` of the fixture's
directory under `<target>/tmp/stack-fixtures-<pid>/` over the committed one
(`<target>` is the Cargo target directory, `target` unless
`CARGO_TARGET_DIR` moves it), and the directory can then go:

```sh
cargo test -p oer-tools-image-stack --test fixtures
cp <target>/tmp/stack-fixtures-<pid>/<fixture>/fixture.elf \
  tools/image/stack/fixtures/<fixture>/fixture.elf
```
