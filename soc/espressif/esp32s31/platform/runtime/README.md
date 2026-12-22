# ESP32-S31 image composition

`Esp32s31` binds the family executor and staged adoption to the S31 HAL port.
Images choose their interrupt table, task set, credentials and terminal policy.

`platform` owns chip-specific runtime preparation, the factory identity and
entropy owner, paired P2/P1 timer installation, interrupt part types, the trace
clock and the unanswered-request reset binding. Its methods consume the actual
owned partitions; they do not claim replacement hardware or hide a fallback.

`exception::capture` is the exception hook every S31 image passes to
`entry!`. The runtime has already retained the trap frame before it stopped
the other hart; the hook adds only what it reads afterwards: the trapping
hart's pending sources, `mtvec` and `mtvt`, and, for an interrupt of a line
without a handler, the routes to that line and its state, which it reads
only when the stop held. The record also copies the claim's terminal
number, which the runtime's frame record holds too, and the frame's
identifying registers (`mcause`, `mepc`, `mtval`, `ra`, `sp`): the two
records are committed and cleared independently, and a later trap at the
same place may leave the same registers, so an image pairs the observations
with a retained trap only when `Observed::follows` it, by terminal and
registers. The printed notes start with their trap's terminal, `mepc` and
the trap vector registers (`fatal_trap_vectors`), also for an exception,
which names no line; the frame's `fatal_terminal` names the same terminal. It
allocates, waits and panics nowhere.
`exception::report_previous` prints the record at the next boot and clears
it only after every note was written whole; `peek_previous` reads it first
without clearing, for an image that serves it. `report_stack_guard` prints
the task stack's watchpoint.

`secondary::launch_hart1` starts hart 1 during boot under its own deadline
on the time driver's clock: it takes the installed time driver's
`TimeDriverReady` as the proof that the counter latch is checked and
published, so an image initializes its timers, and may grant hart 1's
executor its comparator (`oer_soc_espressif_family_platform_executor::grant`), before the
launch hands hart 1 its parts. The image's composition places hardware on
hart 1 by moving it into those parts: boot-smoke moves `AesParts` and builds
`crypto::aes_engine` there over hart 1's router's `Silent` proof, which
holds because every hart's router silences its own bank at install; images
that do not launch hart 1 keep AES on the boot hart.

`console::Binding` mounts the family USB driver on image-selected interrupt and
executor entries. The nominal `Console` implements async Read/Write, and `Pads`
retains the independent right to disconnect USB. Early output and lost-record
accounting keep the HAL's existing exclusive writer protocol.

`sampler::Storage<I, N, T>` is a sampler of the program counter on a TIMG1 timer
`T` (`Timer0` on hart 0, `Timer1` on hart 1) for an image that binds its
entry `I` above the levels it wants to see. T1's handler takes its entry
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

The handler and the task share four queues of `portable/hand-over` and no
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
