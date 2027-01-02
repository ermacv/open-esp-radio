# Repository layout

Where code and data live, and how packages are named. The dependency and
execution rules are in [architecture](architecture.md); a component's
README or its crate documentation covers its API.

## The rule

**A folder is what its code knows. A package lies with the most specific thing
it knows.** Three steps give a place to any package:

1. **Who runs it?** The chip, the developer's computer, or both sides of one
   check.
2. **What is the most specific thing it knows?** That is its root, and inside
   the root its folder, by the same question.
3. **It joins two things that do not know each other?** It lies above both.

What knows less is used by what knows more, never the reverse. So the roots
have one order, and no two folders of one level use each other in a circle.
In doubt: what in the world must change for this code to change?

An interface that two sides agree on, so that neither knows the other, is a
package of its own under its subject's `contracts/`, and is called by no other
word, but that its trait may be called a port, what one side fulfils. The subject is the side that knows less: what a chip's driver fulfils for
Wi-Fi is `protocols/ieee80211/contracts/lower-mac`, what computes a cipher
`portable/crypto/contracts/engine`. A trait that one package declares for its own
need stays in it.

A contract is what the two sides of one program are compiled against. A form that
crosses between two programs, a frame, a file or a record, is no contract: it is
its subject's format (`protocols/ieee80211/wire`, `protocols/host-link/wire`,
`lab/records`, `build/image/taken`).

