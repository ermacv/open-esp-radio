# Shared RV32 layer

The `oer-analysis-riscv-*` packages are the RV32 analysis layer that two tools share:
[Blobray](cli/README.md), which researches and compares captured code,
and the stack analyzer [`oer-tools-image-stack`](../image/stack/README.md), which bounds the
stacks of our firmware images. Both read ELF through [`oer-tools-analysis-elf`](elf/README.md),
which names no architecture; [`oer-tools-analysis-riscv-program`](riscv-program/README.md)'s
`rv32` table is the one classification of RV32 relocations.

The [question-owner map](blobray-docs/design/architecture.md#question-owners)
records which module owns each analysis question and the current overlapping
paths. New analyses extend that owner; duplicate implementations need a reason
in the map.

Limits distinguish input validation, resource budgets and precision bounds.
Validation rejects invalid input; precision bounds leave explicit unknown
evidence. Work budgets belong to a function or query: local exhaustion degrades
that result with a typed reason and a report count. The operation-wide work,
cancellation and admitted-memory limits are safeguards whose original
errors terminate the operation. Summary catalogs retain proved, no-proof and
local-budget outcomes; register reports count these functions and the reasons for
unavailable summaries of executable inputs and incomplete signature audits. See the
[limit contract](blobray-docs/design/architecture.md#question-owners).

| Package | Owns |
| --- | --- |
| [`oer-portable-address-space`](../../portable/address-space/README.md) | Positions and extents in a 32-bit memory address space (no network address): `Address<S>` of the image's (`Image`) or a section's (`Section`) space, `Offset`, and `Wider`, a file's field refused past 32 bits; no fact of an instruction set |
| [`oer-tools-analysis-riscv-model`](riscv-model/README.md) | Identities, errors, run control and the function-record vocabulary every layer shares |
| [`oer-tools-analysis-riscv-decode`](riscv-decode/README.md) | Instruction bytes to typed instructions for a selected extension set |
| [`oer-tools-analysis-riscv-execute`](riscv-execute/README.md) | Concrete execution of one RV32 function, under the extensions its caller gives, over memory segments and a bus |
| [`oer-tools-analysis-riscv-lift`](riscv-lift/README.md) | Function decoding, relocation interpretation and instruction semantics |
| [`oer-tools-analysis-riscv-analysis`](riscv-analysis/README.md) | The bounded control-flow and value analysis of one function |
| [`oer-tools-analysis-riscv-program`](riscv-program/README.md) | The view of one static RV32 image: segments, image memory, code symbols and executable sections |
| [`oer-tools-analysis-journal-run`](journal-run/README.md) | A function of an image laid out from its ELF, run on a bus onto a journal over device models, and two journals compared in two planes; a consumer of the layer, not part of Blobray |
| [`oer-tools-image-stack`](../image/stack/README.md) | Worst-case stack bounds of a static image; a consumer of the layer, not part of Blobray |

The layer is Blobray's ISA layer: Blobray's application depends on the
ISA-neutral model, the function analysis and the static image view, and its
command line selects the concrete decoder from `oer-tools-analysis-riscv-lift`. RV32 facts,
such as relocation types and register numbers, belong to this layer, never to
Blobray's application.

## Dependency table

The workspace manifests declare these internal dependencies. Blobray's
component boundaries are described in its
[architecture](blobray-docs/design/architecture.md#crates-and-modules).

| Package | May depend on |
| --- | --- |
| `oer-portable-address-space`, `oer-tools-analysis-elf` | none |
| `oer-tools-analysis-riscv-decode` | `oer-portable-address-space` |
| `oer-tools-analysis-riscv-model` | `oer-portable-address-space`, `oer-tools-analysis-riscv-decode` |
| `oer-tools-analysis-riscv-execute` | `oer-portable-address-space`, `oer-tools-analysis-riscv-decode` |
| `oer-tools-analysis-riscv-lift` | `oer-tools-analysis-riscv-decode`, `oer-tools-analysis-riscv-model`, `oer-tools-analysis-riscv-program` |
| `oer-tools-analysis-riscv-analysis` | `oer-portable-address-space`, `oer-tools-analysis-riscv-decode`, `oer-tools-analysis-riscv-model` |
| `oer-tools-analysis-riscv-program` | `oer-portable-address-space`, `oer-tools-analysis-elf`, `oer-tools-analysis-riscv-decode`, `oer-tools-analysis-riscv-model` |
| `oer-tools-image-stack` | `oer-portable-address-space`, `oer-tools-analysis-elf`, `oer-tools-analysis-riscv-analysis`, `oer-tools-analysis-riscv-decode`, `oer-tools-analysis-riscv-lift`, `oer-tools-analysis-riscv-model`, `oer-tools-analysis-riscv-program` |

The rows of the `blobray-*` crates are in
[Blobray's architecture](blobray-docs/design/architecture.md#crates-and-modules).

The table describes repository dependencies, excluding test-only fixtures.

## Format libraries

A third-party library that reads a format has one owner, and no other
package takes it as a normal or build dependency in this layer: `object`,
`gimli` and `addr2line` belong to `oer-tools-analysis-elf`.
`object` has one more owner, `oer-tools-analysis-blobray-artifacts`, Blobray's streaming
reader: it reads archive members and sections metered under Blobray's work
budget, keeps the artifact identities its evidence names, and writes ELF
objects, none of which the whole-file view of `oer-tools-analysis-elf` does.
An owner exposes only its own types, so the library's types cannot leak
through another package's interface. Tests may use them for fixtures.
