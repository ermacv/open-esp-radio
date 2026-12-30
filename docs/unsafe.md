# Unsafe boundaries

Safe callers must not manufacture register, interrupt, descriptor or DMA
ownership. An `unsafe` contract states only memory safety: memory the
hardware reaches, a raw descriptor's ownership, a symbol's ABI or placement.
Lifecycle order, power and membership are correctness, which typestate
holds without `unsafe`. The policy lives in standard Rust and Cargo lint
settings, so every `cargo check`, `cargo build` and `cargo lint` enforces
it:

- Every sans-IO crate and every crate above the boundary starts with
  `#![forbid(unsafe_code)]`. The layer test `every_crate_above_the_unsafe_boundary_forbids_unsafe_code`
  (`tools/test/layers`) checks each library and executable root against the
  boundary below. Sans-IO membership is defined in [architecture](architecture.md).
- The workspace's first list denies `unsafe_code`, `unsafe_op_in_unsafe_fn` and
  `clippy::undocumented_unsafe_blocks` to every package, its tests included, so
  the root of a crate below the boundary says nothing of them
  (`no_crate_root_repeats_a_listed_lint`). Such a crate permits unsafe code only
  by an expectation at the item or the module, with its reason; a probe that
  holds none may forbid it. Being below is not blanket permission to add unsafe
  operations.
- A macro another crate expands emits no `allow(unsafe_code)`: `forbid`
  refuses that attribute even from a foreign macro (E0453), while the lint
  does not fire on the macro's own unsafe code. A crate that expands its own
  macro allows the unsafe code at the call site.
- Clippy's lints lie in three lists of the root `Cargo.toml`, and a lint is in
  one of them (`each_lint_is_in_one_of_the_three_lists`).
  `[workspace.lints.clippy]` holds all code and all tests: the unsafe and
  pointer lints, `let_underscore_must_use`, the lints that ask for a reason.
  `[workspace.metadata.open-radio.code-lints.clippy]` holds all code without
  its tests, the host's too: the panic lints (`unwrap_used`, `expect_used`,
  `panic`, `unreachable`, `indexing_slicing`, `arithmetic_side_effects`) and
  the casts that lose a value.
  `[workspace.metadata.open-radio.image-lints.clippy]` holds an image's code
  alone, without its tests: `disallowed_methods`, `disallowed_macros`,
  `disallowed_types`, printing, floating point. `cargo lint` runs them
  ([tools/lint](../tools/lint/README.md)), and CI's chip step runs all three
  for the chip's target. No test says that the last two are not its own, and
  no host package that the last is not.
- The one `clippy.toml` (`one_clippy_configuration_serves_the_tree`) is the
  catalogue the bans read: direct `core::mem::{zeroed, transmute}` and their
  `std` counterparts and the methods only their home calls, each with its
  reason; the methods that panic, plain; the assertion macros; the types. A
  field's value is `oer_portable_values_bounded::bits::U32<WIDTH>`, which
  no constructor truncates, so no ban is needed for it (the `bits`
  module's compile-fail examples show the refusal).
  It also sets `suppress-restriction-lint-in-const = false`: a
  runtime-callable `const fn` is not a compile-time-only check.
- A package with sites left expects a lint at its crate
  root, naming the request that removes them, a host package that they are the
  host line's (code built only for the
  chip, under `cfg_attr(target_arch = "riscv32", …)`). `disallowed_methods`
  is expected at a banned method's own home, with its reason, or at a site of
  debt, naming its step; never at a crate root. The
  compiler holds that a silence says its reason and that its lint still
  fires; a layer test holds that no code but a test's switches off the lints
  that ask for it, or a group at once
  (`no_code_switches_off_a_group_or_the_lints_that_ask_for_a_reason`); a crate root silences nothing for its tests
  (`no_crate_root_silences_a_lint_in_silence_or_for_its_tests`). The PAC
  expects `fn_params_excessive_bools` at its root
  for good: the value form of a one-bit field (`assign_`,
  `retain_…_if`, `with_…_assigned`, `store_assign_`) takes the bit's value,
  one fact and not a choice of behaviour, and a literal has the pair
  without an argument.
