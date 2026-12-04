# Staged build fixtures

`bootstrap-loader.elf` is a bootstrap linked through the shared bootstrap
script, the input of the staged encoder's test
(`a_linked_bootstrap_encodes_to_the_held_application_image_and_boot_file_header`
in `../tests.rs`, read with `include_bytes!`).

- `bootstrap-loader.o` is its relocatable object: `loader_object` in
  `../../../tests/toolchain.rs` for the esp32s31 profile (an entry, the
  ESP-IDF application descriptor, a 64-byte runtime payload and the flash
  tuning reference).
- `bootstrap-loader.x` is its script: the esp32s31 memory map of the chip
  facts (`chips/esp32s31/facts/chip.toml`), with the read-only window after
  the image segment header, and the shared
  `chips/family/platform/layout/linker/bootstrap/sections.x`.

The ELF is the output of the pinned toolchain's `ld.lld`, run in this
directory with the esp32s31 profile's values:

```sh
"$(rustc --print sysroot)/lib/rustlib/x86_64-unknown-linux-gnu/bin/gcc-ld/ld.lld" \
  -L ../../../../../../chips/family/platform/layout/linker \
  -T bootstrap-loader.x \
  --defsym=MMU_PAGE_BYTES=65536 \
  --defsym=IMAGE_SEGMENT_HEADER_BYTES=32 \
  --defsym=FLASH_TUNING_REFERENCE_BYTES=65536 \
  --defsym=RETAINED_ORIGIN=771751936 \
  --defsym=SECOND_STAGE_LOADER_START=788975536 \
  bootstrap-loader.o -o bootstrap-loader.elf
```

`the_shared_script_encodes_two_read_only_mappings_and_the_loader_rejects_one`
in `../../../tests/toolchain.rs` holds all three. `loader_object` for the
esp32s31 profile is `bootstrap-loader.o`, and the profile's script is
`bootstrap-loader.x`. Their link through the checkout's current shared
script is `bootstrap-loader.elf`, byte for byte. The test writes the object
into its build directory as lld's input, hands lld the script as a memfd,
and lets lld write the ELF beside the object.

A change to `loader_object`, the shared script, the memory map or those
values fails that test. To renew the fixtures, run it, and once it has
failed on a mismatch, copy its two files over them from this directory.
`<target>` is the Cargo target directory, `target/` of the checkout unless
`CARGO_TARGET_DIR` moves it:

```sh
cargo test -p oer-tools-image-build --test toolchain
cp <target>/tmp/toolchain/loader-mappings-true/loader.o bootstrap-loader.o
cp <target>/tmp/toolchain/loader-mappings-true/loader.elf bootstrap-loader.elf
```

The failing assertion names both paths. A changed script is shown by the
test's assertion on `bootstrap-loader.x`. The staged encoder's test then
holds the digests of the new ELF.
