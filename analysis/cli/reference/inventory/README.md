# Inventory

Inventory captured executables, in process.

[Choose a task](../../../blobray-README.md#choose-a-task) · [All command references](../../README.md#reference-navigation).

## Inventory

`oer_analysis_blobray_application::captured::inventory(executable, memory, control)` reads
one executable given as bytes and returns an `ArtifactInventory`: the container
kind (`elf`, `archive` or `thin-archive`), whether member framing was intact,
and one `ObjectInventory` per object with its `ObjectId`, member name, payload
content identity, ELF sections, symbols and relocations, and diagnostics.

Archive members keep their container ordinal: duplicate names and identical
bytes remain distinct objects of one container content. A thin archive names
its member files instead of holding them; each member is reported with a
`missing-member` diagnostic and no payload, and the caller gives the member
objects as executables of their own. A member whose payload is malformed is a
known member with a diagnostic and no ELF tables. Broken member framing ends
enumeration and reports `malformed-container`: the remaining membership is
unknown and the inventory is incomplete.

Names are native bytes; human rendering can be lossy, JSON byte arrays preserve
them exactly. The inventory charges the caller's control for every member and
record; exhausting it fails the call rather than truncating the inventory.

### Symbols and strings

Two read-only commands present the inventory without extracting members or
running external tools on captured objects:

```console
blobray symbols --input libtest=/path/to/libtest.a --match 'rx_*_gain'
blobray strings --input libtest=/path/to/libtest.a --object unit.o
```

`symbols` lists every defined, named function and data symbol with its input,
archive member, section, address, size, kind, binding and citation
`ROLE[member]::name`; with the pinned artifact's id as `ROLE` that is the form
`cargo vendor-check check provenance` prints. `--match` selects names
containing a substring, or matching a whole-name pattern when it contains `*`.
Same-named archive members stay separate rows; an empty `--match` answer is an
answer. `strings --object` refuses a member no input holds, and `strings` lists every
NUL-terminated run of at least `--min-length` (default 4) text bytes in the
allocated, read-only, non-executable `PROGBITS` sections, with its section
offset; text is printable ASCII, tab, newline, carriage return and bytes above
0x7f, rendered with `\n`, `\t`, `\r`, `\\`, `\"` and `\xNN` escapes so a
non-UTF-8 string stays exact. A run without its terminator is not reported.
Both JSON documents are schema 2 (`{"schema":2,"analysis_resources":{...},"inputs":[...],"symbols":[...]}`,
`{"schema":2,"analysis_resources":{...},"inputs":[...],"strings":[...]}`).

### Instruction sets

Every operation that decodes code reads each file by its own set: an ELF
file, and each archive member apart, by the architecture it declares
(`Tag_RISCV_arch`). A file of an input that declares none is read as that
input's `--isa ROLE=ISA` names (`--isa phy=rv32imc`), one per input, so
inputs of different sets share a run; without it an analysis is refused,
naming the file and the census below. An `--isa` whose role no input has,
or that names a role twice, is refused. No value means "any set". An encoding outside a file's set is no instruction of it. A
project command passes each pinned artifact's record's set to that
artifact's input; `cargo blobray` does so for an input bound as
`ROLE=pin:CHIP/ID`, and an `--isa` for that role naming another string is
refused, naming both.

```console
blobray instruction-sets --input lib=/path/to/lib.a --isa lib=rv32imc
```

`instruction-sets` prints, for each file, the architecture it declares, or
`undeclared, read as` its input's `--isa` string; the declared names the
decoder does not decode; and each encoding of its functions outside its
set, with its place (the offset in its section in an object, the address in
an executable), its function, the encoding and the extensions it needs, or
`undefined` where no extension the decoder decodes defines it.

A file that declares no set and is given none is not refused here: it is
`undeclared, counted`. Its code is read by the base alone, and each encoding
the decoder knows of another extension is counted for the extensions it
needs. The input's census prints the smallest set that reads every counted
encoding, as `--isa` and a pin's record take it; each extension with its
number of encodings and its first sites (member, function, place,
encoding); and each undefined encoding apart. The census draws no
conclusion: an extension a few encodings need, in a function where data may
lie, is the reader's to judge by its count. Every file that declares no set is counted, whatever set
it is read by; a declared file is not. A file its input reads by a given
set prints both, `undeclared, read as <isa>` with its encodings outside the
set and the input's census, which repeats what a pin's record cites; where
the given set is wider than the census's smallest, one line names the
given names no encoding needs. A Zcmt table jump read by the base alone
is no instruction the decoder names: the census counts it as undefined. The JSON document
(`{"analysis_resources":{...},"inputs":[...],"sets":[...]}`) gives the same:
`declared` null for a file that declares none, `read` either the set's
encodings outside it or `census`, and each input's `census` or null.