- The layer tests do not replace Clippy or prove transitive absence of panics.
  A build-time check takes the form `if !cond { panic!("…") }` in a const
  item or block, never an assertion macro.

Sans-IO code contains no `unsafe` and no runtime panic paths, including
`panic!`, `unreachable!`, `todo!`, `unimplemented!`, assertions and debug
assertions, `unwrap`/`expect`, indexing or slicing that can
panic, arithmetic overflow or invalid division, and panicking core methods.
Those paths return typed errors. Sans-IO crates do not depend on fatal, reset or retained-record
owners and do not reset: reset belongs to the image or HAL owner. Their
explicitly selected finite reset deadlines are enforced by the platform
watchdog owner, outside sans-IO; the portable deadline policy only takes time
observations and returns typed errors.
Compile-time checks use a const item or inline const
of the form `const { if !cond { panic!("…") } }`; assertion macros are
forbidden in these checks. Panics evaluated at compile time and test
assertions are allowed. A `const fn` alone does not require compile-time
evaluation.

Every `unsafe` block and `unsafe impl` below the boundary needs a
`// SAFETY:` comment on the lines immediately before it, stating why its
prerequisites hold. A forwarding call inside an `unsafe fn` names the
`# Safety` contract it relies on. Put the comment below any
`#[expect(unsafe_code, ...)]` attribute: Clippy 1.101 does not accept a comment
above an attribute that spans several lines. Each block holds one unsafe
operation (`multiple_unsafe_ops_per_block`), so each comment proves one
operation's prerequisites. An unsafe trait states its contract in its
`# Safety` doc section; an unsafe attribute and an `unsafe extern` block state
why they are sound in a plain comment above them, since Clippy reserves
`// SAFETY:` for blocks and impls (`unnecessary_safety_comment`).

CI's `miri` job runs the tests of these packages' libraries under Miri, by tree
borrows, once a day on `main` and by hand: undefined behaviour that a test reaches fails
it. `OUTSIDE_MIRI` of the layer tests names the packages it does not run, each
with why, and `PARTLY_UNDER_MIRI` the one of which it runs the modules that hold
`unsafe` alone; a new package below the boundary is run at once. Miri knows no
hardware: a test that writes as the hardware does it through a pointer the
place's owner gives.

