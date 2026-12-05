# RV32 concrete execution

`oer-tools-analysis-riscv-execute` runs one RV32IMAC function on concrete
values, as the [unprivileged ISA](https://docs.riscv.org/reference/isa/unpriv/)
defines each instruction. It decodes through
[`oer-tools-analysis-riscv-decode`](../riscv-decode/README.md), which is its
only dependency; it reads no file and knows no ELF. Its user hands it memory
as segments and owns the rest of the address space through a `Bus`.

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

`Machine::new(memory, entry, sentinel)` sets `ra` to `sentinel`, which no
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
- a stack byte read before it was written (`UnwrittenStack`);
- a fetch, load or store nobody owns, or misaligned to its width;
- a parcel outside RV32IMAC, including F, Zicsr, Zb* and Zc* forms
  (`Undecoded`), and `ecall`, `ebreak` and the A extension's forms
  (`Outside`): this machine is one hart with no traps;
- the step budget.

`fence` changes nothing: one hart's bus sees each access in program order.
Division by zero and `MIN / -1` give the M extension's results, register
shifts take the low five bits of their amount, and `jalr` clears the target's
low bit.

## Tests

The unit tests run programs written in their source: four-byte forms encoded
by rv-asm (a dev-dependency), two-byte forms as the C extension's table gives
them, over buses held in memory. They cover each operation at its edges,
each load's extension, each store's width, each branch both ways, the links
of `jal`, `jalr` and their compressed forms, the bus's loads, stores and calls,
every `Stop`, and `Repeat` on a wait loop, a counted loop, a loop with a store
or a call, a read whose address moves, and two reads in one loop.
