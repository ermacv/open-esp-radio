# open-esp-radio

Rust 2024 `no_std` radio stack for Espressif chips, today Wi-Fi on the
ESP32-S31, without vendor radio binaries. Of Bluetooth LE and IEEE 802.15.4
the tree holds the register model's facts and no code; their last sources are
at the tag `legacy-bluetooth-ieee802154-2026-11-15`
([repository layout](docs/repository-layout.md)).
Read [docs/architecture.md](docs/architecture.md) before any task: it is the
system these rules serve. This file holds the rules; the contracts of each
subsystem live in its page or README, listed under **Subsystem contracts**.

## Code

- **Ask, never fall back.** When a choice changes a shared crate, drops data,
  adds a fallback, leaves work unfinished, changes on-hardware
  behavior, or departs from a contract shape already accepted, explain it,
  recommend an option and ask before writing code. Decide small, local,
  reversible details (a name, a variant, a test shape) yourself and state
  each in one line of the PR; batch the real questions. Memory changes are
  reported in the PR, not approval gates; shared-contract changes needed to
  return typed errors follow the same rule, with every caller migrated.
- **Keep your word.** A departure from the plan you stated goes into the PR
  as your own decision. Before calling something unused, grep its field and
  method accesses, not only its type name.
- **No compatibility layers.** Change an interface together with all its
  callers: no deprecated aliases, re-export shims or fallback paths.
- **Chip ownership.** The S31 workspace contains no esp-* platform crates
  or bridges. Host `espflash` and its two transitive dependencies,
  `esp-idf-part` (the image format) and `esp-metadata-generated` (its chip
  metadata), are host tools. The PAC's single `take()` claims the chip; the
  chip's root (`Root::take`) splits it through `into_bootstrap` or `into_runtime`.
  Only these owned partitions grant register access.
- **Compile time first.** Every check that can run at compile time runs there;
  a runtime check stands only where that proof is impossible, and their number
  tends to zero. A runtime check answers what no build can know: the
  hardware, the air, a peer, the host, the application's input, time and
  load. What this repository's own code decides is not among them: a place
  is handed out once by its owner's claim, never asked for and refused; a
  checked value made from constants is built in a const item, by the
  constructor that refuses the same value given at run time; a contract
  between two of our modules is a type or a proof, never a violation
  variant; a store with a slot for every token that can enter it cannot
  refuse. A `const fn` alone does not enforce this: fixed values use
  const items or blocks, and generic geometry uses inline const checks at
  monomorphization. An existing runtime check of these kinds is debt to
  remove, never a precedent to repeat.
- **Errors stay errors.** An error never becomes a status, a dummy value or a
  success. A refusal for temporary unavailability exists only where it is
  needed and proven, and it names what comes next: a release event, a
  registered waker, a retry time, or a final refusal returning its owners. A
  permanent fault is never reported as temporary. A status may accompany a
  result or keep a diagnostic such as the last fault; it never replaces a
  result. Every API names its acceptance point: before it a refusal, after it
  an outcome or a fault. A confirmed result never becomes unknown through a
  later failure, and a side effect of unknown result is not repeated
  automatically. Air, peer, host and API input return a handled error.
  [Operation results](docs/architecture.md#operation-results) is the
  decision procedure.
- **An anomaly is an indication.** A backend that observes what its
  hardware must not do raises one indication with no payload to the core
  that owns the peripheral's life, which answers with the stop it has. It
  is never the return value of a data call, a state, or an owner set aside,
  and until the stop the place that saw it gives nothing. What was observed
  goes to the backend's diagnostic record. A cause is admitted with its
  `SOURCE:`. A port contract and a sans-IO core name no chip's cause.
  A level has one stop, the strongest its owner has, made at every end: no
  code tries a softer one first, and none climbs by itself. The next wider
  level is ended by the scope that holds it, once everything on it is down,
  because it failed itself, the lower level's next start failed, or its
  anomaly came again. Whether to start again, how often and after what delay
  is the application's policy value, never a constant of a core or a backend.
- **A quantity has a type.** A value with a unit or a domain (a time, a
  duration, a frequency, a channel, a width, a rate, a power, a
  temperature, an index of a table, a length) crosses a function as its
  type, never as a bare integer whose name says the unit. A time is
  `oer-portable-time-values`'s instant or duration of its clock's domain, and a
  count of a counter's steps is that counter's ticks, a duration only by its rate; an
  index and a length are `oer-portable-values-bounded`'s; a field's code is the register
  model's generated name. A bare integer is such a value only at three
  borders: a register's word, a field of an air or wire format, a record
  that crosses a link; it becomes its type one step inside. A value our
  own code has checked is not checked again by the module it is handed to:
  its type is the proof. A number that selects behaviour is an enum of
  names. An existing bare quantity is debt to remove, never a precedent to
  repeat.
- **Decisions are values.** A function another module calls to learn
  whether a transition may happen never answers `bool` or a bare variant:
  it returns the proof of the transition, or the value that names
  everything blocking it, and it changes nothing while it answers. A
  predicate of one fact inside its own module may be `bool`.
- **State stays in its place.** An object with state larger than two
  machine words (a machine, a driver, a table, a queue, an owner of memory)
  is built where it will live and reached by reference from then on: no
  constructor returns it to be moved into its place, no transition consumes
  it, no function passes it on by value. A future is such an object: it
  is pinned where it is made and crosses a function as `Pin<&mut F>`.
  Ownership crosses a function as
  at most two machine words: a small `Copy` value, a proof, or the handle
  of the place the object stays in. What may cross a task is **A machine
  stays on its task**'s. A refusal leaves
  its owner where it was: the callee is lent the place and takes the owner
  at its acceptance point. Outside the rule are data kept between turns (a
  payload, a stored block), whose copy names its reason at the site, and that
  of a frame's octets in the table of `docs/network.md`; and a
  report made once an operation (a failure with its diagnostic path). An
  existing move of state is debt to remove, never a precedent to repeat.
  The measure is the image's copy and frame reports
  ([image checks](build/image/checks/README.md)), not the source's shape:
  the compiler elides no move by contract. Where this rule and "A state
  is a sum" cannot both hold, the sum holds: the copy is recorded for the
  audit of copies and frames and is removed where the image's reports
  show its cost.
- **One owner.** A state has one owner, which holds it by `&mut`. A
  module does not enter another's state: what it needs it asks of the
  owner and is answered. Counters and data are taken by the one that
  asks, never pushed into a place several contexts enter. Between
  contexts that preempt each other the one shared thing is an owner's
  private hand-over to its own level's task, a primitive of `portable/`
  in its home; a level's task talks to its owner alone, and the owner
  runs on the application's level. An atomic operation ordered weaker
  than sequentially consistent carries its reason at its site
  (`// ORDERING:`): what the other side reads and why the weaker order
  suffices. A static that several contexts
  enter behind a lock, a critical section or a claim that can be refused
  at run time is debt to remove, never a precedent to repeat.
- **A machine stays on its task.** A machine (a state whose
  operations have an order: a driver, a role, the PHY) is made,
  lives and is taken down on one task. The boot alone, which runs
  before any task does, may make a machine in its place and give
  its handle to its task, once. After that its handle, its proofs and
  its views never cross a task, a level or a hart. What crosses is
  a datum, whose whole state is who holds it: a command, an answer,
  a buffer's handle, a part at rest (before its machine is made,
  after it is taken down). Inside a task the order of operations is
  types. Across a boundary it is the asker's own flow and what the
  answers say, and what is in flight lies in the hand-over, the one
  place both sides see. An operation on hardware is awaited to its
  end by the task that owns its machine: nothing drops its future,
  and an abort is an input it reads where it names. The kind of a
  boundary (another task of the executor, a level above or below,
  another hart) changes the hand-over's primitive, chosen at the
  composition, and who may wait for whom, never the owner's code.
  A machine's handle or proof that crosses a task, and an
  operation's future dropped by a race or a timeout, are debt to
  remove, never a precedent to repeat.
