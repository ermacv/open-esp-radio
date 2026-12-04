# Image check fixtures

Each directory holds `fixture.elf`, an RV32 ELF the pinned toolchain built,
the input of one unit test, which reads it with `include_bytes!`:

| Fixture | Source | Read by | Debug sections kept |
|---|---|---|---|
| `cached-callee` | two objects and a link script of the old layout, written by `cached_callee` in `../tests/fixtures.rs` and linked by the pinned LLD | `an_sram_entry_does_not_excuse_a_cached_callee_or_constant` (`../src/placement/tests.rs`) | none: it has none |
| `inlined-section` | `lib.rs`, the crate `oer_chips_family_platform_runtime`, compiled by the pinned rustc at opt-level 3 and linked at 0x1000 by its LLD | `an_inlined_section_shim_is_detected_in_its_containing_function` (`../src/critical_section/tests.rs`) | `.debug_abbrev`, `.debug_info`, `.debug_line`, `.debug_str` |
| `type-identities` | `main.rs`, the program `fixture`, compiled and linked by the pinned rustc at opt-level 1 | `namespaces_generics_futures_and_arrays_keep_their_identity` (`../src/sizes/types.rs`) | `.debug_abbrev`, `.debug_info`, `.debug_line`, `.debug_str` |

Every debug section a fixture's test does not read is removed by the pinned
`llvm-objcopy`. rustc reads its source on standard input, with debug
information and `panic=abort`; the build directory and the toolchain's
sysroot are remapped to `/build` and `/sysroot`, so no path of the machine
that built a fixture is in it.

`every_fixture_is_the_pinned_toolchains_build` in `../tests/fixtures.rs`
rebuilds the three, each into its own build directory, and compares each
with `fixture.elf`, byte for byte. Its programs read their sources on
standard input and the objects and the script lld links as memfds of the
test process, and write only their output there. A change to a source, to
a build or to the kept sections fails that test.

To renew a fixture, run the test, and once it has failed on the mismatch,
run the `cp` line it prints for that fixture from the checkout's root; it
copies the one file `fixture.elf` of the fixture's build directory under
`<target>/tmp/checks-fixtures/` over the committed one (`<target>` is the
Cargo target directory, `target` unless `CARGO_TARGET_DIR` moves it):

```sh
cargo test -p oer-tools-image-checks --test fixtures
cp <target>/tmp/checks-fixtures/<fixture>/fixture.elf \
  tools/image/checks/fixtures/<fixture>/fixture.elf
```
