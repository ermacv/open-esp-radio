# Host toolchain

`oer-tools-repository-toolchain` is the one place repository tools locate the host programs
builds run and record which ones ran.

- `program(Tool)` / `command(Tool)`: a non-empty override variable names the
  program (`CARGO`, `RUSTC`, `LLVM_NM`, `LLVM_OBJCOPY`, `LLVM_OBJDUMP`).
  Otherwise Cargo and `rustc` come from `PATH`, and the LLVM tools from the
  `llvm-tools` component of the toolchain `rust-toolchain.toml` pins
  (`<sysroot>/lib/rustlib/<host>/bin`, which `rustc` names when it is started
  at the root of the checkout the tool was built from), never from an
  unrelated LLVM on `PATH`.
- `require(Tool)` fails unless the tool runs; `versions()` lists every tool
  with the program and the version it reports (`llvm-objdump` included),
  started at the checkout's root as the sysroot's `rustc` is.
- The image compiler setup is the image pipeline's
  (`oer_tools_image_build::compiler`).
- `host_target()` names the host's target triple of the pinned toolchain
  (`rustc` is asked at the checkout's root), for a workspace whose Cargo
  configuration defaults to a chip target.
- `workspace::{binary, build}`: locate a host binary in this workspace's
  `target/tools` directory, or build its package with the tools profile.

It depends on `oer-tools-os-process` and, for the checkout's root,
`oer-tools-repository-checkout`.

```console
cargo test -p oer-tools-repository-toolchain
```
