# oer

What an application may name: the one package of this repository it depends on, with the
capabilities it needs as features (`console`, `host-link`, `network`, `second-hart`, `station`, `access-point`). The crate is names, each
listed, and holds no code of its own. The image pipeline selects the
board's chip (`esp32s31`, exactly one) and links the image for it.

A program begins at `fn main(chip: Chip) -> !`, which is given the chip whole, once. Its
start is one module, `start.rs`, and **that module alone names the chip**, by
`oer::esp32s31`: another chip is another start beside the same application. Everything
else takes what the start hands over, by a trait or by a type of `oer::time` and
`oer::network`.

```rust
use oer::esp32s31::{Chip, InterruptTable, Interrupts, Root, StartFault, Time, Waits, console};

oer::esp32s31::entry!(main);

fn main(chip: Chip) -> ! {
    let Err(fault) = start(chip);
    fault.record_and_reset()
}

fn start(chip: Chip) -> Result<Infallible, StartFault> {
    let last = chip.last();
    let (chip, irq, hart) = chip.adopt(InterruptTable)?;
    let Interrupts { wake, alarm, console_usb } = irq;
    let time = Time::start(chip.system_timer)?;
    let waits = Waits::new();
    let own = hart.waits(&waits, time.clock, alarm, time.alarm1);
    let timer = own.timer();
    let (_clocks, shares) = chip.clocks.running();
    let mut console = console::device(&hart, console_usb, shares.console)?;
    let on_hart = hart.on_hart();
    pinned!(app = async {
        let mut console = console.on(&on_hart, &timer).await;
        report::run(console.stream(), timer, last.cause()).await
    });
    let lines = chip.software_interrupts;
    hart.run(own, chip.watchdogs.rtc, lines.line0, wake, lines.irq0, Root::new(app))
}
```

The steps are the composition's
([start](../soc/espressif/esp32s31/composition/README.md)): each takes what it needs from
the one before, and refuses with one type, `StartFault`, for what no build can know. Until
the executor runs there is no level that could handle a failure, so `main` records it and
resets the chip. `chip.last()` tells how the last start ended and how many came in a row
since one that called itself well: what to do then is the program's policy. A program that
runs ends by its own word alone, `restart_chip` or `program_fault`. The bootstrap hands the
chip over with its watchdog armed and fed: `main` has nine seconds to `adopt`, which arms the
program's own. Hart 0 alone feeds it: a program that runs hart 1 asks it now and then, since
a hart 1 that hangs or locks is ended by nothing else.

A program says that it is well (`Well`) once it does what it is for; the HIL's agent says it for
its images. A failure of a start that said so is no failure of a row. At the second failure by
its own record behind another, the fourth, the eighth and so on, the whole chip is reset and
leaves USB for a moment.

Eleven images begin so: [`formatted-text`](../examples/README.md), [`log`](../examples/README.md), [`station`](../examples/README.md),
[`hil-access-point`](../hil/images/access-point/README.md), [`hil-access-point-two-harts`](../hil/images/access-point-two-harts/README.md), [`hil-aes`](../hil/images/aes/README.md), [`hil-station`](../hil/images/station/README.md), [`hil-station-two-harts`](../hil/images/station-two-harts/README.md), [`hil-station-and-access-point`](../hil/images/station-and-access-point/README.md), [`hil-network`](../hil/images/network/README.md) and
[`hil-network-two-harts`](../hil/images/network-two-harts/README.md).

## A second hart

An image declares its harts (`[package.metadata.open-radio] harts = { boot = {}, 1 = {} }`) and takes
the feature `second-hart`, or `network-on-hart-1` where the network behind its radio runs there. `chip.adopt_both::<Second>(InterruptTable)` brings hart 1 up and
gives it at rest; `secondary::second!` names what the program runs there and what it lends
it, and `Hart1::run` begins a run, which ends when that function returns. Its executor's
alarm is `secondary::HartAlarm1`, which `Hart1::alarm` makes of a comparator: the run waits by it
and gives it back. The places by which
the harts hand something over lie in the SRAM: `secondary::placed_static!` puts them there.
A buffer handed over lies where its owner chose.

## What it names

