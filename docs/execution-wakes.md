# Task and interrupt notifications

The execution levels are in [architecture](architecture.md#execution). Task
notifications that travel upwards use `oer_portable_sync::PriorityWaker`. It has one
serialized consumer on one hart. A higher-priority producer completes before
interrupted registration resumes; a lower-priority producer may remain suspended. Producers publish input before notifying; the consumer registers
before its Acquire check of that input. Notifications can coalesce and do
not store payloads. The two slots keep registration away from a suspended
producer's `AtomicWaker` operation; a nesting count retains each slot until
all its notifications finish. No lock, critical section or unsafe code is
needed. Cross-core memory safety does not imply this priority progress
guarantee.

`oer-portable-sync` is a separate portable crate because memory ownership, protocol
ports and chip drivers consume it independently. Its only dependency is
`oer-portable-waker`, whose `AtomicWaker` holds one task's waker and is the one
place of this notification's `unsafe`; neither pulls memory's buffer machinery or
Embassy into a protocol contract.

A call to `AtomicWaker` makes a fixed number of atomic operations and at most one
waker call, with no retry loop of its own. That bound is algorithmic, not a
machine-time bound: a strong compare-and-swap is a reservation loop on RISC-V.
A registration owes its task a wake when a wake came during it, and carries that
wake through the waker it was given. Its model checks run with
`cargo test -p oer-portable-waker --features loom --release`.

## Notification paths

Paths in the table are relative to the repository root. A row naming a file
of a package in the workspace's `exclude` (what stood on the old Wi-Fi path) describes sources outside the build: no built
image runs it ([repository layout](repository-layout.md)). P1 includes the
station service, network stack and applications; the word “radio” in a type
name does not establish that its task runs on P2.

| Place | Producer → waiter | Risk, mechanism and progress |
| --- | --- | --- |
| `protocols/network/runtime/src/returns.rs`: return lane | Any holder of a `Returner` → the task holding the `ReturnEnd` | Same hart. One cell with one registrant, the service holding the end. The block is stored and `pending` set before the wake, and `pending` is read after registering |
| `protocols/network/runtime/src/socket.rs`: result places, credits | Network service or an observer dropped or read → one observer, or the socket waiting for a credit | Same hart: a socket and its service share one, and an observer is affine to its one place. One cell per place and one for credits, so registrations of a cell never differ. The word is published before the wake and checked after registering |
| `protocols/network/runtime/src/socket/lent.rs`: lent buffers' returns | The application dropping a `Lent` → the network service holding its socket's loans, or the next service that adopted its `LateSocket` | Same hart: a lending socket and its service share one. One cell per lending socket, registered by one task at a time: its service, then the service that adopted it. The count is raised after the buffer went back to its port and before the wake, and read after registering |
| `protocols/network/runtime/src/local.rs`: a producer's end flag | The service's retirement or drop → the one task waiting in `LocalEnd::ended` (a producer's blocked sender) | Same hart, one registrant: the flag is stored before the wake and read after registering |
| `protocols/network/runtime/src/watch.rs`: the interface's address | The network service's publication at a turn's end or its retirement → the one task waiting in `ConfigurationWatch::changed` | Same hart as the service, one registrant: the value is written and the count moved before the wake, and the count is read after registering |
| `hil/probes/esp32s31-case-c-sender/src/radio.rs` (both pair probes): the radio's hand-over | The radio's owner P1 → the radio level's task P2 (a command); the radio level's task P2 → the owner P1 (a result) | `portable/hand-over`'s exchange, one command in work at a time. The radio level's end is woken from the level below it: its notify is a `PriorityWaker` (upward). The owner's end is woken from above: an ordinary AtomicWaker (downward). Each place's value is published before the wake and its end checks after registering. Asking spends the owner's end until the result, so neither side waits for room (`protocols/hil/agent/src/line.rs` holds it for the console). |
| `soc/espressif/esp32s31/drivers/radio/ieee80211/port/src/link.rs`: the port's questions of the radio's session (`soc/espressif/esp32s31/drivers/radio/session/src/lib.rs`) | The port P2 → the session P1 (a question); the session P1 → the port P2 (its answer, and the indication that a stop is needed) | `portable/hand-over`'s exchange, one a question. The session's end is woken from the level above it: an ordinary AtomicWaker (downward). The port's end is notified by a pend of its level's line, which the composition gives and which stores no waker. The indication is a latch raised before the pend. |
| `portable/embassy/net/src/ip.rs`: `State.runner` | The service's `Control` → its runner, P1 | `PriorityWaker` after the atomic request. |
| `soc/espressif/family/platform/executor/src/peer/obligation.rs` | Peer client task → liveness supervisor task, both of one executor `C` | No waker cell: the supervisor's task handle (`C::current`) sits in a `ContextCell` of `C`'s context and every seat write wakes it with `C::wake`. Writes take the checked proof of `C`'s context (`signal::enter`) and the supervisor registers only after `signal::enter_task`, so both run in one executor context, never at once, and the wake stays on its hart. |
| `portable/hand-over/src/waking.rs`, `exchange.rs`, `lib.rs` | One context → another of the same hart, or of the other | Ordinary AtomicWakers are the default consumer and producer notifies (`lib.rs` re-exports the type). Ends on two harts name executor-signal notifies instead and use no waker. The generic queue must not be composed across priorities with an upward wake. The exchange (`exchange.rs`) is two places of depth one with a notify an end, named by the composition, and an end woken from a level below its own names a `PriorityWaker`. |
| `portable/hand-over/src/one_executor.rs`: the queues of `protocols/network/runtime` | Network service ↔ application, two tasks of one executor | No atomic: the cursors are cells and the waker lies in one (`TaskWaker`). The queue is not `Sync`, so an end never leaves its executor. Registering comes before the look, as in every form. |
| `soc/espressif/family/platform/executor/src/time_driver.rs`, `timer_queue.rs` | Timer alarm P4 (`radio`)/P1 → owning executor P2/P1 | Alarm latches/pends; the executor services its own timer queue. Expired timers and foreign-context rejection call the task waker directly without an AtomicWaker or a lock held by a lower-priority producer. |
| `soc/espressif/family/platform/interrupt-table/src/signal.rs` | Higher handler (`FromHandler`), lower task (`FromTask`), the executor's own task (`FromOwnTask`) → bound executor on the same hart; a peer hart's task (`FromPeerHart`) | Shared state is an atomic fact word. The executor's own task cannot preempt its round; it publishes facts and pends the next round. Only the receiving executor touches its task handle (`SignalExecutor::Task`, woken by a direct call, no `Waker`); the raising context never owns it, and a waker that names no task of the executor is refused. |
| The Wi-Fi model, `portable/time-virtual` | Parts of one task or one host model world | RefCell/Option or MultiWakerRegistration, not Sync. No shared cell crosses execution levels. |
| Cooperative `cx.waker().wake_by_ref()` in driver/HIL/probe steps | Task → itself | Direct executor waker, no shared registration held during the callback. |

The network device, radio runner, RX publisher and link controller cannot be
copied or sent to another thread. The RX queue's ordinary wakers and the pool
waiter remain in one P1 composition; no new cross-priority distribution is
admitted.

A cell holds one waker, so all its live registrations must be interchangeable
for waking; otherwise each needs a registration of its own. One task does not
give this: a combinator may hand each child its own waker. A queue's affine ends
prove it by type. The cells reached through `&self` keep it by composition.

No package depends on `embassy-sync`; the layer test refuses a direct normal
edge, and the absence of priority preemption does not admit a new
mutex-backed path.

## Static check

`cargo test -p oer-tools-test-layers` inventories raw AtomicWaker spellings in
production source under `soc/`, `portable/`, `protocols/`, `oer/`, `examples/`
and `hil/`. Only reviewed files with their recorded occurrence counts are
admitted; new files or additional uses require review. It sees neither a
`PriorityWaker` nor a cell a queue's default type parameter names. The upward
fields are separately checked for `PriorityWaker`. This is a grep gate, not
priority inference:
a change of executor placement, a type alias or a renamed dependency needs the
composition review described above. It does not infer priorities from a
Rust type name or audit the source of external dependencies.
