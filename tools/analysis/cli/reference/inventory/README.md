# Inventory

Inventory captured executables, in process.

[Choose a task](../../README.md#choose-a-task) · [All command references](../../README.md#reference-navigation).

## Inventory

`oer_tools_analysis_blobray_application::captured::inventory(executable, memory, control)` reads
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
record and reserves working memory for what it keeps; exhausting either fails
the call rather than truncating the inventory.

### Symbols and strings

Two read-only commands present the inventory without extracting members or
running external tools on captured objects:

```console
blobray symbols --input librftest=/path/to/librftest.a --match 'rx_*_gain'
blobray strings --input librftest=/path/to/librftest.a --object phy_test.o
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
