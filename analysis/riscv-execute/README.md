# RV32 concrete execution

`oer-analysis-riscv-execute` runs one RV32 function on concrete
values, under the extensions its user gives it, as the [unprivileged ISA](https://docs.riscv.org/reference/isa/unpriv/)
defines each instruction. It decodes through
[`oer-analysis-riscv-decode`](../riscv-decode/README.md), which is its
only dependency; it reads no file and knows no ELF. Its user hands it memory
as segments and owns the rest of the address space through a `Bus`.

Every address it takes or gives is `oer-portable-values-address-space`'s `Address<Image>`: the
entry and the sentinel, a segment's base and a `Layout`'s, each `Stop`'s
address and the stopped program counter, and the bus's addresses and
program counters. A register holds a word: the machine computes a target, a
next instruction or an access's base and displacement as RV32 does, wrapping
at 2^32, and the word becomes an address where it is used as one (a fetch, a
load, a store, a transfer taken).

## The set it runs

A machine is given its set as a `Runs`, a const item at its caller:
`const RUNS: Runs = Runs::base().with(M).with(C);`. The set holds the RV32I
base and only the extensions this machine implements, each a marker type of
the sealed trait `Implemented`: M, A, C, F in part, Zba, Zbb, Zbs, Zcb, Zcmp, Zicsr and
Zifencei. Asking for another, such as Zcmt, does not compile; a doctest holds it. The machine decodes with exactly this set.

`base.rs` holds the integer registers and RV32I's control and accesses,
`atomic.rs` the A extension on one hart, `float.rs` what is modelled of F, `stack.rs` Zcmp's lists. The others have
no module: the decoder gives the operation that each form encodes and its value.

**Of F six operations run**: `flw`, `fsw`, `fcvt.s.w`, `fsub.s`, `fdiv.s` and `flt.s`. Every other
stops the run by its name (`Stop::FloatOperation`). A rounding is the instruction's own mode, or
`frm`'s, asked of the bus, where it leaves it to that; to nearest with ties to even is the one modelled,
and another stops the run by its name (`Stop::Rounding`), exact result or not. A NaN is the canonical
one. The exception flags are not kept: `fflags` is the bus's to answer.

**A control register is the bus's** (`Bus::read_csr`, `Bus::write_csr`): the
machine makes the access's old and new value and knows no register by its
number. A bus without registers has none, and the run stops as `NoCsr`.

**Traps, interrupts and waits are their owner's.** A run stops at `wfi` and at a
trap's return with the program counter on it, and `Machine::go_on_at` says where
it goes on: so the owner of the privileged state enters a handler between two
instructions, returns from it and ends a wait.

## Memory

`Memory::new` takes `Segment`s that are non-empty, inside the 32-bit address
space and apart; it refuses any other layout with a `Layout`. Each segment's
`Contents` names what may be done there:

| Contents | Fetch | Load | Store |
| --- | --- | --- | --- |
| `Code` | yes | yes | stops: `ReadOnly` |
| `ReadOnly` | stops: `NotCode` | yes | stops: `ReadOnly` |
| `Data` | stops: `NotCode` | yes | yes |
| `Image` | yes | yes | yes |
| `Stack` | stops: `NotCode` | a byte written before | yes |

A load or store at an address no segment holds goes to the bus with its
width, its address and the program counter of the instruction that makes it.
A load also says whether it repeats one that changed nothing (`Repeat`): its
instruction is reached with the same address and registers as at its
previous arrival, but for its own destination, with no store (to the bus or
to a segment) and no call (a jump that links) between. Only the device's
answer can end such a loop. One reached so but with other registers or at
another address is `Moved`: a counted loop, which moves its counter, and the
second turn of a loop whose first left a register otherwise than it found it.
Every other load is `Changed`. The machine decides this itself, since the bus does not see
stores to segments.
The bus answers with the value, with "not mine" (the run stops as
`Unmapped`) or with a refusal of the width (`BusRefused`). An access that
starts in a segment and runs past its end stops at the first address past it.

## A watched run

`Machine::run_watched` tells a `Watch` of each instruction before it runs, and of
each access of memory, the bus's and the machine's own alike, with its address.
Nothing of it changes the run.

## A run

`Machine::new(memory, entry, sentinel, runs)` sets `ra` to `sentinel`, which no
segment may hold, and leaves every register but `x0` unset; the user sets the
entry's arguments and `sp`. `run(bus, budget)` steps until control reaches
the sentinel (`End::Returned`, with the registers and the instructions run)
or a `Stop` (`End::Stopped`, with its program counter and the instructions
run). A stopped instruction leaves the program counter on itself.

Each jump and call is offered to the bus after its link is written: the bus
takes it (it ran the callee itself, its results in the registers, and the run
goes on at `ra`), leaves it to the code, or has the run stop before the code at
the target (`Called::Paused`, `Stop::Before`): its owner looks at the machine
there and runs it on. A transfer to the sentinel ends the run and is never offered.

**An instruction is decoded once** and kept with its flow, its access and its
computations. A store over any octet of it has it decoded anew at its next run, as
if each fetch read the memory: no `fence.i` is waited for.

Nothing is guessed. The run stops at:

- a register read before the entry or an instruction set it (`UnsetRegister`);
- a stack byte read before it was written (`UnwrittenStack`), unless the user
  said what such a byte holds (`Memory::with_unwritten`);
- a fetch, load or store nobody owns, or misaligned to its width; a load or a store of its own
  memory is made misaligned where the user says that the hart does so (`Runs::with_misaligned`),
  one at an address of the bus never;
- a parcel outside the machine's set (`Undecoded`): an extension it was not
  given or does not implement (F, Zcmt), RV64's shift past 31
  and `unimp`, and the first parcel of an instruction longer than 32 bits
  (its length from `riscv_decode::length`, the one rule of a parcel's
  length);
- `ecall` and `ebreak` (`Trap`), whose meaning is a trap, which this machine,
  one hart, does not have;
- a trap return (`TrapReturn`), with no privileged state to return to;
- `wfi` (`Wfi`), by name: a wait for an interrupt, which this machine has
  none of, so it does not go on as if one came;
- an atomic access at an address of the bus (`AtomicOnBus`): what a device
  answers one with is not known here;
- a control register the bus has not (`NoCsr`);
- a transfer before which the bus asked for it (`Before`);
- the step budget.

`fence` changes nothing: one hart's bus sees each access in program order.
Division by zero and `MIN / -1` give the M extension's results, register
shifts take the low five bits of their amount, and `jalr` clears the target's
low bit.

## Tests

The unit tests run programs written in their source: four-byte forms encoded
by the decoder's encoder (its `test-support`), two-byte forms as the C extension's table gives
them, over buses held in memory. They cover each operation at its edges,
each load's extension, each store's width, each branch both ways, the links
of `jal`, `jalr` and their compressed forms, the bus's loads, stores and calls,
every `Stop`, and `Repeat` on a wait loop, a counted loop, a loop with a store
or a call, a read whose address moves, and two reads in one loop.

One test checks the decoder's two descriptions of an instruction against each
other on this machine (`src/tests/description.rs`): its effects (`flow`,
`memory`, `value`), which the machine runs, and the registers it names
(`reads`, `writes`). For every 16-bit parcel and every 32-bit opcode,
`funct3` and `funct7` with five sets of register fields that the machine
runs, under every extension it implements: on three states of the registers, a step changes no register outside
`writes`; on the first, a register outside `reads`, changed before the step,
changes neither a register of `writes`, nor the program counter, nor the
bus's accesses. F, which the machine does not run, is not checked.
