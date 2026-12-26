# `cargo fw`

Builds the staged images, writes them into a stand board's flash and runs
them to a verdict. An image is named by its directory: an example
(`examples/<name>` is `<name>`), a probe (`hil/probes/esp32s31-rx-ring`
is `esp32s31-rx-ring`) or a HIL image as `hil-<directory>` (`hil/images/aes` is
`hil-aes`). A path is refused, so a bundle stays below `target/fw/`. An image
on `oer` names its chip in its start alone: the build selects the board's chip
(`oer/<chip>`) and links the image for it.

```console
cargo fw sizes <base-output-directory> <head-output-directory>
cargo fw sizes <base-image> <new-composition> --add-base <second-base-image>
cargo fw decode-console <console.raw.txt> [--image <image>] [--texts <texts.json>]
cargo fw build <image> [--no-default-features] [--features <a,b>] [--layout-seed <number>]
cargo fw cfgs <package> [--no-default-features] [--features <a,b>]
cargo fw build <probe-image> --bin <binary> --diagnostic
cargo fw flash <image> --board <id|MAC> [--diagnostic] [--layout-seed <number>]
cargo fw run <image> --board <id|MAC> [--timeout <duration>] [--diagnostic] [--layout-seed <number>]
cargo fw monitor [<image>] --board <id|MAC> [--start] [--level <level>] [--texts <texts.json>]
cargo fw boards
cargo fw power-cycle --board <id|MAC>
```

## Build

`build` runs the image pipeline (`build(ImageSpec)`, [README.md](README.md))
on the image's package: the stage-two runtime for
`riscv32imafc-unknown-none-elf` with the `firmware` profile, packed and
embedded in the bootstrap, and the flash contents encoded for the chip's
boot chain: its ROM, the vendor SDK's second stage and partition table
(`soc/espressif/esp32s31/vendor/esp-idf/`). The bundle lands in
`target/fw/<image>/`, described by its `bundle.json`; `flash` and `run`
write its flash files in `ImageBundle::segments` order, checked against the
digests the manifest records.