- **DMA memory.** Memory the hardware reads or writes has three facts, and
  one layer answers each: its place (a fixed address in the chip's DMA
  window, a fact of the link: `portable/memory/dma`), its layout (what the
  hardware reads there: the PAC's generated layouts) and its custody (who
  may touch the bytes now: the atoms of the block that reads or writes
  them). The custody of a buffer the
  hardware writes is a value, never an inspected state: its handle is held
  by the CPU and gives slices, or is lent and gives nothing; lending takes
  the handle and only a release proof gives it back. A release proof is a
  claim about the hardware (it no longer reads or writes this memory), made
  by the one atom of that block that observed it and citing its stand record. Memory
  the hardware only reads (a transmit buffer; the fact that the hardware
  never writes it has its `SOURCE:`) has no custody: it is its owner's
  ordinary memory at its place, borrowed as any other, and that nothing
  writes a frame while the hardware reads it is the state of the device
  that sends it. Words the hardware shares for
  good (a descriptor, a receive header) are read through the layout's
  volatile accessors and never lie under a slice. Above the block there is no
  address: pools, spares and what to do under pressure are policy there. A
  block's atoms lie in its unit. An
  existing pool or state machine of a buffer's custody in
  `portable/memory/dma` or in a block's DMA modules is debt to remove, never
  a precedent to repeat.
- **A state is a sum.** A state is an enum whose variant holds
  exactly what exists in it: two fields that are not independent are one
  enum, and a fact that can be derived is not stored. An `Option` is a
  datum that may be absent, with one meaning; it is never a slot that is
  filled and taken. The one exception is an owner a destructor or a poll
  gives away through `&mut self`, which says so at its site. A `bool` is one independent fact; a parameter or a
  field that selects behaviour is an enum of two names. What answers at
  once is asked inside a core's step, which is resumed with the answer;
  only what comes later is an input, so neither a core nor its pump keeps
  a book of what is in flight, and a pump has no field that is a state.
  The order of a caller's requests is the caller's type: a permit the
  request takes and its end returns. An existing flag or slot of these
  kinds is debt to remove, never a precedent to repeat.
- **Set up, take down.** An operation that sets hardware up has the one
  that takes it down: an install its retirement, a start its stop, a key's
  installation its removal. A stop leaves its block in the one known state
  its start begins from, so that a second run is as the first: it writes
  known values, and keeps nothing that a set-up read in order to write it
  back. What an owner does not own it does not take down: it opens it and
  leaves it, and the other user is named at the site with its `SOURCE:`. A
  block has one owner, which alone resets it: when it takes it, and where
  nothing else ends a use or erases what it left. An end goes in one order:
  the block's line closed; its interrupts masked and cleared, and what runs
  outside its reset, or must be asked before one, stopped by writes, in the
  order the block asks; the reset, its clock on, where
  it is needed; what the pulse leaves on or spares written; its gate and its
  power in the reverse of the start. No gate closes over what still runs or
  over a raised interrupt. A reset ends every claim
  about its block and no right to it: it takes the block by value and gives
  it back as a type that says what the pulse leaves on. What was built over
  the block is released by a borrow of that value, never by a token. A line
  that reaches another owner's words is pulsed only in an operation that
  writes them back; a group's line takes the whole group. A block an earlier
  stage hands over running, with a user on it (the console with the host's
  session), is not reset at its take: its owner compares every word it owns
  with the values it wants, a constant; equal, it writes nothing; different,
  it runs its one set-up, the reset first. The enable of the block's
  interrupts is not compared: it is a step of the owner's start, one
  constant written at every take. No write is chosen by the difference
  found.
  A word that serves several blocks has one writing
  context: its owner gives each block's owner an operation, and does in it
  what the word's other users need. A port holds state about its hardware
  only: no count or delay of a policy, no plan for later, nothing of a
  run that outlives its stop. What a port owns for the installation's
  life (its devices, its claimed memory and the rights to them) rests in
  it between runs, in the variants of its one state. A value that is split has its reunion: it takes every
  part, and holding the parts is its proof, so it cannot refuse. This holds
  up to the chip's root: what the code itself runs on (its clock, its cache
  and mapping, its memory) is set up and taken down by code placed in
  memory the operation does not reach. An existing refusal of a reunion, a
  split that drops a part, a set-up without its take-down and a value kept
  from before a set-up for its take-down are debt to remove, never a
  precedent to repeat.
