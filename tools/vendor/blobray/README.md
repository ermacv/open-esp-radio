# `cargo blobray`

`oer-tools-vendor-blobray` is the repository's Blobray command, the binary of
the same name that `cargo blobray` runs. Its grammar, run and output are those of
[`oer-analysis-cli`](../../../analysis/cli/README.md) (`door::blobray`): it
adds no command and no option. What it adds is the input it reads. An
`--input` (and `--old`, `--new`) is `ROLE=PATH` or `ROLE=pin:CHIP/ID`, the
pinned artifact `ID` of `CHIP`
([`oer-build-pins-artifacts`](../../../build/pins/artifacts/README.md)), fetched and
verified against its SHA-256.

- **A pinned artifact is named by its pin.** A path into the pins' store, or
  into the checkout's `target/vendor`, is refused, also through a link. With
  the pinned artifact's id as `ROLE`, `symbols` prints the citation form
  `cargo vendor-check check provenance` prints.
- **The chip's facts must be fresh.** Before a pin is resolved, every layer
  file its chip's facts read must be the one this build compiled in
  (`oer-build-chip-facts`). A changed or added layer is refused with a
  `cargo blobray` rebuild message.

The general command, `blobray`
([`oer-analysis-blobray`](../../../analysis/blobray/README.md)), reads only
the files a caller names and knows neither pins nor chips.

```console
cargo blobray --format json register-accesses --input lib=pin:esp32s31/libphy --range 0x60000000:0x100000
cargo test -p oer-tools-vendor-blobray
```
