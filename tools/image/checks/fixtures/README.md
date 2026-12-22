# Image check fixtures

Each directory holds `fixture.elf`, an RV32 ELF the pinned toolchain built,
the input of one unit test, which reads it with `include_bytes!`:

| Fixture | Source | Read by | Debug sections (`.debug_*`) | `compiler_builtins` |
|---|---|---|---|---|
| `cached-callee` | two objects and a link script of the old layout, written by `cached_callee` in `../tests/fixtures.rs` and linked by the pinned LLD | `an_sram_entry_does_not_excuse_a_cached_callee_or_constant` (`../src/placement/tests.rs`) | none: it has none | no |
| `inlined-section` | `lib.rs`, the crate `oer_soc_espressif_family_platform_runtime`, compiled by the pinned rustc at opt-level 3 and linked at 0x1000 by its LLD | `an_inlined_section_shim_is_detected_in_its_containing_function` (`../src/critical_section/tests.rs`) | `abbrev`, `info`, `line`, `loc`, `str` | no |
| `type-identities` | `main.rs`, the program `fixture`, compiled and linked by the pinned rustc at opt-level 1 | `namespaces_generics_futures_and_arrays_keep_their_identity` (`../src/sizes/types.rs`) | `abbrev`, `info`, `line`, `ranges`, `str` | yes |

A fixture keeps every debug section gimli's `Dwarf` loads (`.debug_abbrev`,
`.debug_addr`, `.debug_info`, `.debug_line`, `.debug_line_str`,
`.debug_loc`, `.debug_loclists`, `.debug_ranges`, `.debug_rnglists`,
`.debug_str`, `.debug_str_offsets`, `.debug_types`) but `.debug_aranges`;
the pinned `llvm-objcopy` removes the rest, `.debug_frame` among them, which
no check reads, and every `.rela.debug_*`. So `.debug_str` stays, and the
names of the debug information are known. Hiding a kept section from the
DWARF loader of `oer-tools-analysis-elf` fails a unit test of this crate
for `.debug_abbrev`, `.debug_info`, `.debug_line` and `.debug_str`;
`.debug_loc` and `.debug_ranges`, which this crate's tests of these
fixtures do not need, are kept by the same rule, and hiding them fails the
stack crate's tests ([`../../stack/fixtures/README.md`](../../stack/fixtures/README.md)).
`type-identities` is a linked program: it holds the code and the debug
information of the `compiler_builtins` the pinned toolchain links in.

rustc reads its source on standard input, with debug information and
`panic=abort`. The checkout, the build directory and the toolchain's
sysroot are remapped to `/checkout`, `/build` and `/sysroot` (the last
match wins), so no path of the machine that built a fixture is in it.

`every_fixture_is_the_pinned_toolchains_build` in `../tests/fixtures.rs`
rebuilds the three, each into its own directory of the process's build
`<target>/tmp/checks-fixtures-<pid>/` (`<target>` is the Cargo target
directory, `target` unless `CARGO_TARGET_DIR` moves it), and compares each
with `fixture.elf`, byte for byte. Every program starts at the checkout's
root, so `rust-toolchain.toml` pins rustc as it pins Cargo. The paths of
lld and llvm-objcopy come from the sysroot rustc prints when the test asks
it in its own working directory, so they are the pinned toolchain's when
the test runs under Cargo, and only then. Its programs read
their sources on standard input and the objects and the script the test
makes for lld as memfds of the test process. Each program writes only its
output into the fixture's directory, and a later program of the same
fixture reads it there (rustc's `lib.o`, which lld links, and the
`main.elf` that `llvm-objcopy` strips): these are outputs of the pinned
toolchain in its own build directory, which the test never writes. A
change to a source, to a build or to the kept sections fails that test.

A passing run removes its build; a failing one keeps it. To renew a
fixture, run the test, and once it has failed on the mismatch, run the
`cp` line it prints for that fixture from the checkout's root; it copies
the one file `fixture.elf` of the fixture's directory over the committed
one:

```sh
cargo test -p oer-tools-image-checks --test fixtures
cp <target>/tmp/checks-fixtures-<pid>/<fixture>/fixture.elf \
  tools/image/checks/fixtures/<fixture>/fixture.elf
```
