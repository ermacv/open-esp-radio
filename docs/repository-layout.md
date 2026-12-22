# Repository layout

Where code and data live, and how packages are named. The dependency and
execution rules are in [architecture](architecture.md); a component's
README or its crate documentation covers its API.

## Roots

| Root | Contents |
| --- | --- |
| `build/` | How does an image come of facts and code: the chips' facts, their model and renders (`chip/`), the register model (`registers/`), the linker scripts' engine (`link/`), the image's pipeline, checks and stack analysis (`image/`), the vendor's second stage and partitions an image is laid out for (`boot-chain/`), the regulatory table's render (`regulatory/`) and the pins of what comes from outside (`pins/`). It stands on `portable/`, `analysis/`, `tools/os` and `tools/repository`. A product crate's build recipe (`build.rs`, `[build-dependencies]`) names packages of `build/` alone and reaches nothing that opens a network or a vendor's file or starts a program (`pins/`, `image/esp-idf`, `tools/os/process`) |
| `analysis/` | What does this binary do: a general-purpose analyzer, ELF, RV32 decoding, lifting, value analysis and Blobray's command line over them. It names no vendor, no chip and nothing of this repository but `portable/`; what is specific to a vendor or to this repository lives in `tools/vendor/`, `cargo blobray` (`tools/vendor/blobray`) among it |
| `board/` | How does one speak with a board that is plugged into this computer: its identity (`identity`), and its port, console, resets and flash (`device`); see [board](../board/README.md). It knows of no stand file, lease or hub: those are `lab/`'s, which stands on it |
| `lab/` | Which boards does a laboratory have, who uses them and since when: the LAB service, its client and records, the stand's hub, router, fixtures and ESP-IDF peers; see [lab](../lab/README.md). It asks nothing of who has no laboratory |
| `tools/` | Is the repository in order, and do we agree with the vendor: the programs over the other roots and the checks, by domain; see [tools](../tools/README.md). `os/` and `repository/` stand under all host code. A product package's code (`[dependencies]`) takes of it only `tools/test/journal`, the register journal's test support: the HAL takes it, optionally, under its `test-support` feature, which only tests enable ([layer tests](../tools/test/layers/README.md#test-support)) |
| `portable/` | Libraries bound to no chip, no vendor, no radio and no image, in groups that answer one question each ([below](#the-groups-of-portable)) |
| `protocols/` | Radio and network formats, ports, cores, runtimes, host models and the HIL protocol and agent |
| `ip/` | The pieces of hardware that name no chip. Each `ip/<vendor>/<unit>` is a unit that holds its parts: `facts/`, its facts, hand-written (its registers and commands with their access forms, how its words divide among owners, what it asks of what carries it, and the sources they cite); `block/`, its devices and operations, whose recipe renders the facts; and `model/`, its host model. A unit is a block inside a SoC, whose instances, their bindings and the owners of their divisions are the chip's, or a part that a package, a module or a board carries beside the SoC (its type says `space = "byte-registers"`), whose operations are sans-IO over a transport's interface of `portable/` and whose driver, which joins it to a chip's blocks, is the chip's. The vendor is who defines the registers or commands, the maker or the body of the standard it follows, and the unit is named after its type, never after an instance |
| `soc/` | The hardware layers of a chip: `<vendor>/family/` what every chip of the vendor's family shares, `<vendor>/<soc>/` one chip's register model, PAC, HAL, PHY, drivers, its own blocks and those with no facts of their own yet (`ip`), compositions, bootstrap and application entry (`entry`) |
| `oer/` | The application entry an image uses (`oer`), its chip selected by the build |
| `examples/` | Examples on the application entry |
| `hil/` | Checks on hardware: images on the entry (`images/`), probes below it (`probes/`), test-only service vocabularies (`services/`), the HIL agent that probes and images mount (`agent/`), one host program per scenario (`scenarios/`) and what they run by on the host (`host/`: the link, the harness and `cargo hil`). A probe differs from a scenario only in what it is allowed to use. A probe may use an API of any level, `unsafe` and any other means it needs; a scenario uses only the public API. The work between the DUT and the host is done through the HIL protocol and the agent. |
| `docs/` | Cross-cutting documents; see the [index](README.md) |

The host's roots stand on one another in one direction: `portable/`, `analysis/`,
`build/`, `board/`, `lab/`, `hil/host/`; the programs of `tools/` stand on all.
`cargo metadata --no-deps` lists the packages.

## The groups of `portable/`

| Group | The question | Holds | What its path says |
| --- | --- | --- | --- |
| `values/` | What is data said in? | bounded values, time, wire formats, addresses, byte registers, the names of RISC-V | anybody may name it |
| `ports/` | What do the surroundings give? | the clock and its timers, a driver's bounded settle, a command port | a sans-IO core names none |
| `records/` | What is told outside? | events, traces, diagnostics | the product reads none back |
| `crypto/` | Who computes, and by which contract? | the engine's contract and what is computed over it, the software engines | `software/` alone takes a cipher from outside |
| `memory/` | Where does it lie, and who may touch it now? | placement, memory shared with DMA, the hand-over between contexts, the waker | a home of `unsafe` |
| `machine/` | How is the processor spoken to? | its instructions, volatile registers, a function's place | hardware layers alone name the first two, whose `unsafe` it holds |

Each group stands on `values/` and on itself, which the layer tests hold. A
library that answers none of the questions lies with its reader.
`portable/embassy/time`, the adapter of the executor's clock, stands outside the
groups.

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
  model (types, reading and queries) is the host's `build/chip/facts`:
  the facts are data about the chip, read on the host, and `soc/` holds
  what runs on the chip.
- `build/chip/render/` holds the sources generated from the facts (the
  layouts, linker scripts, vector tables, entries, stacks and the boot
  chain's copies and clears) and the links of a chip's staged images. It is
  a crate of its own for the dependency's direction: it depends on the
  model (`build/chip/facts`), never the reverse, so the readers of the
  model alone (the image tools, the lab, the pins, Blobray) build no
  render. Its readers are the build scripts of `soc/` and `hil/probes/`,
  each in one line, the image pipeline's link and `cargo registers
  generate`.
- `build/link/script/` is the linker scripts' engine: a script as typed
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
- `lab/peers/` and `tools/vendor/references/` contain ESP-IDF projects, whose
  `firmware.toml` entries form the image catalog.
- `lab/linux-net/` contains the network helper and pinned build inputs.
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
`oer-soc-espressif-esp32s31-hal`, `tools/fw` is `oer-tools-fw` and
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
`oer-tools-test-layers`: the network codec stands on `oer-portable-values-wire` and the
IEEE 802 wire (`protocols/ieee802/wire`) alone and the network contract on the
two. The IEEE 802 wire holds the addresses and the EtherTypes both the IEEE 802.11 and the
network codecs carry and stands on `oer-portable-values-wire` alone. A package
`ip/<vendor>/<unit>/block` is a unit's block: it stands on `portable/` alone, its
MMIO among it, and names no chip; the PAC depends on it, which makes its
instances and claims their words, and so do the HAL and the chip's drivers on
blocks. A unit whose facts say that it lies beside the SoC takes no MMIO and no
instructions, and the PAC does not depend on it. A model
(`ip/<vendor>/<unit>/model`, `soc/<vendor>/<soc>/ip/<block>/model`) is given its
role by the path's component: a unit's stands on its unit, `portable/` and the
register journal, a chip's block's on the PAC, its block and the journal; a
product package takes either only as a dev-dependency.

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
