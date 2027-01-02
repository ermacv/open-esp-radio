# Espressif executor

`oer-soc-espressif-family-platform-executor` runs a program's futures over the platform port.
The image selects its chip binding, contexts and timers. Protocol
runtimes expose futures; images choose which executor polls them.

## Tasks

An executor's tasks are its roots (`task::Roots`, `()` for none): futures pinned in the frame
of the function that runs it, whose types only the image knows. They compose as pairs, at most
`MAX_TASKS` of them, checked at monomorphization. A root borrows its state from that frame, so
neither it nor its state need be `Send`, and nothing starts or refuses a task at run time.

The executor keeps one ready bit a task, polls each
task ready when a round starts once, by a direct call, and does not poll a
finished root again. Every root is ready for the first round. A task woken during a round waits for the
next one, after the executor's timers. Every waker has one vtable, the binding's, whose data is the executor and the task's
index, never a pointer; an executor's deadlines, one a task, lie by that
index. Each poll of a root is one direct call of its never-inlined instance of
`task::poll_root`, whose zero-sized first parameter, `task::PollBoundary`,
marks it in the DWARF for the image checks. A hardware handler tells a task by `HandlerNotify`, the notify of a
`WakingLatch` (`portable/memory/hand-over`): it keeps the word of the task's waker and marks that task by a direct
call, or pends the line of a level's task, and it lies in the SRAM. A waker of another kind, a combinator's own, no
handler can call: such a wait is woken at once and asks again in each round. A wake from the context of the task's own
executor needs no pend: which one runs on the core, at which interrupt level it entered (`mintstatus.mil`), says it. The executor's calls into the chip
(software interrupt lines, the wait for an interrupt, the interrupt level,
the core, the system timer's counter, the pending sources) sit in
`chip.rs`; architectural instructions come from `oer-portable-machine-riscv`. The executor
names no chip: its code is generic over a chip binding `B: Binding`, whose
`Port` is the chip's platform's implementation of the platform port's
`ExecutorPlatform` and `Platform` (`oer-soc-espressif-family-contracts-platform`) for each
hart's own software line and its source, the counter, the debugger's read and the fatal path; the hart geometry is the port's. Rust has no
generic statics, so the chip's composition crate declares the binding once
with `bind!(Esp32s31, Port)` (`soc/espressif/esp32s31/composition`): the `Storage` of what
every context reads, the counter and each hart's line, each in a cell that one right of the
root fills, and the one `static` waker vtable. An
image links one binding.

## A hart that may be held still

A hart takes the chip to sleep, and the PSRAM has no clock meanwhile. So the other hart has to stand still, in the SRAM, for that time. `Resting` is a
form of what an executor waits by (`WaitsBy`), around `Own` or `NoWaits`: its wait for an interrupt is also its word that it rests until its next deadline
(`oer-portable-memory-hand-over`, `Standstill`), and runs from the SRAM, as does the hart's stack. Asked, the hart looks once more whether a task was woken, and then reads that
word until it is let go. An image whose harts are never held names `Own` alone and has none of it. `Timer::woken` is the same look for the hart that asks.

## A level's task

`level` holds a level's one task: an `async fn` declared with its entry by
`level_task!`, whose host is the vector of a `Task` entry of the image's
table (`TaskPart => Host, …, Task`). Its place (`level/place.rs`'s
`LevelPlace`, whose operations name who may call each) is one static: the
stage (`Empty`, `Started` with the start, `Running`, `Ended`), the storage of
the future, the slot of the line's pend and the one-slot hand-over of the end, which carries
the output. A task that never ends names no output in `level_task!`: its place has no such hand-over, and `Running::ended`
of it does not build.

- `bind` takes the entry's token: the router gives the closed line's pend, which goes to the slot once, and its control (enable,
  disable, clear). The owner's handle, `LevelLine`, holds the place's owner
  side, the control and a pend, and stays in its owner's place: it is the task at rest.
- `LevelLine::start` borrows the line and the proof of its hart, writes the start, enables and
  pends the line, and gives `Running`, **a guard**: the task runs no longer than that lives. Its destructor disables the
  line, clears its pending byte and leaves the place empty. A future that did not finish is dropped there with all that it
  holds: the last resort, and who wants the task's parts back asks it to end and awaits `Running::ended`.
- A start does the same before it writes, so a guard that was forgotten leaves nothing in its way, and a pend that came
  while the line was shut enters nothing.
- `LevelLine::start_for_good` takes the line and gives no guard: for a level that lives as long as its program.
- **The line and its guard are neither `Send` nor `Sync`**: they stay in the context that bound the line, below the task on
  its hart. A handler above it, or the other hart, would let its future go in the middle of a step.
- The entry makes the future in place, at its first poll, from the start
  ([below](#a-start-in-its-place)), and polls it under
  its poll boundary (`level_entry`) with the level waker: the binding's one
  vtable, whose level kind takes an even word for a slot's address (a task's
  word is odd) and pends its line.
- At the future's end the entry drops it in place and sends the output, which `Running::ended` waits for and takes, once a
  start. A wait let go has taken nothing.
- The task's timer (`LevelTimer`) writes nothing to the hardware: a wait
  records the earliest deadline, and `drive`, which holds the alarm
  (`LevelAlarm`), arms it after each poll that ends pending and disarms it at
  the end. A wait is polled again on every entry, as the whole future is.
- A hand-over's end the task waits on is notified by its `Pend`
  (`LevelNotify`), which stores no waker; the task's timer's handler holds
  its own `Pend` in its part (`WithPend`) and raises it with its witness.
- `OwnLevel` is a level task's own level: the proof of its hart, which its entry handed
  down when its future was made (`LevelHost::make`); it never crosses a task.
- A level's task, its owner and its raisers are on hart 0; the module's doc
  says what a level's task on hart 1 needs.

## A start in its place

A start and an output are two machine words at most, and a larger one does not compile
(`LevelPlace::new`): it lies in a static place of its composition and crosses as
`placement::Occupied`, which its other side empties and fills again at its end. So a restart
carries a word each way.

The entry takes the start out of the place's stage and makes the future of it, which empties the
start's place at its first poll:

```rust
async fn host_task(start: Occupied<'static, Host>) -> Occupied<'static, Host> {
    let (mut host, place) = start.vacate();
    serve(host.console, &mut host.owner).await;
    Occupied::fill(place, host)
}
```

A body that keeps a large start whole, as above, lays it once, where it lives between
the waits. Taken apart as it is taken out, it crosses the frame of every poll. That a
future is written straight into its place is the compiler's choice, not the
language's promise: the image's report names a frame above the move limit.

## Radio interrupt levels

[`executor`](src/lib.rs) (`oer-soc-espressif-family-platform-executor`) places
the image's contexts on one core: the radio's interrupts at the `radio` level
(P4 in the application's grid), the data's level task at P2, the application below
both. The table declares
named levels once.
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
access. Across harts this order rests on two facts of the hardware: the core
honors the I/O bits of FENCE and the two harts' writes of one
`HP_CPU_INT_FROM_CPU_n` word are serialized (H1), and a level last written 1
eventually pends on the receiving hart (H2). No text of the vendor's states them; a
million wakes each way at once lost none (`HW_S31_FROM_CPU_ACROSS_HARTS_20261223`).

## Harts

Each executor starts with its hart's `Hart<H>` (from that hart's interrupt
enable) and const-checks that its table entry names hart `H`. Each executor's ready mask and task slots are its own, as the running
context is its hart's.

A wake of a task works from any hart: it marks the task, atomically, and raises its
executor's software interrupt, whose table entry routes it to the executor's hart. So
tasks on two harts share a hand-over as tasks on one do, an exchange or a queue of
[`oer-portable-memory-hand-over`](../../../../../portable/memory/hand-over/README.md) with its
default notify, and an asker's deadline is a wait on its own timer. A level's task, which is on
hart 0, is woken by a store of its line's pending byte: hart 0 stores it in its own controller, hart 1
through its window into hart 0's (`PendFromHart1`). The line enters as for a wake of its own hart
(`HW_S31_DOORS_BETWEEN_HARTS_20261227`).

## Time

A task waits by a timer that it is lent, and nothing about a wait is shared between
contexts:

- **`Waits`** holds one executor's deadlines, a cell a task, in the frame of the program that
  runs it. A wait writes the cell of the task that polls it (the executor's waker names the
  task) and reaches no register. A wait polled with another waker, a join's for each of its
  children, is woken at once: it is polled in every round until its deadline and ends when it
  is due.
- **`HartAlarm`** is the executor's comparator of the system timer at rest: its target, and
  the line of its row of the table, closed. It is made on hart 0 and crosses to its hart
  (`Send`). Row `Alarm<B, SWI, P> => Alarm::enter` has the comparator's interrupt, whose
  handler acknowledges its own bit and pends the executor.
- **`Own`**, the two together, lends the tasks their `Timer<'_, B, SWI>` (`Copy`, not `Send`)
  and is taken by the run. **An `Own` let go without a run wakes nobody**, and it says so
  (`must_use`). `NoWaits` stands for none: such an executor's tasks have no timer.
- **`SystemClock`** (`Copy`, `Send`, `'static`) only reads. `publish_counter` makes it of a
  started timer's counter.

A round marks the tasks whose deadline has come, polls, and then has the
comparator hold the earliest deadline: once, whatever its tasks asked. It loads nothing where
the comparator holds that deadline and no alarm came. After a load it reads the counter: a
target that passed meanwhile, or is nearer than a load takes, is due, and the executor goes
round again before it sleeps (`oer-ip-espressif-systimer-access-order`, `arm`). No
deadline is a target two years ahead: a comparator stays enabled from the timer's start on, so
that no executor writes a word another one writes. An alarm that comes for a target that was
replaced finds nothing due.

After an alarm the deadline is loaded again even where it stands: the read of the counter may
end unverified, on a floor below the deadline, and the alarm that came would be the only one.

Every context of every hart reads the counter through
`oer-ip-espressif-systimer-access-order`: strobe, 64 bounded
VALID polls per settle, then up to 16 LO/HI/LO rounds, retaining a
monotonic floor when other strobes (a preempting context's, or another
hart's between any two accesses) prevent verification. The binding
requires the family driver's latch atoms on the platform port's counter owner;
The latch performs no retry. The latch's owner names its counter's rate (`CounterLatch::RATE`).

## Statics and sources

The writable statics of this package that contexts of two harts reach, the arrays whose
neighbouring entries they write included, lie in critical SRAM: each executor's
ready mask and current task, each hart's running context, the binding's storage and the word
of each executor's alarm that it came (`placed_static!`), and the wake flags (`zeroed_static!`). The idle account of a
`cpu-load` build, an entry a hart, lies in ordinary memory. An image places its own the
same way, by `placed_static!` in `critical_data`: the hand-overs between its harts.
Nothing checks an image's choice.

An executor is its hart's: executor `n` runs on hart `n`, by software interrupt `n`
(`SoftwareInterrupt`), so who wakes it knows its hart. Fixed source numbers are checked in
const contexts.

The interrupt table uses numeric levels and harts and each part's
`InterruptSource`, with no vendor enum. Executor start and an alarm
consume the table token and interrupt part through `Router::bind` or `Rows::bind`.
Constructors consume owned parts from the chip's root; only the PAC root
claims hardware.

## Setup and invariant failures

Nothing here refuses. The one fault of the hardware, a counter whose latch does not settle,
is the timer's start's (`Fault::CounterLatchStuck`), which the image records by the fault's
never-returning `reset`, through the staged runtime's `fatal::reset_recording` on platform
`P`. `Executor::run` never returns: the hart's program ends with the chip's
reset. `Executor::run_to_end` returns when each of its roots has finished, and leaves the
executor's words as they were before: no task ready, no deadline kept, its alarm's line closed
and its comparator without a target, and gives the alarm back. A waker that outlived its task
marks a bit and raises the hart's line, which finds nothing; the next run forgets it. `Executor::rest` is the idle of a hart that
runs nothing: it lowers the hart's own line, looks for work and waits. `Raise` is the
notify by that line, and `OwnLine` the line installed before its executor is made on its
hart.

A level task's waker that is woken on another hart is the one fault of our own software left.
Four diagnostic words and the
reason reuse the runtime's retained panic slot; the next boot prints them,
retaining the record if console output is refused.

## Idle account

A build of the `cpu-load` instrumentation class (`oer_cpu_load`) keeps each
hart's time in its thread-mode executor's wait for an interrupt and its
wakes (`IDLE`, one `idle::IdleAccount` a hart, under `chip`). The wait reads
the counter's time at its two edges, with interrupts
masked, and adds the span: two clock reads and three stores a wake, nothing a
poll or a frame. The hart's thread mode is the one writer, and an account is read on
its own hart (`idle_of`, which any build has and which gives `None` without the class), so that a read never
overlaps a write. The total is a 64-bit span of
microseconds and a wait is added whole, however long; a reader takes differences between two reads. The
trace's idle boundaries below take the same two readings; a build of
neither class reads no clock in the wait.

## Hart 0's work, by who ran it

A build of the same class keeps the cycles and the instructions of hart 0 parted exactly (`account`): the handlers of the
data's level, the level's task without what came over it, and by difference what is below. Each context adds two reads
of its own clock, the hart's counters without what ran above it, so none masks an interrupt for it. The accounts lie in
critical SRAM, for the handlers write one. The cycle counter runs through the wait too, so a reader takes the wait from
the idle account. The image's reader, with the cache's counters, is the composition's `HartWindow`.

## Trace observations

`Binding::observer` supplies the observer of each boundary, without an executor counter:
`Noop`, unless a binding says another. Under `oer_trace`, `observation::Activity` reports work and
idle boundaries with hart, executor, raw CLIC level and wrapping platform
monotonic microseconds. The event uses platform kind 40, channel 7. No factory,
clock or context read is compiled into these points without `oer_trace`.

Work brackets the timers' service and the entire poll round, including
preemption. Work spans of different executors overlap. Idle brackets WFI with
interrupts masked; both edges are reported after the wait and before the waking
handler runs, excluding observer work. A debugger-skipped WFI reports no idle.
The image owns counters and computes whole-hart busy time as `window - idle`;
it never sums inclusive work spans. The HIL station's `measurements` collector
samples on its own hart and refuses windows of zero or at least 2^31 us
(about 35 minutes). Timestamp and cumulative-counter differences wrap. This
information has no scheduling policy or acceptance threshold.

Timer events use the same observer and cfg: when a round looked for deadlines and whether an
alarm had come, and what it loaded (`observation::timer`). All observer calls are static, with
no callback table. The executor retains no measurement totals or window state.
The PHY diagnostic image owns the timer report collector and its window guard.
Uninstrumented builds contain no observation clock reads or observer state.
