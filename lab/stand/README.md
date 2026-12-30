# oer-lab-stand

`cargo stand`'s one executable (`.cargo/config.toml`). It runs the LAB service
when its first argument is `serve`, as the service's systemd user unit starts
it, and the client commands (`oer-lab-cli`) otherwise.

The package exists for the dependency rule: the client library reaches the
stand only through the service's protocol and never builds against the service
(`tools/test/layers/tests/lab_service_boundary.rs`). One executable must still
hold both, so that the service a tree runs is the tree's own build. This
package is that meeting point, and the rule's one named exception.

## A board for a while

```console
cargo stand lease --board any -- bash
```

waits for the first board that comes free of those that may be a device under test (`dut` in the stand file), says which
it took, and gives it to the shell until the shell ends. Tried inside one:

- The shell reads the terminal and has its job control. Ctrl-C ends the command inside, not the shell and not the lease.
- `cargo fw run <image> --board any` and `cargo fw monitor --board any` have the lease's board without a wait: inside a
  lease `any` is the board that it holds. Its name does the same.
- Without `--board` they are refused where several boards are plugged in, as outside.
- A command that ends leaves the board to the shell; what it wrote runs on.

The service ends every lease after two hours (`HARD_LIMIT`), and the shell with it. A lease without `--air` shares the air.
