# `blobray`

`oer-analysis-blobray` is Blobray's general command, the `blobray`
binary. It sets the heap's limit, then runs
[`oer-analysis-cli`](../cli/README.md)'s `door::blobray` over the host's
files. An input is `ROLE=PATH`, a file the caller names. It knows no project,
pin or chip. The repository's command, `cargo blobray`
([`oer-tools-vendor-blobray`](../../tools/vendor/blobray/README.md)), runs the same
grammar over pinned artifacts too.

```console
cargo run -p oer-analysis-blobray -- --format json symbols --input lib=/path/to/lib.a
```
