# oer-hil-host-cli

`cargo hil`. A HIL scenario is a workspace package with
`[package.metadata.open-radio] hil-scenario = true`; its name drops the
`oer-hil-scenarios-` prefix. The tool knows no scenario, image or result.

```console
cargo hil list
cargo hil run aes --list
cargo hil run aes --board dut --case reference-wraps
cargo hil run aes --board dut --layout-seed 7
```

`run NAME ARGUMENTS` builds and runs the scenario's program with the
arguments that follow; its exit code is the scenario's verdict (0 pass,
1 fail, 2 incomplete). The program runs in a process group the tool owns:
SIGINT, SIGTERM or SIGHUP to the tool gives the group 60 seconds to finish
its session before it is killed, which the tool says on stderr; the exit
code is the program's in every case. A tool that dies any other way takes
the group with it.

The run of the program to its end is the package's library
(`oer_hil_host_cli::owned`); the binary finds the checkout and the
scenario. `tests/ending.rs` plays the tool around the library in a role of
its own binary, on pipes and pidfds, and checks that a stopped or a killed
tool leaves no scenario or descendant; finding the checkout and running
`cargo` are the thin line no test holds.

```console
cargo test -p oer-hil-host-cli
```
