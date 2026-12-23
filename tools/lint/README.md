# `cargo lint`

Clippy over the three lists of the root `Cargo.toml`, each lint in one of
them:

| List | Holds | Pass |
| --- | --- | --- |
| `[workspace.lints]` | all code and all tests | every target of the packages |
| `[workspace.metadata.open-radio.code-lints]` | all code without its tests, the host's too: the panic lints, the casts that lose a value | the code alone |
| `[workspace.metadata.open-radio.image-lints]` | an image's code alone: the bans of `clippy.toml`, printing, floating point, flags | the code alone of an image's packages, with the list above |

There is more than one pass because Clippy has no "but not in tests" for most
of these lints, and Cargo gives a package one list. So no test says that a
rule of the code is not its own, and no host package that an image's is not.
A package costs two passes: the first, and the one of its kind.

```console
cargo lint                      # the whole workspace
cargo lint -p oer-portable-hot  # one package, or several
cargo lint packages             # which packages are an image's code
cargo lint flags                # what an image's code is given after `--`
```

`--locked` and `--offline` are Cargo's. Every pass runs whatever an earlier
one finds; the exit code is a failure where any finds something. The program
runs on the host: CI's chip step gives the same `flags` to Clippy for the
chip's target, with the features and the `cfg`s of each image.

An image's code is every package but the host's (`os`, `analysis`, `build`,
`board`, `lab`, `tools`, `hil/host`, `hil/scenarios`), the host models
(`model`, `models`) and the testing packages (`testing`): `image_code` of the
library, which the layer tests read too.
