# Repository layout

Where code and data live, and how packages are named. The dependency and
execution rules are in [architecture](architecture.md); a component's
README or its crate documentation covers its API.

## Roots

| Root | Contents |
| --- | --- |
| `tools/` | Host libraries and programs, grouped by domain; see [tools](../tools/README.md). A product crate's build recipe (`build.rs`, `[build-dependencies]`) depends on tools alone and compiles no crate of `soc/`, `protocols/`, `oer/`, `hil/` or `examples/` for the host; its code (`[dependencies]`) depends on no other tool. Of them only `tools/test/journal`, the register journal's test support, is a dependency of a product package: the HAL takes it, optionally, under its `test-support` feature, which only tests enable ([layer tests](../tools/test/layers/README.md#test-support)). |
| `analysis/` | What does this binary do: a general-purpose analyzer, ELF, RV32 decoding, lifting, value analysis and Blobray's command line over them. It names no vendor, no chip and nothing of this repository but `portable/`; what is specific to a vendor or to this repository lives in `tools/vendor/`, `cargo blobray` (`tools/vendor/blobray`) among it |
| `board/` | How does one speak with a board that is plugged into this computer: its identity (`identity`), and its port, console, resets and flash (`device`); see [board](../board/README.md). It knows of no stand file, lease or hub: those are `tools/lab/`'s, which stands on it |
| `portable/` | Libraries bound to no chip, no vendor, no radio and no image: values and time, formats and records, the architecture's instructions and volatile access, memory and the hand-over |
| `protocols/` | Radio and network formats, ports, cores, runtimes, host models and the HIL protocol and agent |
| `devices/` | The parts a package, a module or a board carries beside the SoC. Each `devices/<device>` is a unit that holds its parts: `facts/`, its facts (its type of the register model and the sources it cites, hand-written; the part's facts name the unit by its directory); `device/`, its sans-IO operations over a transport's interface of `portable/`, whose recipe renders the facts; and `model/`, its host model, which answers transactions as the facts say and names no chip. The driver that joins a device to a chip's blocks is the chip's |
| `ip/` | The blocks inside a SoC that name no chip. Each `ip/<vendor>/<unit>` is a unit that holds its parts: `facts/`, its facts, hand-written (its registers with their access forms, how its words divide among owners, the clocks, resets and interrupt outputs it asks its chip to bind, and the sources they cite); `block/`, its devices and their atoms, whose recipe renders the facts; and `model/`, its host model. The vendor is who defines the block's registers or commands, the maker or the body of the standard it follows, and the unit is named after its type, never after an instance. A chip's root names the units it has instances of; the instances, their bindings and the owners of their divisions are the chip's |
| `soc/` | The hardware layers of a chip: `<vendor>/family/` what every chip of the vendor's family shares, `<vendor>/<soc>/` one chip's register model, PAC, HAL, PHY, drivers, its own blocks and those with no facts of their own yet (`ip`), compositions, bootstrap and application entry (`app`) |
| `oer/` | The application entry an image uses (`oer`), its chip selected by the build |
| `examples/` | Examples on the application entry |
| `hil/` | Checks on hardware: images on the entry (`images/`), probes below it (`probes/`), test-only service vocabularies (`services/`), the HIL agent that probes and images mount (`agent/`) and one host program per scenario (`scenarios/`). A probe differs from a scenario only in what it is allowed to use. A probe may use an API of any level, `unsafe` and any other means it needs; a scenario uses only the public API. The work between the DUT and the host is done through the HIL protocol and the agent. |
| `docs/` | Cross-cutting documents; see the [index](README.md) |

## Workspace packages

Each path below contains a `Cargo.toml`. Braces list sibling package
folders. This inventory corresponds to `cargo metadata --no-deps`.

```text
analysis/{blobray, blobray-analysis, blobray-application, blobray-artifacts,
    blobray-domain, cli, elf, function-identity, profile,
    riscv-analysis, riscv-decode, riscv-execute, riscv-lift, riscv-model,
    riscv-program}/
board/{device, identity}/
tools/chip/{facts, profile, render}/
tools/hil/{cli, harness, link}/
tools/image/{build, bundle, checks, cli, compiler-facts, esp-idf, linker,
    stack, taken}/
tools/lab/{arbiter, board, cli, client, fixture, fixture-helpers, model,
    records, router, service}/
tools/link/script/
tools/os/{clock, durable, process, serial}/
tools/pins/{artifacts, cli}/
tools/registers/{cli, contracts, generate, model, shape}/
tools/repository/{checkout, command-tree, toolchain}/
tools/regulatory/generate/
tools/test/{journal, layers, ui-cases}/
tools/vendor/{blobray, cli, journal-run, lineage, provenance, run}/
portable/{address-space, aes-software, bounded, byte-registers, clock,
    command-port, crypto, curve-software, diagnostics, events, hand-over, hot, memory,
    mmio, receive-keeper, riscv, riscv-isa, settle, sync, time, time-virtual, trace,
    waker, wire}/
portable/embassy/time/
protocols/bridges/ieee80211-ethernet/
protocols/hil/{agent, protocol}/
protocols/ieee802/wire/
protocols/ieee80211/{runtime, wire}/
protocols/ieee80211/contracts/{port, security}/
protocols/ieee80211/core/{arbiter, datapath, installation, upper-mac}/
protocols/ieee80211/core/roles/{ap, sta}/
protocols/ieee80211/core/security/{cipher, rsn}/
protocols/ieee80211/testing/{conformance, model}/
protocols/network/{core, port, runtime, wire}/
protocols/network/testing/model/
protocols/radio/{coex, port, regulatory}/
devices/ap-octal-psram/{facts, device, model}/
devices/spi-nor-flash/{facts, device}/
ip/espressif/{aes, ecc, timg}/{facts, block}/
ip/espressif/ecc/model/
soc/espressif/esp32s31/{entry, hal, knowledge, pac}/
soc/espressif/esp32s31/drivers/{aes, brownout, cache, cpu-clock, ecc, flash, lp-clocks,
    psram, watchdog}/
soc/espressif/esp32s31/ip/{cache, hp-alive-sys, hp-sys, hp-sys-clkrst, i2c-ana-mst,
    iomux-mspi-pin, lp-ana, lp-aon-clkrst, lp-wdt, memspi2, memspi3, pmu, spi-mem-c,
    spi1-mem-c}/block/
soc/espressif/esp32s31/ip/{cache, memspi3, spi1-mem-c}/model/
soc/espressif/esp32s31/platform/{board, bootstrap, layout, runtime}/
soc/espressif/esp32s31/drivers/radio/phy/
soc/espressif/esp32s31/drivers/radio/ieee80211/port/
soc/espressif/esp32s31/drivers/radio/session/
soc/espressif/esp32s31/testing/models/
soc/espressif/family/{boot, entry}/
soc/espressif/family/drivers/{efuse, pmu, receive-list, regi2c, system-timer,
    usb-serial-jtag, watchdog}/
soc/espressif/family/registers/analog-i2c/
soc/espressif/family/platform/{bootstrap, executor, interrupt-table, layout, port,
    runtime}/
soc/espressif/family/radio/{coex, modem-clock, phy, power}/
soc/espressif/family/radio/ieee80211/policy/
oer/
hil/agent/
hil/images/aes/
hil/probes/{esp32s31-boot-smoke, esp32s31-case-c-sender, esp32s31-hart-extensions,
    esp32s31-ecc-facts, esp32s31-peer-overdue, esp32s31-profile-shares,
    esp32s31-rx-ring,
    esp32s31-timer-facts}/
hil/scenarios/{aes, ecc-facts, hart-extensions, profile-shares, radio-pair, timer-facts}/
hil/services/{aes, ecc-facts, hart-extensions, profile, profile-shares, radio-pair,
    timer-facts}/
```

Of Bluetooth LE and IEEE 802.15.4 the tree holds the register model's facts
(`soc/espressif/esp32s31/registers/`, what the PAC generates from them, the chip
knowledge and the vendor facts) and no code.
The last tree in which CI built both radios is the tag
`legacy-bluetooth-ieee802154-2026-11-15`.

Every package in the tree builds. The packages that stood outside the build
(ESP-NOW's `protocols/ieee80211/core/extensions/esp-now/`, the old Wi-Fi
path's images, scenarios and services, and the retained trace recorder) are
at the tag `legacy-unbuilt-2026-12-08`; the old path's own backend, station, radio
system and client are at `legacy-wifi-2026-11-20`.
The host replay of the PHY's searches for a minimum over recorded curves
(`tools/analysis/search-replay`) is at `legacy-search-replay-2026-12-22`.
The application entry's observation counters (`soc/espressif/family/entry/src/observe`)
are at `legacy-observe-2026-12-22`.

Inside built packages, files stay as sources outside their
crate's module tree:
- what no step of the current work reads: the wire's ESP-NOW formats
  (`extensions/espressif{.rs,/}`), NDP Announcement (`ndpa{.rs,/}`) and
  Trigger frames with HE control (`trigger{.rs,/}`), and the upper MAC's
  monitor channel sequence and policy (`monitor/channels.rs`).

## Data and supporting files

- `soc/espressif/family/facts/layers/` holds family and ISA fact layers. Their
  model (types, reading and queries) is the host tool `tools/chip/facts`:
  the facts are data about the chip, read on the host, and `soc/` holds
  what runs on the chip.
- `tools/chip/render/` holds the sources generated from the facts (the
  layouts, linker scripts, vector tables, entries, stacks and the boot
  chain's copies and clears) and the links of a chip's staged images. It is
  a crate of its own for the dependency's direction: it depends on the
  model (`tools/chip/facts`), never the reverse, so the readers of the
  model alone (the image tools, the lab, the pins, Blobray) build no
  render. Its readers are the build scripts of `soc/` and `hil/probes/`,
  each in one line, the image pipeline's link and `cargo registers
  generate`.
- `tools/link/script/` is the linker scripts' engine: a script as typed
  rows (regions with attributes, output sections with their requirement of
  memory, symbols, assertions), checked and rendered with each row's fact
  and file. It names no chip, family or vendor; the renders give it their
  rows.
- `soc/espressif/esp32s31/facts/` holds chip, module and board facts, partitions,
  ROM functions and stack budgets. `registers/` holds block types, layouts,
  the chip root, evidence and ownership policy, and `vendor/` holds artifact
  pins and generated facts.
- `soc/espressif/family/platform/executor/` contains the executor and its `bind!` macro,
  without a chip-specific feature or dependency. `soc/espressif/esp32s31/platform/runtime/`
  declares the `Esp32s31` executor binding over the HAL's platform port,
  alongside the chip's retained fault records and its platform, console and
  SAR/PWDET bindings.
- `soc/espressif/esp32c5/` contains `vendor/artifacts.toml` and `facts/` flash
  metadata and partitions for ESP-IDF peers; it contains no Rust package.
- `tools/lab/peers/` and `tools/vendor/references/` contain ESP-IDF projects, whose
  `firmware.toml` entries form the image catalog.
- `tools/lab/linux-net/` contains the network helper and pinned build inputs.
- The root `Cargo.toml` and `Cargo.lock` define one Rust workspace.
  `.cargo/config.toml` defines the host command aliases.
  `target/` holds rebuildable output; generated evidence stores and caches
  are described by the tools that own them.

## Chip crates

The family and each chip group first by subject, and a subject holds fixed
layers. A chip may hold a directory the family lacks: a family directory exists
only for code proved neutral.

| Word | Meaning |
| --- | --- |
| `ip/<block>` | A block of the chip's own, whose fields name other blocks of it (a clock and reset keeper, the pad mux), or one with no facts of its own yet, which becomes a unit of the root's `ip/` when it has them: `block/`, its devices and their atoms over its PAC partitions, on the PAC, the family's register vocabulary, `portable/` and the MMIO alone; and `model/`, its host model, which answers the writes to that block's words (the command port's model turns them into a transaction) |
| `hal` | Owners and hardware atoms over the PAC; one crate per chip; the chip's composition of its IP blocks |
| `drivers/`, a `driver` | Sequences and state over HAL atoms, a register port or IP blocks; a driver on IP blocks names no HAL item |
| `backend` | A chip's implementation of a protocol port |
| `engine` | Neutral logic of a protocol over its ports |
| `platform/` | Startup and execution |
| `testing/models` | The chip's composition of its units' host models (a bus on its clock, a port on the die the package wires to it), read by the tests of more than one crate; a product package takes it as a dev-dependency, the HAL under its `test-support` feature |

`soc/<vendor>/<soc>/hal/src/` groups its modules in `system`, `power`, `peripherals`
and `radio`; `peripherals` there holds a block's atoms, not its driver.
`soc/<vendor>/<soc>/drivers/radio/` holds the crates above the HAL's radio atoms: the PHY
driver, and under each protocol its port (`ieee80211/port`).

## Names

Every package is `oer-` and its whole path: `protocols/ieee80211/wire` is
`oer-protocols-ieee80211-wire`, `soc/espressif/esp32s31/hal` is
`oer-soc-espressif-esp32s31-hal`, `tools/image/cli` is `oer-tools-image-cli` and
`hil/probes/esp32s31-rx-ring` is `oer-hil-probes-esp32s31-rx-ring`. The
application entry (`oer/`) is `oer`. Rust imports replace hyphens with
underscores. A program called by name, such as the image linker, sets its
binary name with `[[bin]] name`. `cargo fw` names an image by its
directory: an example or a probe by it alone, a HIL
image as `hil-<directory>` (`hil-aes`).

## Layer roles

Each package under `soc/`, `protocols/hil/` and `hil/` (but `hil/probes/`) has one
role in `oer-tools-test-layers` that names its level
([architecture](architecture.md#layers)); a directory name grants nothing.
A protocol leaf named `hil` takes its role from the list. A package under a protocol's
`contracts/` is a protocol contract, which a backend may use, except
`contracts/port`, which keeps the port's role; `testing/conformance` is a
backend conformance suite and `testing/model` a reference model, and no
product package depends on either; and
`protocols/bridges/*` are bridges, which stand only on the codecs they
join. Each `protocols/network/*` package has an explicit layer in
`oer-tools-test-layers`: the network codec stands on `oer-portable-wire` and the
IEEE 802 wire (`protocols/ieee802/wire`) alone and the network contract on the
two. The IEEE 802 wire holds the addresses and the EtherTypes both the IEEE 802.11 and the
network codecs carry and stands on `oer-portable-wire` alone. A package
`devices/<device>/device` is a device: sans-IO, it stands on `portable/` alone, and
only a chip's driver on its blocks and the device's and the chip's models
depend on it. A package `ip/<vendor>/<unit>/block` is a unit's block: it stands
on `portable/` alone, its MMIO among it, and names no chip; the PAC depends on
it, which makes its instances and claims their words, and so do the HAL and the
chip's drivers on blocks. A unit's model (`devices/<device>/model`,
`soc/<vendor>/<soc>/ip/<block>/model`) is given its role by the path's
component: a device's model stands on its device and `portable/` alone,
a block's on the PAC, its block and the register journal; a product
package takes either only as a dev-dependency.

## Known deviations

- `protocols/ieee80211/runtime` and `protocols/network/testing/model` have a
  dev-dependency on `soc/espressif/family/radio/ieee80211/policy`.
- A normal dependency outside its role: `soc/espressif/esp32s31/hal` depends on
  `protocols/radio/coex`.
- HAL production files that wait or poll are listed with exact counts:
  modules of `system::boot`, `radio::ieee80211` and `radio::phy`.

The layer tests enforce the normal and build dependency exceptions, the
source-file inclusions and the HAL files in their own deviation lists. The
family-to-chip normal/build deviation list is empty. Development
dependencies above are separate from those lists.