A value that proves something has private fields, so the code that alone may make
it lies in its package, whatever else the package is. The two computations that
end in a point of the curve lie in the engine's contract, which stays a contract.
The router that gives the proof of a bound interrupt is a mechanism, with a table
and vectors of its own that every driver uses, so its package lies beside the
family's `contracts/` and not in it (`interrupt-table`). Where a block of `unsafe`
relies on a proof and another package sees what the proof claims, the proof's
constructor is `unsafe` and that package calls it: the block for a buffer the
hardware let go, the runtime for the hand-off between the stages, the interrupt
table for the hart its entry runs on. Where no block relies on it, the value's
package gives the other a key to make it with, and nothing is `unsafe`
(`PortKey` of the lower MAC's contract).

## Roots

| Root | It knows | It changes when |
| --- | --- | --- |
| **On the chip** | | |
| `portable/` | nothing outside: how we say a value, lend memory, compute, speak to the processor, in groups that answer one question each ([below](#the-groups-of-portable)) | we find a better way to write programs |
| `ip/` | one piece of hardware, whatever carries it ([units](#units)) | the block has a new version |
| `protocols/` | a standard, or an agreement of two sides: radio and network formats, contracts, cores, runtimes, host models, the HIL protocol and agent | the standard changes |
| `soc/` | a chip: `<vendor>/<soc>/`; what the chips of a vendor's family share: `<vendor>/family/` ([chip crates](#chip-crates)) | there is another chip |
| `oer/` | what an application may ask for; the build selects its chip | applications need more |
| `examples/` | one application | |
| **On the developer's computer** | | |
| `host-os/` | this computer's system: its files, programs, serial ports, waits, a command line; see [host-os](../host-os/README.md) | we support another system |
| `analysis/` | binaries: ELF, RV32 decoding, lifting, value analysis, Blobray's command line over them. It names no vendor, no chip and nothing of this repository but `portable/` | a format or an instruction set grows |
| `build/` | how an image is made of facts and code; see [build](../build/README.md) | the making changes |
| `board/` | one board plugged into this computer: its identity, port, console, resets and flash; see [board](../board/README.md). No stand file, lease or hub | boards are reached in another way |
| `lab/` | a laboratory: its boards, who uses them and since when, its hub, router, fixtures and ESP-IDF peers; see [lab](../lab/README.md). It asks nothing of who has no laboratory | the laboratory changes |
| `tools/` | several of these at once: the everyday command, the comparison with the vendor, the checks of the repository; see [tools](../tools/README.md) | the repository's own life changes |
| **On both** | | |
| `hil/` | what is checked on hardware, both sides of a check side by side: images on `oer` (`images/`), probes on the composition itself (`probes/`), test-only service vocabularies (`services/`), what the images with a network have in common (`echo/`) and the numbers of that network, which `cargo passes` reads too (`plan/`), the HIL agent that probes and images mount (`agent/`), one host program per scenario (`scenarios/`) and what they run by on the host (`host/`: the link, the harness, the judge of a capture of the air and `cargo hil`) | we check something else |
| `docs/` | cross-cutting documents; see the [index](README.md) | |

The order: `portable`, `ip`, `protocols`, `soc`, `oer`, `examples`, `host-os`,
`analysis`, `build`, `board`, `lab`, `hil`, `tools`. A package uses its own root
and those before it; the chip's roots come first, so no code of a chip uses the
computer's, nor does that of `hil/`, which stands late for its host side (its role
refuses it). The computer's code may use a chip's: the host's side of the HIL its
protocol, the comparison with the vendor our PHY. `host-os/` and `analysis/` stand on
`portable/` alone, and `build/` uses no code of a chip but in tests that hold what
it makes against that code. A package's tests keep the order
too, so a test that joins two packages lies with the one that knows more; only
the runner of compile-fail cases (`tools/test/ui-cases`), which knows no package,
is taken by the tests of every root.

A build recipe (`build.rs`, `[build-dependencies]`) is another relation: it
runs on the computer while a crate of the chip is built. It names packages of
`build/` alone, compiles no crate of `soc/`, `protocols/`, `oer/`, `hil/` or
`examples/`, and reaches nothing that opens a network or a vendor's file or starts
a program (`build/pins/`, `build/image/esp-idf`, `host-os/process`).

Data is not run, so it lies with the thing it tells of: a chip's facts in
`soc/`, a unit's in `ip/`, a stand's record of a fact beside that fact.

| What | Where | Why |
| --- | --- | --- |
| a serial flash's commands and words | `ip/jedec/spi-nor` | it knows one part, no chip |
| that flash on the S31's controllers | `soc/espressif/esp32s31/drivers/flash` | it knows the chip |
| a checksum the image's maker and the chip's loader need | `portable/values/checksum` | it knows nothing outside |
| a power in dBm, of a block's word and of a frame's element | `portable/values/power` | it knows nothing outside |
| a voltage, of a regulator's level and of what a memory runs at | `portable/values/voltage` | it knows nothing outside |
| a time drawn by chance, that not all speak at once | `portable/time/chance` | it knows a span and nothing outside |
| a clock a test moves by hand | `portable/time/model` | it stands in for the time's contract |
| writing an image to a plugged board | `board/device` | one board, no laboratory |
| `cargo fw flash` | `tools/fw` | it joins the making, the board and the laboratory |
| the laboratory's router | `lab/router` | its equipment |
| libphy against our PHY | `tools/vendor/run` | it joins the vendor's binary and our code |
| an IP packet's priority as Wi-Fi's | `protocols/bridges/` | it joins two standards |
| a board's memory and pins, as an image needs them | `soc/<vendor>/<soc>/board` over `facts/boards/` | it is a fact of what carries the chip; the root `board/` is a board on this computer |

`cargo metadata --no-deps` lists the packages.

### Units

Each `ip/<vendor>/<unit>` is a unit that holds its parts: `facts/`, its facts,
hand-written (its registers and commands with their access forms, how its words
divide among owners, what it asks of what carries it, and the sources they
cite); `block/`, its devices and operations, whose recipe renders the facts;
where users that may not know a register need it, or the hardware and its driver share a
list, the order in which the block's words are reached (`systimer/access-order/`) or the list
is kept (`wifi-mac/receive-order/`), over `portable/` alone, without `unsafe` and without a
register, for which `block/` has the atoms; where no chip is needed to say it, `driver/`, its sequence, waits and failure over
`block/`, which asks for what lies in other blocks' words (a power, a gate, a reset, a rate) by an
interface of `block/` that the chip fulfils (`ecc/driver/`); and, where a test needs one, `model/`, its host model. A unit is a block inside a SoC, whose instances, their
bindings and the owners of their divisions are the chip's, or a part that a
package, a module or a board carries beside the SoC (its type says `space =
"byte-registers"`), whose operations are sans-IO over a transport's interface of
`portable/` and whose driver, which joins it to a chip's blocks, is the chip's.
The vendor is who defines the registers or commands, the maker or the body of the
standard it follows, and the unit is named after its type, never after an
instance.

**What makes a block a unit is that other chips have it too**, as it is or in another version, and not whom it
serves: a DMA controller and the gates of a modem's clocks are units, though their lines lead to other
blocks. The unit that needs such a line names it by a role, and the chip joins the two. A block that every
chip has of its own, since its words count that chip's blocks, stays the chip's. What such keepers have in
common, how a gate or a reset is moved, is written once and is no block. Where the words of two chips' blocks
differ, they are two versions of the type: a unit has no condition on a chip.

## The groups of `portable/`

| Group | The question | Holds | What its path says |
| --- | --- | --- | --- |
| `values/` | What is data said in? | bounded values, wire formats, a checksum, addresses in memory, a counter's ticks | anybody may name it |
| `time/` | What time is it, and who waits? | the values of a clock's domain; its contracts, a clock with its timers and a driver's bounded settle; virtual time (`model`) | a sans-IO core names its values alone |
| `machine/` | How is the processor spoken to? | the names of an ISA, its instructions, volatile registers; the registers' journal (`model`) | hardware layers and the image's checks alone name the instructions and the registers, whose `unsafe` it holds |
| `memory/` | Where does it lie, and who may touch it now? | placement, a function that runs without the cache (`uncached`), memory shared with DMA, the hand-over between contexts, the waker | a home of `unsafe` |
| `bus/` | How is a device beside the chip spoken to? | its contract, a command port; the fields of byte registers | a device's operations name no chip |
| `crypto/` | What is computed, and by whom? | its contract, an engine; the modes over it; the software engines | `software/` alone takes a cipher from outside |
| `records/` | What is told outside? | its contract, an event sink; traces, diagnostics | the product reads none back |

A group is a subject, and holds all of it: a subject's interfaces are its
`contracts/`, and what stands in for it in a test is its `model`, which a product
takes for tests alone. A group stands
on `values/` and on itself, which the layer tests hold; `machine/model`, whose
devices take time, stands on the time's too. A test is a reader as any other: the
software curve serves the tests of four packages. A library that answers none
of the questions lies with its reader. A group may name `core::task::Waker`,
which is the language's; it names no executor but in what is left
[below](#known-deviations).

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
The former application entry's observation counters (`soc/espressif/family/entry/src/observe`)
are at `legacy-observe-2026-12-22`.

Inside built packages, files stay as sources outside their
crate's module tree:
- what no step of the current work reads: the wire's ESP-NOW formats
  (`extensions/espressif{.rs,/}`), NDP Announcement (`ndpa{.rs,/}`) and
  Trigger frames with HE control (`trigger{.rs,/}`), and the upper MAC's
  monitor channel sequence and policy (`monitor/channels.rs`).

## Data and supporting files

- `soc/espressif/family/facts/layers/` holds the family's layer of the facts. Their
  model (types, reading and queries) is the host's `build/chip/facts`:
  the facts are data about the chip, read on the host, and `soc/` holds
  what runs on the chip.
- `build/chip/render/` holds the sources generated from the facts (the
  layouts, linker scripts, vector tables, entries, stacks and the boot
  chain's copies and clears) and the links of a chip's staged images. It is
  a crate of its own for the dependency's direction: it depends on the
  model (`build/chip/facts`), never the reverse, so the readers of the
  model alone (the pins, the boot chain, the chip profile, Blobray) build
  no render. Its readers are the recipes of `soc/` and `hil/probes/`, the
  image pipeline with its checks and its stack analysis, and the register
  model.
- `build/image/` is the image pipeline. What it must know of a role's
  frames it asks a program that lies above it: it finds the role's program
  by the package manifests (`[[package.metadata.passes]]`, whose `plays` is
  the role), builds it, and starts the host tool that the same table names
  by `runs-by`. So no package of `build/` depends on one that runs a radio,
  and the two meet in the form of `build/image/path` alone.
- `build/link/script/` is the linker scripts' engine: a script as typed
  rows (regions with attributes, output sections with their requirement of
  memory, symbols, assertions), checked and rendered with each row's fact
  and file. It names no chip, family or vendor; the renders give it their
  rows.
- `soc/espressif/esp32s31/facts/` holds the facts of the chip, its ROM, its parts,
  modules and boards, and the stack budgets. `registers/` holds block types,
  layouts, the chip root, evidence and ownership policy, and `vendor/` holds
  artifact pins, the vendor SDK's second stage and partitions, and generated
  facts.
- `soc/espressif/family/platform/executor/` contains the executor and its `bind!` macro,
  without a chip-specific feature or dependency. `soc/espressif/esp32s31/composition/`
  declares the `Esp32s31` executor binding over the chip's platform (`esp32s31/platform`),
  alongside what the chip adds to the runtime's fault records and its platform and
  console bindings.
- `soc/espressif/esp32c5/` contains `vendor/`, its artifacts' pins and partitions,
  and `facts/`, its flash metadata, for ESP-IDF peers; it contains no Rust
  package.
- `lab/peers/` and `tools/vendor/references/` contain ESP-IDF projects, whose
  `firmware.toml` entries form the image catalog.
- `lab/linux-net/` contains the one-time setup of the laptop's radio and the pinned build
  inputs of its programs.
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
| `soc/<vendor>/<soc>/ip/<block>` | A block of the chip's own, whose words are the list of this chip's blocks (the keepers of its clocks, resets and power, the pad mux, the fuses' map), or one that has no facts or no render of its own yet, which becomes a unit of the root's `ip/` when it has both, never before: `block/`, its devices and their atoms over its PAC partitions, on the PAC, the facts (the chip's `knowledge`), `portable/` and the MMIO alone; and `model/`, its host model, which answers the writes to that block's words (the command port's model turns them into a transaction) |
| `root` | The one claim of a chip and its split into owned parts for the bootstrap and for a program; the blocks joined with what the chip has around them; the names of the PAC that what lies above takes. One crate per chip |
| `drivers/`, a `driver` | Sequences and state over a block's atoms, a register port or IP blocks; a driver on IP blocks names no item of the root |
| `backend` | Who fulfils a protocol's contract: a chip's driver or a host model |
| `engine` | Who computes behind a contract: the data plane over the lower MAC's; software or a block over the cipher's |
| `policy` | In a family's `radio/<protocol>/`: the family's values behind a core's seam, above the port; it names no driver and nothing of the root |
| `contracts/` | What a chip's platform and the family's agree on: the platform's side of a chip and the staged layout |
| `starts`, `stage-two`, `memory-map` | In a family's root, what separate programs read of a staged boot: the words that a start leaves in retained memory, the header of the stage-two image, the type of a chip's address map |
| `interrupt-table` | The bindings of an image's interrupts: what the chip's controller, the drivers and the platform agree on, with the router that makes its proofs. A chip's is its one table for the images on `oer`, with what stands on its rows |
| `platform`, `platform/` | In a chip's root, what its code runs on: the harts, their interrupts, the clock every context reads, the chip's reset, as the family's contract asks for them; it is given its parts by the root above it. In a family's root, startup and execution |
| `layout`, `board` | In a chip's root, what its images are given as constants: the address map of the staged boot, and what the board that carries the chip asks of them |
| `sleep` | What the whole chip does at once and no device of it does alone: asleep and back, over the chip's drivers, which do not know it. Each depth of a sleep is a name of one enum |
| `composition` | How a chip's parts are joined for an image; one crate per chip |
| a protocol's name in a chip's root (`ieee80211`) | The same of that protocol on the chip: its memory, its driver under the protocol's runtime and its tasks, so that an image without it builds none of it |
| `bootstrap` | A chip's first image |
| `model` | In the chip's roots, what stands in for a thing in a test. On the computer a thing as data: the registers' model (`build/registers/model`), a laboratory's (`lab/model`), a program's (`analysis/riscv-model`) |
| `testing/models` | The chip's composition of its units' host models (a bus on its clock, a port on the die the package wires to it), read by the tests of more than one crate; a product package takes it as a dev-dependency |

In `soc/<vendor>/<soc>/root/` a module of a block's name joins the block with what the chip has around it, its clock and
its power; it is not its driver.
`soc/<vendor>/<soc>/drivers/radio/` holds the crates that make the radio of the partitions that
the root hands out: its clocks (`clocks`), the PHY's driver, the radio's session and each protocol's driver, which fulfils its
contract (`ieee80211`).

## Names

Every package is `oer-` and its whole path: `protocols/ieee80211/wire` is
`oer-protocols-ieee80211-wire`, `soc/espressif/esp32s31/root` is
`oer-soc-espressif-esp32s31-root`, `tools/fw` is `oer-tools-fw` and
`hil/probes/esp32s31-port` is `oer-hil-probes-esp32s31-port`. What
an application names (`oer/`) is `oer`. Rust imports replace hyphens with
underscores. A program called by name, such as the image linker, sets its
binary name with `[[bin]] name`. `cargo fw` names an image by its
directory: an example or a probe by it alone, a HIL
image as `hil-<directory>` (`hil-aes`).

## Layer roles

A package's role names its level and what it may use
([architecture](architecture.md#layers)), follows from its path
([the table](../tools/test/layers/README.md#roles)) and is written nowhere else,
but for the two the layer tests list. A path without a role fails the layer
tests.
What the ports of a protocol keep alike, whatever the chip, stands below its port on the port and
the codec alone (`ieee80211/transmit-book`), and a driver uses it. A package under a protocol's
`contracts/` is a protocol contract, which a backend may use, except
`contracts/lower-mac`, whose role is the port's; `testing/conformance` is a
backend conformance suite, `testing/model` a reference model and
`testing/radios` whole radios of the cores and the runtime over that model, and no
product package depends on any of them; and
`protocols/bridges/*` are bridges: each lies above the two sides it joins, on their codecs, the
traits of their border and `portable/memory/hand-over`, and names neither side's machine, core or
runtime; neither side names it. Each `protocols/network/*` package has an explicit layer in
`oer-tools-test-layers`: the network codec stands on the values and the time of
`portable/` and the IEEE 802 wire (`protocols/ieee802/wire`), and the network
contract on the two codecs. An application's protocol over it (`protocols/network/mdns/core`) stands on
its messages in the codec, and on neither the network's core nor its runtime; its program (`protocols/network/mdns/runtime`)
stands on it and on a socket of that runtime. The IEEE 802 wire holds the addresses and the EtherTypes both the IEEE 802.11 and the
network codecs carry and stands on `oer-portable-values-wire` alone. A package
`ip/<vendor>/<unit>/block` is a unit's block: it stands on `portable/` alone, its
MMIO among it, and names no chip; the PAC depends on it, which makes its
instances and claims their words, and so do the root and the chip's drivers on
blocks. Its `driver` stands on it and `portable/`, and a chip's composition takes it. A unit whose facts say that it lies beside the SoC takes no MMIO and no
instructions, and the PAC does not depend on it. A model
(`ip/<vendor>/<unit>/model`, `soc/<vendor>/<soc>/ip/<block>/model`) is given its
role by the path's component: a unit's stands on its unit, `portable/` and the
register journal, a chip's block's on the PAC, its block and the journal; a
product package takes either only as a dev-dependency. What the facts of a
vendor's units say of their words, from which a memory of a unit's test begins,
is `ip/<vendor>/testing/words`, taken as a model is.

## Known deviations

- `soc/espressif/esp32s31/ip/{modem-syscon,modem-lpcon,pvt}` stand in other chips of the family, the
  same or in another version. Each becomes a unit as its code is next worked on.
- `portable/records` knows who reports: `trace` numbers the domains, the PHY and
  Wi-Fi among them. The numbers go to their owners.
- Two packages have a role their folder does not say
  ([the table](../tools/test/layers/README.md#roles)), each until its code is what
  the folder says.
- The root's and the platform's production files that wait or poll are listed with exact counts: those of
  `boot`, until the boot's sequence leaves the root.

- `soc/espressif/esp32s31/drivers/{brownout,cache}` are each one unit's sequence in
  substance: what holds them in the chip's folder is the family's boot wait and, for the caches, one
  clock of the keeper. They stay by choice until a second chip reads them, which shows what the
  interface of the unit's driver is.

The layer tests hold the roles and the root's files each in a list of its own,
with what ends it, that only shrinks. No normal dependency is outside
its role, and no package of the family depends on a chip's.
