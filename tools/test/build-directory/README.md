# Test build directories

`oer-tools-test-build-directory` is what a host test that runs a program of
the pinned toolchain shares: `Build`, a build directory of its own process
below the package's `CARGO_TARGET_TMPDIR`, which its drop removes (or keeps
on a failure, `OnFailure::Keep`, so that its output can replace a committed
fixture), and `held`, bytes in a memfd and the `/proc/<pid>/fd/<n>` path a
program reads them by. Only such tests use it (CLAUDE.md **Tests**).

```console
cargo test -p oer-tools-test-build-directory
```
