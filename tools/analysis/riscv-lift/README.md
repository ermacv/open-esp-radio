# RV32 function decoding, relocation interpretation and lifting

`oer-tools-analysis-riscv-lift` owns the `FunctionDecoder` and `FunctionSemantics`
implementations of [`oer-tools-analysis-riscv-model`](../riscv-model/README.md) and RISC-V relocation
interpretation. It receives bytes and structural facts, never a
archive path or loader capability. Unsupported encodings remain
explicit gaps. Relocation types are classified by the one RV32 relocation
table of [`oer-tools-analysis-elf`](../elf/README.md) (`rv32::kind`), never a local list.

Decoding belongs to [`oer-tools-analysis-riscv-decode`](../riscv-decode/README.md).
`RiscvDecoder::new` takes the set of the file it reads, the one the file
declares or the one its caller names for a file that declares none: an
encoding outside it is no instruction, so it lifts to `Unsupported`. Of code
built for `rv32imafc_zba_zbb_zbs_zcb_zcmp_zcmt` with Zicsr, read by its own
set, only the Zcmt table jumps stay undecoded. `unfollowed_reads` is the
mask of integer registers an instruction reads that its lifted operation
does not follow: a CSR access's source and an F operation's integer
operands, every register but `x0` for an instruction it does not lift. Integer and Zcb memory forms lift to single operations;
`IntegerOp::evaluate` in the model is the one concrete definition the
analyses share. A Zcmp form lifts to the steps its specification performs,
each a plain operation: a push stores the listed registers from `s11` down to
`ra` below `sp`, then lowers `sp`; a pop loads them back from the top of its
frame down, `cm.popretz` zeroes `a0`, then `sp` is raised and the returning
forms return through `ra`, as the decoded flow states; `cm.mvsa01` and
`cm.mva01s` are two register copies.

The FP register file is not modeled: single-precision loads and stores lift to
`FloatLoad`/`FloatStore` accesses through their integer base, a form with an
integer destination (`fmv.x.w`, `fclass.s`, comparisons, `fcvt.w[u].s`) lifts
to `Opaque`, and every other form to `None`. A Zicsr access writes only its
`rd` among the integer registers and lifts to `Opaque` of it.

A `jalr` through `ra` or `t0` at offset zero that links neither decodes as
`InstructionFlow::Return` (the ISA's pop hint), as do the returning Zcmp pops;
every other `jalr` is `Indirect`, so no consumer recognizes returns by
register.

`RiscvDecoder::is_base` is the provenance consumers' classification: an
operation of the RV32I base, M or A, as the decoder's `extension()` names
it, of either length (a C or Zcb form is the operation it encodes); `unimp`,
a trap return and `wfi`, of no extension either, are named apart. It excludes Zicsr, Zba, Zbb, Zbs, Zcmp and
floating-point forms even when their semantics are supported; it does not
assert complete register effects. Queries over
`SemanticOp` live in the model, independently of this machine classification.

`wfi` lifts to no operation, and `interrupt_wait` answers it alone: the
value analysis forgets the memory words it remembers across it
(`SemanticGapReason::WaitMemory`) and keeps the registers.

Lifting returns bounded typed operations over RV32 registers. Loads, stores and
atomics describe effects without reading memory. Compressed instructions use the
shared normalized operands, including the decoder's signed C.ANDI immediate.
The backend declares relocation roles;
analysis validates the flowing address relationship and owns abstract states.

A fence lifts to its typed mode, predecessor and successor sets.
Analysis consumes the typed fence record; it never parses
instruction display strings.
