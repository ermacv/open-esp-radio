# Architecture

The guide to the system: what it is, how it is divided, and why the rules of
[CLAUDE.md](../CLAUDE.md) are what they are. A detail lies in the README beside
its code, which each section names; [the index](README.md) has the topic pages.

## Goals and scope

- **Chips.** ESP32-S31 is the product chip; the ESP32-C5 runs the stand's
  ESP-IDF peers. An example or a HIL image names its chip in one module, its
  start (`oer::<chip>`); the rest of it takes what the start hands over, and the
  image pipeline selects the chip from the board.
- **Radios.** Wi-Fi in every mode, Bluetooth LE (every controller capability the
  hardware offers, multiple connections, the peripheral role first), IEEE
  802.15.4, with hardware coexistence between them. Bluetooth Classic later: ACL
  first, one Bluetooth driver with LE and BR/EDR phases, one air reservation for
  all of Bluetooth.
- **Configuration.** An image chooses at build time what it holds and where it
  runs: no Wi-Fi role, the station, the access point or both, and the network on
  the radio's hart or on another. Chips of the family with one core are consumers
  of the one-hart placement. An image has one network an interface; several
  interfaces are several networks.
- **Where an image is configured.** In its code: the network, its connections and
  every policy are constants and types there. Its manifest
  (`[package.metadata.open-radio]`) has only what is needed ahead of that code:
  what the image pipeline reads (harts, stacks, sections) and the numbers of the
  radio's memory, whose static lies in a library. A capability of `oer` says
  whether a thing is there and carries no number; what is known only as the program
  runs is an argument of a call. A module reads no configuration: it takes its
  numbers by its types. An image that names no number of what it holds does not
  build, so none is chosen for it unseen.
- **Not used, not paid.** An image is to pay in code and memory only for what it
  uses: a role, a format's optional mechanisms and a security suite it does not
  choose are not to be in it, and an image with both roles is to hold their common
  logic once. A choice removes code by being a capability of `oer`
  or a type parameter of a closed set; a constant is not relied on to remove code.
  Today the capabilities are the console and the network; nothing selects
  a role, a mechanism or a suite.
- **Vendor parity is not a goal.** Clean architecture with hard boundaries, sans-IO
  protocols tested on the host and hardware offloads come first. Vendor code is
  evidence of hardware behaviour, not a design to copy; a vendor algorithm may sit
  behind a seam as one policy but never shapes an interface. What a standard
  defines follows the standard; a vendor's value replaces it only with a stated
  reason.
- **Licensing.** One licence, the root's, for every package ([README](../README.md#license)).
  Code written from the vendor's libraries and ROMs records facts, not a port; pinned
  vendor files may be analysed and run on the host and are never published
  ([source policy](source-policy.md)).

## Layers

```text
application          credentials, sockets, the image's own tasks
what it may name     `oer`: the chip's start for the image's one module that knows
                     the chip, the time, the network, a line on the console
composition          how the chip's parts are joined
  runtimes           one async loop a role set, over the protocol's contract
  protocols          sans-IO state machines: frames, MAC, security, roles
  contracts          what two sides agree on, so that neither knows the other
  drivers            sequences: PHY, Wi-Fi's MAC, flash, PSRAM, clocks, console
  platform           boot order, entry and traps, interrupt table, executor
  root               the chip's claim and its split, blocks joined with what
                     the chip has around them
  a chip's platform  its harts, their interrupts, its clock and its reset
  blocks, units      one block's devices and atoms: the chip's own, or bound to
                     no chip
  PAC                the exact register model, generated, and the one claim
  facts              chip, module and board, with their `SOURCE:`
```