| Module | What | Who reads it |
| --- | --- | --- |
| `time` | `Clock`, `Timer`, `Duration`, `Instant`: the time as a trait, so that a caller names no chip | an application's own code |
| `network` (`network`) | the network core and its runtime (`core`, `runtime`), what a port of theirs is written in (`ethernet`), the frames' and addresses' types (`wire`) | an image with a network |
| `esp32s31` | the start: `entry!`, `Chip`, `Hart0`, `StartFault`, `Time`, `Waits` and `Timer`, what a program observes at its own end (`Controller`, `Nothing`), how the last start ended (`Last`, `End`) and where each hart stood (`Stood`, `Lockup`, `Exception`), the program's own word of this one (`Well`, `program_fault`, `restart_chip`), the generator (`Entropy`), the first right to a place (`First`), the interrupt table and a root | `start.rs` |
| `esp32s31::secondary` (`second-hart`) | hart 1: `second!`, the hart at rest, in a run and on itself (`Hart1`, `Hart1Running`, `OnHart1`), its executor's alarm and a place in the SRAM (`placed_static!`) | `start.rs` |
| `host_link` (`host-link`) | what a program and its host say to each other: `log!` and its lanes, `service!`, `messages!`, the values of a line ([the link](../protocols/host-link/device/README.md)) | whoever logs or serves |
| `esp32s31::host_link` (`host-link`) | the link over the console: `serve`, what it is mounted with, the boot's identity | `start.rs` |
| `esp32s31::console` (`console`) | the USB Serial/JTAG as a device, and its byte stream while it is on | `start.rs` |
| `esp32s31::aes` | the AES accelerator as one synchronous AES-128 engine | `start.rs` |
| `esp32s31::brownout` | the brownout detector's switch off and on again; a program has it on from its start | whoever may sink the supply |
| `radio` (`radio`, which either role brings) | what a radio of Wi-Fi counts, whatever its role is: what it refused of what it received, the MAC's counters, the chains that it sent; and the radio's handle (`Radio`), its stop | who asks an image's radio |
| `station` (`station`) | a Wi-Fi station as an application names it: its network and secrets, the application's numbers, its handle (`Station`) and its watch (`StationWatch`, of `Standing`), and the secret of a network made of its password (`Asker`) | an application with a station |
| `esp32s31::station` (`station`) | the station's start and its parts, each for a root: the radio's session, the controller and the engines it is lent (`engines`), the curve's engine, the network's port ([what it is made of](../soc/espressif/esp32s31/ieee80211/README.md)) | `start.rs` |
| `access_point` (`access-point`) | an access point as an application names it: its network and secrets, the application's numbers, its handle (`AccessPoint`) and its watches: where it stands (`NetworkWatch`, of `NetworkStands`) and who is on it (`ClientsWatch`, of `Clients`) | an application with an access point |
| `esp32s31::access_point` (`access-point`) | its start and its parts, as the station's | `start.rs` |
| `esp32s31::station_and_access_point` (`station-and-access-point`) | the start of a radio of both, and its parts: a network and a port of each, one session and one task of both controllers. An image has one of the three | `start.rs` |
| `esp32s31::sampler` (the class `profile`) | the sampler of the program counter, at rest, and where its memory lies | `start.rs` of an image that a run profiles |
| `esp32s31::Cycles` (`network`) | the hart's cycles, by which a network counts its work | `start.rs` |

A name enters with its first reader. Two stand here before theirs, since a product has no
other way to them: `End` and `restart_chip`, which a probe reads below `oer`. What a hart counts of its own work has none: a
program that asks reads the cycles and the retired instructions from
`oer-portable-machine-riscv`, the cache's counters from `chip.cache_counters` and the idle
account from the executor, as the probes do.

## A log

A running program says a line by `log!(lane, Info, "ipv4 {}/{}", Ipv4(address), prefix)`, on a lane of
its task's own, and the link tells it to the host
([a log](../protocols/host-link/device/README.md#a-log)). `cargo fw monitor` shows it.

## A line of the start

Before its console's device exists a program says a line by the same macro on the early writer:
`log!(early(&mut chip.console, &time.clock), Info, "up after {} us", took)`, where `early` is
`esp32s31::host_link`'s. Such a line goes out at once, by the lane 0. It waits for room within a
fixed bound and answers whether it went out whole (`Written`); one that did not is lost and
counted, and the next line, or the link, tells the host how many. `cargo fw run` reads an
application's verdict from a line that begins with `OER-RESULT: `, of any lane.

`chip.console` is a value with one owner. A start lends it to what says a line and gives it whole
for the console's device (`esp32s31::console::device`); after that a line by it does not compile.
No path that ends the program says anything: `program_fault` and a start that refuses write their
reason, and the next start says it once it has adopted the chip.

## Memory that two harts share

A program's own statics lie in the PSRAM, behind the data cache, unless it places them
elsewhere. **On two harts nobody waits in a loop for a word there**: a flag that one hart
sets and the other polls is such a loop. While a hart loads one cached address again and
again, the other hart's access that the cache does not hold may stand for up to 1 ms, or end
in an access fault at a good address. A hart waits for the other by a wake, whose mark lies
in SRAM; what both write lies there too.

SOURCE(esp32s31): ESP_IDF_ISSUE_19369_DCACHE_ARBITRATION. A case of ours that polls so on
purpose did not show it (HW_S31_DCACHE_ARBITRATION_20261224).

## Interrupts (ESP32-S31)

| Entry | Line | Level |
| --- | --- | --- |
| hart 0's executor's wake | 40 | 1 |
| its alarm (system timer comparator 1) | 41 | 1 |
| the console (`console`) | 42 | 1 |
| hart 1's own line (`second-hart`) | 40 of hart 1 | 1 |
| its executor's alarm (`second-hart`, system timer comparator 0) | 41 of hart 1 | 1 |

An entry no driver binds routes no source. An image that needs a table of its own or
another level is a probe today.

```console
cargo test -p oer
cargo lint -p oer
cargo clippy -p oer --target riscv32imafc-unknown-none-elf --features esp32s31,console,network
```
