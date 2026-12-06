# `blobray`

`oer-tools-analysis-blobray` is Blobray's general command, the `blobray`
binary. It sets the heap's limit, then runs
[`oer-tools-analysis-cli`](../cli/README.md)'s `door::blobray` over the host's
files. An input is `ROLE=PATH`, a file the caller names. It knows no project,
pin or chip. The repository's command, `cargo blobray`
([`oer-tools-vendor-blobray`](../../vendor/blobray/README.md)), runs the same
grammar over pinned artifacts too.

```console
cargo run -p oer-tools-analysis-blobray -- --format json symbols --input lib=/path/to/lib.a
```
