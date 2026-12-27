# ESP32-S31 image composition

`Esp32s31` binds the family executor and staged adoption to the S31 HAL port.
Images choose their interrupt table, credentials and terminal policy.

`platform::Entropy` is the entropy owner a program's start draws its
seeds from.

`start` is how a program begins. `entry!(main)` places the entry's symbol and the two
fault handlers and decides nothing; `main` is a `fn(Chip) -> !` that calls the
program's own `start`, whose steps are written out in it:

| Step | Takes | Gives |
|---|---|---|
| `chip.last()` | the chip, lent | how the last start ended, and how many came in a row |
| `chip.adopt(table)` | the chip | the devices, the table's tokens, `Hart0` |
| `Time::start(chip.system_timer)` | the system timer | `Time`: the clock and the three comparators |
| `hart.waits(&waits, clock, token, alarm)` | the place of the deadlines, lent; a comparator | `Own`, which lends the tasks their timer |
| `hart.router()` | hart 0, lent | the router, for a driver's entry |
| `hart.well()` | hart 0, lent | what the program says it is well by |
| `hart.run(own, watchdog, line, wake, irq, roots)` | hart 0, and each by value | nothing: it runs for good |

A step takes what the one before gave, so none comes too early or twice: a chip is
adopted once, no executor of hart 0 runs without a time or with an unfed watchdog, and no entry
is bound after `run`. A step refuses, with a `StartFault`, only for what no build can
know: the clock the bootstrap left, a counter that does not latch, the generator's
health, hart 1's start. Until the executor runs nothing could handle that, so it ends
in `main`: the reason is recorded, the chip is reset, and the next boot prints it.

A program that hangs is reset by the RTC watchdog, some nine seconds after its last feed.
First the harts' system alone, which keeps where hart 0 stood; four seconds later the whole
chip, where the board did not start. A start whose last start failed has the wide reset at
once (`reset_causes::hang_reset`): the narrow one leaves the PMU and the modem's power as they
were, which may be what fails. A hang is always a failure; a fault that its record tells
(a panic, an exception, a fault of the program, a refused start) is one only where that start
had not called itself well. A start that came of the wide reset or of the supply is clean and
has both stages again.

A program that ends by a recorded fault is reset by the software, and as wide as the watchdog
can at the second such failure behind another, the fourth, the eighth and so on by doubling. The
record is written first, and the next bootstrap makes that reset at once. **A board that fails at
every start** is made clean so now and then, and leaves USB for a moment each time; between two
such resets there is ever more time to write a new image. The failures are counted and not the
starts: a program that never says it is well has its first at the first, whatever starts came
before, and a hang or a restart among them begins the count anew.

Before the
adoption the watchdog is the bootstrap's, fed as it handed the chip over: a program adopts
within nine seconds of its entry.

`Last::stood` tells where each hart stood: held, if the image runs nothing on it; untold,
after a power-on or the wide reset, and for hart 1 where the last start had not released it; at
an address; or **locked**, by an exception inside the
handler of another. Of a lock-up the bus monitor keeps both exceptions, and keeps them until
the RTC's domain is reset, so it is told where the hart's counter is the later one's address,
and nowhere else (`stood`). What ends a lock-up:

- **Of hart 0, the watchdog**, some nine seconds later. The adoption switches the hart's own
  reset by a lock-up off for both harts, right after it armed the watchdog: that reset leaves
  the other hart and the devices running into the start. The next start tells the lock-up,
  unless this one's last start failed, whose wide reset takes it. Before the adoption the
  loader's switch stands, and the hart is reset alone (cause `0x1a`).
- **Of hart 1 while hart 0 runs on, nothing**: hart 0 feeds the watchdog, and
  hart 1 stands. **It ends only where the program asks that hart**, hears no answer in time
  and ends by its own word.
- **Of hart 1 that had stopped hart 0** (an exception's handler does so first): the watchdog.
  Its narrow reset leaves hart 0 stopped, its wide one ends in a start (cause `0x10`). That
  start is told hart 1's first exception by the retained record, and no lock-up: the wide reset
  took it.

What a program does with a start that fails is its own: `Last` tells it how the last one
ended (a panic, an exception, a refused start, a fault of the program, its own restart, a
start that ended in the bootstrap, or nothing that says) and how many came in a row. A
program that is well says so, once it does what it is for; for a HIL image its agent does. Two operations end a running
program, and both take the owner of the cores, which the start gives to the program alone:
`restart_chip`, its own word, and `program_fault`, a fault of its own with its reason. A
start takes the table's tokens apart by name, so that an entry nobody binds does not build.

A task is a root of the executor and borrows its state from `start`'s frame. It waits
by the timer that `own` lends (`own.timer()`); a level's task and whoever only reads
take `time.clock`. `Chip<O>` names in its type what the program observes at its own
end beside the runtime's record: `Nothing` by default, or `Controller`, the interrupt
controller's words after an exception, which needs more of the interrupt stack. A
program's own places are opened by the rights the chip comes with (`chip.rights`, the
first of which is `start::First`).

