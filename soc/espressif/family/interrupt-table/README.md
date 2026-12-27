# oer-soc-espressif-family-interrupt-table

Espressif interrupt-matrix bindings and vector ABI, including the symbols
consumed by the staged runtime. A chip's controller writes a line at a level
(`Control`, from `oer_portable_machine_riscv::clic`) and closes it; the trigger
and vectoring of a line are the chip's. It is the one writer of these
words and reads none back to decide anything. A line's enable byte is the right to its
handler. Chip facts select geometry and MNLBITS. Chip crates
and firmware use this crate directly.

Each image's static table of its interrupt bindings, declared once per image
with `interrupt_table!` (a chip's platform wraps it with its CPU lines, such
as `oer_soc_espressif_family_platform_runtime::interrupt_table!`), and the router that
writes the routes and lines by it.

One line, one part, one direct call. Each entry binds one interrupt part
to one CPU line at a level on a hart:

```text
byte: [LineEnable];
contexts { app_wake: 1; radio_executor: 2; radio: 3; }
field: Token = Part => handler, line LINE, context radio, hart HART, CLASS;
```

`byte` names the chip's enable byte of a line (`LineByte`), by its path without the hart.
Contexts name levels once per image. Every entry selects a declared context;
an unknown name fails to compile. The level check enforces the chip facts'
range for every declared context, including unused ones. Entries at each
level on each hart appear from lowest to highest arbitration priority. The macro checks that order against the
facts' tie-break: on S31 a later, higher-priority peer must have a higher line
ID. Peers at one level never preempt each other.

The sources come from the part's type (`oer_portable_machine_mmio::InterruptSources`: the one
source of an `oer_portable_machine_mmio::InterruptSource`, which the PAC generator implements
for a block's interrupt side, or the several sources of a part one handler
serves together), never from the entry's text, and the handler is a
`fn(&mut Part) -> Leaves`; it learns which source fired from its peripherals' status,
never from the matrix. A part made of several members builds its sources
with `interrupt_sources![Member, ...]`, at compile time; a source listed
twice fails to compile. For each entry the macro defines:

- `__oer_interrupt_h<HART>_l<LINE>`, the strong symbol the line's vector
  calls: through a hidden entry point, `__private::vector`, it lends the
  bound part and the witness of the call (`Here<'_, Token>`) to the handler
  and runs nothing before the part is bound, never panicking (a level's task
  gets its witness through `task_vector`). An
  entry that asks for the witness names it after its handler
  (`=> on_wifi, with here, line ...`), whose handler is then a
  `fn(&mut Part, Here<'_, Token>) -> Leaves`; the caller of an entry point promises to
  be that vector, which has no name, and an entry's handler cell is the
  crate's own;
- a token type, neither `Copy` nor `Clone`, which `Table::tokens` hands out for the
  program's one right to them (`TableRight`). `Entry` is a safe trait: its mandatory `EntryProof<Self>`,
  which binds its vector to the cell that vector reads, and a token's private
  part have `unsafe` constructors, which the macro calls, and another entry's
  proof does not type-check. The macro also declares the table's type,
  `InterruptTable`, and makes it every entry's `Entry::Table`: an entry, its
  table element, its class and its handler and cell come from one
  declaration, so `Router::bind` asks nothing of the table at run time.
  A token is the one right to its entry's cell (`Single`), so a binding fills the
  cell and nothing refuses it;
- with `#[cfg(...)]` before its doc comment, nothing at all in a build that
  leaves the entry out: its table element has no handler (a zero word).

The table holds one element per source of each entry, each with the
entry's line, level, hart, class and handler.

A level between the handlers and the application runs one task: an entry
of class `LevelTask` whose part lists no source, with the token, proof,
cell, storage and `Router::bind` of every entry, and a handler
`fn(&mut Part) -> Leaves`:

```text
keeper: KeeperToken = KeeperPart => on_keeper, line 34, context keeper, hart 0, LevelTask;
```

Its line is a software line its raisers pend. The image exports it in its
own table, `LEVEL_TASK_TABLE` (`__OER_LEVEL_TASK_TABLE`): line at 0, level
at 1, hart at 2 (`u8` each), the handler's word at 4, 8 bytes on the chip
(`TaskBinding`), with no source and no class; it has no element in the
source table. The table fails to compile when a `LevelTask` entry's part
lists a source or another entry's part lists none, two tasks share a level
and hart, or an entry with a source sits on the level of its hart's task. Hardware reaches a level's
task only through a handler above it, which pends it: a timer a task one
day needs is a `Hardware` entry that pends it, which is why a task's part
never has a source.