- **A level is a guard.** A level of hardware that is set up and
  taken down is a guard: a value that borrows its parent level
  and the part it uses, made before the level's first write, whose
  destructor is the level's stop. So a level is up no longer than
  its guard lives, every way out of a scope (an error, its end, a
  future let go) takes the levels down in the reverse of their
  set-up, and no path of failure is written. A destructor's stop
  has no wait: its writes and their bounded settles. An end that
  waits or answers is an awaited call beside the destructor, which
  then makes the last resort. A stop without a wait answers through
  its destructor: the scope that makes the guard lends it a place
  for what its writes observed and returns that after the body's
  own failure. Such a level is run by its scope and held by no
  procedure. What a destructor's writes observed
  goes to the diagnostic record. A guard is never forgotten
  (`mem::forget`, or any other way of leaking it): a forgotten guard
  leaves its level up until the level around it is taken down, and
  the lints hold the spelling, not the property. A state that
  alternates without nesting is a
  state inside its level, not a guard. A level its owner must
  remember to take down, and a record of how far a set-up came,
  are debt to remove, never a precedent to repeat.
- **A device is lent.** A peripheral is a device with two types, the
  one that is off and the one that is on: the second is made from the
  first, switches it off at its end, and alone has the operations
  that need it on. The image's composition owns a device and lends it
  to an operation by reference: its user neither switches on a device
  that is not its own nor keeps a record that it is on. A device's
  state lies in the device: its user is lent the view of the state it
  is in, with that state's operations alone, and holds no value that
  stands for that state. A device that
  must be on for another is borrowed by that other's guard. Where the
  order of its users cannot be known at compile time, one owner holds
  the set of its named holders, each with a proof it gives back; when
  to switch off what idles is the application's policy value. A block
  gives a device and its atoms; a procedure with a table or a
  decision is a driver's, never the block's. A block whose clock,
  reset or power another owner can take away does not say that it is
  on: the operation that needs it on takes the proof from that owner,
  so that a write without it does not build. A field of a shared word
  has one writer. A block has every word of its own interrupts. Their enable
  is its owner's alone: one constant at its start for every channel it lends,
  zero at its end. Raw, status and clear are its owner's and its handler's,
  where a read changes nothing and a clear is a write of ones. The way to the
  hart is another's: the right to a handler, one value, is the enable byte of
  its line. A block takes it in where it is put together and gives it back
  where it is taken apart. Without it the block is another type, which polls
  and has no operation that waits for its handler. A line is open for as long
  as a guard of a running block; its one other writer is its own entry, which
  only closes it. A device reached only through its user's partition,
  a user that switches on a device it does not own, a field with two
  writers, a record that a device is on and a value outside a device
  that stands for its state are debt to remove, never a precedent to
  repeat.
