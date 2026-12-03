# The repository's checkout and Git

`oer-tools-repository-checkout` holds what a tool knows about the checkout
of this repository it acts on. It starts every process through
`oer-tools-os-process`.

- `git`: every repository tool runs Git as `git -C <directory> …` through
  `git::output`, `git::text`, `git::lines`, `git::run` or, for extra
  arguments or environment, `git::command`; a failure carries Git's error
  output. `git::Worktree` checks another revision out beside a checkout.
- `Checkout` and `built_root`: the checkout a tool acts on. A tool is built
  from a checkout and this package is its path dependency, so
  `built_root()` is the tree the binary came from, and
  `Checkout::discover(tool)` refuses to run inside another checkout
  (`--root` selects one explicitly; `CheckoutArgs`, with the `clap`
  feature, is that argument).

```console
cargo test -p oer-tools-repository-checkout --features clap
```
