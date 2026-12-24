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
the sealed trait `Implemented`. Asking for another, such as A or F, does not
compile; a doctest holds it. The machine decodes with exactly this set.

Each extension has one module: `base.rs` holds the integer registers and
RV32I's control, accesses and values, and `m.rs` holds the M extension's
multiplication and division. C has no module, since the decoder gives the
operation each 16-bit form encodes.

## Memory

`Memory::new` takes `Segment`s that are non-empty, inside the 32-bit address
space and apart; it refuses any other layout with a `Layout`. Each segment's
`Contents` names what may be done there:

| Contents | Fetch | Load | Store |
| --- | --- | --- | --- |
| `Code` | yes | yes | stops: `ReadOnly` |
| `ReadOnly` | stops: `NotCode` | yes | stops: `ReadOnly` |
| `Data` | stops: `NotCode` | yes | yes |
| `Stack` | stops: `NotCode` | a byte written before | yes |

A load or store at an address no segment holds goes to the bus with its
width, its address and the program counter of the instruction that makes it.
A load also says whether it repeats one that changed nothing (`Repeat`): its
instruction is reached with the same address and registers as at its
previous arrival, but for its own destination, with no store (to the bus or
to a segment) and no call (a jump that links) between. Only the device's
answer can end such a loop; a counted loop moves its counter, and its loads
are `Changed`. The machine decides this itself, since the bus does not see
stores to segments.
The bus answers with the value, with "not mine" (the run stops as
`Unmapped`) or with a refusal of the width (`BusRefused`). An access that
starts in a segment and runs past its end stops at the first address past it.

## A run

`Machine::new(memory, entry, sentinel, runs)` sets `ra` to `sentinel`, which no
segment may hold, and leaves every register but `x0` unset; the user sets the
entry's arguments and `sp`. `run(bus, budget)` steps until control reaches
the sentinel (`End::Returned`, with the registers and the instructions run)
or a `Stop` (`End::Stopped`, with its program counter and the instructions
run). A stopped instruction leaves the program counter on itself.

Each jump and call is offered to the bus after its link is written: the bus
takes it (it ran the callee itself, its results in the registers, and the run
goes on at `ra`) or leaves it to the code. A transfer to the sentinel ends the
run and is never offered.

Nothing is guessed. The run stops at:

- a register read before the entry or an instruction set it (`UnsetRegister`);
- a stack byte read before it was written (`UnwrittenStack`), unless the user
  said what such a byte holds (`Memory::with_unwritten`);
- a fetch, load or store nobody owns, or misaligned to its width;
- a parcel outside the machine's set (`Undecoded`): an extension it was not
  given or does not implement (A, F, Zicsr, Zb*, Zcmp), RV64's shift past 31
  and `unimp`, and the first parcel of an instruction longer than 32 bits
  (its length from `riscv_decode::length`, the one rule of a parcel's
  length);
- `ecall` and `ebreak` (`Trap`), whose meaning is a trap, which this machine,
  one hart, does not have;
- a trap return (`TrapReturn`), with no privileged state to return to;
- `wfi` (`Wfi`), by name: a wait for an interrupt, which this machine has
  none of, so it does not go on as if one came;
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
runs: on three states of the registers, a step changes no register outside
`writes`; on the first, a register outside `reads`, changed before the step,
changes neither a register of `writes`, nor the program counter, nor the
bus's accesses. The families the machine does not run (A, F, Zicsr, Zba,
Zbb, Zbs, Zcmp, Zifencei) are not checked.
