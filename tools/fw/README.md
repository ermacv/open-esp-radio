# `cargo fw`

Builds the staged images, writes them into a board's flash and runs
them to a verdict: the board plugged into this computer, with nothing installed and nothing
configured, or one of a laboratory. An image is named by its directory: an example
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
cargo fw flash <image> [--board <board>] [--direct] [--diagnostic] [--layout-seed <number>]
cargo fw run <image> [--board <board>] [--direct] [--timeout <time>] [--diagnostic] [--layout-seed <number>]
cargo fw monitor [<image>] [--board <board>] [--direct] [--start] [--for <time>] [--until <text>] [--level <level>] [--texts <texts.json>]
cargo fw reset [--board <board>] [--direct]
cargo fw boards [--direct]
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
it did, each before the board is held, and name the check, what broke it and by how much. They
are the frames of functions, the interrupt stacks, the task stacks and the bootstrap's, the
placement, the runtime's large copies, what its futures hold of their own and its loops that wait on cached memory
(`Enforced::for_a_board` of [the image checks](../../build/image/checks/README.md)). The panic budgets
only report. No image chooses its checks.

**The one exception is `--diagnostic` in the command**, for an image of `hil/probes` alone. It holds
for that command: nothing is refused, and the last line names the flag and the checks that the image
broke. A bundle built with it is written by `flash` with the flag again.

An interrupt stack without a proven bound (`partial + ?`) or above its budget
fails `build`, and so CI. A task stack without a proven bound and without the image's
declared size (`bytes`) fails the link; a declared size smaller than the known
part of the stack's need fails `build`, and what is not known is reported. The panic limits are
reports under every policy: `build` prints the panic counts by layer and hardware context, with their sites. `run` and
`flash` print one line where every check passed, the image, its size, its panic sites and its report, and the tables of
`build` where one did not. Missing or
malformed panic-budget declarations remain configuration errors. The goal
of zero runtime panics and the ban on new panic sites remain code rules.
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
([`oer-board-host-link`](../../board/host-link/README.md)): the ROM's text and the frames of
the bootstrap and of the program. What did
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

**Which board.** One that fits needs no name. Of several, `--board` names one by its MAC, its port or,
where this user has a [stand file](../../lab/router/README.md), its name there. `boards` lists them, and resets
none for it: a chip that nobody asked yet is `unknown`. **`--board any` is the first that comes free** of those that
fit; the command says which it took.

```
BOARD  MAC                CHIP      PORT
-      02:00:00:00:00:0A  esp32s31  /dev/ttyACM0
-      02:00:00:00:00:0B  unknown   /dev/ttyACM1
```

Only an ESP32-S31 is written or reset. A console that resets nothing is any board's.

**Which way.** On a computer without a laboratory the command opens the board's own port. Where the [LAB
service](../../lab/service/README.md) is installed it goes through it: under a lease, one user at a time for every
checkout, and in its turn. A service that does not answer is a refusal, which says why; `--direct` goes past it, on
purpose, and is refused for a board that the service lent. The whole table is [the way's](../../lab/access/README.md).

**The wait.** A board of a laboratory that is named, or `any`, is waited for without a bound. In a terminal one line
says how long already, how many are served before, who has the board, for which command and how long such work takes;
without a terminal there is a line for each change. Ctrl-C leaves the queue at once. On a board's own port nothing
waits: a board that is used is a refusal, which names its user.

A board is held by the command from its first act on it to its last, on either way. What was written runs on behind it. A
lease's end resets the board into its image, which stops what the command left running.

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
- A command that had a lease ends it after the work and prints
  the end beside its result: an end that left a resource unavailable, or
  was not heard, turns an exit 0 into 3 and leaves every other code as the
  work gave it.
- `monitor` opens the console without a reset: RTS is released before DTR.
  `--start` resets it into its flashed image first. `--for` ends it after a time (`10s`, `2m`), `--until` at the
  first line with a text, and exits 1 where none came. A watch with either is kept, as a `run` is.
- `reset` starts the flashed image again by an RTS pulse and prints the ROM's reset line. Its other ways, over JTAG or by a
  hub's power, are a laboratory's: `cargo stand board reset <board> --via <path>`.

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
