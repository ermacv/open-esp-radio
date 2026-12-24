# ESP32-S31 image composition

`Esp32s31` binds the family executor and staged adoption to the S31 HAL port.
Images choose their interrupt table, task set, credentials and terminal policy.

`platform::Entropy` is the entropy owner a program's start draws its
seeds from.

`start` is how a program begins. `entry!(main)` places the entry's symbol and the two
fault handlers and decides nothing; `main` is a `fn(Chip) -> !` that calls the
program's own `start`, whose steps are written out in it:

| Step | Takes | Gives |
|---|---|---|
| `chip.last()` | the chip, lent | how the last start ended, and how many came in a row |
| `chip.adopt(table)` | the chip | the devices, the table's tokens, `Hart0` |
| `hart.start_timer(counter, comparators, token, alarm)` | each by value | `Time` |
| `hart.router()` | hart 0, lent | the router, for a driver's entry |
| `hart.well()` | hart 0, lent | what the program says it is well by |
| `hart.run(&time, watchdog, line, wake, irq, roots)` | hart 0, and the time lent | nothing: it runs for good |

A step takes what the one before gave, so none comes too early or twice: a chip is
adopted once, no executor runs without a time or with an unfed watchdog, and no entry
is bound after `run`. A step refuses, with a `StartFault`, only for what no build can
know: the clock the bootstrap left, a counter that does not latch, the generator's
health, hart 1's start. Until the executor runs nothing could handle that, so it ends
in `main`: the reason is recorded, the chip is reset, and the next boot prints it.

What a program does with a start that fails is its own: `Last` tells it how the last one
ended (a panic, an exception, a refused start, a fault of the program, its own restart, a
start that ended in the bootstrap, or nothing that says) and how many came in a row. A
program that is well says so, once it does what it is for. Two operations end a running
program, and both take the owner of the cores, which the start gives to the program alone:
`restart_chip`, its own word, and `program_fault`, a fault of its own with its reason. A
start takes the table's tokens apart by name, so that an entry nobody binds does not build.

A task is a root of the executor and borrows its state from `start`'s frame. It waits
by a timer lent by the time (`time.timer()`); a level's task and whoever only reads
take `time.clock()`. `Chip<O>` names in its type what the program observes at its own
end beside the runtime's record: `Nothing` by default, or `Controller`, the interrupt
controller's words after an exception, which needs more of the interrupt stack. A
program's own places are opened by the rights the chip comes with (`chip.rights`, the
first of which is `start::First`).

`exception::capture` is the exception hook of a program that observes the controller
(`start::Controller`). The runtime has already retained the trap frame before it stopped
the other hart; the hook adds only what it reads afterwards: the trapping
hart's pending sources, `mtvec` and `mtvt`, and, for an interrupt of a line
without a handler, the routes to that line and its state, which it reads
only when the stop held. The record names its start, as the runtime's frame record does, and copies the frame's
identifying registers (`mcause`, `mepc`, `mtval`, `ra`, `sp`): the two
records are committed and cleared independently, and a later trap at the
same place may leave the same registers, so an image pairs the observations
with a retained trap only when `Observed::follows` it, by start and
registers. The printed notes start with their trap's start, `mepc` and
the trap vector registers (`fatal_trap_vectors`), also for an exception,
which names no line; the frame's `fatal_start` names the same start. It
allocates, waits and panics nowhere.
`exception::report_previous` prints the record at the next boot and clears
it only after every note was written whole; `peek_previous` reads it first
without clearing, for an image that serves it. `report_stack_guard` prints
the task stack's watchpoint.

`secondary` is hart 1, in two levels with two owners. **The image's start brings it up**:
`Chip::adopt_both`, for a program that names its side of hart 1 by `second!`, adopts the
chip as `adopt` does and releases hart 1 under a boot deadline on the system timer's
counter. What the hardware may refuse is refused there. Hart 1's root then rests:
interrupts masked, it looks for work and waits in `wfi` for its own software line
(`FROM_CPU1`), whose row in the program's table is of class `Rest` and whose token no
program is given. **A run is the program's**: `Hart1::run` has hart 1 do the program's
`main` for it with what it is lent, and refuses nothing. `Hart1Running` has nothing but
the end, which gives hart 1 at rest and what was lent. Let go, the run goes on for the
program's life.

- The program binds hart 1's rows on hart 0 (`Hart1::rows`) and lends the lines; the
  run opens them, by guards that close them.
- `OnHart1::run` runs roots on hart 1's executor until each has finished. Its interrupts
  are enabled meanwhile and masked otherwise.
- The question and the answer are one `Exchange` in SRAM. It orders memory; lines and
  devices cross too, so a full fence stands before and after each crossing.
- What a run opened or drove and did not close is the program's, as on hart 0: the end
  resets nothing.

`console::Binding` mounts the family USB driver on image-selected interrupt and
executor entries. The nominal `Console` implements async Read/Write, and `Pads`
retains the independent right to disconnect USB. Early output and lost-record
accounting keep the HAL's existing exclusive writer protocol.

`sampler::Storage<N, T>` is a sampler of the program counter on a TIMG1 timer
`T` (`Timer0` on hart 0, `Timer1` on hart 1) for an image that binds its
entry above the levels it wants to see. T1's handler takes its entry
as the event: its interrupt part strobes T1's acknowledgement and cannot
read the group's status words. Between `start`
and the tick after `stop` the timer runs an absolute schedule: tick `k` is due
`(k + 1) * period` after the start on the timer's own counter, and each
tick moves the alarm one period on without a reload, so handler latency
shifts no later tick; a tick due under masked interrupts fires where they
open. Each tick sends one `Sample`, three words: the interrupted `mepc`, the
tick with `mcause.mpil`, and in an image of the class `profile` the
interrupted `ra`, which the staged runtime's interrupt entry recorded
(`stacks::interrupted_ra`; the sampler's level is the hart's highest, so no
entry runs between); in a function that calls nothing it names the caller.

The handler and the task share four queues of `portable/memory/hand-over` and no
flag: the session (the timer's program with the schedule and the account)
goes to the handler at the start and back at its end; a stop is found at the
next tick; and the samples, `N` of 12 octets each, are taken by the task
(`Sampler::sample`). A sample that finds its queue full is left out, and the
session's `Account` (`Sampler::ended`) counts it as missed: it falls into the busiest
stretches, so a reader with many missed gives no shares. A tick that finds a
stop sends none, stops the timer and hands the session back. The right to
start is a value (`Idle`), which a start takes and the end gives back, so one
session runs at a time. A start gives `Runs`, with which the session is
stopped and its account asked for. A stop names its session: one that comes
after its session ran out by itself waits for a tick of the next and stops
nothing, and beside it there is room for the next one's own. The start runs
with the hart's interrupts masked, so that the first tick finds the session.
Idle, the timer stands still.

The composition has no HIL dependency, credentials, reconnect policy or test
verdict. Instrumentation remains an image cfg, with no diagnostic counters in
the product path.
