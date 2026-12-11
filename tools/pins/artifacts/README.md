# oer-tools-pins-artifacts

The pinned vendor artifacts of a chip. `chips/<chip>/vendor/artifacts.toml`
is the only pin: git sources at a revision and release assets, each
artifact with its SHA-256, and firmware outputs, pinned by the tracked
catalog image whose recipe builds them and by no digest. This crate is its only reader
(`Manifest::parse`, `Manifest::load`, typed `Source` and `Artifact`,
`Manifest::location`, `artifacts::fetched(root, chip, id)` for one verified artifact
such as the ROM ELF the firmware stack gate reads). It resolves every
artifact in the host-wide store (`$OER_VENDOR_CACHE`, default `open-esp-radio/vendor` in the
user's XDG cache directory, through `oer-tools-os-durable`, linked from each
checkout's `target/vendor`), and fetches and verifies what is missing.

An artifact that declares no architecture (`Tag_RISCV_arch`) names in its
record the ISA string its code is read by (`isa = "rv32imc"`), with the
measurement it was taken from as its `SOURCE:`; `artifacts::undeclared_isa`
gives a run's inputs their one such string, which the project commands
pass to Blobray as `--isa`.

It reads chip profiles and facts through `oer-tools-chip-profile` and
`oer-chips-family-facts`, and uses `serde`, `toml` and the host process and
durable-file libraries.

The `cargo pins fetch` program is in `tools/pins/cli`. Vendor checks and
the [image pipeline](../../image/build/README.md) also read the pins through
this library; `oer-tools-image-esp-idf` manages the pinned ESP-IDF checkout and its
submodules.