- **An application has handles.** A program is three things. Its start alone
  names the chip: it takes the devices, gives the memory and puts the parts
  together, and has no logic. The machinery (a radio's session and controller,
  a network's service, the console) is given to the executor by the start, and
  the application does not see it. The application names no chip and is lent
  handles. A command is a method, `async fn(&mut self)`, that answers one
  `Result` of an outcome or a refusal; the exchange that carries it is the
  handle's own. Each says what becomes of it when its wait is dropped, and no
  handle is lost by that. What stands is read by one form everywhere, now and
  as it changes. What a command needs is its argument, so the order of calls
  is its type's. A handle is a concrete type; a trait stands where there are
  several implementations. The times of a protocol have a `DEFAULT` that is
  seen in its source; what the application decides (the country, the channels,
  the attempts, the memory) has none. An application that holds an end of an
  exchange, and an application's logic in a start, are debt to remove, never a
  precedent to repeat.
- **Runtime panics.** Runtime code has zero panics; a change adds no runtime
  panic site. Compile-time panics and test assertions are allowed; a
  compile-time check is `const { if !cond { panic!("…") } }` as a const item
  or inline const, never an assertion macro. `debug_assert!` is not a guard.
  Arithmetic on peer values names its overflow behavior with `checked_`,
  `wrapping_` or `saturating_` operations. A removed panic leaves its owners
  kept, the operation's outcome correct and progress assured; the panic count
  is a secondary measure. Remove existing runtime panics from image crates,
  probes and HIL included; a panic that an image's roots reach refuses the
  image, at either level of the optimiser; only a probe whose subject is a
  panic states how many it has.
- **Sans-IO crates** (the layer in `docs/architecture.md`) start with
  `#![forbid(unsafe_code)]` and contain no runtime panic paths: `panic!`,
  `unreachable!`, `todo!`, `unimplemented!`, `assert*`, `debug_assert*`,
  `unwrap`/`expect`, unchecked indexing or slicing,
  overflow, invalid division and panicking core methods return typed errors
  instead. They never depend on fatal, reset or retained-record owners and
  never reset.
- **Panic lints.** The root `Cargo.toml` holds three lists of lints, each lint
  in one of them: for all code and all tests; for all code without its tests,
  the host's too, with the panic lints; for an image's code alone. `cargo lint`
  runs them, and no crate states a lint of them again, but for
  `forbid(unsafe_code)`. A test says nothing of the last two lists, and the
  host's code nothing of the last. A package with sites left expects a lint at
  its crate root, naming the request that removes them; for a host tool the
  request is the host line's. A change adds no expectation to a clean package.
  `disallowed_methods` and `disallowed_types` are never allowed or
  expected at a crate root or for a module: a site expects one only at the
  method's or the type's own home, with its reason, and a site of debt
  expects it at the site, naming the request that removes it. The methods
  that fill or empty an `Option` are banned with them, and a site expects
  that ban, with its reason, where an owner is given away by a destructor
  or a poll, or where the `Option` is a place of a store of fixed size. The
  root `clippy.toml` holds the bans; there is no other. A table is read by its index
  through `oer_portable_values_bounded::Index`, whose read reduces the index below
  the table's length where it reads: it is the one site that expects
  `clippy::indexing_slicing`, with that proof as its reason, and no crate
  writes a second index type to hold another.
- **Terminal decisions.** A reset or a runtime panic exists only at the
  hardware level, behind a proof marked `HW_PANIC_SOURCE: <name>` at the site
  and named in `[proofs]` of `tools/test/layers/terminal-sites.toml`. The
  proof is a statement that the state is impossible, naming the model,
  revision, preconditions, event order and limits (a cited value alone proves
  no lifecycle invariant), or an observed hardware failure where continuing
  would hand another owner memory or a peripheral the hardware may still use.
  Without such a proof, return a handled typed error and handle it at its own
  level: an error never travels up the stack to end in a panic or reset. One
  thing ends in a reset without it, a program's start: until its executor
  runs no level could handle a failure, so every step refuses with one type,
  and `main` records it and resets the chip. How many such boots in a row it
  allows is the program's policy value, and its start tells it how the last
  ones ended. A program that runs may reset the chip by its own word, which
  no library says for it: a peripheral that fails again and again is no reason
  for one, its level stays down, the cause is reported, and the next ask
  makes the same full start. An
  impossible state of a peripheral whose owner can take it down is an
  indication to that owner and ends in its stop, not in a reset (**An
  anomaly is an indication**). What no stop can take down (a CPU exception,
  an invalid hart, a peripheral whose own reset a stand run refuted)
  returns a named fault retaining its source observations, and the image or
  the platform calls safe `fatal::reset_recording`, without `panic!`. A
  watchdog is not this mechanism. That sequence is no license to
  quarantine. A quarantine (a
  peripheral, an installation, an owner or a buffer left unusable until reset:
  a poisoned state, memory kept out of its pool on purpose) counts as a
  runtime panic: every peripheral and every owner has a recovery path. A new
  one needs a proof that no handled error can keep the owners, and the owner's
  approval before any code is written. Existing quarantine, in the PHY and in
  the Wi-Fi path, is debt to remove, never a precedent to repeat. The
  subsystem contracts linked from this file do not lift this requirement. A
  software contract violation not yet removed by types restarts the station
  and records its cause, never the chip. The policy and its limits (debugger,
  retained diagnostics, repeated boot failure) are in [Fatal decisions and
  reset](docs/architecture.md#fatal-decisions-and-reset).
- **Unsafe.** The argument of an `unsafe` block relies on what a value's
  private fields hold, so who can write those fields is who must be read: the
  block lies in that value's package, and the package where its code knows
  (**Where code goes**). [docs/unsafe.md](docs/unsafe.md) lists the packages
  that hold `unsafe` and says what each argues from; the library and the
  programs of every other package forbid it, a change brings none into its
  tests, and the owner alone adds a package to the list.
  - A mechanism is written once: a second one that rests on a first one's
    argument is debt.
  - Code outside a home cannot break its blocks. A function or a trait it can
    reach whose misuse would break one is `unsafe` or sealed; a macro takes
    nothing that could: the section of a static is a name of a closed set,
    never its caller's expression; what only an entry's or a trap's assembly
    calls has no name and no pointer for it. A lint or a sentence alone holds
    none of this. That is the measure of a home, not the number of its sites.
  - New `unsafe` needs its benefit shown in the PR (what it replaces and what
    it costs) and the architect's approval. A move raises a package's count by
    the moved sites alone and does not raise the total of the packages it
    touches, and a site is never put outside its value's package to keep a
    count low.
  - A site is narrow, holds one operation and says why it is sound, of memory
    safety alone: `// SAFETY:` at a block or an implementation, `# Safety` at
    a function or a trait, a comment at an attribute. The order of operations
    and lifecycle are enforced by `&mut` ownership and typestate.
  - Only `oer-portable-machine-riscv` contains `asm!`, for architectural
    operations. Entry/trap ABI assembly uses `global_asm!` or `naked_asm!`
    only in staged entry/trap code, bootstrap and probes; host compiler
    fixtures are test inputs.
  A block that lies elsewhere and a way for safe code to break one are debt to
  remove, never a precedent to repeat.
- **Execution.** Nothing on the chip enters a critical section: the runtime
  gives none, so a crate that asks for one does not link. An interrupt handler
  never shares a lock with a task. A wake works from any hart. An executor's
  task is marked and the software line of its hart raised. The line of a level's
  task is pended, from the other hart through its window into that hart's interrupt
  controller, and only where that hart is known to run. There is no third way from
  hart to hart.
  Between the interrupt handlers and the
  application an interrupt level runs one task, with a hardware timer of
  its own where it has delays: the task gives the CPU up only by waiting
  for its event or its timer, by ending, or to a higher level, and no task
  is sliced for another's sake. A level is given by a deadline: levels
  stand in the order of the time from an event to the end of what must be
  done about it, and one activity enters another's work only for a reason
  said in numbers, its deadline against the other's longest run. Without
  that reason two activities share a level, and what has no such deadline
  lies on the application's level. Two activities that share a level
  between the handlers and the application are one task, which serves them
  in an order written in it and holds the level's state by `&mut`. At most
  one of them waits in the middle of its work; the others run to their end
  at each entry. The routes, the triggers and the levels of a hart's lines
  are one constant, written once at its start with every line closed; no code
  writes them after it. A line no handler has stays closed, and its one shared
  entry closes it again, records it and returns. A source's interrupt handler
  shares no state with anything: it reads its hardware, clears exactly what it
  read, latches it and pends, and it says what it leaves. It writes no enable
  of a block. What stands after its clear, and an entry that saw nothing,
  closes the handler's own line, which only the holder of its right opens
  again. The strict code of a hardware handler and of the terminal
  path (the exception entry, the panic entry, the fatal reset)
  touches no cached data: what it reaches lies in SRAM. A machine has one entry, its level's task,
  however many sources feed it; what must react sooner than the
  application is the task of a level below the handlers. A driver's
  handler, its levels' tasks and its port's task are on one hart; only the
  network stack may be on another. No task of the radio awaits an answer of
  another hart: it tells, and is asked. The words by which two harts hand
  something over, which either may write at any time, lie in SRAM. What is
  handed over has one owner at a time and lies where that owner chose. No hart
  polls a word of cached memory. Several tasks on one level between the
  handlers and the application, and work cut into steps so that they may
  share it, are debt to remove, never a precedent to repeat. A signal
  has one raiser, who holds its raising end: a handler has it in its part,
  given with its row's bind. A level's line is pended by the raisers that
  its type names. A raising handler sits strictly above
  what it wakes, an executor or a level's task; the raisers that are tasks
  are listed in [Execution](docs/architecture.md#execution). Driver code never
  blocks: a wait leaves its level through the level's timer, or yields to
  its executor. What is spun is bounded and named: a settle of up to
  20 µs, and a poll whose count and period are named. Every stretch that
  holds a level off (a run between two waits, a stretch at a raised
  interrupt threshold or with interrupts masked) has a declared longest
  length, said at its site and counted against the deadline of each live
  source of each level it holds off: a stretch that holds the proof that a
  source is off is not counted against that source's deadline. A task that
  runs a stretch at a raised threshold takes a higher level for that
  stretch, by that level's kind of reason, the stretch's deadline against
  the longest run of each level it holds off: it raises to the lowest
  level the reason names, and its body is a plain function, so it holds no
  wait. Before an executor exists (the bootstrap and early boot), console
  output may wait for room in the USB FIFO up to a bounded budget per
  record, and hardware bring-up (PLL, RC calibration, cache, MSPI, PSRAM)
  may poll in named boot waits, each with its own bound from its source
  and all under one boot deadline below the armed RTC watchdog; a timeout
  is a typed boot failure, never a fallback value. Portable protocols take
  no blocking mutex.
- **Static call graph.** Library code an image's roots reach (drivers,
  protocols, runtimes, the platform) makes no
  indirect call but through the executor's one waker vtable, the generated
  interrupt table and a compiler jump table, makes no recursive call,
  direct or through a cycle of calls, but a direct one the image's stack
  analysis bounds: it proves that the call's own call cannot recur, and
  never reaches `core::fmt`: no trait object, no function pointer chosen at run time, no `write!`,
  `format_args!` or `Debug`/`Display` call outside tests and host tools. A
  `dyn` the optimizer happens to devirtualize is still one. A closed set is
  a generic parameter, an enum or a tuple; diagnostics are lines of
  numbers whose text the host has (`oer-protocols-host-link-line`). The image stack analysis
  bounds a stack only over such code
  ([stack bounds](build/image/stack/README.md)): an image whose task
  stack is sized from its bound does not link otherwise, and every
  interrupt handler follows the rule in every image. An application may use
  both in its own tasks by declaring its task stack's size in place of the
  proof.
- **Hardware facts.** A fact about the hardware (an address, a memory
  region, a peripheral, an interrupt source, a CPU line count, the number of
  cores, an ISA extension, a ROM function) has one source of truth in the
  chip facts, the register model and a unit's facts, each value with its
  `SOURCE:`. Code, linker scripts and tables where a person could err (vector
  tables, memory layout, stack placement) are generated from that source;
  only what the facts cannot express is written by hand. Which line, level,
  hart and handler an interrupt source has is no fact but the image's choice:
  its interrupt table says it once, and the build checks it against the facts.
  What a study finds of a register, by the vendor's code or on a board, goes
  into the facts in that study's own request; a page of notes is no home for
  it. That nothing was found is a fact too, and names what was searched.
- **Hardware access.** MMIO only through typed accessors, the PAC's or a
  unit's. A missing field is added to `soc/<vendor>/<soc>/registers/`, or for a unit
  to its `facts/`, and the next build renders it; it is never written as a
  local mask or shift. Code preserves reserved and unknown bits; the
  exception is a vendor's store of a whole word, with its `SOURCE:`: a PAC
  policy fixed image marked `whole-word`, or a word whose facts state
  `store-without-read`, whose store names every bit. Write-trigger (WT/WTC) and
  `read-observed` words follow
  [build/registers/model/README.md](build/registers/model/README.md). A
  register the code wrote is not read again to decide anything, unless its
  `SOURCE:` does so.
- **Hardware dictionaries and geometry.** Field codes and opcodes are named
  values in the register model, including analog-I2C and hardware-consumed
  memory layouts; the block or its driver selects the generated names. Field widths, maxima,
  register-array counts and block geometry come from generated constants.
  Sequence settings remain its constants with `SOURCE:`. An observed image
  without an established code meaning stays cited configuration, not a model
  dictionary entry. Who takes a generated name in its API publishes it and
  never writes it again: an enum of its own beside a generated one is narrower or
  means something else, and has one translation.
- **Air formats** use the `oer-portable-values-wire` field macro and its bounded
  cursor; each field names its clause of the standard. No hand-written masks
  or shifts.
- **Tests.** Every behavioral change gets a focused regression test beside its
  module (`#[cfg(test)]`) or in the crate's `tests/`. Tests check behavior and
  ownership, never generated register addresses, masks, shifts or layout
  constants; time comes from `oer-portable-time-model`. A test is hermetic
  and safe in parallel: it lives in its own memory. It creates no file,
  regular or temporary; it depends on no external program and replaces
  none; it starts nothing from outside; it touches no process-wide state,
  fixed path, network port or real time. A pipe or a socket pair the test
  makes for itself is its own memory. A test ends, also when the code it
  checks is broken: every wait of its own (a fake device's read, a helper
  thread's join) is bounded by the test's virtual time or by the end of
  what it waits for, and what did not come is a failed assertion, never a
  wait. A test reads committed files of the
  checkout only where the repository itself is the subject (the layer
  tests); any other input is in its source (`include_str!`,
  `include_bytes!`). Code that reads or writes files reaches the file
  system in a thin line without a test and is tested on bytes; where the
  order of its file operations is the subject (a write and its rename, the
  recovery after a failure), it reaches the file system through a value
  its caller passes, and the test passes one held in memory. What another
  program prints is given to a test as data; the call that obtains it
  stays a thin line without a test. The package's own built binary is not
  an external program: a test may start it in a role, without files. One
  exception starts a program and writes its output: a test may run a
  program of the pinned toolchain (`rust-toolchain.toml`) into a build
  directory of its own, only where that program's behavior on our code is
  what is checked (a compile failure, a link, a reference disassembly).
  That a misuse does not compile is shown beside the item, by a `compile_fail`
  example with its error's code; it lies in `tests/ui` where it needs a crate
  of its own or the words of the error are what is checked.
  An existing test that creates a file or starts a program outside this
  exception is debt to remove, never a precedent to repeat.
- **Generated files.** What a tool renders from the tree lies in no file of the
  tree. A crate's recipe renders it at its build: the PAC, a unit's registers
  and divisions, the layout's `section!` and zeroed regions, the bootstrap's
  entry, the regulatory tables. Each link renders its scripts (`runtime.x`,
  `bootstrap.x`, `module.x`), and the image checks render the stack analysis's
  coverage reviews in memory. `cargo registers generate --chip <chip> --print
  <dir>`, and for a unit `cargo registers unit --path ip/<vendor>/<unit>
  --print <dir>`, write them into a directory for a review to diff; the printed
  PAC is 18 MB, so it is grepped, never read whole. The family's link rows
  (`[link]` of `soc/espressif/family/decisions/layers/link.toml`) are the one source of
  every input section name the code writes but two, each its own macro's:
  `#[uncached]`'s, which is `oer-portable-memory-uncached`'s, and that of the text of a
  line, which is `oer-protocols-host-link-line`'s. What a tool extracts from a vendor's files lies
  under `target/`, made by the tool that reads it; what it is made from is
  named in the tree once, by its pin or by the tool's README. In the tree stay
  `Cargo.lock`, the reviewed fingerprints of the vendor's functions
  (`soc/<vendor>/<soc>/vendor/facts/provenance.toml`), which are never read whole or
  edited by hand, and what a test reads or compares with.
- **Sources.** No vendor binaries, disassembly or credentials in git. A
  recovered value carries its `SOURCE:`. What a stand run showed is a record
  beside the facts (`registers/evidence/`, a unit's `facts/sources.toml`):
  its `id`, the board's label, the run, the date and what was seen; code
  cites the `id`, and a record stands without the raw data. From the works of others only
  facts, never code
  ([docs/source-policy.md](docs/source-policy.md)). To find something in vendor libraries, ROM or
  a vendor image, use Blobray (`cargo blobray`,
  [analysis/blobray-README.md](analysis/blobray-README.md)) first.
  Where our code repeats a vendor's operation that looks redundant (a write
  of a value the hardware already holds, a read whose result nothing uses, a
  step a later step replaces, a procedure for a radio that is not there),
  the site says so as `// REDUNDANT: <what>. <the evidence, cited>. <what is
  not known, and so why it stays>`. A mark changes nothing: the operation
  stays until a stand run shows the hardware without it, and its removal is
  a departure with the owner's word. A mark without its evidence is not
  written; the marks are the list (`git grep -n "REDUNDANT:"`). Where our
  code keeps a vendor's order of operations that looks arbitrary and
  costs our form (two brackets that cross, so that one level ends both),
  the site says so as `// VENDOR_ORDER: <the order kept>. <the evidence,
  cited>. <what is not known, and so why it stays>`, under the same terms:
  the order stays until a stand run shows another, and a change of it is
  a departure with the owner's word (`git grep -n "VENDOR_ORDER:"`).
  Where our code departs from a standard by decision, the site says so as
  `// DEPARTURE: <the document and its clause, and what it asks>. <what we
  do>. <why>`, and names the owner's word where the document says "shall" or
  "MUST". A departure without its mark is debt to remove; the marks are the
  list (`git grep -n "DEPARTURE:"`).
- **A departure has its pair.** Our code is compared with the
  vendor's by running both over the same device models
  ([tools/vendor/run/README.md](tools/vendor/run/README.md)). A
  procedure in which we depart from the vendor by decision has a
  pair: the vendor's function against ours, from a stated start, the
  difference stated in the pair's test as an expectation computed
  from the vendor's steps, each item with its reason and its
  `SOURCE:`, every other step the vendor's exactly; an item taken
  from a cited source and not from steps that were run says so.
  Nothing of the comparison lies in product code: no mark, no tally's
  call and no reader made for the tool. The whole-run comparisons are
  the safety net of a rewrite: they explain nothing and admit only
  what lies inside a vendor's procedure that has a pair. A procedure
  that is the vendor's exactly has no pair. What the models cannot
  tell (they answer what was written) is a stand's to show. An
  existing mark of the comparison in product code and a kind of
  admission in the whole run are debt to remove, never a precedent to
  repeat.
- **Where code goes.** A folder is what its code knows, and a package lies
  with the most specific thing it knows; what joins two things that do not
  know each other lies above both. What knows less is used by what knows more,
  never the reverse, and no two folders of one level use each other in a
  circle. In doubt: what in the world must change for this code to change?
  [docs/repository-layout.md](docs/repository-layout.md) is the other half of
  this rule: what each root, group and word means, units and recipes, and the
  known deviations with what ends each. This half:
  - The order of the roots is `portable`, `ip`, `protocols`, `soc`, `oer`,
    `examples`, `host-os`, `analysis`, `build`, `board`, `lab`, `hil`, `tools`. A
    package uses its own root and those before it, in its tests too (but for
    the runner of compile-fail cases, `tools/test/ui-cases`), and no code of a
    chip, that of `hil/` among it, uses the computer's.
  - An interface that two sides agree on, so that neither knows the other, is
    a package under its subject's `contracts/` and is called by no other word,
    but that its trait may be called a port, what one side fulfils. A form
    that crosses between two programs (a frame, a file, a record) is its
    subject's format and no contract.
  - A module read by one crate lives in that crate, unless a rule names its
    home (a hand-over between contexts is `portable/memory/hand-over`'s,
    whoever reads it). It enters `portable/` where it answers the question of
    a group and has two readers in the build, each using it for its own
    purpose (a crate that only passes on another's types is not a reader),
    named in the pull request. `portable/` knows nothing outside and holds no
    mechanism of the platform: nothing whose contract names an entry of an
    image's table, a level as a deadline, the line an image gives a source, or
    an executor. What the processor defines (a trap, a hart, a level in a CSR)
    lies in `machine/riscv`; an interrupt controller is a block like any other.
  - The recipe of a package built for the chip (`build.rs`,
    `[build-dependencies]`) is a thin line that calls a package of `build/`;
    it names no other root and reaches nothing that opens a network or a
    vendor's file or starts a program. No recipe compiles a crate of `soc/`,
    `protocols/`, `oer/`, `hil/` or `examples/`, and no product crate holds
    the computer's code behind a feature but for what its tests take. A value
    derived from the facts is computed once, by the tool, and rendered as a
    constant; where the code must compute it too, a check at compile time
    compares the two.
  - A probe differs from a scenario only in what it is allowed to use: a probe
    may use an API of any level, `unsafe` and any other means it needs, a
    scenario only the public API. The work between the device and the host
    goes through the host link and the agent.
  - Only the image pipeline builds images: `cargo fw`, and the HIL harness for
    a scenario's image. An example or a HIL image names the chip in one module,
    its start, by the path `oer::<chip>`; nothing else of it names one. Of what
    knows a chip it depends on `oer` alone, a HIL image on the chip's HIL agent
    besides, with the capabilities it needs (`network`, `console`, …), and the
    pipeline links it for the board's chip.
  - Every package builds and is named `oer-` plus its whole path (`oer/` is
    `oer`). A crate never sits inside another; a new crate needs a reason
    (dependency direction, target, independent consumer). Executables
    lie only in `examples/`, `hil/`, `tools/`, `build/`, `analysis/`, `lab/`
    and a chip's `bootstrap`.
  What departs from this rule is debt to remove, never a precedent to repeat.
- **Names** of standard mechanisms follow the standard that defines them
  ([Names of standard mechanisms](docs/architecture.md#names-of-standard-mechanisms)).
- **HIL.** The HIL core (`protocols/hil` over `protocols/host-link`, and
  `board/host-link`) only carries
  data and commands between the host and the device under test; it stores
  nothing and knows no scenario, service or stand equipment. A scenario's
  host program holds its cases and verdict; the image it runs serves
  services whose every endpoint has a handler (`oer_protocols_host_link_device::service!`);
  several scenarios share one image. A probe differs from a scenario only in what it is allowed to use. A probe may use an API of any level, `unsafe` and any other means it needs; a scenario uses only the public API. The work between the DUT and the host is done through the host link and the agent. A HIL image is built on the product API
  (`oer`) and takes its runs' control at runtime from the host. Stand
  equipment, its drivers and its ESP-IDF peer firmware belong to `lab/`.

## Subsystem contracts

A change to one of these follows its page; this file does not repeat them.
A page never relaxes a rule above: where they differ, the rule above holds.

| Subject | Contract |
|---|---|
| The packages that hold `unsafe` and what each argues from, lint catalogues and panic budgets | [docs/unsafe.md](docs/unsafe.md) |
| Harts, executors, interrupt enable, signal raisers, the radio interrupt levels' handlers and lines | [Execution](docs/architecture.md#execution), [interrupt-table](soc/espressif/family/interrupt-table/README.md), [executor](soc/espressif/family/platform/executor/README.md) |
| Fatal policy, terminal-site classes and reset owners | [Fatal decisions and reset](docs/architecture.md#fatal-decisions-and-reset), [terminal-site registry](tools/test/layers/README.md#terminal-site-registry) |
| WT/WTC triggers and `read-observed` words | [register model](build/registers/model/README.md) |
| Runtime-switchable network-core diagnostics, the one exception to zero-cost instrumentation | [Switchable network-core diagnostics](docs/architecture.md#switchable-network-core-diagnostics) |
| Each rule above and what holds it: the build, a stand run, a report, review or nothing | [docs/rules-and-their-checks.md](docs/rules-and-their-checks.md) |

## Work

- **Roles.** The architect, an agent the owner appoints, sets tasks as files
  in the notes repository (`tasks/`), reviews every result against the code
  and merges. An executor implements, makes the stand runs and reports
  in the form its task names. A reported check the architect cannot repeat is
  not evidence.
- **Do what the task asks and check what it names.** No stand run,
  comparison or measurement series the task does not ask for. A question the
  task does not answer goes to whoever set it.
- **Ownership and shutdown contracts.** These rules govern every change to such
  a contract; a local fix needs no table for form's sake.
  - **State the property first.** Before changing an ownership or shutdown
    contract, name its acceptance point, owners, obligations and terminal
    outcomes. State the assumptions and the cases outside the change.
  - **Trace every transition and consumer.** List creation, transfer,
    cancellation, return, destruction, retirement and reuse, together with every
    reader and policy decision. When ownership moves, inspect consumers that did
    not change too.
  - **Check the public contract independently.** Exercise adverse event orders
    and lifecycle boundaries through the public API. Keep expected ownership and
    results separate from the implementation being checked. Test counts and
    mutations cover the scenarios written; they do not establish missing
    scenarios.
  - **Review before integration.** Such a change needs independent review of the
    exact revision before merge and before dependent work builds on it. Record
    unresolved findings. After a revision changes, recheck the affected property;
    previous review does not automatically cover the new revision.
  - **Report what the evidence establishes.** Distinguish observed results, type
    guarantees, assumptions and untested boundaries. Do not turn passing checks
    into a broader guarantee or close a milestone while its agreed acceptance
    conditions remain open.
- **Evidence is short.** A pull request lists the checks it ran with their
  exit codes, run IDs and a short table. Longer text goes to the notes
  repository outside this one, unhashed. A binary kept outside git (a vendor
  image or capture, a raw dump) goes to
  `<XDG data>/open-esp-radio/evidence/<task>/` with one SHA-256 line in the
  notes; nothing else is hashed or inventoried. `target/` holds only output
  that can be rebuilt.
- **Checks on the host** are the fast ones, run once, on the revision that goes
  to review: `cargo fmt --check`, `cargo lint -p <pkg>` and
  `cargo test -p <pkg>` for the packages changed, and
  `cargo test -p oer-tools-test-layers`. A change that only the chip's target
  compiles (a probe, an image, code under that `cfg`) adds
  `cargo lint --chip -p <pkg>` for the packages changed. What passed on a tree is not run on
  it again, by anybody: a rebase over other packages repeats the format and the
  layer tests alone, and a review runs what nobody ran. Everything else is
  CI's: the workspace, another configuration (a feature set, a `--cfg`), Miri,
  the comparison with the vendor, images, their checks and sizes, and the
  mutants of a diff in the sans-IO crates and in those tested on the register
  journal, a report and never a gate
  ([mutation testing](tools/README.md#mutation-testing)). Judge a check only by
  its own exit code, never through a pipe (redirect to a file and print
  `exit=$?`).
- **Breaks by hand** show that a check or a test a change adds catches what it
  is for: three a pull request at most, five minutes in all, each over the one
  test that is to fail.
- **Image builds.** An image is built on the host only where nothing else
  answers the question: a stand run flashes it, or a task asks for one figure of
  it. The question and the expected result are written before the build. All
  images are built by CI alone, once a day on `main` and by hand. If three
  consecutive builds do not improve the target metric, stop and report the
  reason and question.
- **Sizes.** CI reports memory growth (code, `.rodata`, SRAM and PSRAM
  sections, a type, future or frame, an allocated task or interrupt stack);
  growth is not a stop. A stack, a task's or an interrupt's, is sized from
  its proven bound plus the image's margin (the stack policy's unless the
  image sets its own, zero included); an image without the proof declares
  its size, and a declaration beside a proof is refused. What limits it is
  the memory it is placed in. A stack guard is the image's choice, placed
  unless the image declines it; it is reported, never a gate. A limit the owner sets for an image is its own gate.
- **Stand.** Runs only when they answer a real question. Hardware runs hold
  the board's lease from the LAB service; never preempt another holder,
  wait. The owner's limits on secrets, eFuse writes, protected boards and hub
  ports apply. A claim about what the hardware puts on air is used only after
  a stand run confirms it.
- **Branches and worktrees.** A branch per task; one worktree per session,
  reused (`git switch -c <branch> origin/main`). Never share
  `CARGO_TARGET_DIR`. Scratch stays under the clone's `target/`, never in
  `/tmp`. Remove a merged worktree with `git worktree remove` (never
  `--force`). Preserve unrelated changes in a dirty tree.
- **Long commands** (builds, CI watches, stand runs) run in the background;
  never block the conversation.
- **Pull requests.** Conventional Commit subjects (`fix(esp32s31): …`). Open
  the PR as a draft at the start, mark it ready when done (`gh pr ready`). The
  owner or the architect merges, after reviewing the exact revision; an
  executor never merges. CI runs the host
  checks on every pull request and on every push to `main`, the mutants of
  a pull request's diff in those crates, and everything once a day on `main` and by
  hand. Nobody waits for it or watches it, a merge included: a PR is ready when
  its host checks pass. A red run that somebody sees is mended first by whoever
  broke it, and holds no merge and no next task. Rebase only on a conflict or
  when main changed the same files. Cite commit hashes as `git` prints them.
  Pass lists of paths as arrays, not one string.
- **GitHub.** Act only in the owner's repositories; upstream projects are
  read-only.
- **Documents state the current state,** in English. No plans, history or
  "the owner decided" in the repository. An owner decision changes this file,
  [docs/architecture.md](docs/architecture.md) or the README of the code it
  governs, in the same change.
