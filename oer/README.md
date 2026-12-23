# oer

What an application may name: the one package of this repository it depends on, with the
capabilities it needs as features (`console`, `network`). The crate is names, each
listed, and holds no code of its own but `println!`. The image pipeline selects the
board's chip (`esp32s31`, exactly one) and links the image for it.

A program begins at `fn main(chip: Chip) -> !`, which is given the chip whole, once. Its
start is one module, `start.rs`, and **that module alone names the chip**, by
`oer::esp32s31`: another chip is another start beside the same application. Everything
else takes what the start hands over, by a trait or by a type of `oer::time` and
`oer::network`.

```rust
use oer::esp32s31::{BOOT_HART, Chip, InterruptTable, Root, StartFault, console, reset_causes};

oer::esp32s31::entry!(main);

fn main(chip: Chip) -> ! {
    let Err(fault) = start(chip);
    fault.record_and_reset()
}

fn start(chip: Chip) -> Result<Infallible, StartFault> {
    let (chip, irq, mut hart) = chip.adopt(InterruptTable)?;
    let timer = chip.system_timer;
    let time = hart.start_timer(timer.counter, timer.comparators, irq.alarm, timer.alarm1)?;
    let (mut console, _pads) = console::open(hart.router(), irq.console_usb)?;
    let app = pin!(async { report::run(&mut console, time.timer()).await });
    let lines = chip.software_interrupts;
    hart.run(&time, chip.watchdogs.rtc, lines.line0, irq.wake, lines.irq0, Root::new(app))
}
```

The steps are the composition's
([start](../soc/espressif/esp32s31/composition/README.md)): each takes what it needs from
the one before, and refuses with one type, `StartFault`, for what no build can know. Until
the executor runs there is no level that could handle a failure, so `main` records it and
resets the chip. A program that runs ends by a policy of its own, in one function beside
its `start`.

Three images begin so: [`formatted-text`](../examples/README.md),
[`hil-aes`](../hil/images/aes/README.md) and [`hil-network`](../hil/images/network/README.md).

## What it names

| Module | What | Who reads it |
| --- | --- | --- |
| `time` | `Clock`, `Timer`, `Duration`, `Instant`: the time as a trait, so that a caller names no chip | an application's own code |
| `network` (`network`) | the network core and its runtime (`core`, `runtime`), what a port of theirs is written in (`ethernet`), the frames' and addresses' types (`wire`) | an image with a network |
| `print` and `println!` | one line on the early console | any module |
| `esp32s31` | the start: `entry!`, `Chip`, `Hart0`, `StartFault`, `Time` and `Timer`, what a program observes at its own end (`Controller`, `Nothing`), the reset's causes, the generator (`Entropy`), the first right to a place (`First`), the interrupt table and a root | `start.rs` |
| `esp32s31::console` (`console`) | the USB Serial/JTAG's byte stream and its opening | `start.rs` |
| `esp32s31::aes` | the AES accelerator as one synchronous AES-128 engine | `start.rs` |
| `esp32s31::Cycles` (`network`) | the hart's cycles, by which a network counts its work | `start.rs` |

A name enters with its first reader. What a hart counts of its own work has none: a
program that asks reads the cycles and the retired instructions from
`oer-portable-machine-riscv`, the cache's counters from `chip.cache_counters` and the idle
account from the executor, as the probes do.

## A line

`println!("ipv4 {}/{}", Ipv4(address), prefix)` writes a typed line
(`oer_portable_records_diagnostics::typed_line!`): the format's static pieces and the
values, which the host prints; the target formats nothing. `cargo fw run` reads an
application's verdict from such a line (`OER-RESULT: `). A hole is a bare
`{}`; `Hex` and `Ipv4` choose a value's text, and an error that describes
itself as a diagnostic path is the last value.

| Limit | Value |
| --- | --- |
| A line | 8 segments (holes and non-empty pieces), 7 value words, 6 pieces of 96 bytes together, all checked when it compiles; an error's path, the last value, past the line's room is marked `line-truncated` |

It uses the early writer, which waits for room within its budget per line. Once a program
opened the console the early writer writes nothing and the line answers `false`; a fatal
note finds the block held too, is kept, and is said by the next boot.

## Interrupts (ESP32-S31)

| Entry | Line | Level |
| --- | --- | --- |
| hart 0's executor's wake | 40 | 1 |
| its alarm (system timer comparator 1) | 41 | 1 |
| the console (`console`) | 42 | 1 |

An entry no driver binds routes no source. An image on `oer` runs on hart 0. One that
needs a table of its own, another level or a second hart is a probe today.

```console
cargo test -p oer
cargo lint -p oer
cargo clippy -p oer --target riscv32imafc-unknown-none-elf --features esp32s31,console,network
```
