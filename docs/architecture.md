# Architecture

What the system is, how it is divided and the rules new code follows.
Details live in the README next to the code they govern; the topic pages at
the end go deeper.

## Goals and scope

- **Chips.** ESP32-S31 is the product chip; the ESP32-C5 runs the stand's
  ESP-IDF peers. Examples and HIL images name no chip: they use the
  application entry by capability (cores, radios, peripherals), and the image
  pipeline selects the chip from the board.
- **Radios.** Wi-Fi in every mode, Bluetooth LE (every controller capability
  the hardware offers, multiple connections and the central role first),
  IEEE 802.15.4, with hardware coexistence between them. Bluetooth Classic
  later: ACL first, one Bluetooth driver with LE and BR/EDR phases, a generic
  HCI layer with LE as one sub-dispatcher, one air reservation for all of
  Bluetooth.
- **Configuration.** An image chooses at build time what it holds and where
  it runs: no Wi-Fi role, the station, the access point or both, and the
  network on the radio's hart or on another. Chips of the family with one
  core are consumers of the one-hart placement. The network's interface
  contract is to carry several interfaces (Wi-Fi station, Wi-Fi access
  point, both at once, Ethernet, IEEE 802.15.4); today it carries one.
- **Not used, not paid.** An image pays in code and memory only for what it
  uses: a role, a PPDU format's optional mechanisms and a security suite it
  does not choose are not in it. An image with both roles is to hold their
  common logic once (the engine, the installation machine, the arbiter, the
  controller, the pump, the port), so that it is smaller than the two
  single-role images together. A choice removes code by being a capability
  of the application entry or a type parameter of a closed set; a constant
  is not relied on to remove code. Today roles are capabilities of the
  entry; the optional mechanisms of a format and the security suites are not
  yet selectable, and every image holds them.
- **Vendor parity is not a goal.** Clean architecture with hard boundaries,
  sans-IO protocols tested on the host and hardware offloads come first.
  Vendor code is evidence of hardware behaviour, not a design to copy; a
  vendor algorithm may sit behind a seam as one policy but never shapes an
  interface. What a standard defines follows the standard; a vendor value
  replaces it only with a stated reason.
- **Licensing.** MIT OR Apache-2.0. ESP-IDF ports are Apache-2.0 only, with
  their modification notices. Code written from the vendor libraries and ROMs
  records facts, not a port. Pinned vendor libraries and ROMs may be analysed,
  emulated and linked into comparison images locally and in CI; they are
  never published. Rules for each source: [source policy](source-policy.md).

## Layers

```text
application          credentials, the network core, sockets
  protocol runtime   one async loop per role set, over the protocol's contract
  protocols          sans-IO state machines: frames, MAC, RSN, station, AP,
  contracts          what a protocol and a backend agree on; the parts of an
                     installation and the radio clock, shared by them
image                boot (chosen peripherals and services), application tasks
  application entry  `oer` over `soc/<vendor>/<soc>/entry`: peripherals taken once,
                     drivers and services with defaults, their interrupts,
                     executors and service tasks, record and reset on the
                     image's behalf
  composition        how the chip's parts are joined (`soc/<vendor>/<soc>/composition`)
  chip adapters      ESP32-S31 Wi-Fi backend
  drivers            block and subsystem operations: PHY (calibration,
                     tracking, channel, TX power; Rust port of libphy), boot
                     blocks, watchdog, console, coexistence, family engines
  platform           startup order, staged boot, entry and traps, interrupt
                     table, executor, panic record, linker layout
  HAL                owners and hardware atoms over the PAC: root,
                     partitions, typestate, routing, DMA addresses;
                     the chip's composition of its IP blocks
  IP blocks          one block's devices and their atoms over its PAC
                     partitions (`soc/<vendor>/<soc>/ip/`)
  PAC                the exact hardware model, generated: blocks, field
                     accessors, value domains, DMA pointers, ownership parts;
                     the units' instances and the one claim
  units              one block's devices and atoms over its own registers,
                     bound to no chip (`ip/<vendor>/<unit>/block`)
  facts              chip, module and board facts, the register model,
                     hardware-free knowledge
```