A folder is what its code knows ([repository layout](repository-layout.md)), so a
package's role follows from its path. The role says what it may depend on, and the
layer tests hold it ([roles](../tools/test/layers/README.md#roles)).

| Layer | May | May not |
| --- | --- | --- |
| Facts | values, tables and pure functions with their `SOURCE:` | hardware access, waits, operation order |
| Unit | a block's registers and divisions, rendered from its own facts, its devices, typestate and atoms, generic over the place of its instance | a chip, its PAC or its facts, another block, waits, policy |
| PAC | generated accessors, the one claim, owned parts, the units' instances; its policy holds the catalogue of named transactions | hand-written sequences, polls, policy |
| Root | the chip's one claim, its split into owned parts and their reunion, the joining of a block with its clock and power, the statics of the DMA window, the names that what lies above may not take of the PAC | waits, polls, deadlines, `async`, retries, error policy, membership, algorithms, startup order |
| A chip's platform | the harts' words, each hart's interrupt grant and controller, the stop and the reset of a fatal path, the counters of time and of a settle, the family's platform contract | a driver, the root that gives it its parts, waits, policy |
| Driver | sequences over register ports, blocks or atoms, waits that yield, typed errors, stop and recovery, calibration and scheduling algorithms | the PAC, raw pointers, protocol cores and runtimes |
| Platform | startup order, the boot deadline, hand-off and adoption, entry and trap ABI, interrupt table, executor, fatal policy | register access past a chip's platform and blocks; a chip's knowledge past its contract |
| Protocol core | frames, completions and time in as values; actions and the next deadline out | waiting, an executor, a clock, an engine it owns, unsafe code, a panic |
| Composition | the chip's side of an image: it joins a protocol's runtime with its backend | the PAC, a second claim, diagnostic counters in a product API |
| What an image may name | the names of its start, of the time and of the network, and the interrupt table of the images on it | register access, a policy, a step of the start |
| Image | profile, board, tasks, capabilities, instrumentation classes | copies of a driver's or the platform's logic |

**An atom** is one field or word access, one sampled acknowledgement or trigger, a
typestate transition matching one such write, or a fixed, sourced vendor write
series without a wait, a branch on a read value or an error. A loop on status, a
deadline, a retry, a reference count or a decision on a read value is a driver's
([root](../soc/espressif/esp32s31/root/README.md)).

**Dependencies turn at a contract.** The family stands above the platform's
contract and the chip's platform implements it, so no family crate depends on a chip's. A
family driver declares its register port and the chip's block implements it. A
protocol's backend depends on the protocol's contract, formats and security
values, never on a core. Only the composition sees both sides.

**Protocol cores are sans-IO**: they never await, so they run under any executor
and in host tests with virtual time. Time enters as values
([time](time.md)). Only a protocol's runtime awaits, and it binds no executor: its
clock and timer come through `portable/time/contracts/clock`. A crate is sans-IO
when its manifest says so (`layer = "sans-io"`): every package under `protocols/`,
every one under `portable/` but the homes of `unsafe` and the models, each package of
a unit beside a SoC, and any other that forbids unsafe code and whose ordinary
dependencies reach no PAC, no root, no MMIO and not `oer-portable-machine-riscv`. The
manifests are the one list, and the rules on unsafe code and panics cover each crate
on it.

**A format belongs to its codec.** IEEE 802.11 codecs carry an MSDU as its fields
and know no VLAN, IP or port; the network's wire knows those; a bridge joins the
two. What a transform authenticates (an AAD, a nonce, a
MIC's input) it takes from the codec, so it holds no header offsets.

**Where the details are**

| Subject | Page |
| --- | --- |
| Cold start: the order of the bootstrap's steps and who owns each device | [bootstrap](../soc/espressif/family/platform/bootstrap/README.md) |
| Adoption by stage two, traps, stacks, retained faults, a secondary hart's launch | [runtime](../soc/espressif/family/platform/runtime/README.md) |
| What lies in which memory, and how each stack is sized | [staged layout](../soc/espressif/family/contracts/layout/README.md), [image linker](../build/image/linker/README.md#placement-and-stacks) |
| What an application may name, and how its program begins | [oer](../oer/README.md) |
| Wi-Fi: which package does what | [protocols/ieee80211](../protocols/ieee80211/README.md) |
| The installation of a port, from its start to its release | [installation machine](../protocols/ieee80211/core/installation/README.md) |
| The network's core, its runtime and what a composition gives it | [network](network.md) |
| Block, curve and mode operations, and what an engine answers | [crypto contracts](../portable/crypto/contracts/engine/README.md) |

### A sequence or a machine

Every operation has a state, and the two forms differ in where it lives: in a
sequence it is the place in the text and the frame's locals, in a machine it is a
value somebody holds. The form is chosen by who decides the next step.

- **Our code decides.** It commands, and the other side answers only what it was
  asked, within a bound: a register, a bus command, a bounded poll. The operation
  is a sequence, a plain function, or an `async fn` where a wait leaves its level.
  Its order is the order of its lines, and a `match` stands only where the
  operation really chooses. The PHY's procedures, the clocks, the analog bus and
  the bootstrap are of this kind. A machine that only replays a fixed order, a step
  enum or a counter with an interpreter that carries its steps out, is such a sequence
  written twice, and is not written.
- **The other side decides.** An input comes that was not asked for, in an order we
  do not choose, a wrong one included: the air, a peer, the host, hardware that
  speaks when it chooses. The state is a value: an enum that has an answer for
  every input in every variant. Where a `match` names each pair, the build checks
  that none is missing; a wildcard arm gives that check away. The sans-IO cores are
  of this kind, and a state a standard names keeps that name.

A place in a sequence is a value all the same where it has to exist outside the
stack that runs it: it outlives a reset or a sleep, another party reads it, another
task continues it, or there is one for each of many peers. Hardware is on both
sides of the line: programmed, it is the first kind; as a source of events, the
second, where its handler latches and the level's task holds the state. The cut is
IEC 61508-7's: structured programming for what the program orders itself, a finite
state machine for what the outside orders.

## Execution

A hart runs handlers, one task for each level between them and the application, and
the application's executor. What each may do follows from two facts: a task is
interrupted at any instruction by a higher level, and never by its own.

**A level is a deadline.** The levels stand in the order of the time from an event
to the end of what must be done about it. One activity interrupts another only
for a reason said in numbers, its deadline against the other's longest run. Without
that reason two activities share a level, and what has no such deadline lies on the
application's. Two that share a level between the handlers and the application are
one task, which serves them in an order written in it. P*n* is level *n* of the CLIC's
eight: a higher one interrupts a lower one, equal ones never interrupt each other, and
*thread* is the hart outside every handler.

| Level (S31) | Runs |
| --- | --- |
| P5 `profile` | what samples the program counter, above all it sees |
| P4 `radio` | a source's handler: it reads its hardware, clears exactly what it read, latches it and pends the task below, and says what it leaves: what stands closes its own line. It shares no state and no lock |
| P3 | no image has an entry here: it is for a level's task whose deadline is shorter than the data task's longest run |
| P2 `data_plane` | the data's task: the port, which owns the MAC while it runs |
| P1 and thread | the application's executor: the owners, the services and the application, which never preempt one another |

An image's interrupt table gives each entry its line, a level of this grid, its hart
and its class, and the build refuses what the chip's facts do not allow
([interrupt table](../soc/espressif/family/interrupt-table/README.md)). The
images on `oer` have entries at P1, those with a station at P2 and P4 too, and one of the class
`profile` its sampler at P5; the other levels are probes'. How long the queues that
the air feeds last, and what holds each level of a station off, has
[its composition](../soc/espressif/esp32s31/ieee80211/README.md#how-long-each-queue-lasts). Lines,
levels and timers are counted against every radio and both harts.

- **A level's task alone holds its machine**, by `&mut`. What commands it is one object
  on the application's level, called its owner, and the two talk through a private
  hand-over ([hand-over](../portable/memory/hand-over/README.md)). A handler never shares a lock with a task,
  and nothing enters a critical section: the runtime gives none, and a crate that
  asks for one does not link.
- **A level's task gives the CPU up** only by waiting, for its event or for a hardware
  timer of its own whose handler pends its line, by ending, or to a higher level. Work
  is not sliced for another level's sake
  ([executor](../soc/espressif/family/platform/executor/README.md)).
- **What is spun is bounded and named**: a settle of up to 20 µs, counted in cycles,
  and a poll with its count and period. Each stretch that holds a level off has a
  declared longest length, counted against the deadline of each live source it
  holds off. No task raises its threshold today.
- **A wake reaches its task's hart.** A level's task is woken by a pend of its line, which takes
  the proof of the hart that the code runs on (`OnHart`); its raisers
  are an entry above it, a task below it, and a task of hart 1. Hart 1 pends a line of hart 0
  through its window into hart 0's interrupt controller (`PendFromHart1`): a store there faults
  while a hart is held in its reset, and hart 0 is not while hart 1 has code to run. The type
  does not offer the other way. The thread's executor reads a mark of its
  hart before it waits, and one on the other hart
  is woken by its `FROM_CPU` source: a wake of a task marks it and raises that source,
  from whatever hart, so tasks on two harts share a hand-over as tasks on one do. On a
  chip without a CLIC there is one hart, and `FROM_CPU` plays both parts
  behind the chip's controller. A hart's controller proves
  its hart once, by reading `mhartid`, and the executor at each wake that carries no
  proof, in an image that runs more than one hart, as does the one entry of the lines without a row, which both harts share; a row's
  vector and the runtime's hand-off know theirs by construction.
- **A signal has one raiser, who holds its raising end**: a handler has it in its part,
  given with its row's bind. It is a latch that wakes (`WakingLatch`), split once: the handler latches its facts and
  marks the task that waits, on whatever hart, by `HandlerNotify`, and a task of the taking end finds them. A level's line
  is pended by the raisers that its type names (`Pend`), which the build checks against the table. A raising handler sits
  strictly above what it wakes, an executor or a level's task. A task raises no signal: it wakes a task as any other does.
- **The other hart is asked.** A program that wants to know that its second hart lives
  asks it something each period, through an exchange, and ends by its own word when no
  answer came in time: the period and the limit are the program's. Hart 0 feeds the RTC
  watchdog, which is the bound of hart 0 alone.
- **Two harts meet in SRAM, and the radio waits for nobody there.** No task of the radio
  awaits an answer of another hart: it tells, and is asked, so no wait can run in a
  circle, and the other hart's load is in no deadline of the radio's. The words by which
  they hand something over, which either may write at any time, lie in SRAM, which no
  cache serves. What is handed over has one owner at a time and lies where that owner
  chose: the harts share one data cache. No hart polls a word of cached memory, since on
  the ESP32-S31 a hart that does so can hold off the other's misses in the data
  cache they share, up to an access fault at a good address (esp-idf issues 19369 and
  19682). A hart waits by `wfi` and its line.
- **Strict code lies in SRAM.** Handlers, the entry of an executor and of a level's task
  up to its poll, and the terminal path run from SRAM or ROM; tasks may run from PSRAM.
  No image of the ESP32-S31 runs code from cached flash today: where its sections lie is
  the chip's layout and the image's choice, and no rule of the family. A handler and the
  terminal path also touch no cached data, which the image check refuses; what an entry
  reaches there before its poll it reports. The check counts the panic sites each root
  reaches and bounds each stack: a proven bound sizes it with the image's margin, and a
  stack without the proof takes the size its image declares ([image
  linker](../build/image/linker/README.md#placement-and-stacks), [image
  checks](../build/image/checks/README.md)).

## Ownership

The rules are [CLAUDE.md](../CLAUDE.md)'s: one owner, a machine stays on its task, a
state is a sum, a level is a guard, a device is lent. What they come to:

- **Who controls a state decides its form.** The caller's own state is a typestate or
  a token; the world's (air, hardware, peers, time) is a typed refusal or an
  outcome. A `Busy` that the caller's own state explains is a design defect. A handle
  shared over a mutex is not ownership; a read-only capability without side effects may
  be `Copy`.
- **A step asks and is answered.** A core is joined to its pump by a step that yields
  one thing at a time and is resumed with its answer. What answers at once is asked
  inside the step; only what comes later (another task, the next turn, a deadline) is
  an input. Neither side keeps a ticket, a flag "asked" or a slot for an answer.
- **A block serves a core in one of two forms**, chosen by the operation. One that
  answers within the step (an AES block) is a capability: a contract in `portable/`,
  the block's driver held by the task that runs the cores and lent to the one step
  that needs it. A user in another context is not lent the block: it has an engine of
  its own, or asks the owner through its hand-over. One that answers later (a multiplication on a curve, a DMA run) is a
  request the step yields and a completion that enters a later step; a long
  computation in software goes behind the same request, so a core cannot tell what
  served it. A core never owns a block's driver, and a block's refusal is a handled
  error with no software fallback.
- **A guarantee is written down only with what enforces it**: a type with a
  compile-fail test, or a stated run-time check. A mechanism of types names the bug
  it prevents.
- **Memory the hardware reaches** has a fixed place, a generated layout and, where the
  hardware writes it, a custody that is a value: lent, a buffer gives no bytes until
  the atom of the block that observed the hardware's end gives it back
  ([hardware memory](hardware-memory.md)).
- **What crosses a task is a datum**: a command, an answer, a buffer's handle, a part
  at rest. An operation on hardware is awaited to its end by the task that owns its
  machine, and an abort is an input it reads.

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
forbidden is uncontrolled polling: a check runs on a wake, on a timer armed for a
named instant, or in the next bounded round. A waiter may check quickly, then
registers its waker, then must check again before `Pending`, or a wake is lost.

A **bound** has one of two grounds. A hardware limit needs a hardware proof, a
`SOURCE:`; a hardware transaction has one. A chosen deadline is the
application's or the protocol's policy and needs none. Reaching either is a
typed end: an outcome or a fault by the question above.

**A failure is defined once**, by the crate that observes it, with its diagnostic path. The
layers above carry it as it is, whole or as the variant that names the layer below it; none
writes the lower layer's cases down again in a vocabulary of its own.

A side effect of unknown result is not repeated automatically. A confirmed
result never becomes unknown through a later accounting or cleanup failure.

**Compile time** covers what the caller controls, each by its form: the order of
operations and the caller's state (a typestate, `&mut`, a token), a subset of a wide
enum (a narrow enum its constructor makes), data tied to a state (held in the
variant), combinations that cannot occur (one variant holds both), capacity (tokens,
const generics), the walk of a fixed table (a cursor whose end is the last step), fixed
geometry (const items, inline const checks) and a counter's range (a type of its proven
maximum, with the transitions that bound it). It does not cover air, peer, host and API
values, which are parsed once at the boundary into a type that carries the result on;
hardware behaviour and timing;
contention with a hart or an interrupt; or a dropped obligation: `mem::forget`
is safe, so `#[must_use]` and a guard's `Drop` catch mistakes and guarantee
nothing, and DMA safety holds under a leaked owner.

## Fatal decisions and reset

A **handled error** is a typed outcome for reachable input or a refused
operation. A **terminal decision** is the image's or the platform's decision to
end execution when safe continuation is not established; it does not make the
error impossible and does not use `panic!`. A **retained record** is diagnostic
data for a later boot, no owner and no proof of the physical reset cause.

Runtime code has zero panics. A reset or a panic exists only at the hardware level,
behind a proof: an impossibility, or an observed hardware failure where continuing
would hand another owner memory or a peripheral the hardware may still use. A proof
of impossibility names the model, the chip's revision, the preconditions, the order
of events and the observation being excluded; evidence for a field's value proves no
order of events, a diagnostic name proves nothing, and a measurement speaks for the
setup it was made on: a missing one proves nothing either way. Each proof is named in
`[proofs]` of the
[terminal-site registry](../tools/test/layers/README.md#terminal-site-registry) and
cited at its site as `HW_PANIC_SOURCE: <name>`.

| Fault class (registry spelling) | Meaning |
| --- | --- |
| `hardware-impossible` | Contradiction of a hardware model with the proof above. |
| `unexpected-hardware` | Unexpected or unsupported observation without that proof, including opaque radio causes. |
| `software-invariant` | A software ownership, lifecycle or range invariant failed. |
| `configuration-boot` | Image configuration, admission or boot initialization failed. |
| `cpu-exception` | CPU exception entry; separate from a Rust panic. |
| `requested-reset` | An explicit reset request; no fault is implied. |
| `rust-panic` | An existing Rust panic path, subject to the no-growth rule and zero target. |

A class describes the cause, not the permission to reset. An error first crosses a
library's boundary as a typed value, and only the image or the platform chooses a
reset. The policy:

- An error is handled at its own level and never travels up the stack to end in a
  panic or a reset. Where continuing would hand another owner memory or a peripheral
  the hardware may still use, that is the second proof above, and its site cites it.
  One thing ends so, a program's start: until its executor runs there is no level that
  could handle a failure, so every step refuses with one type, and `main` records it and
  resets the chip.
- An anomaly of a peripheral whose owner can take it down is an indication and ends in
  its stop. For Wi-Fi the port raises one, "the port needs a stop", and the
  installation machine answers it; a stop always ends in `Stopped`, and the port keeps
  no fault.
- What no stop can take down (a CPU exception, an invalid hart, a peripheral whose own
  reset a stand run refuted) ends in a named fault and `fatal::reset_recording`, its
  owners not released before the reset. The fatal path never takes over a block another
  owner holds: it stops the other hart, records and resets.
- A debugger changes nothing of this. Stopping after a record is an explicitly selected
  probe's mode with a checked watchdog policy.
- Retained diagnostics are best effort, in memory a reset may keep, beside each hart's
  raw reset cause; there is no guarantee after a loss of power. A record names its start,
  so an old one does not explain the latest reset.
- A boot that fails again records and resets explicitly. At the second recorded failure behind
  another, the fourth, the eighth and so on by doubling the reset is the widest the chip has,
  which the next bootstrap makes at the program's request; at every other it is the software's,
  over which the console stays. Any other end among them, a hang too, begins that count anew,
  and so does a start that called itself well. A watchdog is armed at every step, the bootstrap's until the runtime
  arms its own, but its expiry is not this mechanism.
- The starts are counted in retained memory, and a program is told how the last one ended
  and how many came in a row since one that was well. What it does then, and when it is
  well, is the program's policy: no library says either for it, but the HIL's agent for its images.
- A running program restarts the chip by its own word, or ends by a fault of its own. Both
  take the owner of the cores, so no library can. The restart is no failure; the fault is
  counted.

What the mechanisms guarantee today, which is less than the policy asks, says
[the runtime](../soc/espressif/family/platform/runtime/README.md#what-the-terminal-path-guarantees).

## Hardware

- **One root at reset.** An image's entry begins the program's rights, once. The PAC's
  `take` gives the chip for the first of them, and the `Root` splits it for the
  bootstrap or for the runtime. Only these owned partitions
  grant access. The workspace holds no `esp-*` platform crate; `espflash` and what it
  brings are host tools.
- **The register model** is the one source of a register, a field, a code and a
  hardware-read layout, each with its `SOURCE:`
  ([registers](../soc/espressif/esp32s31/registers/README.md),
  [the model](../build/registers/model/README.md)). The PAC is its render: typed
  accessors by class, value domains, ownership parts. A hardware block with facts and a
  render of its own is a unit (`ip/<vendor>/<unit>`): its registers lie in its `facts/`,
  not in the chip's model, and its code is generic over the place of its instance.
- **A device is lent.** A peripheral has two types, off and on, the second made from
  the first and switching it off at its end. The composition owns the device and lends
  it; its user keeps no record that it is on. Where a block's clock, reset or power is another's to take away, the
  operation that needs it takes that owner's proof. A block has every word of its own interrupts, and the
  right to its handler is the enable byte of its line, one value
  ([interrupt table](../soc/espressif/family/interrupt-table/README.md)). A field of a shared word has one writer:
  there is no owner of common power, and what the radio's modules share is written by
  the modem clock's accounting at its first hold and its last release
  ([the radio's clocks](../soc/espressif/esp32s31/drivers/radio/clocks/README.md)).
- **Harts.** The chip's facts name them. The bootstrap holds each secondary hart; an
  image declares the ones it runs, and one it does not declare stays contained
  ([facts](../soc/espressif/esp32s31/facts/README.md#secondary-hart-launch-and-containment)).
  An image that runs a second hart brings it up in its start, where alone that may be
  refused, and the hart is up for as long as the image: it rests, its interrupts masked. A
  program lends it runs, which nothing refuses, and each gives back what it was lent
  ([composition](../soc/espressif/esp32s31/composition/README.md)).

## Radio system

The radio is two tasks. **The session**, on the application's level, owns the radio's
clocks, the PHY and Wi-Fi's power; **the port**, on the data's level, runs
the MAC. The port asks and the session answers: for the MAC (its block's reset), for a
channel, for the halted MAC's reset; and it sends the MAC home. The one thing the
session says unasked is that a stop is needed, since the PHY failed under a MAC that
runs. No built image owns the radio but probes.

- **Each level of the hardware** (not an interrupt level) **is a guard over the one
  below**: the PHY over the domain, Wi-Fi's power and
  clocks over the PHY. An error, an end or a future let go takes them down in the
  reverse order of their set-up, and no path of failure is written
  ([session](../soc/espressif/esp32s31/drivers/radio/session/README.md),
  [PHY](../soc/espressif/esp32s31/drivers/radio/phy/README.md)).
- **Calibration** runs in full at each registration. It is right when each field stays
  within the spread the vendor's own runs show for it, measured in the same run on the
  same board; that comparison runs when the calibration's sources change. When to track
  and when to close RF are the application's numbers.
- **Regulatory domain.** Without one no radio installs. A tune, a scan and a transmission
  take a `Permitted` channel, one ceiling of power covers all three radios, and a DFS
  channel is refused until radar detection exists
  ([regulatory](../protocols/radio/regulatory/README.md)).
- **Coexistence.** Ordinary traffic is served by the hardware's priority: each event has the
  vendor's, from a table that no code changes
  ([coexistence](../soc/espressif/family/radio/coex/README.md)). A hard deadline (a BLE
  connection event, a timed 802.15.4 slot, a dozing station's beacon) is served by a
  typed claim of the air, for which no code exists.

## Radio contracts

What a protocol's logic and a chip's backend agree on is a package under `contracts/`,
whose traits are called ports. The contracts are not frozen: they grow with the
protocols, each change with its model and its conformance case. The principles are in
[radio contracts](radio-contracts.md); Wi-Fi's port, cut by plane so that a core is
bound on what it uses, in
[the lower MAC's contract](../protocols/ieee80211/contracts/lower-mac/README.md). Two
things hold for Wi-Fi's port: every right of an installation is a value that a transition
consumes, so a call with a stale or a foreign one cannot be written; and what an
operation sets up its opposite takes down, so a stop always ends and returns the port to
its state before the start. No call refuses for a state its caller holds. What the world
refuses comes back with its rights: a start that failed gives the stopped radio and its
cause, a retune, a sleep or a waking that failed a radio that only a stop leaves.

## Protocols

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

[Protocol naming](protocol-naming.md) has the families and the module names.

## Instrumentation and probes

- **An owner reports, the caller decides.** A protocol's owner gives each decision to the
  sink its caller lends one call, as a `Copy` value of its own type
  ([events](../portable/records/contracts/events/README.md)); a chip's or a platform's
  owner reports through `observe!`
  ([observer](../portable/records/contracts/observer/README.md)). A
  protocol's owner never stores the sink; a chip's or a platform's holds its observer as
  a field, `Noop` by default. Neither reads anything back or keeps a count, and `()` or
  `Noop` leaves no code. A refusal or a result a call returns is its caller's to count.
- **An image's class, never a library's feature.** `trace`, `cpu-load`, `profile`,
  `debug-control` and `fault-injection` are classes an image declares, whose `cfg` the
  image pipeline alone sets ([image build](../build/image/build/README.md)); the layer
  tests refuse a library's feature that carries such a word.
- **A probe is built over production as it is.** It may use an API of any level and
  `unsafe` of its own. Production has no `cfg` for it, no constructor and no module; an
  owner may give a reading that a probe alone uses (typed access to registers, a
  register's whole word for a record), which grants nothing its partition does not hold.
  A probe's needs do not justify another form of a driver's attachment or life.

### Switchable network-core diagnostics

One narrow exception to zero-cost instrumentation: the network's counters, which a
product image may carry and switch at run time. It covers the agreed counters alone,
which lie in [the runtime's page](../protocols/network/runtime/README.md#diagnostics)
with their cost while off. They are off by default; off, the core reads no clock and
updates none; on, the work is bounded and never changes a decision of the core. A
network whose service has `()` holds none of that code, and the exception extends to
no other subsystem.

## Tools

Only the image pipeline builds images, for `cargo fw` and for a scenario's harness.
An image goes on a board only if it passes the checks of its functions' frames, the interrupt stacks, the task stacks, its
placement, large copies, what a future holds of its own and the loops that wait on cached memory,
whichever command builds it; `--diagnostic` in the command lets a probe through, and the run names
it ([`cargo fw`](../tools/fw/README.md)). What a link refuses (a stack
that it can size from nothing, strict code left in cached memory), the harts'
containment and the bootstrap's placement are gates for all; sizes and panics
are always reports ([image build](../build/image/build/README.md)). Every command that touches a board
leases it from the one LAB service ([lab](../lab/README.md)). Vendor binaries are read with Blobray and run beside our
procedures over the same device models
([the comparison](../tools/vendor/run/README.md)). What each program is for says
[tools](../tools/README.md).

## HIL

A scenario checks a device from the host. The HIL core carries data and commands and
knows no scenario; an image serves services; a scenario's host program holds its cases
and its verdict ([hil](../hil/README.md)).

- Only the host decides what a device may send: it answers a request, and greets once a
  boot. A request without an answer is unconfirmed and is not repeated
  ([the link](../protocols/host-link/wire/README.md)).
- An endpoint is an **observation**, answered at once in the step that decoded it, or a
  **command**, awaited beside the link's read; one command is in work at a time
  ([its device's half](../protocols/host-link/device/README.md)).
- A case passes, fails (the device refutes it) or is incomplete (the stand, the link, a
  cancellation), and the program exits 0, 1 or 2.
- A probe speaks the same protocol: it differs from a scenario only in what it may use.

## Topic pages

[Repository layout](repository-layout.md) · [unsafe](unsafe.md) ·
[source policy](source-policy.md) · [hardware memory](hardware-memory.md) ·
[radio contracts](radio-contracts.md) · [time](time.md) · [network](network.md) ·
[hardware errata](hardware-errata.md) · [protocol naming](protocol-naming.md)
