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
arguments that follow. The program says first which runs the chosen cases need, one for each build that they are for,
and **the plan is printed before anything is built or leased**: the builds, their cases and the sum of their limits. Then
come the runs, one behind another, each with its own lease and its own record. Without `--features` that is every build
that the scenario declares, and `--case` leaves those that hold the cases named; `--features` is one build, and
`--features ''` the images as they are. A cancellation ends them all.

The exit code is the worst verdict ([verdicts](../harness/README.md#verdicts)): 1 a case failed, 3 the scenario is wrong, 2
one was not judged or skipped, 0 all passed. The program runs in a process group the tool owns:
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