The family's `oer-soc-espressif-family-boot::drivers` holds
secondary containment and release, access-filter and TRNG startup operations
over register ports implemented by the HAL's owned boot parts. `oer-soc-espressif-esp32s31-bootstrap` supplies
S31 profiles, including the generated LP-fast source, which the chip's
`drivers/lp-clocks` selects on the selector's IP device. This chip binding sits
above HAL and family drivers so neither HAL nor chip knowledge chooses or
executes those policies. The family platform-bootstrap cold-start runner owns
claim/console/time startup through the deadline, LP-fast and SoC, the
watchdogs' takeover (the chip's `drivers/watchdog` on the timer groups' and
the LP watchdog block's IP devices), the slow clock's measurement (the chip's `drivers/lp-clocks` on
timer group zero's frequency counter and its target word) and brownout
(the chip's `drivers/brownout` on the detector's IP
block and the analog bus's master), the caches' take (the chip's
`drivers/cache` on their IP block), the flash take, the CPU clock (the chip's
`drivers/cpu-clock` on its IP blocks, given the profile's root, dividers and
CPLL dividers by the chip binding), PSRAM, staging/CRC, flash tuning and publication
through the final RTC disable and jump. The S31 boot binding supplies its
`BootProfile` as a chip composition; the bootstrap image declares resources.
The order, reports and common deadline remain unchanged.

The family boot adoption driver accepts the existing CPU rate and permanent
MPLL reference, installs the console/core/debug owners and runs the chip's
arming step of the runtime watchdogs, which the chip composition's binding
gives (the chip's `drivers/watchdog`), before publishing interrupt owners. Both HAL root splits return
unstarted owners without startup effects. The platform-runtime adoption runner
uses that driver through the chip composition's binding, then reports retained
records, adopts the board's existing mapping through the staged layout's contract
and installs the interrupt context. Only then can it publish a `Runtime`.
The opaque `Prepared` phase lets an image report startup after console
installation while keeping hardware private until mapping/context adoption.
An image callback after console installation and driver initialization reports
raw reset causes and retained records before mapping/context adoption. It
consumes the reset-cause owner once and forwards the remaining image owners;
HIL retains the observed values for later boot evidence. Isolated verifier
sessions call the same family driver directly without a staged runtime,
handoff or fabricated mapping proof; there is no second sequence. Neither path
repeats cold boot or reconfigures CPU clocks, the MMU or PSRAM. Runtime SYSTIMER
owners transfer unchanged to the executor, which retains its latch check.

A folder is what its code knows ([repository layout](repository-layout.md)), so
a package's role follows from its path and is written nowhere else but for the
few the layer tests list; the role
names the level and its allowed direct dependencies
([layer tests](../tools/test/layers/README.md#roles)).

| Level | Roles | May | May not |
| --- | --- | --- | --- |
| Facts | `Facts` | values, tables and pure functions with their `SOURCE:` | hardware access, waits, operation order |
| Unit | `Unit` | a block's registers and divisions, rendered from its own facts, its devices, typestate and atoms, generic over the place of its instance | a chip, its PAC or its facts, another block, waits, policy |
| PAC | `Pac` | generated accessors, the one claim, owned parts, the units' instances with what they bind; beside ownership its policy holds the catalogue of named transactions | hand-written sequences, polls, policy |
| HAL | `Hal` | the root and its partitions, owners, typestate, routing; atoms; implementations of the family drivers' register ports and of the platform contracts; the typed DMA addresses and the placement of statics in their window | waits, polls, deadlines, `async`, retries, error policy, reference counts and membership, algorithms, startup order; chip drivers, services, protocols |
| Driver | `HardwareDriver`, `ChipAdapter` | sequences over register ports or HAL atoms, waits that yield to the executor (named boot waits before it), typed errors, stop and recovery, calibration and scheduling algorithms | the PAC, raw pointers, protocol cores and runtimes, the platform runtime |
| Platform | `PlatformContract`, `Platform` | startup order, the boot deadline, staging, handoff and adoption, entry and trap ABI, interrupt table, executor, fatal policy | register access past the HAL; chip knowledge past the platform port |
| Composition | `Composition` | the chip's side of an image: it assembles a protocol runtime with its backend | the PAC, a second claim, diagnostic counters in a product API |
| Application entry | `Sdk` | the default interrupt layout, executors and service tasks of the drivers and services an image selects; their terminal policy on the image's behalf | the PAC, register access, policy the image did not delegate to it |
| Image | firmware | profile, board, interrupt table, tasks, the entry's capabilities it selects, instrumentation cfgs | copies of driver or platform logic |

A HAL atom is one field or word access through a PAC accessor, one sampled
acknowledgement or trigger, a typestate transition matching one such write,
or a fixed, sourced vendor write series without a wait, a branch on a read
value or an error. A loop on status, a deadline, a retry, `async`, a
reference count, membership or a decision on a read value is driver code.
A family `HardwareDriver` declares its register port and the chip's HAL
implements it; a `ChipAdapter` implements a protocol port or a family engine
contract over the HAL. Family policy chosen with the cores is
`CoreSidePolicy` and counts as a core; an instrumentation event vocabulary
is an `ObservationContract` and depends on no owner. No other chip role
except `Composition` reaches a protocol core or runtime by any
normal path. HIL has `HilProtocol` (framing and message skeleton), `HilAgent` (the
device library), `HilBinding` (the dictionary of one HIL service: its
requests, answers and, where it is generic, its handler over a product
contract) and `HilImage`, an application of the entry (`Sdk`) with
the chip's HIL agent (`HilSdkAgent`), the bindings and the agent. HAL files whose production code waits are a per-file list in the
layer tests that only shrinks, and so are the HAL's files and directories
that decide (the Wi-Fi DMA's machines, the PHY's
calibration machines, the domain's transactions),
by their lines ([HAL](../soc/espressif/esp32s31/hal/README.md)).

Wi-Fi is split into `wire` (over-the-air formats), `contracts/` (the
backend port and the installed-protection contract), the sans-IO cores under
`core/` (`upper-mac`, `datapath` (the data plane, the link's numbering and the
transmit queues) and `arbiter`, the security transforms and handshakes in
`security/`, the `roles/` station and access point, and `installation`), a
`runtime`, and `testing/` (the backend conformance suite and the reference
model), which no product package depends on. A backend depends on its
protocol's port, wire formats, protocol contracts and implemented `cipher`
only. A protocol contract (`protocols/<protocol>/contracts/*`) owns what a
protocol installs and a backend programs, apart from the codecs and the
cores; it takes `portable/` and no core. Two carry more: the lower MAC's takes
the codecs, the security contract, the radio's contracts and the regulatory
tables, whose values it carries, and the network's Ethernet contract its two
codecs. The IEEE 802.11 security
contract owns the CCMP-128 temporal key: no `Clone` or owned extraction,
redacted `Debug`, and zeroized on its drop.

Each format belongs to its codec. IEEE 802.11 codecs carry an MSDU as its
fields: destination, source, the EtherType of its RFC 1042 LLC/SNAP header
and its payload. The data plane is handed an MSDU behind its Ethernet II
header, as the network gives it, and reads that header alone
(`MsduHeader::parse`). VLAN, IP and transport fields are
`protocols/network/wire`'s. IEEE 802.11 packages reach them only through
`protocols/bridges/ieee80211-ethernet`, which joins the two codecs and depends
on nothing else; `oer-tools-test-layers` checks both rules. The network side's
adapter reads and writes its Ethernet header through the network codec. IEEE 802.11 security transforms and MAC
consumers take what they authenticate or route from the IEEE 802.11 codec:
the AAD and nonce of a protected MPDU, the Management MIC element, the
EAPOL-Key MIC input and the address fields; they hold no header offsets.

An outgoing frame requests a user priority from its VLAN PCP or IP DSCP
through the bridge; the mapping is a policy, not an authorization. The
station decides the final priority before it takes an owner or a sequence
number: a link without QoS sends best effort, and an access category whose
admission control is mandatory is closed to the station, which holds no
admission, so the frame takes the canonical priority of the next lower open
category. That priority names the frame's TID, its sequence space and its
access category together; the station's own EAPOL follows the same rule,
management frames keep the Voice queue. A changed ACM applies to the next
MSDU; a numbered one keeps its TID.

Cryptographic operations shared by protocols have one contract,
`portable/crypto/contracts/engine` (`oer-portable-crypto-contracts-engine`), and one copy of
each mode over it, `portable/crypto/modes` (`oer-portable-crypto-modes`: CCM, CMAC,
RFC 3394). An operation is a function over what
its caller lends it for the call: a synchronous engine, the key and the
buffer it works in place (`rfc3394::unwrap`, which answers the plaintext as
a slice of that buffer); no operation outlives the call. A mode works over a
synchronous block engine that finishes each block on return or answers its
stop, which carries nothing (`EngineStopped`; a software engine cannot stop,
its stop is `Infallible`). A protocol's synchronous software primitive
lives in its `cipher`. The chip composition chooses the engine as a static type.
The S31 Typical AES engine lives in `soc/espressif/esp32s31/drivers/aes`, over the
unit's atoms (`ip/espressif/aes`). Its gate, its reset and the source of its
clock are the crypto clocks', a device of the chip's `hp-sys-clkrst`
(`soc/espressif/esp32s31/ip/hp-sys-clkrst`) that alone writes
their word: it is set up once from the crystal or the 240 MHz reference, and
the application entry takes the reference. The shared chip composition's `crypto` (`oer-soc-espressif-esp32s31-composition`) selects
it and gives it to the application entry (`aes_engine`). The image's composition places the AES owner on a hart: the
boot hart takes it from `Hardware` (Wi-Fi images), or an image that
launches hart 1 moves `AesParts` and the crypto clocks into hart 1's launch parts, and its
task there owns the clocks and builds the engine on them over hart 1's router (boot-smoke). Its `Silent` proof holds on
either hart: the proof checks the table's entries of every hart and that
router's own bank, and every hart's router silences its own bank at install,
before that hart first unmasks. The engine (`oer-soc-espressif-esp32s31-drivers-aes::AesBlocks`)
is a synchronous AES-128 engine: it owns AES by value, retains IRQ55 with
`Silent`, waits for each Typical block on its `STATE` flag within a named
settle and erases the hardware key and intermediates when its keyed view
drops. A block that times out or ends in an unsupported status ends its
keyed run with the engine's stop, and what the stop observed stays in the
engine's record for its holder (`last_stop`); nothing else of the failure
outlives the keyed view, and the next key starts the accelerator as the first
did. Its one owner is the image that takes it from the library
(`AesAccelerator::engine`) or boot-smoke's hart-1 task. An
operation borrows it for the length of its call (`oer_portable_crypto_modes::rfc3394::unwrap`),
so no operation outlives the call and no AES service, client or async
operation exists.

An operation on the curve P-256 (SAE's multiplications, a point's check, an
addition, a value's map to a point and the point of an x) takes longer than a
step may hold its task, so it has the other form:
`oer_portable_crypto_contracts_engine::curve` has the types of a request and of its completion, and no engine. A core asks as
a type of its own, its asker, and has at most one operation out. The request
lends its operands for the start and carries the one maker of its completion,
typed by the asker and by the operation and spent by the answer or by
`EngineStopped`, so one that nobody asked for does not exist. A completion
says no kind: the state in which an operation is out is a type, a step, which
asks for one kind and reads its completion as that kind's answer, so a step
that asks for one and reads another does not compile. The engine has several askers (an access point's
exchanges, a network's password token, a station), and its owner orders them.
A stop ends what was computed: nothing is asked again by itself and nothing is
computed in software after it. The software engine
(`portable/crypto/software/curve`) is a composition's choice where there is no
block, and it is where the `p256` crate is: `core/security/rsn` has no
arithmetic modulo the prime, and takes the crate for a test's second opinion
alone. The map and the point of an x are procedures over an engine's one
multiplication (`oer_portable_crypto_contracts_engine::curve::procedure`), the same for a block
and for software.
The S31's block has its driver in `soc/espressif/esp32s31/drivers/ecc`, over the
unit's atoms (`ip/espressif/ecc`): an operation is started, and awaited to its
end by the task that owns the engine. The end of a product, a sum and a check
is the block's interrupt; between the turns of a procedure the driver lets
its executor's other tasks run. The engine is a guard on the crypto clocks
that its task's owner of them lends, beside AES's view of its own.

Protocol cores are **sans-IO**: frames, completed operations and the current
time enter as values; actions and the next deadline leave as values. They
never await, so they run under any executor and in host tests with virtual
time; the layer tests scan every package under `protocols/` but a runtime,
a model, an agent, a testing package and the three contracts whose methods
are woken for waiting, with a list of the files that still wait which only
shrinks. Time's values
(`oer-portable-time-values`: the instant and span of a clock's domain, the window,
the relation of two domains) are every layer's, a codec's and a dictionary's
included; its ports (`oer-portable-time-contracts-clock`: the monotonic `Clock` and `Timer`)
and the settle are not a core's, and the layer tests refuse a core that
depends on either. Only a protocol's runtime awaits, and it binds no executor: time comes
from `oer-portable-time-contracts-clock`, interrupt signals from `portable/`, no executor,
`embassy-time`, `embassy-sync` or HAL dependency
(`embassy-futures` is allowed). The firmware composition declares the tasks
that poll the futures.
The Wi-Fi runtime (`oer-protocols-ieee80211-runtime`) holds
`installation::drive`, which carries a step of the installation machine
(`oer-protocols-ieee80211-core-installation`) out on the port. The machine
is one sans-IO machine a port: it decides every transition of the port's
installation for every role (start, retune, halt, restart, release),
through the port's stop, the data plane's, the controller's tokens, the
stopped port's cleanup, the network's stop, the retirement, the
reinstall and the release. A step yields one thing at a time and is resumed
with the port contract's own answer; `drive` answers each ask at once,
passes each message and end on to its party and returns the step's rest,
which names what comes next (a wake, with the instant of a deadline or of
the retry time, or the next round). A controller asks from its permit
(live: anything; spent: a release alone), which only the machine makes,
one at its placement and one at each end but a release's: a request while
another is open, a run, a retune or a halt after a release's request (the
installation's one future is then its release) and a request after a
release cannot be written, and each request is closed by
exactly one end. The machine is the one holder of the port's proofs and of
the stop's right, so `drive` is the only caller of the port's transitions,
by type.
The neutral `oer-protocols-network-contracts-ethernet::NetDevice` transfers Ethernet owners and publishes
the link epoch; the transmit owner (`OwnedTransmit`)
writes each frame in the role's transmit buffer it goes to the radio in. The
network core (`oer-protocols-network-core` and its runtime) is the one network:
an instance over one role's port, with the storage the image lends and a brand of its own
([docs/network.md](network.md)). Its interface is leased by DHCP or given;
reassociation is a new link epoch, which the core's DHCP client follows.
Stop wakes independently of queue capacity. The HIL network vocabulary
serializes the core's configuration without constructing a network. Neither
the neutral device nor the configuration exposes a Wi-Fi core type. The core
carries TCP, and the runtime gives an application a seat for each connection.
Drivers own hardware and wait; adapters bind executors.

Direct normal dependencies on external async crates follow their role,
including aliases, optional entries and target-specific entries:

- `embassy-futures` is allowed except in wire, cipher, protocol cores,
  core-side policy, facts, PAC and HAL roles.
- `embassy-sync` and `bt-hci` have no home: no package of the workspace
  depends on either.
- `embassy-time` belongs to `portable/time/embassy` and the chip's application
  entry (`soc/<vendor>/<soc>/entry`), which re-exports the executors' clock;
  `embassy-time-driver` belongs to `soc/espressif/family/platform/executor`.

A crate is sans-IO when its manifest says so: `layer = "sans-io"` in
`[package.metadata.open-radio]`. The manifests are the one list; the layer
tests (`tools/test/layers`) and CI's `mutants` job read it, and the sans-IO
safety and panic rules cover every crate on it. Every package under
`protocols/`, and every one under `portable/` but the unsafe homes and the
registers' model, declares it, which the layer tests check. A crate elsewhere
declares it when its ordinary dependency closure contains no PAC, HAL or mmio
crate and not `oer-portable-machine-riscv` (the ISA string's reader
`oer-portable-machine-isa` is portable data) and its root forbids unsafe code;
the layer tests check both for every crate that declares it. Build and
development dependencies do not determine this membership.
The workspace denies both `clippy::disallowed_methods` and
`clippy::disallowed_macros` for every package; the root `clippy.toml` holds
the whole catalogue for every product crate, and a sans-IO crate (testing
packages aside) has no configuration of its own.

The console `oer-soc-espressif-family-drivers-usb-serial-jtag` depends transitively on mmio
through `oer-soc-espressif-family-interrupt-table`, which owns platform interrupt
bindings below the unsafe boundary. `oer-soc-espressif-family-contracts-layout`
owns an unsafe memory/ABI contract;
platform-bootstrap, platform-runtime and executor depend on the platform.
`oer-soc-espressif-family-contracts-platform` holds the family's platform contracts (the
early console writer, the fatal path's mask, stop of the other harts and
software reset, a secondary hart's release, boot-word retirement and the
hand-over of its interrupt grant, which only that hart makes into its
controller, and the executor's sources, reads and owned blocks) and the hart geometry of the chip
its HAL selects. The family sits above the port
and the chip implements it: the chip's HAL implements the contracts on its
own types, and the staged bootstrap, staged runtime and executor reach the
chip only through them; no family crate depends on a chip crate. The staged
runtime's vectors come from the facts of the chip the port names in its build
metadata, and an image names its platform (the HAL's port type) once, in the
runtime's `entry!`, which also defines its panic handler and, as a parameter,
its panic hook. The executor is generic over a chip binding `B` whose port is
the HAL's; Rust has no generic statics, so the binding's `bind!` declares its
statics once in the chip's composition crate: the storage of the port's owned
blocks and the one waker vtable. Each image declares its Embassy time driver
and observer through `time_driver!`; the driver's exported ABI remains shared.
The platform port names the counter owner; the executor binding requires
`oer-soc-espressif-family-drivers-system-timer::CounterLatch` on it. HAL supplies
strobe/VALID/LO/HI atoms, and the family driver owns settling, verification
and the bootstrap's named `Monotonic::start_initial_latch_check` check.
The core driver likewise owns status, confirmation, peer-stop and reset
preparation; HAL keeps ownership, fatal election, the sealing of the
control owners that are not released before the reset, and the final
system-reset trigger.
`oer-soc-espressif-esp32s31-composition` is the chip's side of an image's platform: the
executor's binding `Esp32s31`, which images name in every executor type
(`Executor<Esp32s31, 0>`), and the Wi-Fi fault records,
which need both the HAL's types and the runtime's retained memory and fatal
path. Its `platform::Entropy` owns the entropy the entry draws its seeds from,
and the console's binding keeps the driver's and the handler's ownership.

The application entry is three crates. `oer` is what an image uses: the
chip's implementation selected by a feature (`esp32s31`) that the image
pipeline sets from the board, its re-exports and `entry!`. A chip's
`soc/<vendor>/<soc>/entry` implements it above the chip's composition
(boot sequence, interrupt table, executors, service tasks, peripherals and
the AES and console API); `soc/espressif/family/entry` holds what every chip's
entry shares (boot identity and the typed channel between task groups). A
second chip adds its
`soc/<vendor>/<soc>/entry` with the same API.

An image built on it writes `entry!(main)`: the synchronous `main` runs once
before any executor, takes the peripherals it needs and builds drivers and
services with defaults through the boot context, overriding a default only
by an explicit setting or a static storage of its own (reconnect, drain,
network storage), and returns what builds the application's future (`impl
Started`): a closure the entry calls where the future stays, so a root
future is never moved. `entry!(main, group = setup)` adds a task group:
`setup` runs once after `main`, before any executor, starts its networks and
returns what builds the group's future; the two exchange data through a
`Channel`. With the `group` feature a chip with a second core runs the group
there on its own executor (the S31 on hart 1); without it, or on a chip with
one core, the group runs beside the application, cooperatively. Both are
product placements: the roles' runners and their network ends are generic
over the placement's notifies, which the chip's entry names once. The entry owns the default
interrupt table, the executors and its service tasks (`SdkTasks`, on the
same executor as the image's roots, in the frame of the entry's run), and
applies record and reset on the image's behalf to every boot error,
application error and unrecoverable service exit; handled errors stay
values. The application runs on the boot hart.

An example and a HIL image are built on the product API alike: a HIL image
takes the same entry and drivers and runs its scenarios' logic on them,
controlled at runtime by its host program, adding only the entry's features
it needs (`console`), explicit settings and the handlers of its
services, which it serves through the HIL agent (`hil/agent`).
An image on the entry depends on nothing the entry places (the composition,
platform, interrupt table) besides it; `oer-tools-test-layers`
checks these direct dependencies. Every HIL image is an image on the entry;
`oer-tools-test-layers` checks that each depends on it. Probes select their
entries, priorities and task spawning through the compositions directly.
These crates are outside the sans-IO layer. The sans-IO rules forbid unsafe
code, runtime panic paths and dependencies on fatal, reset, retained-record,
HAL, PAC or mmio owners. Errors cross the boundary as typed values; the
image or HAL owner decides when to reset ([unsafe boundaries](unsafe.md)).

Code whose value is recovered knowledge or a pure algorithm is kept when it
moves; ownership, orchestration and wiring are rebuilt.

### A sequence or a machine

Every operation has a state, and the two forms differ in where it lives:
in a sequence it is the place in the text and the frame's locals, in a
machine it is a value somebody holds. The form is chosen by who decides
the next step.

- **Our code decides.** It commands, and the other side answers only
  what it was asked, within a bound: a register, a bus command, a
  bounded poll. The operation is a sequence, a plain function, or an
  `async fn` where a wait leaves its level. Its order is the order of
  its lines, and a `match` stands only where the operation really
  chooses. The PHY's procedures, the clocks, the analog bus and the
  bootstrap are of this kind.
- **The other side decides.** An input comes that was not asked for, in
  an order we do not choose, a wrong one included: the air, a peer, the
  host, hardware that speaks when it chooses (a receive ring that
  fills, a transmission's status, a fault's interrupt). The state is a
  value: an enum that has an answer for every input in every variant.
  Where a `match` names each pair, the build checks that none is
  missing; a wildcard arm over the state or the input gives that check
  away. The sans-IO cores are of this kind, and a state a standard
  names keeps that name.

A place in a sequence is a value all the same where it has to exist
outside the stack that runs it: it outlives a reset or a sleep, another
party reads it, another task continues it, or there is one for each of
many peers (a station's entry). Hardware is on both sides of the line:
programmed, it is the first kind; as a source of events, the second,
where its handler latches and the level's task holds the state.

The cut is IEC 61508-7's two techniques: structured programming
(C.2.7 in the 2000 edition: sequences, iterations and selection, so
that a program can be analysed without running it) for what the program
orders itself, and a finite state machine (B.2.3.2: an action for every
input in every state, checked for completeness) for what the outside
orders. A machine that only replays a fixed order (a step enum or a
counter with an interpreter that carries its actions out) is a sequence
written twice: the PHY's machines that remain are of this kind and are
debt to remove, never a precedent to repeat.

## Execution

The critical section is hart-local; staged build/run checks confine linked section
entry points to the image's declared hart roots. A secondary hart starts only
through the image's declared hart set and the root's one-shot launch permit,
during boot, before executors; any failure after release records and resets.
Before its acknowledgement the launch hands the hart its interrupt grant and
the image's parts for it through the image's SRAM mailbox
(`secondary_entry!`); the hart then makes its own interrupt context and may
run its own executor.

A task reads the image's monotonic time and waits on it through the ports of
`oer-portable-time-contracts-clock`, which its owner or caller gives it: the executor's
clock in an image, virtual time in a host test. A package that must not wait
(a protocol core, a codec) depends on neither those ports nor the settle; it
takes time as values.

P*n* names level *n* of the 8 the CLIC offers. Each context's level, and each
entry's line and hart, come from `[interrupt-layout]` in the chip's facts;
the application's grid is `app_wake` P1, `radio_executor` P2, `keeper` P3,
`radio` P4 and `profile` P5. In the built tree the application entry's table
has entries at P1 only; P2 to P5 are levels of the grid with no entry of the
entry's. A probe image declares its own contexts and entries (the pair's
probes have their radio's level task at P2 and its timer's handler at P4).

A level is given by a deadline: the levels stand in the order of the time
from an event to the end of what must be done about it. One activity enters
another's work only for a reason said in numbers, its deadline against the
other's longest run; without that reason two activities share a level, and
what has no such deadline lies on the application's level. Two activities
that share a level between the handlers and the application are one task:
it serves them in an order written in it and holds the level's state by
`&mut`. At most one of them waits in the middle of its work; the others run
to their end at each entry.

| Context | Runs | Rule |
| --- | --- | --- |
| P5 (`profile`) | no entry in a built image | above every other level, so that what samples there sees what it interrupts |
| P4 (`radio`), boot hart | no entry of the application entry's; a probe's hardware handler above its level task (the pair's TIMG0 T0 alarm, line 18) | a source's interrupt handler shares no state: it reads and acknowledges its hardware, latches what it read and pends; the machine it feeds has one entry, its level's task |
| P3 (`keeper`), boot hart | a level task, in an image whose table declares one: the level's one task, on a line of its own | its entry strict up to its poll; no entry with a source on its level and hart |
| P2 (`radio_executor`), boot hart | no entry of the application entry's; a probe's level task (the pair's radio task, line 17, waiting on TIMG0 T0) | an executor: cooperative admission between hardware atoms, long waits on timers; a level task: one task, which gives the CPU up only by waiting on its event or its timer |
| P1 / thread, boot hart | the application executor's wake (line 40) and alarm (line 41), and the console (line 42, `console`): the library's service tasks and the application | tasks of one executor never preempt each other and share no lock: they talk only in single-producer queues of that executor |
| hart 1, images that declare it | the image's hart-1 main on its own PSRAM task stack, with its SRAM interrupt stack and the common exception path installed; its own router and an interrupt-mode executor on `FROM_CPU1` (hart 1's line 16, P2) with its tasks, and that executor's SYSTIMER alarm on hart 1's line 17 (P3): in boot-smoke the exchange's server, the AES engine and the liveness responder, on alarm 1. The entry's task group (`oer`, `group`) runs a thread-mode executor on `FROM_CPU1` instead (hart 1's lines 40 and 41, P1) with the group's networks and the image's future, on alarm 2 | its sources route only to hart 1's bank; it reaches the boot hart's tasks only by raising their executor's signal (`FromPeerHart`); its timers come through an alarm grant, and the boot hart's writer executor programs its comparator; no `critical-section` and no SYSTIMER register write on hart 1 but its own alarm's acknowledgement |

- `oer-portable-memory-placement::ExecutionContext` owns the unsafe memory-exclusion contract.
  `Entered<X>` is non-transferable, checks entry and rechecks each
  `ContextCell` access. `SignalExecutor` is safe and names this context;
  its signal payload and list use the same context type. Shared cells require
  a `Send` payload and a `Sync` sharing marker. Host signal constructors
  return a local owner (!Send/!Sync) and an atomic raiser (Send + Sync).
  The raiser only publishes facts; the owner takes or services payload on
  its constructing thread. A foreign-thread raise invokes no payload access
  or waker. Each executor mode and software line has its own typed list.
- An interrupt handler never shares a lock with a task and reaches tasks
  through static typed signals, never through an executor's waker.
- A source's interrupt handler shares no state with anything: it reads and
  acknowledges its hardware, latches what it read and pends. A machine has
  one entry, its level's task, however many sources feed it.
- A software wake from the same hart is the CLIC's pend of the woken line
  (a level's task); a wake from another hart is a `FROM_CPU` source, the one
  mechanism shown to cross harts. Software lines, levels and timers are
  counted against every radio and both harts. On a chip without a CLIC
  there is one hart and `FROM_CPU` plays both parts; which mechanism backs
  a level's software entry is behind the chip's controller. The executors'
  wakes are `FROM_CPU` sources on either hart.
- The pend of a level task's line is a store of the line's pending byte
  through its hart's pending bytes (on the S31 the CLIC's `IP` bytes, a
  shared part each hart reaches as its own), which takes the proof that the
  code runs on that hart, `oer_portable_machine_riscv::OnHart<H>`: zero-sized,
  neither `Send` nor `Sync`, made only where the hart is known. A hart's
  controller takes it once, as it is made, by reading `mhartid`
  (`OnHart::check`), and so does the executor at each wake of a level's task that
  holds no proof (a waker carries one word); two know it by construction and
  promise it (`unsafe` `OnHart::assume`): the runtime's hand-off, whose `Hart<H>` never leaves the
  hart, and an entry's vector, which gives it to its handler through the
  witness of the call (`Here<'_, E>`, the build checking the entry's hart). A level task's pend (`Pend`) names its two
  raisers, an entry above it (a handler whose raise its witness proves, or
  a level task that raises from its task) and a task of an executor below
  it, on its hart, checked at build, and fixes its line;
  a read of a pending byte (an observer's, the fatal path's) takes no
  proof.
- A level between the handlers and the application runs one task: an entry
  of the image's table (`oer-soc-espressif-family-interrupt-table`) of
  class `LevelTask` whose part lists no source, with the token, cell and
  binding every entry has and a handler `fn(&mut Part)` that runs the task
  to its end on each entry. Its line is a software line of its own that its
  raisers pend; `Router::bind` places the part, binds the line
  hardware-vectored and positive-edge (the trigger follows from the class: a
  routed line is level-triggered), its pending bit cleared before its
  enable, routes nothing and returns its `Bound` proof. The image exports
  the task in a table of its own, `__OER_LEVEL_TASK_TABLE` (line, level,
  hart, handler), with no source and no class, and never in the source
  table. At compile time: a task's part lists no source and every other
  entry's lists one; one task a level and hart, never on an executor's
  level, and no entry with a source on its level of its hart. Hardware
  reaches a level's task only through a handler above it, which pends it.
  The image checks read both tables: a task's entry is strict up to its
  poll, as an executor's is, and its level is one level of its hart's
  interrupt stack bound.
- A level's task of the `Task` form (`TaskPart => Host, …, Task`) is one
  `async fn` in a static place of its host (`oer-soc-espressif-family-platform-executor`'s
  `level`): the router binds its line disabled and gives its control
  (enable, disable, clear) once to the one holder of its `LevelLine`, which
  stays in its owner's place; a start takes the proof of rest (the line
  enabled and pended), the end gives the output with the proof of the end,
  and the retirement takes that proof (the line disabled, its pending byte
  cleared, the place empty) and gives the proof of rest again.
  The entry polls the future under its poll boundary with the level waker
  (the binding's one vtable, its data the address of the place's pend
  slot); its code beyond the poll is task code, which may lie
  in PSRAM, its hot path in SRAM by `#[hot]`. Its timer is a hardware timer
  of its own whose handler, a `Hardware` entry above it, pends its line;
  a wait records its deadline and the task's driver arms the alarm.
- A level's task between the handlers and the application (a `LevelTask`
  entry, or an interrupt-mode executor's task) talks to its owner alone.
  The owner runs on the application's level (in the pair's probes, an
  object whose methods the HIL console calls): it commands the level's
  task through its private hand-over (`portable/memory/hand-over`'s `Exchange`, one
  command in work and its one result) and answers. The
  level's task wakes its owner below it; the owner starts a command by the
  level's wake on the same hart. The hand-over's ends are split once at the
  image's composition and named nowhere else.
- Each hart has its own local interrupt controller (the S31 CLIC is
  context-relative) and one router. The root pairs each hart's CLIC parts,
  which the PAC claims once per hart, with that hart's route bank in one
  `InterruptGrant`; only that hart's handoff (`Handoff::adopt` for the boot
  hart, `SecondaryHandoff::adopt` for a secondary hart) makes it a
  controller, on that hart (a runtime hart check), and the controller and
  its router stay there (`!Send`). The router names its hart in its type
  (`Router<C, H, T>`, with its table `T`): a binding of another hart's or
  another table's entry fails to compile, and so does a table whose entry
  lies outside the controller; the router asks its table nothing at run
  time. Each hart sets its own CLIC's level bits.
  A hart's interrupt enable consumes its `PreAdmission<H>` and returns its
  router with `Hart<H>`.
- Each executor starts with a borrowed affine `Hart<H>`; its interrupt entry
  must name that hart at compile time. A software source identifies one
  executor globally, and its task wakers stay on its owning hart: a wake on
  another hart records `WakerCrossedHarts` and resets, because the type
  system cannot keep a `Waker` on its hart. A task
  reaches an executor on another hart only by raising that executor's
  signal, declared with a `FromPeerHart` raiser
  (`oer-soc-espressif-family-platform-executor::peer` carries one request and its answer that
  way, over an in-place request slot, with a deadline on the client's
  executor timer; `peer::liveness` supervises a peer hart with a periodic
  such request, below). Every software-interrupt raise fences `w, o` after the
  raiser's facts, and every handler lowers its line and fences `o, rw`
  before it takes them; across harts the order holds on two preconditions
  the repository has not established: the core honors FENCE's I/O bits with
  both harts' writes of one `HP_CPU_INT_FROM_CPU_n` word serialized, and a
  level last written 1 eventually pends on the receiving hart. Current
  execution state has one slot per facts-defined `HARTS`.
  An idle wait checks its hart's
  debug status, a read-only selection by the PAC's checked hart identity;
  invalid raw IDs take the retained fatal path.
- Each executor has its own timer queue and SYSTIMER comparator; one
  writer executor, named at the time driver's `init`, writes every SYSTIMER
  configuration word. Another executor publishes its next deadline to the
  writer and pends it. An executor on another hart than the writer's gets
  its comparator through an affine `AlarmGrant`: `grant` borrows the
  writer's hart-local `TimeDriverReady` on the writer's hart, publishes the
  assignment and binds the comparator there; the grant moves to the
  executor's hart (`Send`), whose own router routes the alarm
  (`AlarmGrant::bind` with that hart's `Hart<H>`, its entry's hart checked
  at compile time). That hart's alarm handler writes only its own
  `INT_CLR` bit. Its timer latency past a deadline is, as stated parts of
  the bound and not measured numbers: the cross-hart raise of the
  publication, the writer context's preemption on its hart, the writer
  executor's longest round in progress (it programs published deadlines
  when it serves its timers at the start of a round), then the alarm
  interrupt and the receiving executor's round. Every context of every hart
  reads the one SYSTIMER counter latch through
  `oer-soc-espressif-family-drivers-system-timer`: across harts strobes and reads
  interleave access by access, and the LO/HI/LO verification still returns
  one whole copy completed during the read, monotonic across harts, or an
  unverified monotonic floor once another hart's strobes exhaust its rounds
  (its module documentation and host tests state the latch properties used).
- `peer::liveness` supervises a peer hart. The image declares its seat, a
  static in-place slot that `liveness::pair` claims once, and a supervisor
  task of its own that never ends and owns the seat and its executor's
  timer, independently of the image's other futures. Every stated period it
  posts a beat that the responder task on the other hart echoes within the
  stated deadline; an echo the supervisor does not take before the deadline
  (its timer read after the take) ends supervision with a typed `Overdue`
  and the supervisor's client answers that `Overdue` from then on (every
  later round reports the same overdue beat), and the image records
  `LivenessOverdue` and resets. Every `peer` request carries its deadline from its post: the
  client keeps it across cancelled waits and never returns a late answer.
  The supervisor also watches every request of its executor's clients:
  each channel holds a seat of the supervisor's static obligation table,
  filled before the server sees the request and emptied only for an answer
  taken in time, so a request whose wait was abandoned or never started,
  expired or answered late still ends supervision with `RequestOverdue` at
  its deadline, recorded as `PeerUnanswered`. A completed
  round proves that the responder's hart runs its executor, polls the
  responder and that notifications cross in both directions within the
  deadline; it proves nothing about other drivers on that hart. When the
  supervisor's own executor stops nothing supervises, and the RTC watchdog
  that executor feeds is the only bound. Period and deadline are stated
  configuration.
- Driver code never blocks: a wait leaves its level through the level's
  timer, or yields to its executor. What is spun is bounded and named: a
  settle of up to 20 µs, which counts against its context's step bound, and
  a poll whose count and period are named. Every stretch that holds a level
  off (a run between two waits, a stretch at a raised interrupt threshold or
  with interrupts masked) has a declared longest length, said at its site
  and counted against the deadline of each live source of each level it
  holds off: a stretch that holds the proof that a source is off is not
  counted against that source's deadline. A task that runs a stretch at a
  raised threshold takes a higher level for that stretch, by that level's
  kind of reason, the stretch's deadline against the longest run of each
  level it holds off: it raises to the lowest level the reason names, and
  its body is a plain function, so it holds no wait.
  No task raises its threshold today. In the pair's probes the threshold is
  written by an interrupt's exit, which gives back the interrupted
  context's own, and by the panic and fatal paths, which raise it to the
  maximum and do not return. The critical section's implementation raises
  it to the maximum too, but no code of the tree enters a section, and the
  image check's `critical-section.txt` finds no caller linked in those
  images. `mstatus.MIE` is cleared by the vectors, by the thread-mode
  executor's check before it waits for an interrupt, by the painting of the
  interrupt stack at boot, before interrupts are enabled, and by the panic
  and fatal paths (`interrupt-masks.txt`).
  The AES driver waits for each Typical block synchronously on its `STATE`
  flag within such a settle, sourced from the measured block time; a block
  still working at its end is a typed timeout.
  Every such settle is `oer_portable_time_contracts_settle::settle`, counted in cycles of a
  `SettleCounter`. On the chip that counter is the HAL's `CycleCounter`: the
  runtime handover adopts the CPU rate from the clock registers as a value
  (a clock of no known rate or a fractional divider is the adoption's
  typed failure, `UnsupportedCpuClock`, which stops the boot), and the counter made
  from it samples `mcycle` and rounds each limit up to whole cycles. Each
  driver takes a copy where it takes its clock (the AES engine, entropy, the
  MAC stop, the TX abort, the receive ring's doorbell, the PHY beside its
  timer). The counter holds the rate the image runs at; a lower rate would
  make a settle longer than its limit, never shorter. No settle needs a ROM
  delay or ROM clock calibration.
- No PHY procedure asks for CPU admission or gives its level up between
  steps: each runs to its next timer wait, and the stretch it makes is
  declared at its site (the registration's in
  `soc/espressif/esp32s31/drivers/radio/phy/src/target_port/registration.rs`)
  ([PHY execution](../soc/espressif/esp32s31/drivers/radio/phy/README.md#runtime-sequence-and-timing)).
- A lower-priority task wakes a higher-priority one only through
  `oer_portable_memory_hand_over::PriorityWaker` ([notifications](execution-wakes.md)).
- Each interrupt table entry binds one interrupt part, whose type names its
  sources, to one CPU line (16 to 47) at a named context's level on a hart: the line's vector
  calls the entry's handler directly, the handler holds the part, and
  binding it returns the `Bound<Entry>` proof carrying that entry's level and hart a driver takes before it enables the
  peripheral's interrupt; a driver that polls a source no entry binds takes
  the router's `Silent` proof instead. A part of several sources (a radio's
  interrupt banks) routes them all to its one line, and its
  handler learns which fired from the peripherals' status. A part is bound
  once and its handler holds it for the image's life, and the CPU route
  never changes. A bank whose enable word is a part of its own (TIMG0's
  program, the Wi-Fi MAC's enable) leaves that word with its driver, which
  enables the bank's events with the proof of their part.
  A binding is refused for nothing of the table's: an entry's membership,
  class, handler and cell are its table's by type, and the controller's
  writes name only its own line and sources, by an entry's number at compile
  time. A failed placement or handler installation returns a named fault
  with source observations; its token and part stay in `Quarantined` and are
  not released before the reset.
  The image records/resets through the existing retained slot, without
  publishing `Bound`, releasing owners or rolling back an unconfirmed write.
  Fault capture stores numeric reasons without reading cached text. Next-boot
  thread reporting decodes their names. The boot-zeroed claim preserves the
  current boot's first fault while allowing it to replace an unconsumed record
  from an older boot. Console and Wi-Fi binding faults terminate through this
  same path.
  The table fails to compile when two entries share a line, or two entries or
  one part list a source twice, and a binding when its entry lies outside
  the chip's interrupt controller.
- `soc/espressif/family/interrupt-table` (`oer-soc-espressif-family-interrupt-table`) owns
  the Espressif interrupt matrix contract, vector ABI and platform-runtime
  symbol names. Its controller contract binds a line at a level, disables
  it and checks it against the table, naming no trigger, enable or
  vectoring: those are the chip's, written in its HAL by the register
  model's values, and a line's observation is its register's word, carried
  into a record unread. `oer-portable-machine-riscv::clic` holds the CSR numbers and
  the arithmetic of a line's control byte; chip facts select line geometry
  and MNLBITS. Signal task cells, atomic
  facts and intrusive lists live in `oer-portable-memory-placement::signal`. Chip crates and
  firmware use interrupt-table directly; portable support and protocol cores
  do not depend on it.
- A signal's constructor declares its receiving executor entry and all its
  raising contexts. An ordinary `FromHandler` is strictly above that executor,
  or the raiser is a task of a lower context; thread-mode tasks are at level
  zero. `FromOwnTask<X, Entry>` admits a task of the receiving executor
  itself: it cannot preempt that executor's round, and the next round
  services its facts. No handler raises on its executor's level.
  `FromPeerHart<X, Entry>` admits a task of executor `X` on another hart
  than the receiving executor; no level relation holds across harts.
  The declaration checks the executor's software source, the directions
  and the common hart, or for a peer-hart raiser a different one.
  These are const checks over the table's entries, with no separate level-order
  proof and no runtime metadata in the signal or binding proof. Signal
  construction in static initializers is checked by `cargo check`. Generic
  runtime constructors and driver calls evaluate their inline const checks at
  monomorphization; paired codegen tests cover their rejection. A signal's
  `raise` call does not check its caller; the composition must keep calls in
  the contexts declared at construction.
- USB Serial/JTAG event enablement and endpoint construction require the
  sealed `EventAuthority` of the endpoint registers' associated interrupt
  part: its `Bound` or `Silent` proof. Missing authority and another part's
  proof fail to compile, including direct calls to the register trait.
- The CLIC facts select three implemented control bits and three level bits
  (eight levels, no priority bits). At equal level the highest line ID wins
  arbitration; equal-level handlers do not preempt one another. Image line
  assignments therefore define an explicit order within each level. The
  image declares its named contexts once and selects a context per entry.
  Entries at one level on one hart appear in
  increasing arbitration priority. The table checks their line IDs against
  the facts' highest-line tie-break. Inputs
  below the facts' first source line are reserved for core-local use. The HAL
  writes its selected MNLBITS without assuming the ROM left the reset
  configuration, each hart into its own CLIC: hart 0's on partition split,
  hart 1's when hart 1 makes its controller, and hart 1's handoff sets its
  threshold to admit every level; the router checks INT_INFO and MNLBITS
  against the facts at install and verify.
  Stage-two adoption and interrupt enable return typed boot failures to the
  image's existing failure reporter when geometry, configuration, vectors,
  routes or lines disagree; they never enable interrupts on a mismatch.
- Each interrupt table entry declares its class: `Hardware` (capture,
  acknowledge, latch, raise a signal; never on its core's executor level),
  `Executor` (one per level and core; strict up to its task polls) or a
  level's task (alone on its level; strict up to its poll). The image check
  applies each class's rules; the level number grants nothing.
- Image code introduces no new runtime panics and removes existing ones.
  The image check counts, for each root
  (the bootstrap, each used hart's task entry, each task, each interrupt
  context), the panic sites it reaches, by the crate layer of the function
  holding them: PAC, HAL, soc, portable, protocols, firmware, core,
  embassy, third-party, unnamed (`#[no_mangle]` and assembly
  symbols). Each image declares a budget of its runtime and bootstrap in
  `[package.metadata.open-radio.panic-budget]`, per layer and for the sites
  its `Hardware` interrupt contexts reach together (`hardware`); a count
  above or below the budget produces a report with each site and its roots;
  image panic counts do not gate builds. Zero reachable panics remains the
  code goal: introduce no new runtime panics and remove existing ones.
  Compiler `panic_const_async_fn_resumed` sites have a separate row outside
  the budgets and target of 0, based on the executor's runtime `DONE` check
  (not a type guarantee) and `.await` never polling a completed child again.
- The boot-smoke image writes diagnostic
  bytes directly, without `core::fmt` writer or argument dispatch. Host and
  test renderers may format values.
  Panic capture keeps static messages through `PanicMessage::as_str()`;
  parameterized messages are marked without rendering them. Next-boot panic
  output uses the existing binary diagnostic record.
- Interrupt handlers and the executor code they run execute from SRAM or ROM.
  P2 tasks may run from PSRAM (the S31 reaches flash and PSRAM through
  separate controllers). Nothing runs from cached flash. The image check
  enforces it.
- Interrupt stacks have a bound, proven or conditional on an admitted
  assumption (the reports name it), and are sized from it at link time;
  task stacks are reported, and an image may declare them proven: any
  unresolved path then fails the build, and each used task allocation is
  sized at link time to its bound plus its policy's minimum free bytes.
  Otherwise the boot hart's task bound may be partial, with unresolved sites
  reported; secondary task roots require complete bounds. Every hart has both
  stacks accounted for; contained harts link explicit zero-byte ranges. Stack
  sections, linker assertions, marker tables and vector coverage derive from
  the same fact geometry. The bootstrap jumps to a stage-two entry known at
  build time and the bootstrap stack's path ends there, once the checks verify
  the jump and that the entry installs its own stack pointer first. There is no
  baseline of accepted holes, and an observed depth above a bound fails the run.
  The frame/move limit (4 KiB) is a reporting threshold: larger frames and
  moves produce messages without failing the build. A stack guard is the
  image's choice, placed unless the image declines it; it is reported,
  never a gate: frame coverage, unknown guard-window frames and guard storage
  cannot fail build, run or analysis. An interrupt stack is sized from its
  proven bound plus the image's margin, or from the size an image without
  the proof declares; the SRAM it is placed in limits it. Proven task, interrupt
  and bootstrap stack bounds, unresolved-path restrictions and placement
  remain gates. Code and stacks run from PSRAM after
  the staged bootstrap. Details: [memory and stacks](memory.md).

## Ownership

- One owner per resource, neither `Clone` nor `Copy`: `&mut` within a call, a
  token or lease beyond it, an actor across tasks. A handle shared over a
  mutex is not ownership. A read-only capability without side effects may be
  `Copy`.
- A level of hardware that is set up and taken down is a guard: a value
  made before the level's first write, borrowing its parent level and the
  part it uses, whose destructor is the level's stop. The level is up
  exactly while its guard lives; leaving a scope by any way, an error, its
  end or a future let go, takes the levels down in the reverse of their
  set-up, so no failure path is written. The destructor's stop does not
  wait (writes and their bounded settles); an end that waits or answers is
  an awaited call beside it, and the destructor stays the last resort.
  What its writes observed is a diagnostic record. A guard is never
  forgotten, and a state that alternates inside a level is a state of
  that level, not a guard of its own ([A level is a guard](../CLAUDE.md)).
- A machine, a state whose operations have an order (a driver, a role,
  the PHY), is made, lives and is taken down on one task, and its order
  is types there. Its handle, proofs and views stay on that task; across
  a task, a level or a hart only data go (a command, an answer, a
  buffer's handle, a part at rest before its machine is made or after it
  is taken down), through a hand-over that holds what is in flight. An
  operation on hardware is awaited to its end by the task that owns its
  machine, and an abort reaches it as an input it reads; the boundary's
  kind chooses the hand-over's primitive at the composition, not the
  owner's code ([A machine stays on its task](../CLAUDE.md)).
- Who controls a state decides its form: the caller's own state is a
  typestate or token; the world's (air, hardware, peers, time) a typed
  refusal or outcome. A `Busy` the caller's own state explains is a design
  defect.
- A state is a sum: an enum whose variant holds exactly what exists in
  it, no flag or slot beside it. A core is joined to its pump by a step
  that yields one thing at a time and is resumed with its answer: what
  answers at once (a call of the port) is asked inside the step, and only
  what comes later (another task, the next turn, a deadline) is an input.
  Neither side keeps a ticket, a flag "asked" or a slot for an answer; the
  pump is a loop of one `match` with no field. A request's order is the
  caller's type, a permit the request takes and its end returns, so a core
  has no refusal for "not now, you already asked". Clippy's
  `struct_excessive_bools` and `fn_params_excessive_bools` are errors
  with no `allow` or `expect`; the layer tests list what no lint sees
  (`HIDDEN_FLAGS`, `HIDDEN_BOOL_PARAMETERS`, `OPTION_SLOTS`).
- A hardware block serves a core in one of two forms, chosen by the
  operation, not by the block. **An operation that answers within
  the step** (its result is a function of what it was given, and its
  wait is a named settle of the execution rule: an AES block on the
  S31's Typical accelerator) is a capability: a trait in
  `portable/`, the core generic over it, the block's driver held in
  its place by the task that runs the cores and lent by `&mut` to
  the one step that needs it. A keyed run is a borrowed view whose
  drop takes the block down, so nothing of a key outlives the call.
  **An operation that answers later** (a DMA run ended by an
  interrupt, a multiplication on an elliptic curve, a software
  computation longer than a step may hold its task) is a request the
  step yields and a completion that enters a later step: "awaiting
  it" is a variant of the core's state, its order a permit, its
  operands named by their place. A long software computation is cut
  into bounded pieces behind the same request, so a core cannot tell
  what served it. A core never owns a block's driver and never names
  an implementation; a block's refusal is a handled error of the
  operation, with no software fallback. A user in another context is
  not lent the block: it has an engine of its own, or asks the owner
  through its hand-over. A core that holds an engine (the station's
  callbacks) or names one (the access point's software AES) is debt
  to remove, never a precedent to repeat.
- A guarantee is written down only with what enforces it: a type with a
  compile-fail test, or a stated run-time check. A type-level mechanism names
  the bug it prevents.
- DMA-reachable storage is permanent. A buffer lent to the hardware gives no
  bytes until its release proof, which the HAL atom that observed the
  hardware's end makes; the proof gives the handle back, and no path leaves a
  buffer out of its pool. The single-frame transmit storage does not have
  this form yet: a lease the hardware may still read is leaked when its
  owner is let go.
- A hardware-impossible fault needs the bounded `SOURCE:` proof below.
  A type named `Fault` does not establish impossibility. API length, range
  and ownership refusals are typed errors. An image or HAL owner may choose
  a terminal decision after a handled error without relabelling it impossible.
  A fault no stop can take down (a CPU exception, an invalid hart, a
  peripheral whose own reset a stand run refuted) ends in a named fault and
  `fatal::reset_recording`, its owners not released before the reset. That
  is the terminal sequence, not a state an owner is left in. What its owner
  can take down is stopped, three owners excepted today: a refused
  binding's token and part, a peer's client after a late answer, and the
  single-frame transmit lease. Watchdog expiry is not an explicit fault
  transition.
- Packet pools accept `oer_portable_values_bounded::Length<CAP>` at publication and prefix
  access. Runtime construction validates input; constants are checked at
  monomorphization. Refused index/state claims lend no bytes. Only affine leases
  publish or release their current slot.
- A fatal path never takes over a block another owner holds: it attempts
  record/reset, subject to the limits below. Its stop of the
  other hart (`StopTheWorld`: its hart masked, the other hart confirmed
  stopped by the hardware's stall status or held in reset) only prepares the
  reset; one compare-and-swap elects the fatal hart, so two failing harts
  never stall each other. A takeover needs a documented drain of the
  stopped hart's bus transactions after its stall, or one a stand run
  shows, and a revocation of the old owner's accesses.

## Operation results

Six kinds of thing come out of an operation. They are categories of meaning,
not a mapping onto `Ok` and `Err`:

| Kind | Answers | With correct code and hardware | Form |
|---|---|---|---|
| Excluded state | nothing: it cannot be written | never | a type, with no runtime representation |
| Status | what is true now | yes | a read; it may accompany a result, never replace one |
| Outcome | how an accepted operation ended | yes | a typed end stating only what is known |
| Refusal | why an operation was not accepted | yes | `Err` with its owners back and what comes next |
| Fault | a contract or the hardware model broke | no | a named fault with its observations, for its owner |
| Indication | that a peripheral needs its owner's stop | no | one latched fact with no payload, for the core that owns the peripheral's life; never a return value |

An `Err` may carry a failed outcome or a fault on its way to its owner, and an
operation may return the state it reached beside its result. A status may keep
a diagnostic such as the last fault. What is forbidden is a status standing in
for a result: `Pending`, `Busy`, a default value or a success in place of an
error.

Every API names its **acceptance point**, where the operation is accepted and
its side effects may begin. Before it there are refusals, after it outcomes or
faults.

Whether something is a refusal or a fault is decided by one question: can it
occur with correct code and hardware behaving as modelled? If it can, it is a
refusal or an outcome. If it cannot, a type excludes it first; what remains is
a fault.

For each case, take the first of these that fits:

1. The compiler can exclude it: a type does.
2. It is the caller's own state: a typestate or a token.
3. It is capacity: a token held in advance. Shortage moves to taking the token,
   which may wait or refuse; an operation holding the token has no `Full`.
4. It is the world's and temporary: wait, or refuse naming what comes next.
5. It is the world's and final for this input: refuse, owners back.
6. An accepted operation ended: an outcome. An unknown end says unknown, with
   its named cause and known observations.
7. The hardware did what its model excludes, and the owner of the
   peripheral can take it down: an indication, answered by the stop.
8. Anything else: a fault, at the level that holds the owners.

**Temporary unavailability** has three shapes, in order of preference:

- Wait inside: `async fn` or `Poll<Result<T, E>>`. `Pending` means no result
  yet and a wake owed by a named producer, and that producer's end wakes the
  waiter too. Every wait defines what its cancellation does to its owners and
  to any operation in flight. Waiting for the next external event needs no
  timer of its own.
- Reserve first: a token taken before the operation.
- Refuse now: `try_*`, where the caller must not wait or chooses a refusal. The
  value comes back, and the refusal names what comes next.

What comes next is at least one of these, and they combine, as an event or a
deadline, whichever is first: a registered waker, a release event, a retry
time, this turn again within its budget, or a final refusal. A variant that
can name none of them is a defect; a timer on every refusal is not required.

**Re-checking** is normal after a wake, which says only "look again". What is
forbidden is uncontrolled polling. A check runs on a wake, a timer armed for a
named instant or the next bounded round. A waiter may check quickly, then
registers its waker, then must check again before `Pending`, or a wake is lost.

A **bound** has one of two grounds. A hardware limit needs a hardware proof, a
`SOURCE:`; a hardware transaction has one. A chosen deadline is the
application's or the protocol's policy and needs none. Reaching either is a
typed end: an outcome or a fault by the question above.

A side effect of unknown result is not repeated automatically. A confirmed
result never becomes unknown through a later accounting or cleanup failure.

**Compile time** covers what the caller controls: order of operations and the
caller's state (typestate, `&mut`, tokens), a subset of a wide enum (a narrow
enum its constructor produces), data tied to a state (held in the variant),
combinations that cannot occur (one variant holding both), capacity (tokens
and const generics), walking a fixed table (a cursor whose end is the terminal
step), fixed geometry (const items and inline const checks) and a counter's
range (a type sized to its proven maximum, with the transitions that bound it).

It does not cover air, peer, host and API values, which are parsed once at the
boundary into a type; hardware behaviour and timing; contention with a hart or
an interrupt; a bound over generic arithmetic, checked at monomorphization; or
a dropped obligation. Rust types are affine and `mem::forget` is safe, so
`#[must_use]` and a guard in `Drop` catch mistakes and guarantee nothing: DMA
safety holds under a leaked owner. A parse such as `split_first_chunk` checks
at run time, once, and its type carries the result onward. A bounded index
type removes a logic error, not the panic branch; a cursor, a constant index
into an array or `.get()` does.

## Fatal decisions and reset

A **handled error** is a typed outcome for reachable input or a refused
operation. A **terminal decision** is the image or HAL owner's decision to
end execution when safe continuation is not established, including after a
handled error. It does not make that error impossible and does not use
`panic!`. A **retained record** is diagnostic data for a later boot, not an
owner, a recovery authority or proof of the physical reset cause.

An **impossible state** contradicts a stated model under all of its admitted
preconditions. For hardware, its `SOURCE:` identifies the primary register
model, document, probe or exhaustive value enumeration, the chip revision,
initialization and ownership assumptions, producer/acknowledgement/rearm
order and the exact observation being excluded. Evidence for a field value
does not prove event ordering, producer shutdown or hidden-pending absence.
A measurement qualifies its measured setup; missing measurements do not
prove either impossibility or a counterexample. Software invariants first
use ownership, typestate or checked ranges. A diagnostic name, a zero status
read or an existing `Fault` variant is no proof.

Runtime code has zero panics. A reset or a runtime panic exists only at the
hardware level, behind a proof: that impossibility, or an observed hardware
failure where continuing would hand another owner memory or a peripheral the
hardware may still use. Each proof is named in `[proofs]` of the
[terminal-site registry](../tools/test/layers/README.md#terminal-site-registry)
and cited at its site as `HW_PANIC_SOURCE: <name>`, so one search finds them
all. An error is handled at its own level and never travels up the stack to
end in a panic or reset.

An interrupt is asynchronous; a CPU exception is synchronous to an
instruction; a trap covers both. Masking interrupts does not mask exceptions.
A physical reset may bypass trap entry entirely.

| Fault class (registry spelling) | Meaning |
| --- | --- |
| `hardware-impossible` | Contradiction of a hardware model with the bounded `SOURCE:` proof above. |
| `unexpected-hardware` | Unexpected or unsupported observation without that proof, including opaque radio causes. |
| `software-invariant` | A software ownership, lifecycle or range invariant failed. |
| `configuration-boot` | Image configuration, admission or boot initialization failed. |
| `exhaustion` | A finite counter, identity, time range or resource was exhausted. |
| `cancellation` | An operation was abandoned while its owners still had obligations. |
| `cpu-exception` | CPU exception entry; separate from a Rust panic. |
| `requested-reset` | An explicit reset request; no fault is implied. |
| `rust-panic` | An existing Rust panic path, subject to the no-growth rule and zero target. |

Classification describes the cause, not the permission to reset. An error
first crosses a library boundary as a typed value. Only the image or HAL
owner chooses reset; sans-IO and ordinary drivers acquire no reset or
retained-record dependency. The image delegates mechanisms to staged
runtime/platform and executor owners, HAL core control and the chip's
composition. Isolated probe reporters belong to their named image.
The checked registry names those owners explicitly. Shared mechanisms can
accept several classes; a reason keeps its own class. Neither a reason
catalogue nor a source-site count measures reachable machine-code panics.

The terminal policy is:

- A reachable handled error may end in an owner-selected record/reset when
  safe continuation is not established. It uses neither `panic!` nor an
  impossibility label.
- A debugger does not change product record/reset policy. Stopping after
  recording requires an explicitly selected debug/probe mode and a checked
  watchdog policy; a spin alone proves no watchdog freeze.
- Retained diagnostics use best-effort LP RAM alongside raw, per-hart reset
  causes. There is no guarantee after power loss. A valid old record need
  not explain the most recent brownout, watchdog or debugger reset.
- An anomaly of the Wi-Fi hardware is no terminal exit and no return
  value: the port raises one indication with no payload, "the port needs a
  stop" (`Facts::needs_stop`), and the installation machine answers it with
  the stop it has. A start or a retune in progress is given up and its
  request ends; a running radio's run is interrupted, its data stops and
  then the radio. A stop always ends in `Stopped`; the port keeps no
  fault.
- Repeated boot failure requires a record and explicit reset with the
  watchdog preserved. An implicit watchdog expiry, diagnostic idle mode or
  a retained "three failures" counter does not implement this policy.

The current mechanisms have narrower guarantees than the policy:

- `platform-runtime::fatal::reset_recording` masks the local hart, attempts
  `stop_the_world`, calls the recorder, then requests the HAL software reset.
  A recorder may write nothing when its slot cannot be claimed. Stop occurs
  before the callback; a failure before it can prevent capture. The stop
  establishes neither DMA quiescence nor a drain of old bus transactions.
  An unavailable core-control owner returns `AwaitWatchdog`; the hart then
  waits for an already armed watchdog without taking over that owner.
- Stage-two boot failures retain a reason before output and explicitly reset
  with the watchdog preserved. Bootstrap halt remains a separate path.
  Every staged entry binds one common CPU-exception handler. Its unchanged
  96-byte trap frame captures `mcause`, `mepc` and `mtval` before Rust or
  platform work; the minimum commits before peer stop and supplemental image
  hooks. Reentry skips capture/stop and requests reset, preserving the first
  committed minimum. A fault before frame/commit completion remains best effort;
  software cannot repair a broken stack or trap entry. One boot-zeroed reset
  gate admits a single platform reset attempt; a fault during it returns to
  the platform's architectural halt with the watchdog preserved. Assuming intact
  SRAM, trap entry and local mask code, at most three exception frames coexist:
  the original, a stop/hook fault, and a reset fault. The runtime exports this
  bound to stack analysis; the IRQ sum includes all three frame/handler bounds.
  The ordinary executor
  idle wait's debugger check does not affect terminal policy.
- All staged fault slots store `oer-portable-records-diagnostics::fault::Record`: layout
  version 1, payload length, registry class, diagnostic domain/reason, captured
  hart (or an explicit unavailable sentinel), context, up to 280 observation bytes, checksum and a completion marker.
  This 316-byte numeric envelope has no previous-layout decoder. The codec is
  transport-independent; it owns no storage or reset policy.
- Staged runtime claims one terminal election in boot-initialized SRAM before
  stopping other harts or running a recorder. Reentry returns `Reentered`;
  a losing terminal skips the recorder and requests reset without waiting.
  The winning claim remains held until reset. It draws the next nonzero
  terminal number from a retained counter, which only a claim locks; a claim
  that finds it held numbers no terminal. A panic or exception hook borrows
  that same claim for its additional observation slots; each committed slot
  remains held, and a record that copies the claim's number names its
  terminal even when an earlier terminal left the same registers.
  Commit publishes its completion marker last. A fresh boot may overwrite
  stale, unconsumed bytes with its first terminal record.
- Peek does not clear. Each reporter clears only after its complete output
  succeeds. Ordinary panic renderers acknowledge the exact snapshot. The HIL
  console serves what the boot read before that. A refused output retains the record.
- Payloads preserve panic text, Wi-Fi RAW, HIL
  failure records, the S31 exception observations, and RX-chain observations.
  PHY retains operation and epoch. None of these values grants ownership.
  Every S31 image on the staged runtime, the SDK's included, binds one
  exception hook (`oer-soc-espressif-esp32s31-composition::exception`). It repeats none of the
  frame's registers: after the stop it samples the trapping hart's pending
  sources and, for an interrupt of a line without a handler, the routes to
  that line and its state, recording whether the stop held, and copies the
  claim's terminal number, which the runtime's frame record also holds, and
  the frame's identifying registers. The next boot prints the frame and
  those observations as separate records, each cleared on its own once
  printed whole; the frame's `fatal_terminal` and the observation notes name
  the terminal, the observation notes also their trap's `mepc`. An SDK boot
  serves both to HIL (`Fault::Exception`, the trap's registers apart from
  the observations), attaching the observations only to the trap of the
  same terminal and registers: a hook that faulted before its commit leaves
  an earlier terminal's record behind, possibly with the same registers. The RX-chain supplement uses the entry-time
  cause/PC/trap value. Neither the frame nor the sequential samples are an
  atomic snapshot of all hardware.
  The route and line view (`fatal_view`) exists only in the boot hart's
  fatal path: hart 1's routes have no claimed observer and its CLIC lines
  are reachable only from hart 1, so a fault on hart 1 records the common
  exception frame and stops the boot hart, without that view.
  Trace and checkpoint rings have independent, non-fault formats.
- `NOLOAD` prevents startup initialization; it promises no hardware
  retention. `HW1_S31_RESET_20261026` in the register evidence observes a
  probe record surviving `SYS_SW_RST`. It establishes no retention for the
  watchdog's `ResetRtc`, super watchdog, brownout or power loss. Checksums
  validate stored words, not power-fail atomicity. Every staged image reports
  per-hart raw reset causes through the chip composition at boot, beside the
  retained diagnostics; output is best effort. Bootstrap reporting remains separate.

[`terminal-sites.toml`](../tools/test/layers/terminal-sites.toml) and its
[source check](../tools/test/layers/tests/terminal_sites.rs) inventory the
terminal mechanisms, retained reason catalogues and explicit image panic
candidates. The [layer-test README](../tools/test/layers/README.md#terminal-site-registry)
defines the scan's scope and limits.

## Hardware

- **One root at reset.** The S31 workspace contains no esp-* platform
  crates or bridges. Host `espflash` and its two transitive dependencies,
  `esp-idf-part` (the image format) and `esp-metadata-generated` (its chip
  metadata), serve image encoding and the stand. The reset root claims the chip once
  through the PAC's single `take()`. The HAL's `Root::take` returns that
  unique owner; `Root::into_bootstrap` and `Root::into_runtime` split its
  partitions for each image's phase. Only these owned partitions grant
  access. The bootstrap owns reset, its linker sections and application
  descriptor, and runs the bounded `oer-soc-espressif-family-boot` sequences over the
  HAL's register traits.
  All bootstrap code and ordinary constants stay in internal SRAM: cache
  suspension and flash tuning may reach out-of-line callees across crates.
  Every staged image build audits the complete linked bootstrap for this
  placement before encoding or flashing, including diagnostic runs. Only
  explicitly tagged image payloads and tuning references remain in flash.
  The chip's PSRAM driver takes the PSRAM MMU's owner, whose window is a
  constant of the driver's table; a failure gives that owner back. Its one
  loan retires the owner, and with it the authority to map the window again,
  before it lends the region once as a static mutable byte slice. Staging
  validates, copies and checks the image through that slice and retains its
  payload loan until the cache publication and stage-two jump.
  The chip's flash driver takes the flash's controllers, maps the image's
  pages and tunes the timing. The tuning region is an array of pages whose
  number is checked at compile time; what the sweep compares them with is
  the tuning's own local, on the bootstrap's stack.
  All polling stays under the common boot deadline; failures use the
  bootstrap's existing terminal report. It writes bounded decimal observations
  directly, without formatter dispatch or another retained allocation.
  Stage two adopts the initialized platform without repeating cold boot.
  Its own traps, vectors, checked exits and the image's `critical-section`
  run on the typed interrupt controller. Each table entry moves its part
  through `Router::bind`; the executor receives owned software lines and
  timer blocks. Source identities come from the platform port's
  `ExecutorPlatform` contract, which the HAL's `Port` implements and the
  image's executor binding names, and architectural CSR access and waits
  from `oer-portable-machine-riscv`.
  Embassy futures, network and time utilities follow the external-crate
  homes above.
  Tasks run on the static executor (`soc/espressif/family/platform/executor`), in static
  slots, polled by direct calls, with one waker vtable, the binding's, whose
  data names the executor and task.
- **Hart topology.** ESP32-S31's `[interrupts] harts` in
  `soc/espressif/esp32s31/facts/chip.toml` is the sole HP-hart cardinality;
  `boot-hart` is required and names primary initialization. Facts derive the
  host core count, vector geometry and the PAC's checked `Hart`,
  `SecondaryHart` and `HARTS`; the platform port renders the same identities
  for the family, and the HAL's port type-checks only while both counts agree. Per-hart register and instance families take
  their counts from that list. Secondary boot-word labels also derive from
  its explicit boot role. Typed indices connect their geometry to HAL reads
  and writes. Fixed indices
  and list/count mismatches fail during the build. An image declares the harts
  it runs (`[package.metadata.open-radio] harts`); the bootstrap holds every
  secondary hart, and one an image does not declare stays contained: the image
  gate rejects starters, routes or storage for it. The runtime root mints one
  launch permit (hart 1's route bank, the ROM wake-stub word and the cache-bus
  observer); `Cores::start_secondary` consumes it to release a declared hart
  into its generated entry during boot, before any executor
  ([secondary launch](../soc/espressif/esp32s31/facts/README.md#secondary-hart-launch-and-containment)).
  An architectural ID outside this list is `InvalidHart { raw }`, never a
  different hart. The fatal path records the full raw ID, seals the free
  control owners, which are not released before the reset, and requests
  reset; it never takes a lent or held owner.
  The next boot reports the retained fault before clearing it; console
  refusal retains the record.
  The runtime's `Hart<H>` execution token and `PreAdmission<H>` stack-install
  authority are local, affine values minted from the boot entry's unique
  handoff proof. Adoption retains that authority until interrupt enable
  consumes it and returns the router with the same `Hart<H>`. Before enable,
  `Adopted::parts` lends the hart and mutable router together for executor
  setup. Facts generate one typed, aligned Rust vector-table row per
  hart, with assembly entry/exit and compiler-derived frame offsets.
  Generated secondary entries admit only the launch handshake and their
  hart's root, which the image declares (`secondary_entry!`): an entry masks
  interrupts first, reports itself, waits for the boot hart's
  acknowledgement after the boot word's retirement and the hand-over of the
  hart's mailbox, programs its PMA chain from the facts and installs its own
  stack; the root checks its hart, takes the mailbox once, mints that hart's
  `PreAdmission<H>`, installs its interrupt stack and the common exception
  path, reports ready and runs the image's hart main. Only an image that
  launches the hart links its entry.
- **Register model.** The chip is block types (one hardware block each,
  offsets from its base) placed by a root at their addresses, with its
  interrupt sources, analog-I2C bytes (a separate space addressed by block
  and index), RAM regions and the memory the hardware reads and writes (DMA
  descriptors, the RX control prefix, TX descriptor words, BLE exchange
  memory), all in `soc/<vendor>/<soc>/registers/`: `types/`, `layouts/` and
  `chip.toml`, with sources in `evidence/` and the schema-7 ownership policy
  in `policy.toml` ([hardware memory](hardware-memory.md)). A bit is
  described, opaque (a use observed, meaning unknown), reserved or absent;
  only described and opaque bits are fields, each of one access class.
  Pointer fields state their target and encoding and take typed references;
  placement is proved by the linker; each block's handover protocol is its
  HAL engine. Hardware codes and opcodes are sourced named field values in
  this model; sequence settings and images with unproved code meaning remain
  cited HAL configuration. HAL derives bounds, array lengths and wrapping
  moduli from generated geometry, including sourced block quantities outside
  registers.
- **PAC and HAL.** The PAC is the exact model, generated whole by its
  crate's recipe from the register model: typed blocks taken once by its root,
  field accessors by class, typed value domains and DMA pointers, interrupt
  sources, ownership parts, memory layouts, the analog-I2C dictionary and
  the few policy items accessors cannot express (whole-word images, masked
  acknowledgements, interrupt snapshots, pointer ORs). Its hardware API is
  generated; `src/lib.rs` exposes it and the single `take()` claim.
  Register atoms, fixed vendor write series and interrupt routing belong to
  the HAL, each vendor step with its `SOURCE:`; phased sequencing, polls,
  retries and lifecycle policy belong to drivers (Layers)
  ([PAC](../soc/espressif/esp32s31/pac/README.md),
  [the thin PAC](../build/registers/model/README.md#the-thin-pac)).
- **Radio access.** The HAL root returns one `RadioHardware` by value.
  Its split gives the PHY's owner the shared `RadioDomain` and each
  protocol its partition. The Wi-Fi driver owns its `RadioAccess` through
  the runtime epoch and lends it with `&mut`. There is no shared register
  arena or dynamic borrow guard.

No owner of common power exists. Wi-Fi's power-up is its own three things
(its power gate, its low-power clock selected and deselected to its reset
values at its power-down, its block's reset); every field the radio's
modules share is written only by the modem clock accounting, at its first
hold and its last release, the modem's bus clock, ICG code and maps being its
edge of "any holder". A take-down writes known values and keeps nothing a
set-up found: the last release writes the ICG code, the maps, the gates of
coexistence and of the analog-I2C master (with its source select) and the
bus clock to their reset or off values. The 160 MHz reference's gate is not
the radio's: the console's PLL chain hangs on it, so a hold opens it and no
release writes it. HAL keeps the clock-word claim, register atoms and PHY custody. S31 modem clock
tables live in `knowledge::modem_clock`, with a HAL newtype implementing the
family dependency and module contracts. `oer-soc-espressif-family-radio-modem-clock`
keeps which modules are held and derives each dependency's edge from that,
and its `execution` orders the upstream-source and device edges; none can
refuse, and a second hold of a module or a release of one not held changes
nothing. The PHY's right (`PhyStateRight`) is the authority over the PHY's
and calibration's holds; Wi-Fi's level, a guard over the registered PHY, holds
Wi-Fi's (`WifiOff::on`). The family `oer-soc-espressif-family-radio-power` keeps the registration's epoch and Wi-Fi's
low-power clock choice. The S31 HAL binding retains
affine public proofs and clock guards and lends its register atoms to those
drivers. The PHY's registers are lent from the domain for the length of one
operation. Neither family depends on a chip or protocol
driver.

The family `oer-soc-espressif-family-radio-phy` owns analog-I2C power/reset decisions,
retained-wake parallel-host sequencing, serial-byte starts and completion
observations, PBus mode/completion order and named short settles over HAL atom
ports. The serial port uses an opaque S31-validated address for command
publication; a fake port cannot manufacture an address for the hardware port. The S31 PHY supplies the retained-wake
command profile and adopted-clock delay binding. HAL retains the physical
parts, fixed vendor write series, calibration restore storage and exact affine
transaction custody, including the existing fault ABI. The analog bus is
an IP block (`soc/espressif/esp32s31/ip/i2c-ana-mst/block`), one device for the
bootstrap and the radio: its atoms and its whole
transactions (byte read and write, field read and write, the command
memory's load), each opening the wait its caller gives; the PHY's old
machines and the family's ports run over those atoms, and the brownout
driver's threshold is the bus's field write.

**A device is lent.** A peripheral is a device with two types, the one
that is off and the one that is on, the second made from the first and
switching it off at its end. The chip's split gives a device to the
image's composition, which lends it to an operation; a user holds no
record that a device is on. Three stand so today. The bootstrap's
analog bus (`system::boot::AnalogBus`: the master, its command memory
and the master's clock) is owned by the bootstrap's runner, which
switches it on for each user (the brownout's driver, lent the master,
and the memory PLL's owner) and lends it on; its end switches the clock off. The analog bus
(`AnalogBus`: the master and the PHY's command memory) lies outside the
radio's partitions (`ProtocolPartitions::analog`); a registration is
lent it for its whole life, because the PHY's take-down, a destructor,
writes through it. The PHY's module (`PhyModule`) is made over the domain
with no write; whether its modem clocks are held is the domain's
accounting's, and `PhyModule::clocked` holds them and lends the view the
PHY's registers are given by, so a closed PHY is not written; the view's
`release` alone switches them off. A state that
alternates inside its level's life, RF's among them, lies in the level's
place and is read there as a view with that state's operations, not as a
guard of its own.

## Radio system

No built image owns the radio but probes. The radio is two tasks: its session,
on the application's level, and the port, on the radio's. The session holds the
HAL's radio
domain (`RadioDomain<B>`) and the PHY's one owner: the place of the PHY's
and of RF's state, and the guard over it (the
[PHY architecture](../soc/espressif/esp32s31/drivers/radio/phy/README.md), "The one owner").
This section describes what the build holds.

- **The session**
  (`oer-soc-espressif-esp32s31-drivers-radio-session`) registers the PHY when
  the port asks for its MAC, holds Wi-Fi's power and clocks for one run, tracks at
  the application's period, closes RF when nobody needed it for the application's
  time, and takes the PHY down after a failure or when the application asks the
  radio back. Everything it switches on is a guard in its frame.
- **The port asks, the session answers** (`link` of
  `oer-soc-espressif-esp32s31-drivers-radio-ieee80211`): for the MAC, its
  block reset; for a channel, the MAC quiet or its core not open yet; for the
  halted MAC's reset; and it sends the MAC home. Each question has a place of its
  own and spends its asking end until the answer. The one thing the session tells
  unasked is that a stop is needed, since the PHY failed under a MAC that runs.

- **PHY.** Nothing calibrates before the owner's `register`, which fills the
  state's place and runs the registration's procedure over it, a full
  calibration inside its levels (the force's, the BBPLL calibration's, the
  calibration clock's). Its result is the PHY's guard, RF open.
  `close` takes the view `RfOpen` and gives `RfClosed`, `wake` the reverse;
  the channel and a tracking pass take `RfOpen` and give the next. The owner asks
  `tracking_due(&PhyState, now, period)` after every registration and every wake and
  runs `track` when a pass is due; the period is the application's (the vendor's
  is 1 s, `PHY_TRACK_PLL_PERIOD_IN_US`). A failed operation returns its leaf cause
  and leaves RF out: the PHY stays up until its guard ends, after the MAC's
  stop. The power detector's
  conversions run inside the tracking pass, in the session's task, lent
  the PHY's registers (`tx::sar::convert`): the tone armed, a named settle of
  at least 1 µs, the SAR triggered, a named settle of at least 2 µs, then
  readiness read, with a 1 µs wait on the level's timer between unready
  reads up to the 40 µs bound from the second settle's end. A read precedes
  the bound's comparison, so a late wake that finds the conversion finished
  succeeds; an unready end reads no result. No interrupt handler and no
  hardware timer of its own take part; TIMG0 is free.
  The PHY is a guard: its parts (the domain, the right, the analog bus,
  the PHY's state and the timer) rest in one place in the owner's frame,
  made once (the PHY's take, the one reset of its block); a registration
  borrows the place, makes the core from that borrow (whose destructor is
  the take-down) before its first write and gives the guard, so the borrow
  is the proof that the PHY is down and a second registration while a
  guard lives does not compile. RF's state lies in the place, and the guard
  lends the view of it: the close, the channel and a tracking pass are open RF's,
  the wake closed RF's. An operation that fails, or whose future is let go,
  leaves RF out: the guard then offers nothing of RF, and the PHY goes down
  as the guard ends. The take-down ends the calibrations' obligations, makes the
  close's edges, writes the PHY's own power, enable and
  reset fields off and releases the PHY's modules; what its bounded
  writes did is the
  domain's record of the last take-down. While a guard lives the domain is
  reached through it.
  Wi-Fi's power and clocks are a guard over the PHY's
  (`radio::ieee80211::client`): they are on for the length of a body, which is
  given the MAC's part and gives it back at rest, and every way out takes them
  down before the PHY.
  The domain is built once in the place its owner
  gives (`RadioHardware::split`) and the reunion empties that place. No
  function of the PHY's path fails to return. A channel is tuned over the
  domain alone; the MAC around it is its port's (Wi-Fi's run: quiet, the
  tune, running again). There is no RF-window calendar. Grant-protect requests bracket RF-sensitive work
  without proving an exclusive RF grant. Calibration
  matches the vendor when each field stays within the vendor's spread for
  that field, measured in the same run on the same board; the comparison
  runs when the calibration sources change. Every registration calibrates
  in full: no retained calibration is replayed.
- **Power and reset.** Wi-Fi's power-up pulses its baseband and MAC at
  every power-up, as the block's owner does when it takes it. The radio domain's owner resets the MAC's block
  (`RST_WIFIMAC`, in the shared reset word only it writes) and writes back,
  in the same step, what
  the domain keeps inside that block: the PHY's channel field of the tuned
  channel and Wi-Fi's constants of the same words, so that each word has one
  writing context. The answer is the reset's proof (`MacBlockReset`) and the
  coexistence priorities. The Wi-Fi owner then runs its cold preparation in
  its own task, on its own partition, and the preparation takes the proof.
  Brownout policy belongs to the bootstrap.
- **Regulatory domain.** `oer-protocols-radio-regulatory` holds a validated domain (a
  generated subset of `wireless-regdb`) fixed for an installation; without
  one no radio installs. Every tune, install, scan and transmission of all
  three radios takes a `Permitted` channel. A no-initiating-radiation
  channel is listened on only; 5 GHz DFS channels are refused until radar
  detection exists. One transmit power ceiling (the domain's EIRP less the
  antenna gain, the chip's maximum, an owner cap) covers all three radios.
- **Coexistence.** Hybrid: hardware priority (PTI) and the vendor schedule
  serve ordinary traffic; typed air claims and grants serve hard deadlines
  only (the BLE connection event, 802.15.4 timed TX/RX and CSL slot, the
  beacon window of a dozing Wi-Fi station). Ports name what an operation is;
  one coexistence owner maps (client, kind) to a priority through the chip
  family's table (`oer-soc-espressif-family-radio-coex`). Each MAC's PTI registers belong to
  its driver. Windows shorter than a grant are enforced by PTI alone and
  reported as blackouts. No coexistence runtime exists: the radio domain
  answers each event's priority from the vendor table, which no code
  changes, and programs coexistence timer 5 alone, for the PHY's grant
  protect.
- **Low-power clock** is a type (`LpClock<RcSlow | Xtal32k>`).

## Radio contracts

What a protocol's logic and a chip's backend agree on is a package under
`contracts/`, whose traits are called ports
([radio contracts](radio-contracts.md), [time](time.md)). `oer-protocols-radio-contracts-installation` and the
protocol ports are not frozen; they grow with the protocols, each change with
its model and conformance case.

- Reference models are backends and use the port's conformance cases.
  Wi-Fi's model lives in its protocol's `model` host crate. Frame protection
  lives in `cipher` where a software implementation exists.
- A port's owner runs on the application's level; the tasks of its levels
  are its own, commanded through its private hand-over and named nowhere
  outside it. The pair's probes are the composition that applies it today:
  their radio's owner on P1, called by the HIL console, and the radio's
  task on P2.
- The Wi-Fi port is one owner, the task that holds it, whose contract is
  cut by plane (on the S31 its receive side is the Wi-Fi driver,
  `soc/espressif/esp32s31/drivers/radio/ieee80211`): its types (`PortBase`: the
  capabilities and the layout), the radio's life (`RadioPort`: start,
  retune, stop, retire, release, the channel and the rates), transmit
  (`TxPort`: the frames laid, published, settled and withdrawn over the
  port's book; `GatePort`: the gate), receive (`ReceivePort`: receive as
  a round), a link's writes (`LinkCommands`: pairwise keys and
  agreements), the controller's writes (`ControlCommands`: group keys, the
  receive rule, values; the clock's sample) and the wake (`PortWake`: the
  facts and the deadline). Each part but the first and the transmit side
  stands on `PortBase` alone, the transmit side on its types alone
  (`TxTypes`); `DataPlanePort` and `Port` are their sums, by blanket implementation,
  and a core, a place or a case is bound on the narrowest part it uses.
  It is the owner of its hardware in the sense of
  RAII: what an operation sets up, its opposite takes down, and a stop
  returns the port to its state before the start. No call returns an
  error.
- Every right of an installation (the radio's position, the stop's right,
  the controller's half of a run, a key or agreement slot, the receive rule)
  is a value branded by the installation and
  made only by the contract from the port's `PortKey`, which only the
  installation's mint hands out; a transition consumes the right it takes
  and returns the next, so a call with a stale or a foreign right cannot be
  written. The installation's rights are two kinds of bundle: the radio's,
  once, and one an
  interface of its layout (its keys' and agreements' places, its receive
  rule), each right of an interface typed by its interface, so that it
  reaches only that interface's calls; the machine holds every bundle
  while the data is stopped, the engine while it flows
  ([the contract's interfaces](../protocols/ieee80211/contracts/lower-mac/README.md#interfaces)). The radio's life is called only by `drive`, from the steps of
  the installation machine, which alone holds the radio's rights and the
  stop's right; the transmit gate's state lies in its one place, the
  engine's, shut at each start and opened by the controller's half of the
  run alone, which a retune takes.
- The transmit buffers and their book are the port's
  ([the contract's transmit side](../protocols/ieee80211/contracts/lower-mac/README.md#the-transmit-side)):
  the engine lays a frame by copy into the buffer it is lent for the call,
  the engine's record beside it, and the network's memory goes home at
  once; a publication sends a logical queue's head as the engine's
  publication names it from the records, one chain a hardware queue; a
  settlement gives each frame's record back, one that leaves to the
  engine and one kept at its queue's front, marked Retry; a withdrawal
  takes the oldest frame of a queue that waits, whatever is on the air. A
  logical queue is a peer's TID: a frame waits behind its own peer's of its
  own TID alone. The radio's stop ends each
  chain on the air and drops no frame. Receive is a
  round that services the ring once and returns, at its close, every unit
  not taken.
- A caller that drops an admitted request detaches only its waker; the port
  keeps the registration and buffer lease until the terminal event and
  reclaims exactly once. Event streams end with the uninstall.
- The Wi-Fi port's stop always ends; the data's stop ends its
  agreements through their places before a retirement. The radio's stop
  is the end of what a run wrote: its keys, receive rules and values (HE,
  EDCA, the BSS color) are as before the start, the key places rest empty
  and no key's end is told; the roles forget theirs at their own end of
  the run. A slot's write answers at once, through its place; the
  gate's closing is the data plane's one operation that is begun and
  polled.

## Protocols

- **Wi-Fi** (`protocols/ieee80211`, backend `soc/espressif/esp32s31/drivers/radio/ieee80211`). The
  driver owns the four EDCA queues and executes caller-selected single
  attempts, or a fixed-rate `ManagementTxPlan`;
  EDCA parameters belong to a VIF. Rate selection is its own portable
  machine: no fixed data or control-frame rate; frames before association and
  to a group use the lowest rate the BSS basic set allows. MSDU age starts at
  software admission. Monitor is a tap in the shared lower-MAC loop, not a
  role; FTM is a client of the lower-MAC port. The installation
  machine decides every transition of a port's installation for every role,
  and `drive` carries its steps out on the port. The engine
  (`core/datapath`) lays and publishes the frames, settles their ends and
  charges what an attempt cost on the air.
### Names of standard mechanisms

- A mechanism or format defined by a standard is named after that
  standard's term. Inside a protocol crate the crate already names the
  standard: `protocols/ieee80211` says `Ssid`, `AccessCategory`,
  `UserPriority`, not `Ieee80211Ssid`.
- A Wi-Fi Alliance name stays where the code implements exactly a WFA
  format, profile or policy (a WMM element, WPA2 and WPA3 profiles), also
  inside sans-IO crates. A WFA profile name never stands for a general
  mechanism, and a rename never suggests wider support than is implemented.
- A mapping taken from another standard is named after that one: the DSCP
  classification follows RFC 8325, not IEEE 802.11.
- `wifi` stays in the product API (`oer::wifi`) and in the exact names of
  vendor hardware blocks. Symbols quoted in a `SOURCE:` stay verbatim.
- Generations in protocol code are named by their PHY mechanism: HT, VHT,
  HE, EHT.
- A rename keeps the type's guarantees (a closed value set stays closed),
  numeric codes and record formats, and migrates every consumer of the name
  in the same change.

## Instrumentation and probes

A protocol owner reports what it decided to the sink its caller lends one
call ([portable/records/contracts/events](../portable/records/contracts/events/README.md)). The event is a
`Copy` value of the owner's own type, without a global identifier, encoding
or time. It carries no affine owner and borrows no frame bytes or owner state;
a field the caller supplied, such as a key, may borrow the caller's data, and
the borrow checker keeps a sink from retaining it beyond that data. The owner
never stores the sink, reads nothing back and keeps no count. A refusal or
result a call returns is its caller's to count; an owner reports only what it
decides and absorbs, so one fact has one place.
A production sink runs in bounded time on the owner's context, without waits,
locks, allocation or I/O. The caller chooses what an event becomes, binds it
to the time of its step and synchronizes only where another context reads the
result.
`()` is the empty sink: no event is built and the point leaves no code. IEEE
802.11 packages depend on no `oer-portable-records-trace`, transport serialization or HIL;
`oer-tools-test-layers` checks it. A runtime holds its composition's sink and lends
it to its cores; the composition or the image maps protocol events into the
image's collection.

`oer-portable-records-trace` contains only event values, encoding, decoding, ordering of
caller-owned record slices and the observer contract
([portable/records/trace](../portable/records/trace/README.md)) of chip and platform owners.
Such an owner holds an `O: Observer` field, by default the zero-sized `Noop`,
and reports through `observe!`. The observer receives a `Copy + 'static`
event value and returns `()`: it holds no owner, register block or lease and
cannot steer the owner. Without `cfg(oer_trace)` an observation point
evaluates no argument and leaves no code. Owners keep no counters of
observations: a count is the number of events of a kind, which the collector
of an image declaring the `trace` class keeps.
Instrumentation is never a Cargo feature of a library under
`soc/`, `protocols/` or `portable/`; `oer-tools-test-layers` rejects feature
names carrying an instrumentation word, and its list of remaining ones only
shrinks. No package of the tree records a trace into retained memory today;
the retained recorder that served the old Wi-Fi backend is at the tag
`legacy-unbuilt-2026-12-08`.
Retained storage uses plain atomic loads/stores; the recorder's read-modify-write
counters and global pointer/mask stay in ordinary atomic RAM.

`trace` is the observation mechanism of chip and platform owners, including
execution cost. Under image cfg `oer_trace`, they emit event values through `observe!`;
only image collectors retain measurement counters and window state. Executor
idle boundaries use the monotonic platform clock with interrupts masked through
the second reading. Executor work intervals include preemption and overlap.
`cpu-load` is each hart's CPU load without the trace: under `oer_cpu_load`
the thread-mode executor's wait for an interrupt adds its span to the hart's
idle account (`IDLE`), two clock readings (the trace's idle boundaries take
the same two) and three stores a wake, nothing a poll or a frame. The hart
reads its own account (`Cpu0::idle`, `Cpu1::idle` of the entry), so the read
never overlaps the write; whole-hart load is one minus the idle fraction.
An image that declares neither class reads no clock in the wait. A hart's
cycle, instruction and cache counters cost nothing unread and are no class:
the entry hands them out in every build. `debug-control` separately names
knobs that force paths under `oer_debug_control`, and `fault-injection` a
one-shot fault on a real path under `oer_fault_injection`, which changes nothing
else, so an image that measures can carry it; neither is an observer. Only
`cargo fw` sets these cfgs for an image declaring the corresponding class. Probe images (`cargo fw probe`) are built
over the production crates as they are: a probe may use an API of any level and
`unsafe` of its own, and production has no `cfg(oer_probe)`, probe constructor or
probe module. An owner in production may give a reading that a probe alone uses
(typed access to registers in the HAL, a register's whole word for a record, what
the PHY's hardware holds); it grants nothing the owner's partition does not hold.
A probe's observation needs do not justify generalizing driver
attachment, lifecycle or retirement APIs.

### Switchable network-core diagnostics

One narrow exception to zero-cost instrumentation exists: the network core's
diagnostics in the product image (with Lending reception), which are
switched on and off and read at runtime without a rebuild. It covers the
agreed counters only: work done through readiness walks; returns processed
and credits restored; loans out at a `no_credit` refusal; materialised frames;
and the time split of the core's main stages. The counters, where each is counted and the cost while off are
in [the runtime's README](../protocols/network/runtime/README.md#diagnostics).
Only an observing image carries them: its network
service counts through them, the network's task their one writer, and a task
of the same executor switches them and takes what they counted. No image in the tree carries them;
the one that did is at the tag `legacy-unbuilt-2026-12-08`.
Every other network image's service has `()`, which leaves no code, so the
remaining cost while off is the observing image's alone.

- Diagnostics are off by default.
- Off, the core reads no clock and updates no diagnostic counter; the cost
  that remains (the enable check and any call it guards) is stated beside the
  counters.
- On, the work is bounded and never changes a decision of the core.
- Shared code instantiated with the `()` sink or the `Noop` observer still
  leaves no instrumentation code; the exception does not extend to it or to
  any other subsystem.

## Tools

- **Images.** Only the image pipeline builds images (`build/image`), for
  `cargo fw` and for the HIL harness, a scenario's; it runs the
  image checks (placement and stacks), reports frames and panics, and
  `cargo fw sizes` compares builds.
- **Stand.** HIL scenarios (`cargo hil list`, `cargo hil run NAME`) start
  by hand when they answer a real question. Stand roles belong to images,
  not boards; the stand file holds no credentials. One LAB service per host
  (`lab/service`) owns the stand's leases and every access to its
  hardware: `cargo hil`, `cargo fw` and `cargo stand` build against its
  client and the records it carries (`lab/client`,
  `lab/records`), `cargo stand` also against the scheduling library
  whose directory it reads and imports (`lab/arbiter`) and the service it
  publishes and starts (`lab/service`); they lease from it and ask it for every
  operation; the tools are trusted, and their own commands stay their
  processes. A board's radio works only on its image's command: after a
  lease a board is reset into its image and is ready again, nothing proven.
  The router is granted again only with its AP down, a resource whose
  emission is unknown closes the air, and a client's release answers with
  what was left unavailable. The board's hardware end is the service's alone. The HIL
  harness leases a board and opens its console, which the service streams;
  the HIL core carries data and commands over it.
- **Analysis.** Binary analysis is a set of building blocks (ELF view, RV32
  decoding, lifting, control-flow and value analysis) under `analysis`,
  with Blobray as the entry point for vendor libraries; ELF is read only
  through `object`. Vendor register sequences are compared by hand with
  `tools/vendor`.

## HIL

The HIL core is `protocols/hil` (the protocol and the agent) and
`hil/host/link`: it carries data and commands between the host and the
device under test; it stores nothing and knows no scenario, service or
equipment. The harness (`hil/host/harness`) holds the run, not the core:
it leases the board, runs the cases over the link and writes the run's
results file.

| Part | Where | Knows |
| --- | --- | --- |
| Protocol | `protocols/hil/protocol` | Keys, framing (a message serialized once from its reference into the encoder's buffer), the envelope, `base` (Hello, image keys, boot evidence, link health, refusal) |
| Agent | `protocols/hil/agent` | The device's request intake, console, image keys and services: `service!` declares a service and the kind of each endpoint, and `image_keys!` refuses two services of an image serving one request at compile time |
| Link | `hil/host/link` | One board's serial line: frames, their boot (`boot_id`), request/response correlation, missing-message counts and the device's diagnostic lines |
| Harness | `hil/host/harness` | A scenario program's life cycle: build its image through the image pipeline, lease and write the board, connect, check the image's services, run the cases, release |
| CLI | `hil/host/cli` | `cargo hil list` and `run`: scenarios are packages marked `hil-scenario` in their metadata |
| Chip's agent | `hil/agent` | The agent on a chip's composition, below the application entry, so that a probe mounts it too: the HIL console over the chip's console, the base module from the SDK's boot identity and evidence, and the image's handlers it calls |
| Scenarios | `hil/` | `images/` the RPC images several scenarios share, `services/` test-only service vocabularies, `agent/` the agent on a chip's composition, one host program per scenario with its cases and verdict |

A boot is named by the `boot_id` every frame carries. Its Hello also names
the image (`image_crc32`, the stage-two payload CRC-32 the bundle records);
`base::GetHello` asks a running boot for the same boot's Hello again.
A frame of another boot means the device restarted: every request of the
earlier boot ended with it. A request without a response is unconfirmed:
its boot takes no further request in the scenario. A case's verdict is pass,
fail (the device refutes it) or incomplete (the stand, the link, an
unconfirmed request or a cancellation); the program exits 0, 1 or 2.

An endpoint is of one of two kinds, which its service declares. An
**observation** is answered at once: a synchronous method of what observes,
called in the console's step that decoded the request. A **command** is
answered later: an `async` method of what commands, which the console's task
awaits beside its read of the endpoint. The image gives the console the two
as separate values, so an observation is answered while a command works;
one command is in work at a time, and a second is refused `Rejected(Busy)`.

Only the host decides what a device may send: a device sends a reply to a
request (the endpoint's response or `base::Rejected`) and one greeting, its
Hello, as the first frame of each boot; it sends no other frame. The
channel is an ordered byte stream to one peer: a lost frame is detected (a
device frame by the gap in its boot's `message_sequence`, a host frame by
its missing reply) and not repaired, a repeat or a reordering of a boot's
sequence ends the link, bytes between frames (the ROM's text, the device's
`OER-DIAG` lines) are allowed, and datagrams are outside it.

Domain message codecs live beside their owners; a message's key hashes its
path and schema, and the host checks the keys the image announces before
any case.


## Topic pages

[Repository layout](repository-layout.md) · [unsafe](unsafe.md) ·
[source policy](source-policy.md) · [hardware memory](hardware-memory.md) ·
[memory and stacks](memory.md) · [notifications](execution-wakes.md) ·
[radio contracts](radio-contracts.md) · [time](time.md) · [network](network.md) ·
[hardware errata](hardware-errata.md) · [protocol naming](protocol-naming.md)
