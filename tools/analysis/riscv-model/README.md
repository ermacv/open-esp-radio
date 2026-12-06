# RV32 program model

`oer-tools-analysis-riscv-model` owns the identities, errors, run control and the ISA-neutral function decoding, lifting and record-navigation contracts that the
[analysis](../riscv-analysis/README.md), the [RV32 lifting](../riscv-lift/README.md) and
Blobray share. It has no internal dependency, no filesystem access and no ISA.

[Identity types](src/lib.rs) retain content (`ArtifactId`), object and symbol
identities, and the shared `Error`, `ErrorCode` and `Result`.

[Resource ports](src/resources.rs) define `Work`, one concrete type passed
by `&mut`: what was spent, the limit and the run position with its phase,
and the allowances of the functions inside it (`Work::within`, which charge
their caller; `Work::outside` for work that is the operation's alone). Work
policy 1 lives there. The caller makes the `Work` with its own limit, a named
constant beside its call, and names its analysis in the report
(`AnalysisResources::new`); domain values enforce nothing.

[Function values](src/function.rs) define physical symbol selectors, extents,
address spaces, per-obligation coverage and the `FunctionDecoder` /
`FunctionSemantics` ports. Typed operations and abstract values describe local
effects without granting access to machine state. `ImageMemory` is a borrowed
immutable-byte port, not a loader or mutable execution bus. Dynamic execution,
inferred function extents and cross-archive definition selection are not
implicit in these values. Calls and possible continuations remain distinct
graph observations.

`FunctionSemantics::lift` answers with a `Lifted`: what one instruction does
as plain operations in the order the ISA gives, at most `MAX_STEPS`, without
allocating. Nearly every instruction is one step; a form that moves several
registers (a Zcmp push, pop or pair of moves) is several. A reader of one
operation takes `Lifted::operation`, which answers `Unsupported` for a form of
several steps, so such a form is to it what an unsupported instruction is.

`SemanticOp::reads_register` and `destination_register` in
[semantics](src/semantics.rs) are the shared queries for described integer
register effects. Integer operands and memory bases/sources count as reads;
`Unsupported` conservatively may read every register. Integer, upper, link,
opaque and memory operations retain their described destination, including
`x0`; no zero-register filtering is implicit. `Fence`, `None` and
`Unsupported` describe no destination.

These queries do not describe every machine-instruction effect: branches
can lift to `None`, indirect jumps to `Link` without their base, and CSR/FP
forms can omit integer inputs. A false read query is not proof of no read,
and no described destination is not proof of no write. Consumers must keep
their instruction-class, control-flow and unknown-effect policies. In the
stack analyzer, task-spawn and typed-address provenance retain their base
instruction gates and flow checks; alias tracking still filters `x0` and
resets at non-base instructions or control transfers. Reaching producers
accept a broader instruction set but explicitly abandon the proof on
`Unsupported` before querying the destination.

[Image values](src/image.rs) record the ELF floating-point calling
convention (`RiscvAbi`) separately from the RV32 integer-analysis target,
load segments (`ImageSegment`) and the windows a caller
asserts read-only at run time whatever an image's section flags say
(`ReadOnlyWindow`). The
[byte-source port](src/source.rs) `ByteSource` gives stable positional,
bounded reads of captured content; `hash_source` identifies it.

The [table-entries port](src/tables.rs) `TableEntries` answers what a jump
table holds, given its base (an object's symbol or an image address) and,
when a bounds check states it, its entry count: the entries in index order
(`TableWords`, with a `TableSource`
of `Labelled`, `DataObject` or `Bound`) and charged to its
`Work`. A build's facts implement it, as `ImageMemory` answers
constants; `NoTables` is a build whose facts hold no table. The value
analysis locates tables for it with `FunctionRecord::Dispatch`: a jump
through `load4[base + (index << scale) + displacement]` whose load, addition and scaling
its unique predecessor chain computes, from a constant, image-address or symbol base.

[Record navigation](src/navigation.rs) `FunctionIndex` borrows one function's
records and builds expression, symbol-reference, call-input and transfer indexes. Exact callsite offsets and original
record positions are retained; absent facts stay absent. Construction, indexed
expression/reference/callsite queries and memory-access visits charge the same
`Work`. Blobray's canonical evaluators retain a borrowed constant-time
operand primitive, `value_expression`, within their own metered traversals.

`RecordPolicy::Canonical` requires sequential expression IDs in definition order
and earlier Integer/Load operands, rejects duplicate instruction/input/transfer
offsets and inconsistent symbol targets, and permits identical references.
An instruction has a `Value` record for each register its steps write and a
`MemoryAccess` record for each access, in the order of its steps
([`Lifted`](src/semantics.rs)): one of each at most for an instruction of one
operation, several for a Zcmp push or pop. Canonical records keep an
offset's values and accesses together, with no other offset's between them;
the offsets themselves may come in any order.
`RecordPolicy::Dictionary` accepts sparse IDs, forward references and cycles and
selects the last source definition for each expression, symbol and input offset.
Neither mode requires complete instruction streams, symbol names, transfer states
or full register arrays. Consumers retain cycle limits, field interpretation,
argument selection and callee selection; the index makes no completeness claim.
