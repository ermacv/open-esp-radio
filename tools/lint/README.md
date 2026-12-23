# `cargo lint`

Clippy in two passes. The first holds the rules of all code and of all tests,
`[workspace.lints]` of the root `Cargo.toml`, over every target. The second
holds the rules of an image's code,
`[workspace.metadata.open-radio.image-lints]`, over the code alone of the
packages an image is built of. There are two because Clippy has no "but not
in tests" for most of an image's lints, and Cargo gives a package one list:
so neither a test nor a host package says that a rule of an image's code is
not its own.

```console
cargo lint                      # the whole workspace
cargo lint -p oer-portable-hot  # one package, or several
cargo lint packages             # which packages are an image's code
cargo lint flags                # what the second pass gives Clippy after `--`
```

`--locked` and `--offline` are Cargo's. Both passes run whatever the first
finds; the exit code is a failure where either finds something. The program
runs on the host: CI's chip step gives the same `flags` to Clippy for the
chip's target, with the features and the `cfg`s of each image.

An image's code is every package but the host's (`os`, `analysis`, `build`,
`board`, `lab`, `tools`, `hil/host`, `hil/scenarios`), the host models
(`model`, `models`) and the testing packages (`testing`): `image_code` of the
library, which the layer tests read too.