A level task's entry of the `Task` form names its host for its part's place
(`TaskPart => Host, …, Task`, class `LevelTask`): it has no cell, its vector
enters the host (`TaskHost`), its line is written by the hart's start
hardware-vectored, positive-edge and its pending byte cleared, and
`Router::bind_task_line` gives, once, the line closed, the line's pend (`TaskLinePend`: shared, what the
raisers and a waker's slot hold) and its control (`TaskLineControl`: enable,
disable and clear, by `&mut`, its one holder's) with the proof of the bind
(`TaskBound`). A handler that raises a level task holds its `Pend` in its
part, `WithPend<P, D>`: `P`'s sources, and the right to such an entry is the right to `P`'s
handler. The router writes a line only in its
install, before any router exists, so after the bind the line's enable is written by its
control's holder alone.

A wake from the same hart is the CLIC's pend of the woken line.
`Here<'_, E>`, zero-sized, neither `Send` nor `Sync` and bounded by the
call, witnesses that the code runs as entry `E`'s handler on `E`'s hart:
`Here::on_hart::<H>()` gives the proof of the hart
(`oer_portable_machine_riscv::OnHart<H>`), the build checking `E::HART == H`. A
level task `T`'s pend, `Pend<T, R, X, L, H>`, names its two raisers in its
type: entry `R` above it, either a handler, whose raise its witness proves
(`Pend::from_handler(&Here<'_, R>)`), or a level task, which raises from its
task with its hart's proof (`Pend::from_level(&OnHart<H>)`, the build
checking `R`'s class `LevelTask`); and a task of the executor whose entry
is `X`, which raises with its hart's proof (`Pend::from_task(&OnHart<H>)`,
from the runtime's `Hart<H>::on_hart`).
A line whose raisers above sit on two levels has a pend for each, both of
its line (the radio task's line 17 in the pair: the alarm's handler's and the
keeper's). `Pend::new` takes the right to `T`'s line and the chip's handle of `T`'s line
(`PendLine<H>`, its line fixed at build), and the build checks that `T` is
a level task of hart `H` on that line, `R` strictly above it and `X`
strictly below it, all on hart `H`. A raiser holds the pend, never the
pending bytes with an index: nothing in a raiser can pend another line.

The table fails to compile when an entry's line, level or hart is outside
the chip's `Lines`, when two entries share a line and hart, when two entries
or one part list a source twice. A handler that takes another
part than its entry's or does not say what it leaves, a token bound with a foreign part,
a part bound twice
and a `Line` made outside a binding fail too (the crate's compile-fail
tests). Each entry ends with its `Class`: `Hardware` (capture, acknowledge,
latch, raise a signal; strict code) or `Task` (a level's one task); the image gate
checks each class's code. A row written `Rest` is a `Hardware` entry too: a hart's own line,
which wakes it where it rests between two runs and its executor while one runs. No program
is given its token (`Rests`): the hart's bring-up binds it and opens it for good.

The table is `INTERRUPT_TABLE`, a slice of `#[repr(C)]` `Binding`s exported
as `__OER_INTERRUPT_TABLE` for the tools that read the image: source `u16` at
0, line at 2, level at 3, class at 4, hart at 5 (`u8` each), the handler's
word at 8, 12 bytes on the chip.
The table and handler symbols are exported through this
crate's `link_fn!`, which owns the export attributes. This crate's unsafe
`LinkSlot` declarations reserve the table slice and vector function types
and names. Exports must match the declared slot's
name, kind and complete type, including function ABI. Each vector is an
`unsafe extern "C"` function inside its entry's proof, where no code has a name
for it; the table holds its address as a `Vector`, which has no operation.

`Router` is the one writer of a hart's routes, triggers and levels, over the chip's
`Controller` (the hart's interrupt-matrix bank and its own CLIC; each chip
HAL's `platform::interrupt_controller` implements it on the typed blocks and
gives the CLIC three level bits). `install` takes the controller by value
and a hart's controller is made only on that hart from its one grant (the
staged runtime's handoffs), so each hart has one router, which stays on it.
Every bank is silenced before its hart first unmasks (the secondary launch
disconnects the released hart's bank; each router silences its own at
`install`) and each router routes only its hart's entries, so a source no
entry binds is routed on no bank:

- `Router<C, H, T>` names its hart and its table in its type (`T` is the
  image's `InterruptTable`, or `NoBindings`, the table of no entry). A table
  whose entry names a source, a line or a level the controller has not fails
  to compile, and so does a controller of another hart than `H`
  (`Controller::HART`). `Router::install` silences every source and closes
  every line of the hart, then writes the table's rows of that hart: each line at its
  level (`Controller::wire`, hardware-vectored, with the trigger the chip's lines have; a
  level task's by `Controller::wire_task`, positive-edge with its pending bit cleared) and
  the route of each of its part's sources. No code writes them after it, no line is
  opened, and nothing refuses: the controller's geometry is the chip facts';
- `Router::bind` consumes an entry's token and its part, moves the part where
  only the entry's handler reaches it, and gives the right to the entry's line, `Line<Entry>`,
  closed. It writes nothing to the controller, so an entry is bound at any time. An entry of
  another table or another hart than the router's
  fails to compile, and nothing else refuses a binding. **A bound entry lives as
  long as the program**; what comes and goes is the right to its line;
- `Rows` binds the entries of a hart from another: a bind writes no register, so it asks for
  the bytes of that hart's lines and no controller. The rights are opened on their hart
  alone;
- a controller's sources and lines are its own values (`Controller::Source`
  and `Line`), one for each it has in its constants `SOURCES` and `LINES`,
  which the router takes by an entry's number at compile time: a write names
  only what the controller has and returns nothing.

## The right to a handler

The right is the switch of the line: the enable byte in the hart's controller, one value a
row, which nobody else can open.

- **`Line<E>`** opens its line for as long as a guard lives (`open`, `Open`), holds it closed for a
  device that starts and stops (`closed`, `Closed`, whose `open` and `Open::close` move the one
  borrow between the two), closes it
  whatever a forgotten guard left (`close`), or opens it for the program's life, for a
  handler nobody takes apart (`open_for_good`: an executor's wake and alarm). Each takes the
  proof of the hart. A right that is dropped leaves its line closed for good.
- **A block needs no proof to enable its own interrupts**: alone they let nobody in. A part
  no entry binds reaches no line, so its block is polled.
- **A handler says what it leaves**, `Leaves::Over` or `Leaves::Stands`. What stands closes
  the handler's own line, in its entry; the right's holder, whom the handler told, opens it
  again (`Open::again`). It is the one byte with two writers: both are on one hart, each
  stores it whole and reads nothing, and the entry only closes. The Wi-Fi MAC's is the one that
  answers `Stands` today.
- **No memory rests on the byte.** The handler reaches its own part alone, which never leaves
  its cell, so nothing waits for an entry the controller took before a closing store reached
  it. Such an entry comes at the first instruction behind the store at the latest
  (`HW_S31_CLIC_ENTRY_BEHIND_A_CLOSING_STORE_20261225`).

## Signals

An interrupt handler reaches its task only through a static signal
(`signal`), never through the router or a lock. `IrqSignal<E, M>` carries facts of one
enum `M` as a set (`Set<M>`), which it alone turns into its atomic word. A signal binds its executor's
entry and all raising contexts at construction:

```text
IrqSignal::<AppExecutor>::new::<
    (FromHandler<WifiToken>, FromOwnTask<AppExecutor, WakeToken>),
    WakeToken,
>()
```

`FromHandler<Entry>` is a handler of the receiving executor's hart, above it as every
handler is. `FromOwnTask<X, Entry>` is a
task of the receiving executor itself: it cannot preempt the executor's
round, so its raise publishes facts and pends the next round, which services them. A task on
another hart raises no signal: it wakes the receiving task.

A wait (`IrqSignal::wait`, `poll_take`) registers the task whose waker polls it. One that names
no task of the executor, a combinator's own waker or a poll outside the executor, cannot be
registered: it is polled again in each round, takes the facts where it may, and so ends with
them. No such wait stays silent.

An executor's wake entry must name its actual software interrupt source, and all
participating contexts share a hart. Nested pairs declare several
raisers of one signal; the signal's layout and atomic publication are unchanged.
The composition must keep `raise` calls within those declared contexts;
`raise` itself does not check the caller. A raise publishes its facts
(fetch-or, Release) before the executor's pend, whose software-line raise
fences `w, o`; the receiving handler lowers its line and fences `o, rw`
before it swaps the facts (`oer-soc-espressif-family-platform-executor`'s software line).

Static signal initializers are checked by
`cargo check`. The generic runtime constructors and driver calls evaluate
their inline const checks at monomorphization, covered by paired codegen
tests here and in the executor and driver crates. Stable Rust cannot use these
associated scheduling constants in generic const expressions in a signature.

```console
cargo test -p oer-soc-espressif-family-interrupt-table
```

Signal memory admission belongs to `oer_soc_espressif_family_interrupt_table::ExecutionContext`.
`SignalExecutor` is safe and names its context; `Entered<Context>` checks
both entry and every `ContextCell` access.
The signal and `oer_soc_espressif_family_interrupt_table::signal::SignalList` own the task cell, atomic facts
and intrusive links and carry that context type, so one context's token
cannot access another's state.

With `test-support`, `host::signal()` and `host::deferred_signal()` return
`(owner, raiser)`. The owner is a local `&'static IrqSignal` that is !Send
and !Sync: only its creating thread takes, polls or services payload.
The `host::Raiser` is Send + Sync and contains only the atomic
pending-word reference. Its `raise` coalesces facts without servicing payload or invoking
a waker; the owner services them explicitly. Raising through the local
`Host` owner retains immediate local service; `Deferred` waits for a take
or service. No transferable handle exposes the owner or context proof.

## The handler's cell

A bound entry's part lies in a `ClaimCell` of `portable/memory/placement`: the
router installs it at the bind, and each call of the entry's vector borrows it
(`docs/unsafe.md`). The part moves there by value, so the table refuses at build
one of more than two words, unless its entry names how many (`Hardware, words 6;`)
and says why; what is no handle lies in a place of its own. The program-counter
sampler's state lies in such a cell too, beside the handler that writes it.

