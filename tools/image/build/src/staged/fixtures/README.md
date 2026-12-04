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

The object is `loader_object`'s output for the esp32s31 profile, which an
ignored test prints; from this directory:

```sh
cargo test -q -p oer-tools-image-build --test toolchain -- \
  --ignored --exact print_the_loader_object --nocapture 2>/dev/null \
  | sed -n 's/^loader-object //p' | basenc --base16 -d > bootstrap-loader.o
```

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
script is `bootstrap-loader.elf`, byte for byte: lld reads the object and
the script from memfds of the test and writes only its output, into the
test's build directory. A change to the shared script, the memory map or
those values fails that test until these commands are run again. The staged
encoder's test then holds the digests of the new ELF.