`exception::capture` is the exception hook of a program that observes the controller
(`start::Controller`). The runtime has already written the exception's record before it
stopped the other hart; the hook adds only what it reads afterwards: the trapping
hart's pending sources, `mtvec` and `mtvt`. It goes beside that record as its supplement, so it is never
another trap's, and it is whole or absent. The printed notes start with their trap's start,
`mepc` and the trap vector registers (`fatal_trap_vectors`). It allocates, waits and panics
nowhere. The next boot prints it inside the runtime's one report of the record
(`Binding::report_beside`), which clears both when every line was taken; `peek_previous` reads it first without clearing, for an image that
serves it. `report_stack_guard` prints the task stack's watchpoint.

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
  run opens them, by guards that close them. `Hart1::alarm` makes the executor's alarm so.
- `OnHart1::run` runs roots on hart 1's executor until each has finished, by an alarm that it
  gives back, or by `NoWaits`. Its interrupts
  are enabled meanwhile and masked otherwise.
- The question and the answer are one `Exchange` in SRAM. It orders memory; lines and
  devices cross too, so a full fence stands before and after each crossing.
- What a run opened or drove and did not close is the program's, as on hart 0: the end
  resets nothing.

`console::Binding` mounts the family USB driver on image-selected interrupt and
executor entries, and gives the console as a device (`Device`). `Device::on` compares the
block with what is wanted, sets it up where it differs, enables its events and opens its
line; the guard it gives (`On`) lends the byte stream, `Console`, and its end closes the
line, masks the events, takes the device off USB and closes its clocks. A set-up waits 10 ms
for the host to see the device leave, so `on` is awaited, in the root's future; a console that
stands as wanted, which every start finds behind its bootstrap, waits for nothing. What a
start says before its executor goes by the early writer (`Hardware::console`), in the frames of
the host link by the lane 0: the bootstrap's hand-over told by the adoption, behind the `Stage`
that names the program's texts, and a program's own lines (`early::early`). Their time is the system
timer's. The device is made of the writer (`Binding::device`, which cannot refuse): how many lines
it lost, and the number of its next frame, go with it to the first stream
(`Endpoint::take_before`), whose link goes on in the same sequence. A start that refuses
says nothing itself, whether it still had the writer or not: the next one says it.

`sampler::Memory<N>` is a sampler of the program counter on TIMG1 T0 for an image that binds
its entry above the levels it wants to see. The image places it; `Memory::split` switches the timer
on and gives the part of the entry, by which the handler reaches its state, and the sampler at rest,
which the line of the bound entry makes a sampler (`Rest::on`). A tick interrupts hart 0. Of hart 1, in an image
that runs it and says so (`Harts::Both`), it reads the program counter that the bus monitor
shows (`Hart1::counter`): hart 1 is not disturbed, its masked code is seen as any other, and
neither its level nor a caller is known. Between a start
and the tick after a stop the timer runs an absolute schedule: tick `k` is due
`(k + 1) * period` after the start on the timer's own counter, and each
tick moves the alarm one period on without a reload, so handler latency
shifts no later tick; a tick due under masked interrupts fires where they
open. Each tick sends one `Sample`, four words: the interrupted `mepc`, hart 1's
program counter, the tick with `mcause.mpil`, and in an image of the class `profile` the
interrupted `ra`, which the staged runtime's interrupt entry recorded
(`stacks::interrupted_ra`; the sampler's level is the hart's highest, so no
entry runs between); in a function that calls nothing it names the caller.

**The timer is the handler's for the program's life, and the handler's line is the task's**. Outside a
session the timer stands still, the line is closed, and one event of the timer stands under
it: the handler left it there (`Leaves::Stands`). A start lays the session down and opens
the line, so the handler enters at once, finds the session and starts the schedule; no
interrupt of the hart is masked for it. A sampler that is let go closes the line, in the midst of
a session too.

The handler and the task share four queues of `portable/memory/hand-over` and no
flag: the session goes to the handler at the start and its account back at its end; a stop
is found at the next tick; and the samples, `N` of 16 octets each, are taken by the task
(`Sampler::sample`). A sample that finds its queue full is left out, and the
session's `Account` counts it as missed: it falls into the busiest
stretches, so a reader with many missed gives no shares. A tick that finds a
stop sends none and ends the session. The handler wakes the task by a
signal of the image's (`sampler::signal`) as the 30th sample waits (`BATCH`) and at a session's end, and at no
other tick; the signal is hart 0's executor's, so the task runs there. How the sampler stands is
the sampler's to say (`Sampler::stands`): idle, which can be started, running, which can be
stopped, or ended, once, with the account. A stop names its session: one that comes
after its session ran out by itself waits for a tick of the next and stops
nothing, and beside it there is room for the next one's own.

The composition has no HIL dependency, credentials, reconnect policy or test
verdict. Instrumentation remains an image cfg, with no diagnostic counters in
the product path.
