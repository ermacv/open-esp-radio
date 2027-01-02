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
cargo lint -p oer-portable-memory-uncached  # one package, or several
cargo lint --chip -p oer        # an image's package for the chip's target
cargo lint packages             # which packages are an image's code
```

`--locked` and `--offline` are Cargo's. Every pass runs whatever an earlier
one finds; the exit code is a failure where any finds something.

**`--chip`** is for the code only the chip's target compiles: an image, a
probe, the entry, whatever stands under that `cfg`. The passes above run for
the host and never see it. It is an image's pass alone, over the packages named
(the host's are refused), for the target of the ESP32-S31, with an empty
runtime where the bootstrap embeds one. The application entry, what depends on
it and a package of a family (`soc/<vendor>/family/`) compile only with a chip:
for those the command checks `oer` beside them with the feature `esp32s31`.
A program over the entry (`examples/`, `hil/images/`) has a pass to itself, as it is built: Cargo gives
`oer` the features that all the packages of one call ask for, so an image beside a station's would have
the radio's rows in its table.
CI's chip step is made of this command. What its images differ in are options:
`--features`, `--no-default-features`, `--cfg <name>` (as `cargo fw cfgs`
prints them) with a `--target-dir` of its own, `--message-format`, and more for
Clippy after `--`.

An image's code is every package but the host's (`host-os`, `analysis`, `build`,
`board`, `lab`, `tools`, `hil/host`, `hil/scenarios`), the host models
(`model`, `models`) and the testing packages (`testing`): `image_code` of the
library, which the layer tests read too.