`--layout-seed <number>` shuffles the ordinary code and read-only data of the
runtime: another placement of the same source, for a measurement that is to
hold over placements
([layout seed](../../soc/espressif/family/contracts/layout/README.md#layout-seed)).
Its bundle lands in `target/fw/layout-<number>/<image>/`, beside the plain one
and those of other seeds; `flash` with the option writes that bundle, and
`compare` names the seed of each side, whose memory it does not compare.

Every image builds with the compiler's frame records (`-Z emit-stack-sizes`),
implicit moves above the stack policy's `max_move_bytes` reported (`-W
large-assignments`), a copy of a constant size above its `max_copy_bytes` in the
runtime's machine code refused by `build`, and through the image linker
(`oer-build-image-linker` of `build/image/linker`), which refuses bytes in an input section
the boot zeroes. The stack checks then bound the runtime's task and
interrupt stacks and the bootstrap's stack under
`soc/espressif/esp32s31/facts/stack.toml` (`runtime-stack.txt`,
`interrupt-stack.txt`, `bootstrap-stack.txt`), and the placement check holds
the runtime to the chip's `[placement]` contract (`placement.txt`).

**One set of checks holds an image back from a board, whoever builds it**: `build`, `run` and
`cargo hil run` refuse the image that breaks one of them, `flash` the bundle whose record says that
it did, each before the board is leased, and name the check, what broke it and by how much. They
are the frames of functions, the interrupt stacks, the task stacks and the bootstrap's, the
placement, the runtime's large copies, what its futures hold of their own and its loops that wait on cached memory
(`Enforced::for_a_board` of [the image checks](../../build/image/checks/README.md)). The panic budgets
only report. No image chooses its checks.

**The one exception is `--diagnostic` in the command**, for an image of `hil/probes` alone. It holds
for that command: nothing is refused, and the last line names the flag and the checks that the image
broke. A bundle built with it is written by `flash` with the flag again.

An interrupt stack without a proven bound (`partial + ?`) or above its budget
fails `build`, and so CI. A task stack without a proven bound and without the image's
declared size (`stack`) fails the link; a declared size smaller than the known
part of the stack's need fails `build`, and what is not known is reported. The panic limits are
reports under every policy: `build` prints the panic counts by layer and hardware context, with their sites. Missing or
malformed panic-budget declarations remain configuration errors. The goal
of zero runtime panics and the ban on new panic sites remain code rules.
Compiler `panic_const_async_fn_resumed` sites have a separate row outside
the budgets and target of 0, based on the executor's runtime `DONE` check
(not a type guarantee) and `.await` never polling a completed child again.
A reported check that does not pass prints as a warning containing
`reported only`.

`build --bin BINARY` selects a companion binary in the image package.
With `--diagnostic` every check still runs and keeps its result in the
bundle's record. It changes no panic budget or stack/frame
limit. Compiler errors and the mandatory bootstrap-placement audit below remain
fatal. A diagnostic bundle is not product qualification.

The bootstrap's cache-off code/constant placement is mandatory in every staged
build, including `run`: all code and ordinary constants must be in internal
SRAM before the image can be encoded. It is never a reported-only failure.
`bootstrap-placement.txt` records this audit of the actual linked ELF.

## Boards

`run`, `monitor` and `decode-console` show what a board says by one reader
([`oer-board-host-link`](../../board/host-link/README.md)): the ROM's text, the early records,
which come as `OER-DIAG:01…` lines, and the frames of the bootstrap and of the program. What did
not come or came damaged is a line of its own; no blank line is shown.

`run` ends at an `OER-RESULT:` line, which a panic's message cannot stand for. A pass behind a loss
is a failure: what is missing may be how the start before ended. It keeps the console octet for
octet in `console.raw.txt` beside the shown `log.txt`. `decode-console PATH` shows that file again
without a board, by the texts of the image or the file that is named, and fails at its end where
something was lost.

A program that speaks the [host link](../../protocols/host-link/wire/README.md) is shown by
`monitor` line by line: when, on which lane, how important, and the text. The text comes from the
table of texts of the image that is named, or of `--texts` for a board of another build
([the texts](../../build/image/bundle/README.md#the-texts)); a table is used only if the board says
its name, and without it a line is numbers. `--level` asks each boot to let its lines through down to
that level. A program whose log waits to be asked says nothing until then, so name the image or a level
to join it. **A plain terminal shows the lines of the ROM and of the second stage, and noise between
them.**

The [codec](../../portable/records/diagnostics/README.md) checks the version,
record type, lengths, UTF-8 and CRC. The host checks sequence from zero,
including the final verdict, so missing, duplicated or reordered records
cannot pass a run. A ROM reset line starts a new sequence, and a console that was opened again
takes it up from the first record it hears. `monitor`
reports decode errors and keeps reading; `run` and offline replay fail.
HIL images retain their existing envelopes and console path.

Boards and hubs come from the owner's stand file,
`~/.config/open-esp-radio/stand.toml` (or `OER_STAND_FILE`, mode 0600),
which `oer-lab-router` reads ([lab/router/README.md](../../lab/router/README.md): its
schema, what each command reads of it, which values are secret). Attached
boards are found by the LAB service in sysfs as Espressif USB Serial/JTAG
devices (`303a:1001`), whose serial number is the chip's MAC. Only ESP32-S31
boards are reset or written; other chips are only listed.

Every board command leases the board from the LAB
service ([lab/service/README.md](../../lab/service/README.md)), which
runs each operation on the board: the board is used by one lease at a time,
for every checkout. When the command ends it finishes the lease: the service
resets the board into its image, which stops what the command left running.

- `flash` writes the segments through one espflash connection, skipping each
  one whose flash contents already match (MD5), the OTA selection last, and
  starts the image.
- `run` builds and writes the image, leaves the chip in the flasher stub,
  opens the console and resets the chip into the image with an RTS pulse, then
  reads until `OER-RESULT: pass …` (exit 0), `OER-RESULT: fail …` (1) or the
  timeout (2): `--timeout` (`90s`, `2m`: a number has its unit), or 30 s by default. The console goes to `target/fw/runs/<time>-<image>/log.txt`.
  An image whose manifest declares `console = "hil"` in
  `[package.metadata.open-radio]` prints no `OER-RESULT:`: `run` opens its
  HIL link instead and exits 0 when the built image's boot says Hello within
  the timeout, 2 otherwise; its verdict is its scenario's (`cargo hil run`).
- `run` and `monitor` follow the board over a reset of the whole chip, which takes its USB off
  the bus: the console that closed is opened again, without a reset, until ten openings in a row
  gave nothing. The line `fw: the console closed and was opened again` stands where it was; what
  the board wrote meanwhile is lost. A program that fails by its record at every start
  makes such a reset at the second failure behind another, the fourth, the eighth and so on.
- `flash`, `run` and `power-cycle` end their lease after the work and print
  the end beside its result: an end that left a resource unavailable, or
  was not heard, turns an exit 0 into 3 and leaves every other code as the
  work gave it.
- `monitor` opens the console without a reset: RTS is released before DTR.
  `--start` resets it into its flashed image first.
- `boards` lists each attached board, as the LAB service finds it, with the
  hub port found on the host and whether that port may be power-cycled (or
  why not).
- `power-cycle` switches the board's hub port off and on with `uhubctl`. The
  port is found on the host and switched only when the board is the one
  device below it and the stand file's hub policy allows it (the stand file,
  in `lab/router`). The board must leave USB while the port is off, or the
  port "did not cut power"; then it waits for the board to return.

## Instrumentation cfgs

`cfgs` prints the `--cfg` flags of the instrumentation classes a build of
the package compiles (its own list and those of the features it enables),
as `build` sets them, and builds nothing: CI type-checks each instrumented
image's default build and its build without default features with them.

## Sizes

`cargo fw sizes` compares the memory of image records (`report.json`) without building: `same`/`report`
exit 0, unreadable input or incompatible provenance exit 1; two builds of
one image with different features or instrumentation are incompatible. See the [summary format and
owner thresholds](../../build/image/build/README.md#size-summaries-and-verdicts).

With `--add-base`, each directory names one bundle with its `report.json`. This explicit
composition mode permits different image recipes and compares each SRAM section
and allocated stack against the sum of the baselines. Compiler, chip, target,
profile and compiler flags must still agree. The table lists each original
image, the allocation budget and the new composition; type/frame inventories
remain reports. No input summary or provenance is rewritten.
