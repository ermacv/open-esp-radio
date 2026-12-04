# Staged build fixtures

`bootstrap-loader.elf` is a bootstrap linked through the shared bootstrap
script, the input of the staged encoder's test
(`a_linked_bootstrap_encodes_to_the_held_application_image_and_boot_file_header`
in `../tests.rs`, read with `include_bytes!`).

It is the pinned toolchain's `ld.lld` output for the esp32s31 profile:
`loader_object` in `../../../tests/toolchain.rs` (an entry, the ESP-IDF
application descriptor, a 64-byte runtime payload and the flash tuning
reference), linked by a script of the esp32s31 memory map of the chip facts
(`chips/esp32s31/facts/chip.toml`), with the read-only window after the
image segment header, and the checkout's
`chips/family/platform/layout/linker/bootstrap/sections.x`.

`the_shared_script_encodes_two_read_only_mappings_and_the_loader_rejects_one`
in `../../../tests/toolchain.rs` makes that link and compares it with
`bootstrap-loader.elf`, byte for byte. It hands lld the object and the
script as memfds of the test process; its build directory holds lld's
output alone, `loader.elf`. A change to `loader_object`, the shared script,
the memory map or the profile's values fails that test.

To renew the fixture, run the test, and once it has failed on the
mismatch, copy that one file over `bootstrap-loader.elf`. From the
checkout's root, with `<target>` the Cargo target directory (`target` unless
`CARGO_TARGET_DIR` moves it):

```sh
cargo test -p oer-tools-image-build --test toolchain
cp <target>/tmp/toolchain/loader-mappings-true/loader.elf \
  tools/image/build/src/staged/fixtures/bootstrap-loader.elf
```

The failing assertion names the output's path. The staged encoder's test
then holds the digests of the new ELF.