Where a block lies says [the boundary](#the-boundary). A move does not raise the
total of the packages it touches. Runtime panic counts never increase. Image
panic budgets report counts and sites without gating builds; zero reachable
panics remains the code goal.
An image has no `panic_const_async_fn_resumed`: a finished async function that is
polled again answers `Pending` there and panics on the host
([a finished future](../build/image/build/README.md#a-finished-future)).

An extern declaration without a memory-safety precondition is declared
`safe fn` or `safe static`. A `safe static` requires the bytes at its address
to be a valid, immutable value of its declared type. A linker symbol used
only as an address is declared `safe static X: [u8; 0]`: reading this
zero-sized value touches no memory. Take its address with `&raw const X` or
`core::ptr::addr_of!(X)` without `unsafe`.

Use `#[derive(Zeroable)]` when it expresses the zero-initialization contract;
an `unsafe impl Zeroable` is reserved for types the derive cannot express.

`cargo lint` applies these lints on the host. Generated PAC code has no crate-root unsafe attribute.

## The boundary

A block's argument relies on what its value's private fields hold, so who can
write those fields is who must be read, and the block lies in that value's
package. Where the package lies says the one rule of the tree
([repository layout](repository-layout.md)): by what its code knows.

| The argument needs | So the block lies |
| --- | --- |
| its own fields alone: a cell, a claimed place, a queue, a waker's cell | in `portable/memory` where two packages read the value, and a hand-over always; with one reader, in that reader's package |
| what a word or a buffer shared with the hardware is, and who holds its bytes | in `portable/memory/dma` |
| what an instruction or a register's access means | in `portable/machine` |
| that the chip's registers are claimed once | in the PAC |
| what the hardware does or follows: it let a buffer go, it reads this address, it maps this window | with the block that observed or placed it: the unit or the HAL (its release proofs, its typed DMA addresses, its placement constructor), the PSRAM's driver, the board |
| when a line's entry runs, which hart runs it, who polls | in the interrupt table, the executor, the runtime |
| a name or a section of the link | with the package whose script or table gives the name its meaning: the runtime and the bootstrap their entries and sections, the interrupt table its vectors and tables, the HAL the section of the DMA window; the staged layout the sections whose first content the boot decides. A static elsewhere takes its section by a macro that names a closed set: the layout's `zeroed_static!` and `retained_static!`, the runtime's `placed_static!` |
| that the hand-off between the stages happened once | with its proof, in the staged layout, which the runtime makes |
| what this computer's system gives | in `os/process` and `os/serial` |

Where an argument rests on another package's proof too (a release on the receive
list's `Completed`), the block lies with who observed the hardware. A probe's
blocks answer for their own image, which nothing else uses. What stands in for
the hardware in a test, a line's entry, a context or a hart's proof, is behind
`test-support`, which no image takes.

These packages hold `unsafe`; the library and the programs of every other forbid
it. The list is the layer tests' (`BELOW_THE_BOUNDARY`), which hold this table
to it; `/` ends a folder of packages.

| Directory | What its blocks argue from |
| --- | --- |
| `portable/machine/mmio` | volatile words of registers and their claim; a volatile load or store of a borrowed value |
| `portable/machine/riscv` | architectural instructions, the running hart |
| `portable/memory/placement` | cells, claimed places, records that outlive a reset |
| `portable/memory/hand-over` | the slots of the queue |
| `portable/memory/waker` | one task's waker in its cell |
| `portable/memory/dma` | words and buffers shared with the hardware, addresses in its window |
| `soc/espressif/family/contracts/layout` | the proof of a secondary hart's entry, the statics the boot zeroes or a reset keeps, the word of an image's texts |
| `soc/espressif/family/interrupt-table` | an entry's part and its witness, an executor's context and the state it alone enters, the names of the vectors and tables |
| `soc/espressif/family/platform/executor` | a future in its place, a level task's place, a waker's word, which executor's context runs |
| `soc/espressif/family/platform/runtime` | entries, traps, stacks, the statics of the link |
| `soc/espressif/family/platform/bootstrap` | the reset entry, the loader's descriptor in its section, the first image's checks and its jump |
| `soc/espressif/esp32s31/pac` | the one claim of the chip's registers |
| `ip/espressif/wifi-mac/block` | release proofs of the receive ring, which it observed |
| `soc/espressif/esp32s31/hal` | DMA addresses, the placement constructor |
| `soc/espressif/esp32s31/drivers/psram` | the loan of the PSRAM's bytes |
| `soc/espressif/esp32s31/bootstrap` | the chip's first image |
| `hil/probes/` | whatever a probe needs, but no `asm!` |
| `os/process` | this computer's processes and descriptors |
| `os/serial` | an open serial port's descriptor |

An `unsafe impl` of `Sync` or `Send` lies with its value, as every block does.
Each is listed by its file, its trait and its type (`SHARED` of `sync_impls.rs`):
a new one fails, in a home of cells and in a probe too.

## What each home argues

Each block proves its own case at its site. Here is what the blocks of one home
have in common: the promise they make to safe code, and what safe code cannot do
for that reason.

What a type must not have for the blocks that rest on it, `Clone` of a proof,
`Sync` of a queue's end, is asserted in the tests beside the type
(`assert_not_impl_any!`), each with its reason: a type that has it fails the
build of its package's tests.

### Registers: `portable/machine/mmio` and the PAC

Generated register code holds no `unsafe`: every access under a typed block is
the private volatile load or store of `portable/machine/mmio`. An access is sound
because its address is a word, or a byte, that the block or the part lists; the
lists, the strides and the counts are constants the build checks, and an array's
index is an `Index<N>`.

`assume_owned` is the one way to such a block, and `unsafe`: its caller promises
that no one else reaches the words listed. The chip's PAC calls it once
(`take`); everything after is a move or a split of what it gave.

- The parts of a split own disjoint words, checked at build; a word of write
  triggers they share is stored with a part's own bits and zeros in the others.
  A device word is not Rust memory, so stores from several contexts are no data
  race.
- A shared block may be a value that is copied (`Copies`): its words are every
  context's already, so a copy reaches what a reference would.
- A `Reader` only reads: its block gave its writes up.
- A shared block (`SharedRegisters`) is `Sync`: its writes are whole-word stores
  that read nothing back. Every other block and part is `!Sync`, and what a host
  test lends is `!Send` too.
- A block each hart has its own copy of at one address is claimed once a hart,
  and used on that hart alone.

`read_volatile` and `write_volatile` of the same package read and write a
borrowed value; the borrow proves the place.

A probe may claim words that another owner holds. Its block says at its site
which context writes which word, so that no word has two writers in two contexts,
and what it claims does not leave the module.

### Instructions and the hart: `portable/machine/riscv`

It alone holds `asm!`. A function is safe where its instruction touches no memory
Rust relies on: a CSR's read, a mask, a fence, a wait. It is `unsafe` where the
instruction changes what other code stands on:

- interrupts let in again (`enable_interrupts`, `restore_interrupt_threshold`):
  the mask may be all that keeps an interrupt from memory in use, while masking is
  safe;
- the trap's registers (`install_trap_stack`): the entries, the table and the
  stack must be a live trap ABI;
- the jump into another image (`jump_to_entry`): the bytes are that image, whose
  entry installs its own stack.

`OnHart<H>` proves that the code runs on hart `H`. `OnHart::check` reads
`mhartid`; `OnHart::assume` is the promise of code that runs there by
construction. The proof is neither `Send` nor `Sync`, so it stays on its hart.

### Places and hand-overs: `portable/memory`

These blocks argue from their own fields alone, or from a right given by value. A
state word says who may reach the value now, and the private fields let nobody else
write it.

- `placement::Right`: a program's series of rights begins once (`Rights::begin`,
  which the entry of each image calls as its first statement) and gives each right once, so a right
  is a value of which there is one (`Single`).
- `placement::Place`: memory that names its right. The right is given up for the
  memory, so the place is opened once and holds no flag: exclusively, or shared where
  something beside the program writes the value too, by the one `Sole`.
- `placement::ClaimCell`: one value, lent to one holder at a time. A cell that names
  a `Single` type is filled for a value of it, which is given up: nobody fills it
  twice, and it refuses nothing. One that names none is installed by the first that
  asks. The one that wins the exchange from `FREE` has the only `&mut`; another is
  refused and never waits.
- `placement::OnceValue`: written by the one that has its `Single` value, or that
  claims it, and read after its release by all; until then a reader finds nothing.
- `placement::Occupied`: a filled place. Its unique borrow of the place proves
  that the place holds the value, and only its end gives the place back empty: it
  drops the value there, or `vacate` hands it out undropped.
- `placement::Ground`: octets that are nobody's to read. Borrowed whole, large and
  aligned enough by a check at build, they are the empty place of any type.
- `placement::pinned!`: a local whose name its pin takes, so no code can move the
  value or reach it but through the pin. The value's expression stands outside the
  block.
- `placement::ZeroedStatic`: a value of zero bytes in memory the boot zeroes,
  claimed once.
- `placement::retained`: a record a reset may leave behind. Its bytes may be any,
  so its type takes every bit pattern; its claim lies in memory every boot
  zeroes, so a reset never leaves it held.
- `waker::AtomicWaker`: the state word gives the waker's cell to one context at a
  time.
- `hand-over::queue`: a cell is written by its sender and read by its receiver,
  never both. The sender's proof is the receiver's cursor, loaded by `Acquire`,
  or, in a circulation, its ticket: there are as many as cells, so the cell a
  ticket sends into has been read. That a circulation's tickets are its own is their brand:
  a scope's fresh lifetime, or a `placement::Single`, whose one value the grant uses up. A question of an exchange stays in its cell while
  its reply lives, which reads it there; the word by which the answering end lets it go
  makes the asker its reader. Where both ends are in one context the cursors
  are cells, and the queue is not `Sync`.

### Memory shared with the hardware: `portable/memory/dma` and the block

The package says how such memory is read; the block says what the hardware does
with it.

- A buffer has one `Handle`. Held, it gives slices; lent, it gives nothing, not
  even the bytes the hardware shares below the slices. The brand of an arena names
  its one place, whose type names the brand, and the right that opens it, of which
  there is one.
- A handle becomes a `Whole`, the same buffer held by its one owner with every byte above
  the floor: what the hardware may write behind a release lies below the floor, which is
  the image's arena and the block's constant at once. The hardware may read such a buffer,
  and is given its address alone.
- A lent buffer comes back by `Released::assume`, and is read while it is lent by
  `Quiet::assume`. Both are claims about the hardware, made only by the block's atom
  that observed it, with the record of its stand run: a unit exchanged after its
  completion, a chain copied where it lies, a ring after its walker's stop and the
  block's reset. What the atom may take is decided by the ring's order, a crate
  without `unsafe` whose values nobody else makes.
- An address the hardware is given is a `DmaRef` or a `DmaWindowAddress`. Only a
  placed value gives one: its own, or that of a part, made of the value's type.
- A static the hardware reaches is a `DmaStatic`, made only by `dma_static!`: the
  macro names the section, whose output the render gives only a region with the
  DMA property, and asks that the value's type names that window; it is a `Place`,
  whose one right gives the value once. A value the hardware writes is
  shared from then on (`SharedPlaced`, an arena's place): an exclusive
  reference would promise that nobody else writes it.
- `VolatileCell` is a word of a layout the hardware shares for good: it is read
  and written by its accessors and lies under no slice. On a host it is an atomic,
  so that a model of the hardware has the layout by a shared reference of its own.
- In tests a place says of each buffer who has it (`Holders`): the operations that
  lend a buffer, take it back and read it where it lies change that word, and nothing
  else does. A model of the hardware writes and reads by a `Device`, which refuses a
  buffer that is not lent, so a release made too early is seen. An image has neither.

The HAL also promises, of a task's line, that after its disable the line is
entered no more, but for an entry the controller took before the store reached
it, which comes at the first instruction behind the store at the latest (`TaskLineControl`,
`TaskController`). The place of a level's task rests on it: the owner empties
the place of an ended task alone, and that late entry finds it ended, or empty,
and touches nothing else.

### Entries: the interrupt table

A vector runs only when its line enters it. It has no name, and its address in
the table has no operation, so no code can call it; what the table's macro must
call in public (`vector`, `task_vector`, the entry's proof, its one token) is
`unsafe fn`.

- An entry's token exists once: the table makes its tokens for the program's one
  right to them. The token is the right to its entry's cell (`Single`), so
  `Router::bind` fills the cell and refuses nothing.
- A vector reaches its entry's part and the witness of the call,
  `Here<'_, E>`, which lives as long as the call. The witness proves the hart:
  only that hart's table, made from the facts, names the vector.
- A `ContextCell` is entered in one execution context, by a proof that is
  checked again at each access; a nested access finds its flag set and is
  refused. `ExecutionContext` is the promise of a context's type: while it answers
  that it runs, nothing else in it does. An executor's signals and timer slots lie
  in such cells. A host test's context stays on its thread.
- An exported name is a `LinkSlot`: its `unsafe` owner says that whoever reads the
  symbol expects this kind and this type, and the export checks both. A second
  definition fails the link.

### Futures in their place: the executor

- A level's place is entered by one side at a time: by its entry while the line is
  enabled and by its owner while it is disabled. Two proofs of zero size, taken and given, keep the
  owner's order.
- One turn (`turn::turn`): at the first the future is made in the storage; it never
  moves until it is dropped there, and its end is told after its drop.
- A waker's word is a task's (odd) or a level's slot (even), told apart by
  constants the build checks. The binding's one table of functions keeps the
  contract of `RawWaker`: a clone copies the word, a drop does nothing.
- The thread's and the interrupt's contexts implement `ExecutionContext`: each executor
  polls on one hart and never within itself.

### The image: the runtime, the staged layout and the first image

The runtime owns the image's entry, its traps and its stacks.

- `entry!` and `secondary_entry!` write the functions the assembly calls, each
  inside a constant's block: the symbol is exported, and no code can name or call
  it. A macro is the only way to them, and to their section or their symbol.
- The runtime's `interrupt_table!` places the harts' vector tables: the symbol and the
  section are the macro's own words, and the value is of a type that the generated
  constructor alone makes, so a word names an entry of the runtime's assembly or nothing.
- The boot's entry begins the program's rights as its first statement: it is called
  once, so the series begins once, and the first right is the proof of the hand-over.
  The PAC gives the chip for it. The bootstrap's own series begins the same way.
- `SecondaryEntry` is made by the runtime alone: the address of a hart's generated
  entry, and what that entry does before it touches anything.
- `Hart<H>` is made only by a start on hart `H`, and stays there: it proves
  `OnHart<H>`.
- A stack is painted by the start's assembly, before anything runs on it, and read afterwards one
  volatile word at a time within the linker's bounds, with no reference over it: functions run
  there meanwhile. The trap's record reads the installed table's words and calls none.
- Interrupts are let in by a hart's start alone: nothing on the chip enters a
  critical section.
- The addresses the link gives are zero-sized statics of one extern block: to
  read one touches no memory.

The first image's own code is two promises: `startup::run`, that the payload is
this chip's runtime and its entry the payload's, made where the pipeline's bytes
are included; and `hand_off`, that this image, published and checked, is what the
jump enters. The PSRAM's driver makes the memory of the mapped window once, after
it read the density and mapped the range, from its own constants; the range is no
argument of anyone's. `Zeroable` of the executor's flag rests on the documented
form of its atomic byte.

### The hot attributes

`portable/memory/hot` holds no `unsafe` and is above the boundary: its two attributes,
`#[hot(N)]` and `#[uncached]`, write `#[unsafe(link_section = ".hot.<N>.text.<module path>::<name>")]`,
or `.uncached.text.<module path>::<name>`, and `#[inline(never)]` into their caller for a
bare-metal target, and nothing on the host. They take functions only and name two families of
sections, which the runtime's script maps to executable memory: a wrong level costs SRAM, never
soundness. The attribute is the expansion's, so its caller still forbids `unsafe`.

The state of a function without the cache is a static of the layout's `uncached_static!`, whose
borrow says its place by its type (`Uncached`, `UncachedRef` of `portable/memory/placement`). No
memory safety rests on that type: it says that the code does not wait for the cache.

### The text of a line

`protocols/host-link/line` holds no `unsafe` and is above the boundary. Its macros `line!`
and `text!` write `#[unsafe(link_section = ".oer.text")]` on a static of octets for a
bare-metal target, and nothing on the host. The section is a row of the family's
`[[link.metadata]]`: a link keeps it in the ELF at the address zero and loads nothing of it.
So at the static's address there is no memory of ours, and nobody may read it. Nobody can:
its name ends with the macro's block, and its address alone leaves it, as the integer of a
`Text`, which has no way back to a pointer. The caller gives a format and names nothing of
the section, and still forbids `unsafe`: the attribute is the expansion's. A mistake there
shows a wrong text and touches no memory.

### This computer: `os/process` and `os/serial`

A descriptor has one owner. `socket_activation` takes the one a launcher passed
across `exec`, for the process it names, and only where this process did not open
it; `os/serial` takes an open port's
descriptor, and is a package of its own so that what needs `os/process` does not
link `serialport`.

## Assembly

Outside `portable/machine/riscv` an image's assembly is `global_asm!` or
`naked_asm!` of an entry or a trap: the bootstrap's and the runtime's entries, the
trap's frame and stack, a probe's cases.
`architectural_instructions_stay_in_oer_riscv` lists these places and refuses an
inline instruction even there. What `global_asm!` reaches it names by a `sym`
operand, where it can, so the function needs no exported name. An entry's assembly
installs what Rust stands on (the stack, `gp`, the zeroed sections, the masked
interrupts, the memory's attributes) before the first Rust function runs.

## Who may name the PAC

The consumers of the PAC are listed apart from `unsafe` (`pac_authority` of the
layer tests): the chip's HAL, its blocks and models, the probes that claim words a
second time, and some drivers for their tests alone. Every other package reaches a
register through a HAL owner, and gets no raw pointer, no lifetime it could
stretch and no callback over PAC types.

## An owner that is let go

`unsafe` never rests on a destructor that must run: safe code may leak a value
(`mem::forget`). A leaked owner leaves its memory lent, its cell held or its line
as it is, and gives nothing back; memory the hardware may still reach returns only
by a release proof. When a level is taken down, and how, is the
[architecture](architecture.md#execution)'s, and where memory lies is the
[staged layout](../soc/espressif/family/contracts/layout/README.md)'s.
