# Espressif executor

`oer-soc-espressif-family-platform-executor` runs statically placed tasks over the platform port.
The image selects its chip binding, contexts, task set and timers. Protocol
runtimes expose futures; images choose which executor polls them.

## Tasks

Each executor's tasks are declared by `tasks!`, as a set bound to that
executor by type (`InterruptExecutor<B, N>` or `Executor<B, N>` of the chip
binding `B`). A set may extend one other set of the same executor and mode
(`App: Executor<B, 0> extends Library { … }`): the base's tasks keep their
indices, the extending set's follow them, and running the executor with the
extending set polls both through direct calls. `Spawner::base` gives the
base's start right from the extending set's spawner, so a library declares
its service tasks once and an image adds its own after them. A base on
another executor fails const evaluation and one of another binding or mode
fails the `Extends` bound.
Each task lives in a static slot of its own type; a start writes the task's
start in place, once: a second
start is refused (`AlreadyStarted`). The executor makes the future in place, around
the start's handle, at the task's first poll, in its own context, and the future never moves.
The executor keeps one ready bit per task (at most `MAX_TASKS`), polls each
task ready when a round starts once, by a direct call per task, and drops a
finished task's future in place. A task woken during a round waits for the
next one, after the executor's timers and signals. An interrupt-mode
executor's tasks may start from a lower context: the start claims the slot,
writes the start and only then sets its bit; only the start crosses
contexts, so it is `Send`, and the future need not be. Every waker has one vtable, the binding's, whose data is the executor and the task's
index, never a pointer; the timer queue keeps one deadline per task by that
index. Each task's poll is one direct call of its never-inlined instance of
`task::poll_task`, whose zero-sized first parameter, `task::PollBoundary`,
marks it in the DWARF for the image checks; a task set whose executor the
image never runs links no boundary and none of its tasks' code.
A thread-mode executor's `run` also takes roots (`task::Roots`, `()` for
none): futures pinned in the frame of the function that runs it, which
never returns, for the futures whose types only the image knows. Each
root is a task at the index after its set's tasks (the set and its roots
fit `MAX_TASKS`, checked at monomorphization): its waker names it, its
signals and timers are a task's, and every root is ready for the first
round. A root is polled through its own never-inlined `task::poll_root`
with the same `PollBoundary` parameter, so the image checks find it as a
task root; a finished root is not polled again. Both executors
implement `SignalExecutor`, so an `IrqSignal` wakes a task of either by its
`TaskId`. An executor's context is the executor that runs on the core and
the interrupt level it entered at (`mintstatus.mil`): a hardware interrupt
that preempts it runs at a higher level and is never its context, so it gets
no signal context and no timer slot. The executor's calls into the chip
(software interrupt lines, the wait for an interrupt, the interrupt level,
the core, the system timer's counter, the pending sources) sit in
`chip.rs`; architectural instructions come from `oer-portable-machine-riscv`. The executor
names no chip: its code is generic over a chip binding `B: Binding`, whose
`Port` is the chip HAL's implementation of the platform port's
`ExecutorPlatform` and `Platform` (`oer-soc-espressif-family-contracts-platform`) for source
IDs, pending and debugger reads, the software lines, the counter, the
comparators and the fatal path; the hart geometry is the port's. Rust has no
generic statics, so the chip's composition crate declares the binding once
with `bind!(Esp32s31, Port)` (`soc/espressif/esp32s31/composition`): the `Storage` of the
port's published lines, counter latch and comparator writer, the one
`static` waker vtable. An image whose tasks still wait through `embassy-time` declares its time driver with `time_driver!`,
which exports the Embassy time driver's `_embassy_time_now` and
`_embassy_time_schedule_wake` symbols. The signal lists and memory contexts
(`ThreadContext<SWI>`, `InterruptContext<SWI>`) name no binding, since an
image links one.

## A level's task

`level` holds a level's one task: an `async fn` declared with its entry by
`level_task!`, whose host is the vector of a `Task` entry of the image's
table (`TaskPart => Host, …, Task`). Its place (`level/place.rs`'s
`LevelPlace`, whose operations name who may call each) is one static: the
stage (`Empty`, `Started`, `Running`, `Ended`), the start's slot, the storage of
the future, the slot of the line's pend and the one-slot hand-over of the end, which carries
the output.

- `bind` takes the entry's token: the router binds the line disabled and
  gives its pend, which goes to the slot once, and its control (enable,
  disable, clear). The owner's handle, `LevelLine`, holds the place's owner
  side, the control and a pend, and stays in its owner's place: every
  transition takes it by `&mut`, the order kept by two zero-sized proofs,
  `Resting` (the bind's and a retirement's) and `Ended`.
- `LevelLine::start` takes `Resting`, writes the start and enables and
  pends the line.
- The entry makes the future in place, at its first poll, around the start's
  handle ([below](#a-start-in-its-place)) and polls it under
  its poll boundary (`level_entry`) with the level waker: the binding's one
  vtable, whose level kind takes an even word for a slot's address (a task's
  word is odd) and pends its line.
- At the future's end the entry drops it in place and sends the output;
  `LevelLine::ended` gives it with `Ended`. It belongs between a start and
  its retirement: at rest nothing ends it. `LevelLine::retire` takes
  `Ended`, disables the line, clears its pending byte, empties the place and
  gives `Resting`.
- The task's timer (`LevelTimer`) writes nothing to the hardware: a wait
  records the earliest deadline, and `drive`, which holds the alarm
  (`LevelAlarm`), arms it after each poll that ends pending and disarms it at
  the end. A wait is polled again on every entry, as the whole future is.
- A hand-over's end the task waits on is notified by its `Pend`
  (`LevelNotify`), which stores no waker; the task's timer's handler holds
  its own `Pend` in its part (`WithPend`) and raises it with its witness.
- The platform's level-task contract (`oer-soc-espressif-family-contracts-platform`'s
  `LevelTaskLine`, `LevelWait`, `LevelRun`) is implemented here, once:
  `LevelLine` is the line an owner holds (with `LevelLine::pend`, the
  owner's pend of it),
  `OwnLevel` is a level task's own level: the proof of its hart its entry
  handed down when its future was made (`LevelHost::make`), made in the
  future and never crossing a task, and its wait for its own next entry
  (`NextEntry`: pending at its first poll, ready at the next, registering
  nothing), and `LevelRaise`, built with it, is a running task's raise of
  the task below. The wait is the waiting task's own, never the line's of
  another task. A driver names the contract, never these
  types, and no image writes an adapter.
- A level's task, its owner and its raisers are on hart 0; the module's doc
  says what a level's task on hart 1 needs.

## A start in its place

A task's start, an executor's and a level's, stays in the slot its starter wrote
it to. The future is made around `Given`, a one-word handle to that slot, and its
body takes the start itself:

```rust
async fn host_task(start: Given<'_, Host>) {
    let mut host = start.take();
    serve(host.console, &mut host.owner).await
}
```

So a new future holds its handle and its state, and there is no start of hundreds
of octets for the compiler to lay out anew in a frame of the future's size. That a
future is written straight into its place is still the compiler's choice, not the
language's promise: the image's report names a frame above the move limit.

A body that keeps a large start whole, as above, lays it once, where it lives between
the waits. Taken apart at the `take`, it crosses the frame of every poll.

The handle's lifetime is its future's (`TaskHost::Future<'a>`,
`LevelHost::Future<'a>`): a body that would keep it in an output or a static does not
compile (`tests/chip-ui/start_handle.rs`). So the slot is free once the future is
dropped. A handle dropped untaken drops the start.

## Radio interrupt levels

[`executor`](src/lib.rs) (`oer-soc-espressif-family-platform-executor`) places
the image's contexts on one core: the radio's interrupts at the `radio` level
(P4 in the application's grid), the radio's level task at P2, the application below
both. An interrupt-mode executor runs on hart 1 alone, in two probes. The table declares
named levels once. Signal declarations check each handler above its receiving
executor, or each raising task below it.
Equal CLIC levels on one hart cannot preempt each other.

Portable protocol policy cannot depend on this execution domain. The
architecture audit follows transitive normal/build dependencies to enforce
that boundary; portable packages cannot depend on these concrete ESP32-S31
runtimes.

Constructing an executor consumes its line's typed block (`FROM_CPU_<N>`, a
shared block: every context raises it through `&self`). Wakers raise the
published line; only the line's handler lowers it, and it lowers it before it
takes the work, so a raise during the work runs another round. A raise
reads the line back. Every raise (`raise_interrupt`)
fences `w, o` after the raiser's published facts and before the device
write, and every handler round (`serve`) lowers, fences
`o, rw` and only then takes the facts: a memory fence alone orders no MMIO
access. Across harts this order is conditional on two hardware
preconditions the repository does not establish: the core honors the I/O
bits of FENCE and the two harts' writes of one `HP_CPU_INT_FROM_CPU_n` word
are serialized (H1), and a level last written 1 eventually pends on the
receiving hart (H2).

## Harts

Each executor starts with its hart's `Hart<H>` (from that hart's interrupt
enable) and const-checks that its table entry names hart `H`. An
interrupt-mode executor's entry names the type `Round<Tasks>` as its handler,
and `InterruptExecutor::start` binds only an entry whose round is that of the
tasks it starts, a type check (`tests/chip-ui/executor_round.rs`); an executor
runs on any hart that has its own router, including a secondary hart's
interrupt-mode executor on its own `FROM_CPU` line routed to that hart's
bank. Each executor's ready mask and task slots are its own, as the running
context is its hart's, and its task wakers stay on its hart: a wake on another hart than
the task's executor's records `WakerCrossedHarts` (the executor, its hart
and the waking hart) and resets, before the task is marked. A task on one hart reaches a
task on another only by raising the other executor's `IrqSignal`, declared
with a `FromPeerHart` raiser. [`peer`](src/peer.rs) carries one request and
its answer between two such tasks over an `oer-portable-memory-hand-over` in-place request
slot: a successful `post` creates the obligation of one answer by the
deadline it names, which the client keeps across cancelled waits; the slot
is `WORKING` only inside the server's call. The client returns an answer
only when its own executor's timer, read after taking it, is still before
the deadline; otherwise it ends in the terminal `PeerError::Expired` and
stays quarantined: a late answer is never returned and nothing more posts.
`PeerServer::serve_one` answers one request; work that waits (an AES
operation on the server's timers) runs between two answers, on what the
first one handed over, never inside the in-place call.

[`peer::liveness`](src/peer/liveness.rs) is the durable supervision of a
peer hart: the image declares a static seat, which `liveness::pair` claims
once, and a never-ending supervisor task that owns it and its executor's
timer. Every stated `Period` it posts a `Beat`, which the `Responder` task
echoes within the stated deadline; an echo not taken before the deadline
ends supervision with `LivenessError::Overdue` (its sequence, deadline and completed rounds), which
the image records (`LivenessOverdue`) and resets on. A completed round
proves that the responder's hart runs its executor and polls the responder
and that both signals cross; it proves nothing about other drivers there.
When the supervisor's executor stops, nothing supervises: the RTC watchdog
that executor feeds remains the bound.

The supervisor also watches the requests of its executor's clients
([`peer::obligation`](src/peer/obligation.rs)). It owns a static
`Obligations<N>` table, claimed once, and issues one seat per channel
(`Supervisor::watch`), which `peer::pair` requires. The client publishes the
request's deadline into its seat before the server sees the request and
withdraws it only for an answer taken before the deadline; an expiry, a late
answer, or a wait abandoned or never started leave it there. The supervisor
wakes at the earliest watched deadline and at every seat write, during the
beat's wait as between rounds, and ends with
`LivenessError::RequestOverdue` (channel and deadline), which the image
records (`PeerUnanswered`, last word 2) and resets on. Executor locality is
checked: `post` and the discharge take the proof that the caller runs in
the client executor's context (`signal::enter`), and the supervisor
registers its task only after proving that one of that executor's tasks
polls (`signal::enter_task`); outside it, `post` returns
`PostError::Foreign` before publishing anything. A seat keeps its posted
flag apart from the deadline, so every `Instant` is watched unchanged; the
64-bit deadline is read whole or skipped and read again after the writer's
wake.

The time driver consumes `SystemTimer`, containing
the running timer's disjoint owners from the reset root: our comparator writer, three alarm
acknowledgers that each strobe their own bit of the shared
acknowledgement block, and the shared counter latch, which every context
of every hart reads through `oer-soc-espressif-family-drivers-system-timer`: strobe, 64 bounded
VALID polls per settle, then up to 16 LO/HI/LO rounds, retaining a
monotonic floor when other strobes (a preempting context's, or another
hart's between any two accesses) prevent verification. The binding
requires the family driver's latch atoms on the platform port's counter owner;
HAL performs no retry. S31 selects 16 ticks per microsecond. Alarm
interrupts never borrow the comparator writer or a task's timer queue.
Successful `init` returns the affine, hart-local `Time<B>`;
each additional `bind` borrows it. A timer binding cannot precede initialization.
`Time::timer` lends the hart's tasks a `Timer<'_, B>` (`Copy`, not `Send`), which
waits in the queue of the task that polls it, and `Time::clock` gives a
`SystemClock<B>` (`Copy`, `Send`, `'static`), which only reads. A wait polled with a
waker that is not the executor's own, a join's for each of its children, is woken at
once: it is polled in every round until its deadline and ends when it is due.
An executor on another hart gets its comparator through `grant`, which
borrows the same authority on the writer's hart, publishes the assignment
and binds the comparator in the writer's bank, and returns an affine,
`Send` `AlarmGrant<B, SWI, Entry>`; on the alarm entry's hart,
`AlarmGrant::bind(&Hart<H>, router)` checks the entry's hart against `H` at
compile time and routes the alarm with that hart's router. The alarm's
handler there acknowledges only its own bit; the writer remains the one
writer of the SYSTIMER configuration. That executor's timer latency past a
deadline adds, as stated parts and not measured numbers, the cross-hart
raise of its publication, the writer's preemption on its hart and the
writer executor's round in progress, since the writer programs published
deadlines when it serves its timers at the start of a round.

The writable statics of this package that contexts of two harts reach, the arrays whose
neighbouring entries they write included, lie in critical SRAM: each executor's claim,
ready mask, current task and mode, each hart's running context, the binding's storage,
the time driver's assignments, published deadlines, slots and fired flags
(`placed_static!`), and the wake flags (`zeroed_static!`). The idle account of a
`cpu-load` build, an entry a hart, lies in ordinary memory. An image places its own the
same way, by `placed_static!` in `critical_data`: a signal with a `FromPeerHart` raiser,
a request slot, the liveness seat. Nothing checks an image's choice.

Software line identities use `SoftwareInterrupt`, and comparator selection uses
the platform's `Comparator`; fixed source numbers are checked in const contexts.

The interrupt table uses numeric levels and harts and each part's
`InterruptSource`, with no vendor enum. Executor start and timer binding
consume the table token and interrupt part through `Router::bind`.
Constructors consume owned HAL parts from the reset root; only the PAC root
claims hardware.

## Setup and invariant failures

`init` and `ComparatorWriter::adopt` refuse a counter whose latch does not settle, with
`Fault::CounterLatchStuck`; the image calls the fault's never-returning `reset`, which
records it through the staged runtime's `fatal::reset_recording` on platform `P`. A binding
refuses nothing, so `bind`, `AlarmGrant::bind` and `InterruptExecutor::start` do not, and
`Executor::run` never returns.

Duplicate publication and missing comparator ownership are named faults. No task, handler, comparator or
line owner is released on their terminal path. Four diagnostic words and the
reason reuse the runtime's retained panic slot; the next boot prints them,
retaining the record if console output is refused.

`SignalExecutor` is a safe scheduling contract. Each executor's context
type's `ExecutionContext` implementation proves exclusive execution on its
claimed hart, excluding preempting handlers; an architectural ID that names
no hart is no executor's context. Checked `Entered` proofs admit its
signal cells; each software line and executor mode has its own typed static
signal list. Signal task handles are `Send` values, while mutable payload
access remains confined to the receiving execution context.

## Idle account

A build of the `cpu-load` instrumentation class (`oer_cpu_load`) keeps each
hart's time in its thread-mode executor's wait for an interrupt and its
wakes (`IDLE`, one `idle::IdleAccount` a hart, under `chip`). The wait reads
the platform's monotonic microseconds at its two edges, with interrupts
masked, and adds the span: two clock reads and three stores a wake, nothing a
poll or a frame. The hart's thread mode is the one writer and the same hart
the one reader (the entry's `Cpu0`, `Cpu1`), so a read never overlaps a
write. Totals wrap; a reader takes differences between two reads. The
trace's idle boundaries below take the same two readings; a build of
neither class reads no clock in the wait.

## Trace observations

`tasks!` accepts `@observer: image::Observer;` before its task declarations;
without that entry the observer is `Noop`. `Tasks::observer` supplies the
image-selected value for each boundary, without an executor counter. Under `oer_trace`, `observation::Activity` reports work and
idle boundaries with hart, executor, raw CLIC level and wrapping platform
monotonic microseconds. The event uses platform kind 40, channel 7. No factory,
clock or context read is compiled into these points without `oer_trace`.

Work brackets timer/signal service and the entire poll round, including
preemption. Work spans of different executors overlap. Idle brackets WFI with
interrupts masked; both edges are reported after the wait and before the waking
handler runs, excluding observer work. A debugger-skipped WFI reports no idle.
The image owns counters and computes whole-hart busy time as `window - idle`;
it never sums inclusive work spans. The HIL station's `measurements` collector
samples on its own hart and refuses windows of zero or at least 2^31 us
(about 35 minutes). Timestamp and cumulative-counter differences wrap. This
information has no scheduling policy or acceptance threshold.

Timer events use the same observer and cfg. Each image declares its Embassy
time driver with `time_driver!(Binding)` (default `Noop`) or
`time_driver!(Binding, image::Observer)` for a unit-struct observer. Alarm
handlers name their receiving task set. All observer calls are static, with
no callback table. The executor retains no measurement totals or window state.
The PHY diagnostic image owns the timer report collector and its window guard.
Uninstrumented builds contain no observation clock reads or observer state.
