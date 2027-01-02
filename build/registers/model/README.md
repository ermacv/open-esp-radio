# Register model library

## Block types and the chip root

`chip_model::ChipModel::load(root, evidence)` reads a chip as one root file
and the block type files it includes; `Chip::load(checkout, chip)` loads
`soc/<vendor>/<soc>/registers/chip.toml` with every evidence catalog of its
`evidence/` directory, and `Chip::policy()` its ownership policy
`policy.toml`. The PAC crate's recipe renders the PAC from them
(`render_into`); `cargo registers generate --chip <chip> --print <dir>`
prints it ([generate](../generate/README.md)).

A **block type** is one hardware block, one TOML file, without an address:
every register has an offset from the block's base. A type is never a
slice of a block by owner or function; who owns which words is policy.
Blocks with a different register set are different types. The **root**
includes the types, places their **instances** at absolute addresses, and
holds the chip's interrupt sources, the analog-I2C space, the devices
behind command ports, the RAM regions and the placement of memory layouts.

### Block type file

```toml
[type]
name = "TIMG"
description = "Timer group: two timers and a watchdog."
space = "mmio"                    # or "byte-registers": 8-bit registers by index
sources = ["IDF_TIMG_REG_H"]

[[interrupt-outputs]]             # named outputs; instances map them to sources
name = "T0"
sources = ["IDF_TIMG_REG_H"]

[review]                          # every register and field, unless overridden
sources = ["IDF_TIMG_REG_H"]
provenance = "imported"
accuracy = "exact"
completeness = "complete"
naming = "vendor"

[review.opaque]                   # registers and fields named `*_OPAQUE`
sources = ["BLOB_TIMG_USE"]       # (naming = "opaque" is implied)
provenance = "observed"
accuracy = "positional"
completeness = "unknown"

[review.entity."INT_RAW.T0"]      # only the keys that differ from the default
accuracy = "bounded"

[[registers]]
name = "INT_RAW"
offset = 0x70                     # from the block's base
width = 32                        # 8, 16 or 32 (mmio, default 32); 8 (analog-i2c)
description = "Raw interrupt status."
reset = { value = 0, mask = 0xffffffff }   # mask: the bits whose reset is known
reserved = { mask = 0xfffffff8, sources = ["IDF_TIMG_REG_H"] }

[[registers.fields]]
name = "T0"
bits = "0"                        # "n" or "high:low"
class = "write-one-to-clear"

[[registers]]
name = "WORD_0080_OPAQUE"         # positional name: offset from the block's base
offset = 0x80

[[registers.fields]]
name = "BITS_0_7_OPAQUE"
bits = "7:0"
class = "plain"

[[registers]]
name = "REGCLK_%s"                # one repeated word: `dim`, `%s` is the index
offset = 0x90
dim = { count = 2, stride = 4 }

[[registers.fields]]
name = "DIV"
bits = "7:0"
class = "plain"
write-range = { min = 1, max = 255 }
values = [{ name = "BYPASS", value = 1, description = "Undivided." }]

[[groups]]                        # a repeated group of registers
name = "T%s"                      # expanded `T0`, `T1`
offset = 0x00
count = 2
stride = 0x24

[[groups.registers]]
name = "CONFIG"
offset = 0x00                     # from the start of the group

[[groups.registers.fields]]
name = "EN"
bits = "31"
class = "plain"

[[groups.registers]]
name = "LOAD"
offset = 0x20

[[groups.registers.fields]]
name = "LOAD"
bits = "0"
class = "write-trigger"

[[registers]]
name = "CMD"
offset = 0xa0

[[registers.fields]]
name = "READ"
bits = "0"
class = "self-clearing"

[[registers.fields]]
name = "ERASE"
bits = "1"
class = "self-clearing"

[[registers.fields]]
name = "BUSY"
bits = "2"
class = "self-clearing"

[[registers.fields]]
name = "WHOLE_CHIP"
bits = "3"
class = "self-clearing"

[[commands]]                      # a command register
register = "CMD"                  # `GROUP.REGISTER` inside a group
commands = ["READ", "ERASE"]
qualifiers = ["WHOLE_CHIP"]
held = ["BUSY"]
sources = ["IDF_TIMG_REG_H"]
```

Hardware pointer and complete value-domain facts belong to the field in its
block type; the ownership policy carries no second encoding, value list or
domain. A domain narrower than an entire field's representable range
remains with the block's code.

```toml
[[registers.fields]]
name = "HEAD"
bits = "19:0"
class = "plain"
pointer = { points-to = "DMA_DESCRIPTOR", placement = "dma-window", encoding = { width = 20, shift = 2 }, sources = ["DMA_HEADER"] }

[[registers.fields]]
name = "PRIORITY"
bits = "23:20"
class = "plain"
value-range = { min = 0, max = 15, sources = ["DMA_HEADER"] }

[[registers.fields]]
name = "ENABLED"
bits = "24"
class = "plain"
values = [
    { name = "DISABLED", value = 0, sources = ["DMA_HEADER"] },
    { name = "ENABLED", value = 1, sources = ["DMA_HEADER"] },
]
write-values-only = true
```

A `pointer` targets a root-included word or array layout (`points-to`) or,
without `points-to`, raw byte storage in its `placement` RAM region. The
region is a row of root `[[ram-regions]]`: `memory` names a place of the
chip's memory facts, whose address and size it takes, or `view`, `base`,
`size` and `sources` state a range the facts do not hold. A layout target
is placed in that region alone. Optional `member-offset` lies inside it.
`encoding.width` equals the field width; `shift` omits aligned low address
bits. Their sum is at most 32. Target alignment and member offset preserve
all omitted low bits. The region fits one fixed high-address prefix, obtained
from its base, and a 32-bit address space. Thus a BLE word index uses width
20 and shift 2 without repeating an SRAM prefix. A full pointer uses width
32 and shift 0. A raw buffer pointer has shift zero and no member offset.

`low-bits = true` identifies an unshifted partial address (width below 32).
Its optional `high-field = "REGISTER.FIELD"` names a field in the same type
supplying the remaining high bits, as with the Wi-Fi RX descriptor window.
The high field is readable and, for a writable pointer, plain. The Wi-Fi TX
queue head instead obtains its prefix from the placement region. Pointer
fields are plain, write-only or read-only and have no numeric domain or write
constraint; a read-only pointer describes an observation, not publication.

`value-range` is an inclusive hardware domain for reads and writes, including
read-only fields. Its bounds fit the field and it has its own sources. Named
encodings use the existing `values`; each value may cite its own sources,
otherwise the field's resolved review supplies them. `write-values-only`
restricts writes to those encodings. Existing `write-range` constraints and
named values must lie inside a declared `value-range`.

Names are unique within a field. Several context-specific names may denote
the same numeric encoding: the first is its read variant, and subsequent
names are associated constants of the same value type. They do not create
ambiguous read variants. `bits()` returns the field image as a number of the
field's width (`oer_portable_values_bounded::bits::U32<W>`), and an open list's
`from_bits` takes that number; `register_bits()` positions the image in its
register.

A memory layout's image (a word or a range) is made inside the PAC only: by
its `ZERO` and field setters, or by the PAC's own read of a register field
that carries it. It has no `from_bits`. Its raw word is read through one trait,
`oer_portable_machine_mmio::LayoutWord::word`, which the root `clippy.toml` bans: tests
are outside the ban and a probe allows it at its site with
its reason; the product reads an image by its fields.

Fields of one meaning share one value list: a type's top-level
`[[dictionaries]]` entry has a `name`, a `description`, a `width`, its
`values` and the `sources` that give its fields that one meaning, and a field
refers to it with `values = { dictionary = "NAME" }` in place of its own
list. Membership is the sources' statement, never equal names or numbers. A
field has its dictionary's width; `values` is either a list or a dictionary,
never both. The dictionary's enum has no `register_bits()`: its fields lie at
several positions.

A definition lives in the narrowest place that holds all its fields. One
type's fields name a dictionary or a flag set of that type (its file's `[[dictionaries]]` and
`[[flags]]`), which lives in the type module's `dictionaries`. Fields of several types name a definition of the
chip: the root's `definitions` names one file of `[[dictionaries]]`
and `[[flags]]`, rendered once in the PAC root's `dictionaries`. A field looks
in its type, then in the chip. A name is defined once: in a type or in the
chip, never both, and a flag set's name and flag name are distinct from every
other name.

A field whose value is any union of named bits holds a flag set: `flags =
"NAME"` names a `[[flags]]` entry of the type or of the chip, which has a `name` for the set,
a `flag` for one member, a `description`, a `width`, its `bits` (each a
`name`, a `bit` below the width and `sources`) and its `sources`. No two flags
share a bit. The field is `plain`, of the set's width, with no values and no
write constraint. Its getter returns the set with every bit as read, including
those no flag names, so a read-modify-write keeps them. The set has `EMPTY`,
`with(flag)`, `union(set)` and `contains(flag)`, and no single-value reader.
Its setter takes the set.

```toml
[[dictionaries]]
name = "RESET"
description = "A modem block reset: the selected block's reset is released or asserted."
width = 1
values = [{ name = "RELEASED", value = 0, sources = ["SRC"] }, { name = "ASSERTED", value = 1, sources = ["SRC"] }]
sources = ["SRC"]

[[registers.fields]]
name = "RST_WIFIMAC"
bits = "9"
class = "plain"
values = { dictionary = "RESET" }
write-values-only = true
```

```toml
# dictionaries.toml, named by the root's `definitions`
[[flags]]
name = "ICG_STATE_MAP"
flag = "ICG_STATE"
description = "The power states in which a clock domain stays ungated."
width = 4
bits = [{ name = "NOGATING_SLEEP", bit = 0, sources = ["SRC"] }, { name = "NOGATING_MODEM", bit = 1, sources = ["SRC"] }]
sources = ["SRC"]

# A type's field:
[[registers.fields]]
name = "CLK_FE_ST_MAP"
bits = "15:12"
class = "plain"
flags = "ICG_STATE_MAP"
```

Each register module exposes `<FIELD>_WIDTH`, `<FIELD>_MAX` and
`<FIELD>_MASK`, as well as `COUNT` for repeated registers. Block geometry
outside register fields is sourced explicitly in the type file:

```toml
[[geometry]]
name = "LINE_BYTES"
value = 64
sources = ["CACHE_HEADER"]
description = "Bytes per cache line."
```

These positive quantities generate constants in the block type's module.
The block's code derives bounds and wrapping moduli from this geometry.

Type-local `[[interrupt-pairs]]` state `status`, `clear` and `sources`.
Both register keys exist and have matching widths and repetition; every
status lane is a lane of the clear word, which may hold more (an event the
caller consumes elsewhere); status reads without side effects and clear
holds only W1C or write-trigger fields. An interrupt snapshot of the policy
takes its clear word from its status register's pair. A status has one clear; several status views may share a clear word.
For example:

```toml
[[interrupt-pairs]]
status = "IRQ_STATUS_0"
clear = "IRQ_CLEAR_0"
sources = ["BT_IRQ_SOURCE"]
```

Loading validates these facts even for a type with no instance or no policy
operation, reporting the type file and field/pair that breaks the rule.

A pointer's `high-field` takes the fixed high bits of its placement
(`base >> width`) and nothing else: it has no `values`, `value-range`,
`write-range` or `write-values-only`, and every pointer naming it agrees on
the prefix. The PAC sets it only to that prefix.

A field whose bits hold the word of a byte layout's range names the range
in `carries`:

```toml
[[registers.fields]]
name = "DATA"
bits = "23:0"
class = "write-only"
carries = ["PHY_FREQUENCY_MEMORY_RECORD.CAP_AND_SDM", "PHY_FREQUENCY_I2C_COMMAND.COMMAND"]
```

Each entry is `LAYOUT.RANGE`, a range of a root-included layout, or, for a
field of a unit's type, of a layout of the unit. The
range's value lies in the field with its bit 0 at the field's lowest bit.
Loading refuses an entry that names no range, one named twice, a range
with a field at or above the field's width, and a key on a field that is
not `plain`, `write-only` or `read-only`, or is a pointer or an indexed
field. The key states what the field holds; it does not narrow the field's
own setter or getter.

A field that is a window of a wider quantity, whose other bits the
hardware does not take (a comparison over bits 35:10 of a TSF, the high
word of a 52-bit counter), says so in `window`, as its encoding: the
quantity's unsigned integer type (`quantity`: `u16`, `u32` or `u64`), the
bit of it at the field's bit 0 (`from`, 0 by default) and the sources that
state the hardware's width.

```toml
[[registers.fields]]
name = "TSF_BITS_35_10"
bits = "25:0"
class = "plain"
window = { quantity = "u64", from = 10, sources = ["SRC"] }
```

The field gets `set_<field>_window(quantity)`, which takes the quantity
whole and writes its bits `from..from + width`: no site shifts, casts or
drops bytes on the way. Loading refuses a window that is the whole
quantity, reaches past it or is signed, and a window on a field with
values, a range, a pointer, a family or flags, or that is not written. A
cut the vendor's code makes and the hardware does not ask for is not a
window: it is the policy's (`vendor-narrowings`).

A field whose reads a record showed to give one value, whatever was written, says so in `reads`, beside
its class: the class says what code may do with the field, `reads` what the chip answers.

```toml
[[registers.fields]]
name = "BIT_9_OPAQUE"
bits = "9"
class = "plain"
reads = { value = 0, sources = ["SRC"] }
```

It changes nothing in the PAC. The tests' journal takes it, by the table below. Loading refuses it on a
field whose class has no read, and a value wider than the field.

**The table of the tests' journal** (`words`): one row a word of each block, with the bits that no write
reaches, those that start something and hold nothing, and the value at the reset in the bits whose value the
facts give. The recipe of the chip's test models renders the chip's; `ip/espressif/testing/words` renders
each unit's, for the tests of the unit, of its model and of its driver. No PAC and no unit's crate has any of
it. A memory in a test
begins from its row (`portable/machine/model`), and a read of a hardware's bit that has no value there fails
until the block's model gives it.

Every field has one `class` from a closed set. The class fixes the admitted access and replay behavior; there is no
separate access key. `read-observed` records a limited CPU access contract,
without claiming hardware read-only behavior or arbitrary writable storage.

| `class` | Header classes | What the renderer can generate |
| --- | --- | --- |
| `plain` | `R/W` | getter, setter and read-modify-write |
| `read-only` | `RO`, `R`, `HRO`, `RO/SS` | getter only |
| `read-observed` | observed reads; other write effects unqualified | getter only; no replay; no write |
| `write-only` | `WO` | setter in a write from zero; no getter |
| `write-trigger` | `WT` | `trigger_<register>_<field>` (a wider one with its value); zero in every other write; no getter |
| `write-one-to-clear` | `WTC`, `W1C` | in a register of only such fields: a sample token and its acknowledgement; otherwise getter only |
| `set-only` | `W1S`, `WTS`, `WS`, `R/W1` | getter only |
| `self-clearing` | `R/W/SC`, `R/W/WTC` | getter only, unless a `[[commands]]` or `[[doorbells]]` entry names it |
| `hardware-written` | `R/W/SS`, `R/W/SS/SC`, ... | getter only, unless it is a data port's field |
| `read-clears` | `R_SS_RC`, "cleared by a read" | nothing: its register has no API |
| `debug-only` | "Do not use it in applications" | getter only; never written |
| `unknown` | none: no source states the access | nothing: neither a read nor a write |

Register-level constructs live in the type file:

- `[[commands]]`: `commands` are one-bit `self-clearing` fields software
  starts; `qualifiers` are one-bit `self-clearing` fields a start writes by
  its argument; `held` names every other one-bit `self-clearing` field of
  the register. Together they are the register's exclusive group: a start
  refuses, writing nothing, while any of them reads one. A command register
  has no `write-trigger`, `read-clears` or `unknown` field and no port or
  read side effect;
- `[[doorbells]]` (`register`, `field`, `sources`): a one-bit
  `self-clearing` field outside a command register that software sets to
  request one hardware action and the hardware clears when it accepts it.
  Its register's other fields are `plain`, `read-only` or `write-trigger`,
  and it is no FIFO, data port or word a read changes. A read-modify-write
  of the register writes the doorbell back as read, as the vendor's own
  read-modify-writes do (the source says so); the PAC sets it only by its
  trigger;
- `fifo = { sources }`: a FIFO port, popped and pushed only; one field, no
  `dim`, neither `write-one-to-clear` nor `unknown`;
- `data-port = { sources }`: a command port's data word, read and stored
  whole; one `plain` or `hardware-written` field;
- `read-side-effect = { sources }`: a read changes the hardware; no API;
- `reset = { value, mask }` and `reserved = { mask, sources }`: reserved
  bits are never fields and every write keeps them;
- analog-I2C types only: `read-safe = { epoch, comparison-mask, sources }`
  and `[[registers.views]]` (`name`, `field`, `bits`, `sources`, a strict
  subrange of one field). Read-safe qualification needs readable fields,
  and its comparison mask covers only readable field bits; without a mask
  it qualifies all declared fields. `write-only` and `write-trigger` have
  no readable value, and neither has `unknown`. FIFO, read-side-effect and
  read-clears registers never qualify, even when the comparison mask
  excludes the affected bits.

A whole-word fixed image is a transaction, so it stays in the PAC policy
(`fixed-register-images`, `whole-word = true`).

`dim` repeats a single word (`count` at least 1, `stride` a multiple of
the register's bytes, the name holds one `%s`). `[[groups]]` repeat a set
of registers, which take their offsets from the group's start; the group
name holds one `%s`, `count` is at least 2, `stride` covers every register
of the group, and a group holds no group. The group's offset and stride
preserve every member's natural alignment, including members with `dim`.
No two words of a type overlap:
registers, `dim` elements and group elements alike, and no register or
other group lies inside a group's span, from its first element's start to
its last element's end. An analog byte's index is below 256. Repeated spans
are checked before expansion. The loader bounds materialization for all
included types combined, and separately for the chip's expanded instances
and root relations, to 65,536 records and 64 MiB of owned expansion
text (including source-string slots); excessive expansion returns a typed
error before creating those records.

Review is by exception. `[review]` is the default record of every register
and field, `[review.opaque]` of every one whose name ends in `_OPAQUE`
(with `naming = "opaque"`). A `[review.entity."KEY"]` with `KEY` one of
`REGISTER`, `REGISTER.FIELD`, `GROUP.REGISTER` or `GROUP.REGISTER.FIELD`
(the template names, `%s` included) overrides the keys it states, and only
keys that differ. Every explicitly supplied source list is validated even
when overridden or unused. After the merge every register and field has
sources, non-hint provenance, accuracy, completeness and naming; a hint
cannot supply reviewed coverage. The naming rules of
[Name origin](#name-origin) apply, with a positional name's offset taken
from the block's base (a group register at the group's first element; a
`dim` register inserts `_%s`), and `BYTE_<index>_OPAQUE` for an analog
register. The first group member's combined offset must fit `u32`, the
positional naming domain. An observation of one instance is a source of
that instance in the root, not a second review.

### Chip root file

```toml
chip = "esp32s31"
interrupt-sources = { count = 169, sources = ["IDF_INTERRUPTS_H"] }
types = ["types/uart.toml", "types/bbpll.toml"]   # relative to the root
units = ["ip/espressif/timg"]     # relative to the checkout
layouts = ["layouts/rx-descriptor.toml"]
# or `instance-files = ["instances/modem.toml"]`, each a list of `[[instances]]`

[[instances]]
name = "TIMG0"
type = "TIMG"
base = 0x20580000
extent = { size = 0x100 }        # covered by the instance's sources
sources = ["IDF_REG_BASE_H"]

[[instances]]
name = "BT_CORE"
type = "BT_CORE"
base = 0x20101000
extent = { size = 0x800, partial = true, sources = ["BLOB_BT_WORDS"] }
sources = ["BLOB_BT_WORDS"]

[[interrupts]]
name = "TG0_T0"
source = 25
instance = "TIMG0"
output = "T0"                     # required when the type names outputs
sources = ["IDF_INTERRUPTS_H"]

[analog-i2c]
read-select-shift = 2             # where a read's word has the first slave's bit

[[analog-i2c.instances]]
name = "BBPLL"
type = "BBPLL"                    # a type with space = "byte-registers"
code = 0x66
sources = ["IDF_REGI2C_BBPLL_H"]

[[analog-i2c.instances.routes]]
profile = "phy"
request-code = 0x66
host = 0
slave-bit = 5                     # the block's bit among the slaves; none for no bit
read-mask-bits = 32
sources = ["IDF_REGI2C_CTRL"]

[[ram-regions]]
name = "dma-window"
memory = "internal-sram"

[[ram-regions]]
name = "beacon-dma"
view = { bus = "WIFI_MAC" }
base = 0x00000000
size = 0x1000
sources = ["WIFI_BEACON"]

[[layout-placements]]
layout = "RX_DESCRIPTOR"
regions = ["dma-window"]
```

A RAM region is unique by name, nonempty and inside 32 bits. A `memory`
row has no sources of its own: its place's bounds and sources are the
facts' (`soc/<vendor>/<soc>/facts/`), and the place's kind must be `dma`. The
`dma-window` row is always such a row, so the DMA window has one source,
the facts. A stated row names its address view: `cpu`, or `{ bus =
"<INSTANCE>" }` for an address a bus master sees, which names an instance
and is left out of the CPU overlap check.

An instance has no per-instance patch: TIMG0 and TIMG1 are two instances of
one type. Every word of its type lies inside its extent, and no two MMIO
instances or CPU-view RAM regions overlap. A `partial` extent is the part of a block
the sources show, with its own sources; a block known only from vendor
binaries is a descriptive type with such an extent. `interrupt-sources`
is required: its sourced `count` declares the complete source range
`0..count` (at most 65536 sources). Each number occurs exactly once in
`[[interrupts]]` or `[[unbound-interrupts]]`; names are unique across both
lists. A bound source names an existing instance and, when its type names
outputs, one of them; several sources may lead to one output. The type of an instance
that raises several names its outputs. An unbound
entry has `source`, `name`, a nonblank `reason`, and `sources`. Missing,
out-of-range, repeated or simultaneously bound/unbound sources fail loading.
The root example is an excerpt: the other S31 sources must also be listed.
Analog-I2C instances are addressed by their block code, not by a CPU
address, and keep their request routes. Memory layout files keep their
own format without a file-level `placement`; the root may place a layout
in RAM regions, which an address field's `placement` also names. Omitting
`[[layout-placements]]` for an included layout leaves it unplaced: it can
still describe bytes or words, but is not a DMA target. A `points-to`
target must be a word layout or word array placed in `dma-window` only.
After root placement, the loader checks pointer targets, equal array and
element placements, and `same-geometry-as` (including equal placement).

A field's `values` name its codes. They are an enum, as a register's field
has, in the module of the layout and of its word or range
(`layouts::wifi_rx_control_prefix::bb_format::BbFormat`), and are never
constants of a number: the accessors are those of
[a register's field](#field-accessors), the `with_` builder in place of `set_`.

A layout's `carrier` says what its fields lie in: `memory` (the default), a
structure in RAM whose format the hardware defines, or `cpu-number`, a
number the CPU computes and packs into named parts, such as the RFPLL code
the ROM's arithmetic splits into four analog-register payloads. A
`cpu-number` layout is one range of owned bytes whose fields the CPU alone
writes, with no placement, phases, pointer, values or `same-geometry-as`;
no other layout names it and the root places it in no region: loading
refuses the mark on anything the hardware reads or writes. The PAC renders
it as one structure of its parts, each a bounded number of its field's
width, and one function, `split`, from the number to the parts. The number
is taken whole: bits outside every part are not stored, and the layout's
description says so with its `SOURCE:`. It has no image, no setter and no
word.

The instances stand in the root, or in the files that `instance-files` names, one file a bus; a root that
names files has none of its own, and a row that is refused is told with its file.

Loading expands every instance: each register element and field gets an
absolute address (an `AnalogAddress` in the analog space) and the identity
`INSTANCE.REGISTER.FIELD`, with `%s` replaced by the `dim` or group index
(`TIMG0.T1.CONFIG.EN`). Every `sources` entry of the chip must be a record of
its evidence catalogs or of a unit the root names, a unit's one of its own
([shape](../shape/README.md#a-units-directory)). A record has one place: an ID
that a catalog and a unit both hold is refused, and so is one that two units
hold with two texts. Every check here runs on load and fails with a typed
`chip_model::Error` that names the file and the entity.

A type lies in one of two places. A block of the chip's own, and one that
has no facts of its own yet, is a file of `types`. A **unit** is a directory
`ip/<vendor>/<unit>` of `units`, whose facts name no chip
([shape](../shape/README.md#a-units-directory)): its type is one of the
model's, its sources are its own, and its registers and divisions are
rendered by its own crate. Its instances are the root's, as any other's, and
loading refuses one that

- leaves a clock, a reset or an interrupt output the unit asks for unbound,
  binds one twice or binds a role the unit does not name;
- has a mux before no clock of the unit: a mux has the name of the clock it stands before, or
  `<clock>-<source>` where several select that clock's source (`wifi-osc-slow`, `wifi-32k`);
- has a field that gates, resets or selects another block's input;
- is hart-local where the unit is not, or is not where the unit is.

A unit of which each hart has its own block says `hart-local = true`. Its instance then is hart-local
too, and binds each role once for each hart, by the role's name with the hart's number behind it (the
unit asks for `core`, the instance binds `core0` and `core1`). A `shared` division of it takes its
hart's proof with each store, and its only stores are the unit's `[[images]]`: whole bytes of an array
that it holds, one method an image.

### The tree of the peripherals

A root that names its `[[buses]]` states the whole tree: what each peripheral of the chip hangs from,
with our code for it or without.

```toml
[[buses]]
name = "HP_PERI1"
ranges = [{ from = 0x20380000, to = 0x2039e000 }]   # `to` is the first address behind it
sources = [..]

[[power-domains]]
name = "HP_CNNT"
off-in-sleep = "PMU.HP_SLEEP_DIG_POWER.HP_SLEEP_PD_HP_CNNT_PD_EN"   # where it can go off
after = ["TOP"]                                     # goes off only behind these
sources = [..]

[[instances]]
name = "PULSE"
type = { unread = "no code touches it" }            # in the place of a type's name
base = 0x2038f000
extent = { size = 0x1000 }
sources = [..]
clocks = [{ role = "bus", field = "..", feed = "APB", sources = [..] }]
resets = { none = [..] }                            # these sources show that there is none
power-domains = { unknown = "what was searched" }   # no source says it
```

- **An instance is of a type or unread.** Of an unread one the PAC has nothing and no policy claims a
  word; its interrupts name no output. Once its registers are read, the type's name takes the place of the reason.
- **`clocks`, `resets` and `power-domains` are rows, or why there is none**: an empty list is refused, for it
  would not tell "has none" from "was not looked at". A clock in `ungated` is a row too.
- **A clock says what feeds it**: a mux before it does, or its `feed`, a clock source or
  `{ unknown = ".." }`; never both.
- **The bus is not said but follows**: an instance lies whole in one range of one bus. Ranges do not overlap,
  and the order of the power domains has no ring.

Two lists of the root go with it:

```toml
[[dma-requests]]
controller = "DMA2D"
number = 2
direction = "in"                # only where the number means another thing in the other way
instance = "PPA"
part = "blend"                  # only where more than one of the instance asks
sources = [..]

[[sleep-maps]]
name = "BUS"
fields = ["PMU.HP_SLEEP_ICG_HP_APB.HP_SLEEP_DIG_ICG_APB_EN"]   # its lowest bits first
sources = [..]
gates = [{ bit = 0, name = "PWM0", of = ["MCPWM0"] }]          # every bit from 0 on
```

A number of a controller stands for one thing in one way. A map has a row for each bit from 0 to its last, whose `of`
is instances, `none` or `unknown`. A number that may be another says so in `doubt`; two rows of one bit stand only where
both do.

A root without buses has no row of this kind. `cargo registers tree --chip <chip>` prints the tree, `--by clock`,
`power`, `reset` or `sleep` too, and `--of <instance>` all of one with its sources; its last line counts what is not told.

### Fixed clocks, resets and selectors

An MMIO instance's `clocks`, `resets` and `powers` are lists of `{ role, field,
sources }`; `muxes` adds `inputs = { encoding = "CLOCK_SOURCE" }`.
`field` is an absolute expanded `INSTANCE.REGISTER.FIELD` identity,
including concrete `dim` and group indices. The referenced instance must
be a different MMIO instance of the root; links to the instance's own block
are rejected. Gates require one `plain` bit; resets require one bit of
class `plain`, `write-only` or `write-trigger` (a reset pulse); a mux
requires a `plain` field. A field has one control kind across all instance
links and gate groups: clock gate, reset or mux. Roles are nonempty segments of ASCII
lowercase letters and digits separated by single hyphens, unique within each
list; leading, trailing and consecutive hyphens are rejected. Several roles
of one instance still count as one user. Input keys are canonical unsigned
decimal numbers within the field's width; every value names a declared
`[[clock-sources]]` entry.
A clock's row may say `registers = { from = 0x1000, sources = [..] }`: the instance's registers, from the
byte offset `from` on or all of them, stand behind this gate, so that a store with the gate shut is lost or a
load is not answered. Its sources show that, a board's record or the vendor's own name of the gate as
the bus clock; a role's name does not. One gate alone of an instance says it, and an instance without it
says nothing of its registers behind a shut gate. A part with a word there is given out
shut (`oer_portable_machine_mmio::Shut`): it has no access without the proof that the gate is open, a value for which
the gate's owner says that it is the proof of this instance (`StandsOn` of the role's type, `<unit>::clocks::<Role>`). A block that goes through states by value says so of the proof (`StandsByStates`).
`ownership::gates` names the role's type by the instance, for the gate's owner, who knows no unit.
A clock that a unit asks for and no bit of the chip shuts is a row of the instance's `ungated`, `{ role = "slow", sources = [..] }`: it
has no `field` and no proof, and a mux may stand before it. A clock has a gate or has none, never both.
A power's row says the same of what it feeds, in the same words: its `field` takes the power off as one, and its source
is a board's record of what an access does behind it. A part behind both a clock and a power is shut by both, a pair
of their roles' types (`Shut<Part, (clocks::Block, powers::Memories)>`): a value that shows the clock alone does not
open it, for the switches' owner says of which pair a value is the proof. One power at most of an instance says it.
What a board showed the registers to stand on, where no source names one bit of it, is a row of `conditions`:
`{ role = "published", before = 0x1000, sources = [..] }`, a name with no `field`, of the registers before the byte offset
`before` or of all. It is no control: nothing is switched by it, and the test journal does not judge it. A part with a word
there is shut by the type of its role (`<unit>::conditions::<Role>`) as by a clock's, and whoever sets the condition up says
which value is its proof.
The part of an interrupt's handler is given out open: its line is open only while the block's owner holds the proof.
A reset's row may say `registers = { sources = [..] }`: the
line, held, puts the instance's registers at their reset values, all of them but those that state
`stands-through-reset` ([block types](../shape/README.md)). Where several lines of an instance say it, no source
says that one alone does it, and they erase it together. The test journal has both ([the register journal](../../../portable/machine/model/README.md)).
The input map is nonempty and identical for all users of one selector;
unlisted encodings remain unknown.

Every field used by at least two distinct instances requires one named
`[[shared-controls]]` entry with `field`, `instances` and `sources`.
The name and field are unique; `instances` lists exactly its users, each
once, at least two. Each user keeps its own role and sourced field link.
Grouping fields in one vendor word does not make them shared controls:
sharing concerns the same field, not adjacent bits or policy dependencies.

`[[gate-groups]]` names a vendor's fixed group of distinct one-bit `plain`
fields, with `fields` and `sources`. It has no consumers or ordering;
group membership does not count as another instance using a field. A group
may include a linked clock gate or a gate without instance links, but never
a field linked as a reset or mux.

**A row that is wrong or missing fails.** What a field is, its own type says by its
dictionary: `CLOCK_GATE` or `RESET`. A clock's row does not name a reset, nor a reset's
row a gate; and a linked `plain` gate or reset names its values. Every
one-bit field of the two dictionaries is linked to an instance, lies in a group, is a clock source's
`gate`, or stands in `[[unbound-controls]]` with its `field`, a nonblank `reason` and `sources`, in
one of the four alone. What this does not see is two rows of one kind exchanged: that takes a
second source, as `cargo vendor-check check interrupts` is for the interrupts' numbers.
`[[clock-sources]]` has a unique `name`, `sources`, optional positive
`frequency-hz` of thirty-two bits, and optional `parent` naming another clock source. Parent
cycles and unknown parents are errors; unknown frequencies stay absent. A frequency is the chip's:
a PLL that a program sets to a rate names its parent alone.

A source that a field selects has a `selector = { field = "..", inputs = { 0 = "XTAL" } }` in the place of its parent;
each input is a source that does not come of it.

A source that one bit opens names it by `gate`, a clock gate as an instance's is: a gate is an
instance's, a group's or a source's, one alone. A source that divides its parent names by `divider`
the `plain` field that holds the divisor less one. Where the parent's frequency, the source's and
the divider's reset value are known they must agree, so a wrong parent, frequency or field is an
error. What a source needs beside one bit (a PLL's power, its ties) is an operation of the block
that holds it and no fact here.

Each known frequency is rendered as a constant of the module `clock_sources`, a `Hertz` of the
source's name.
Names of shared controls, gate groups and clock sources are `UPPER_SNAKE`.
All new source lists obey the same evidence-catalog checks as type sources.
Controls, mux inputs, shared-control users, gate-group fields and clock
sources share the chip expansion budget. Copied identities, roles, input
names and source-string slots count toward its text limit. Budget checks
precede relation expansion; parent-chain validation visits each clock once.

There are no instance `parents`: a reset that holds several blocks is not stated by the root. Where a
source establishes such a reset, the owner of its word says so (`CRYPTO_CTRL0`'s three, in
`soc/espressif/esp32s31/ip/hp-sys-clkrst/block/src/crypto.rs`).
Known common controls use explicit field links and shared controls.
Reference counts, module dependency sets, enable/reset order, writers,
retention and fixed write sequences belong to the block's code or to the PAC's policy. In-block
register-clock fields and interrupt status/acknowledgement banks belong to
the block type.

These are S31 root excerpts. Included types, other sources and modem
instance placements are omitted. Evidence IDs below denote entries for
ESP-IDF `4d80c1b29aeabc8e735ffc6e1be9bb23e95d1d5d`:

| Evidence ID | Source under `components/` |
| --- | --- |
| `IDF_REG_BASE_H` | `soc/esp32s31/register/soc/reg_base.h:8-144` |
| `IDF_TIMG_LL` | `esp_hal_timg/esp32s31/include/hal/timg_ll.h:35-68` |
| `IDF_TIMER_LL` | `esp_hal_timg/esp32s31/include/hal/timer_ll.h:100-158` |
| `IDF_MWDT_LL` | `esp_hal_timg/esp32s31/include/hal/mwdt_ll.h:273-297` |
| `IDF_USB_LL` | `esp_hal_usb/esp32s31/include/hal/usb_serial_jtag_ll.h:337-350` |
| `IDF_MODEM_IMPL` | `esp_hw_support/modem/port/esp32s31/modem_clock_impl.c:17,19,178-181` |
| `IDF_MODEM_SYSCON_LL` | `hal/esp32s31/include/hal/modem_syscon_ll.h:401-412` |
| `IDF_MODEM_CLOCK_HAL` | `hal/esp32s31/modem_clock_hal.c:18-20,203-212,242-251,281-290` |
| `IDF_INTERRUPTS_H` | `soc/esp32s31/include/soc/interrupts.h:19-188` |

```toml
[[instances]]
name = "TIMG0"
type = "TIMG"
base = 0x20580000
extent = { size = 0x100 }
sources = ["IDF_REG_BASE_H"]
clocks = [
  { role = "bus", field = "HP_SYS_CLKRST.TIMERGRP0_CTRL0.REG_TIMERGRP0_APB_CLK_EN", sources = ["IDF_TIMG_LL"] },
  { role = "t0", field = "HP_SYS_CLKRST.TIMERGRP0_CTRL0.REG_TIMERGRP0_T0_CLK_EN", sources = ["IDF_TIMER_LL"] },
  { role = "t1", field = "HP_SYS_CLKRST.TIMERGRP0_CTRL0.REG_TIMERGRP0_T1_CLK_EN", sources = ["IDF_TIMER_LL"] },
  { role = "wdt", field = "HP_SYS_CLKRST.TIMERGRP0_CTRL0.REG_TIMERGRP0_WDT_CLK_EN", sources = ["IDF_MWDT_LL"] },
]
resets = [
  { role = "group", field = "HP_SYS_CLKRST.TIMERGRP0_CTRL0.REG_TIMERGRP0_RST_EN", sources = ["IDF_TIMG_LL"] },
]
muxes = [
  { role = "t0", field = "HP_SYS_CLKRST.TIMERGRP0_CTRL0.REG_TIMERGRP0_T0_SRC_SEL", inputs = { 0 = "XTAL", 1 = "RC_FAST", 2 = "REF_F80M" }, sources = ["IDF_TIMER_LL"] },
  { role = "t1", field = "HP_SYS_CLKRST.TIMERGRP0_CTRL0.REG_TIMERGRP0_T1_SRC_SEL", inputs = { 0 = "XTAL", 1 = "RC_FAST", 2 = "REF_F80M" }, sources = ["IDF_TIMER_LL"] },
]

[[instances]]
name = "USB_DEVICE"
type = "USB_SERIAL_JTAG"
base = 0x20391000
extent = { size = 0x84 }
sources = ["IDF_REG_BASE_H"]
clocks = [
  { role = "bus", field = "HP_SYS_CLKRST.USB_DEVICE_CTRL0.REG_USB_DEVICE_APB_CLK_EN", sources = ["IDF_USB_LL"] },
  { role = "phy", field = "CNNT_SYS.SYS_HP_USB_DEVICE_CTRL.SYS_USB_DEVICE_48M_CLK_EN", sources = ["IDF_USB_LL"] },
]
resets = [
  { role = "block", field = "CNNT_SYS.SYS_HP_USB_DEVICE_CTRL.SYS_USB_DEVICE_RST_EN", sources = ["IDF_USB_LL"] },
]

# Excerpts of modem instances: their sourced placements are separate facts.
[[instances]]
name = "BT_BB"
type = "BT_BB"
clocks = [{ role = "baseband", field = "MODEM_SYSCON.CLK_CONF1.CLK_BTBB_EN", sources = ["IDF_MODEM_IMPL"] }]

[[instances]]
name = "IEEE802154"
type = "IEEE802154"
clocks = [{ role = "baseband", field = "MODEM_SYSCON.CLK_CONF1.CLK_BTBB_EN", sources = ["IDF_MODEM_IMPL"] }]

[[shared-controls]]
name = "BT_I154_COMMON_BB"
field = "MODEM_SYSCON.CLK_CONF1.CLK_BTBB_EN"
instances = ["BT_BB", "IEEE802154"]
sources = ["IDF_MODEM_IMPL"]

[[instances]]
name = "MODEM_PWR"
type = "MODEM_PWR"
muxes = [{ role = "32k", field = "MODEM_LPCON.MODEM_32K_CLK_CONF.CLK_MODEM_32K_SEL", inputs = { 0 = "XTAL32K", 1 = "RC32K", 2 = "EXT32K" }, sources = ["IDF_MODEM_CLOCK_HAL"] }]

[[instances]]
name = "COEX"
type = "COEX"
muxes = [{ role = "32k", field = "MODEM_LPCON.MODEM_32K_CLK_CONF.CLK_MODEM_32K_SEL", inputs = { 0 = "XTAL32K", 1 = "RC32K", 2 = "EXT32K" }, sources = ["IDF_MODEM_CLOCK_HAL"] }]

[[shared-controls]]
name = "MODEM_32K"
field = "MODEM_LPCON.MODEM_32K_CLK_CONF.CLK_MODEM_32K_SEL"
instances = ["COEX", "MODEM_PWR"]  # MODEM_PWR has LP-timer and Wi-Fi-power outputs
sources = ["IDF_MODEM_CLOCK_HAL"]

[[gate-groups]]
name = "WIFI_BB"
fields = [
  "MODEM_SYSCON.CLK_CONF1.CLK_WIFIBB_22M_EN",
  "MODEM_SYSCON.CLK_CONF1.CLK_WIFIBB_40M_EN",
  "MODEM_SYSCON.CLK_CONF1.CLK_WIFIBB_80M_EN",
  "MODEM_SYSCON.CLK_CONF1.CLK_WIFIBB_40X_EN",
  "MODEM_SYSCON.CLK_CONF1.CLK_WIFIBB_80X_EN",
  "MODEM_SYSCON.CLK_CONF1.CLK_WIFIBB_40X1_EN",
  "MODEM_SYSCON.CLK_CONF1.CLK_WIFIBB_160X1_EN",
]
sources = ["IDF_MODEM_SYSCON_LL"]

[[clock-sources]]
name = "XTAL"
sources = ["IDF_TIMER_LL"]
[[clock-sources]]
name = "RC_FAST"
sources = ["IDF_TIMER_LL"]
[[clock-sources]]
name = "REF_F80M"
sources = ["IDF_TIMER_LL"]
[[clock-sources]]
name = "XTAL32K"
sources = ["IDF_MODEM_CLOCK_HAL"]
[[clock-sources]]
name = "RC32K"
sources = ["IDF_MODEM_CLOCK_HAL"]
[[clock-sources]]
name = "EXT32K"
sources = ["IDF_MODEM_CLOCK_HAL"]

[[interrupts]]
source = 124
name = "MODEM_BT_MAC"
instance = "BT_MAC"
output = "PRIMARY"
sources = ["IDF_INTERRUPTS_H"]
[[interrupts]]
source = 133
name = "MODEM_BT_MAC_INT1"
instance = "BT_MAC"
output = "NRT"
sources = ["IDF_INTERRUPTS_H"]

[[unbound-interrupts]]
source = 95
name = "MSPI_FLASH"
reason = "Raising instance is unresolved between SPI0 and SPI1."
sources = ["IDF_INTERRUPTS_H"]
```

The BT_MAC type declares `PRIMARY` and `NRT`; both sources bind to that
single instance. Shared acknowledgement banks are type facts. The 32 kHz
selector is shared by two instances, even though MODEM_PWR uses it for two
outputs. Unknown-owner sources remain explicitly unbound with a reason.

`ChipModel::controls()` returns each link's instance, kind, role, sources,
resolved absolute field identity, absolute register address and bit range,
and numeric mux inputs. `gate_groups()` returns resolved fields and sources;
`shared_controls()`, `clock_sources()`, `interrupt_sources()` and
`unbound_interrupts()` retain their checked root facts.

### Ownership policy

`chip_policy::ChipPolicy::load(path, model)` reads the ownership
policy over a loaded `ChipModel`.

The policy holds ownership and the transactions the PAC renders only. A **part** is the words
of one MMIO instance one owner holds; a **partition** is one owner, a
generated owner type holding parts of any number of instances, with no
limit on the parts of one instance. Every word (an expanded element: a
register, a `dim` element or a group element) of every MMIO instance is
held by exactly one part or is explicitly unclaimed: nothing claims "the
rest" of an instance or of the chip. Analog-I2C instances are reached
through their I2C master's words and are not partitioned.

```toml
chip = "esp32s31"                 # the root's chip

[[partitions]]
name = "Ieee802154Peripherals"    # owner type, UpperCamelCase
member = "ieee802154"             # its member in the generated root
description = "The IEEE 802.15.4 MAC and its event channels."

[[partitions.parts]]
name = "Task"                     # UpperCamelCase, unique in the partition
instance = "IEEE802154"
registers = ["CONFIG", "ED_CONFIG", "RX_STATUS", "TX_STATUS"]

[[partitions.parts]]
name = "Irq"
instance = "IEEE802154"
registers = ["EVENT_STATUS", "EVENT_CLEAR"]
observes = ["RX_STATUS", "TX_STATUS", "ED_CONFIG"]
isr-side = true
description = "The handler samples and acknowledges events and reads the RX and TX status."
sources = ["IDF_IEEE802154_LL"]

[[partitions.parts]]
name = "Etm"
instance = "MODEM_ETM"
registers = ["CHANNEL_ENABLE"]
elements = [{ register = "CH%s_EVENT", first = 0, count = 2 }]
triggers = [{ register = "CHANNEL_ENABLE_SET", fields = ["CH0", "CH1"] }]
description = "Event channels zero and one."
sources = ["IDF_IEEE802154_ETM"]

[[partitions]]
name = "SystemTimerPeripherals"
member = "system_timer"
description = "The system timer."

[[partitions.parts]]
name = "Counter"
instance = "SYSTIMER"
registers = ["UNIT0_VALUE_HI", "UNIT0_VALUE_LO", "UNIT0_OP"]
shared = true
description = "The counter latch every context reads."
sources = ["IDF_SYSTIMER"]

[[unclaimed]]
instances = ["UART1", "UART2"]    # whole instances
reason = "No driver uses them."

[[unclaimed]]
instance = "MODEM_ETM"            # or words of one instance
registers = ["CH3_EVENT"]
triggers = [{ register = "CHANNEL_ENABLE_SET", fields = ["CH3"] }]
reason = "Event channel three is unused."

[[fixed-register-images]]
name = "enable_ieee802154_etm_channel0"
register = "MODEM_ETM.CHANNEL_ENABLE_SET"
value = 0x00000001
whole-word = true
sources = ["IDF_IEEE802154_ETM"]
```

Each rendered fixed-register image also exposes `<NAME>_IMAGE: u32` in
the block type's module, with its sources. The generated method uses that
constant for its fixed payload; the block's code can use the same image without
reconstructing its lanes. Preserved bits remain outside the fixed payload.

A part selects words of its `instance` by `registers` (element names
below the instance, `STATUS`, `REGCLK_1`, `T1.CONFIG`, or a template key
holding `%s`, `CH%s_EVENT`, which selects every element), `elements`
(`count` elements of one template from index `first`) and `triggers`. Only
a word whose fields are all one-bit `write-trigger` fields is split by
field (`triggers`): each of its fields is then held by exactly one part or
unclaimed. Field-level ownership of any other word does not exist. An
`[[unclaimed]]` entry takes either `instances` (whole instances, which no
part names) or `instance` with the same selectors, and a nonblank
`reason`.

A part on a unit's instance names the unit's `division` and nothing else:
the words, the triggers and the interrupt are the unit's facts'.

```toml
[[partitions.parts]]
name = "Timg0Timer0"
instance = "TIMG0"
division = "Timer0"
```

Two parts take no division of one instance twice. A division no part names is
held by nobody, and needs no `[[unclaimed]]` entry; no other row of the policy
names a unit's word. The PAC claims the words of the divisions that have an
owner, divides them with the unit's own function, and implements the unit's
`Outputs` for each instance. An instance of a unit that holds addresses
has the chip's `DmaWindow` for its memory (`Addresses`), and the module `layouts`
publishes the unit's: a type that names the memory as an alias over that window,
the others as they are.

A part's flags:

| Flag | Meaning | Rule |
| --- | --- | --- |
| `observes` | registers of the instance it reads | each reads without a side effect and is held by another part |
| `isr-side` | an interrupt handler owns it: the older form of a bank, whose words now divide by kind of access (`shared`, below); IEEE 802.15.4's part has it | not `shared`; names its `interrupt` |
| `interrupt` | the root's interrupt sources the part serves: a name, or a list of names when one bank of the part acknowledges several sources | each bound to the part's instance, listed once; one part per source; the part's owner names one source (`InterruptSource`) or several (`InterruptSources` alone) |
| `shared` | every context reaches it through `&self` | each word is a side-effect-free read, write-trigger strobes, `write-one-to-clear` fields alone or one `plain` or `write-only` field stored whole; a strobe writes from zero, never a read-modify-write, so a `write-one-to-clear` field beside the strobes takes zero and is only read, and in a word of such fields alone each one-bit field is cleared by a one, zero in every other bit; no FIFO, data port, command, `read-clears`, and no `write-one-to-clear` field in any other word; no `observes`, `triggers`, `read-only`, `isr-side`; no transaction but an `interrupt-snapshot`, whose acknowledgement keeps no bit as read |
| `lent` | its owner lends it to the instances whose clock and reset links lie in its words: a view for each, with that instance's setters through `&self`, each one read-modify-write of one field | the links of at least two instances; not `shared`, `isr-side`, `read-only` or `copy`; no `observes`, `triggers` or transaction; alone on its block |
| `read-only` | the owner only reads its words | each word reads without a side effect; no `triggers`; no writing transaction |
| `copy` | the owner is `Copy`: each holder has a value of its own, and none needs a static place | only with `read-only`, or with `shared` and no `hart-proof` where each written word only clears interrupts: the clear word of an `[[interrupt-pairs]]`, or `write-one-to-clear` fields alone |

**`shared` or `lent`.** Both are written through `&self`. A `shared` part is
for every context at once, a handler and the other hart among them, so its
words are ones whose write needs no read: a strobe, a clear by ones, a word of
one field. So a bank of interrupts divides by kind of access: its enable is
its owner's alone, and its raw, status and clear words are one `shared` part,
for the owner and the handler, with the sample and its acknowledgement.

A shared part asks for `copy` itself: it is not what every shared part becomes
(an executor's software line is shared, and its one value is what the executor
takes). A copy is harmless because its reads have no effect and its stores
change nothing another holder relies on: a clear by ones of what it has read.

Two holders that sample at once may both report one event. It does not happen
where the owner clears only while the handler's line is closed, which its driver
keeps and the types do not. A
`lent` part is a word of several users' fields, where every write reads the
others' and writes them back: it is lost when another write falls between.
Its views are not `Send` and the part is not `Sync`, so all its users are in
the context of its owner, and it is **not for a handler, another interrupt
level or the other hart**. The owner sets the word up and takes it down
through `&mut self`, which does not compile while a view lives.

A part with any flag, `observes` or `triggers` has a `description` and
`sources`. Partitions have unique names and members, a description and at
least one part; a part selects at least one word.

Transactions name `INSTANCE.REGISTER` and `INSTANCE.REGISTER.FIELD` of the
root, a template key for every element (`MODEM_ETM.CH%s_EVENT.ID`), and take
no `peripheral` or `exposure`. Each renders a method no field accessor
expresses ("The thin PAC", "Owners, names and policy items"); every other
write is a sequence of field accessors and belongs to the block's code, which keeps no
record of it. The kinds:

| Kind | What it renders |
| --- | --- |
| `interrupt-snapshots` (`status`, optional `events`) | a sample of the status word into an affine token and its acknowledgement |
| `zero-based-field-writes` (`fields`, `whole-word-bits`) | a write from zero of the fields beside the vendor's fixed ones |
| `fixed-register-images` | a `whole-word` image, an acknowledgement with its proof (`masks` or `consumed-event`), or a configuration of a readable hardware-updated word without a modify accessor |
| `fixed-register-sequences` | each step's whole-word image, one method a step; the block's code orders them |
| `field-or-modifies` (`field`) | the vendor's OR of a typed reference's image into a fresh read of one pointer field |
| `vendor-narrowings` (`field`, `value`, `from`, `arithmetic`, `description`) | the vendor's fitting of a number of its own into one field: a setter `name` on the field's register writer |

A record that would render nothing is refused, so none enters the file: a
`field-or-modify` of a field that is not a hardware pointer fails to
load; a write from zero without `whole-word-bits` and a sequence
step that is not a whole-word image cannot be written; a fixed image of
none of the forms above fails to render, which `cargo registers validate`
runs. Names are unique `lower_snake_case` across all transactions; the
fields of one transaction lie in one register.

A vendor narrowing is how the vendor's code fits a number of its own into
a field the hardware does not ask it to fit: a table's byte masked, an
index taken modulo, overlapping fields, a bit dropped, a signed
coefficient clamped. Its entries are the places the vendor guards no
overflow, the candidates for a refusal in the steps that own those
values.

```toml
[[vendor-narrowings]]
name = "set_power_0_of_table_byte"
field = "WIFI_MAC.TB_POWER%s.POWER_0"
value = "u8"
arithmetic = "low-bits"
description = "hal_init_tb_power stores the low six bits of the table byte."
sources = ["SRC"]
```

`field` is `INSTANCE.TEMPLATE.FIELD`. `value` is the vendor's integer type
(`u8` … `u64`, `i8`, `i16`, `i32`). `arithmetic` is one of:
- `low-bits`: the number's bits `from..from + width`; the field lies inside
  the number and is not all of it;
- `symmetric-saturation`: a signed number, `from` 0, clamped to
  `±(2^(width − 1) − 1)`, then its two's complement; the field is 2 bits
  up to the number's width.

The setter `name(value)` is rendered for that entry alone, on the writer `W`
of the field's register, and is called inside the part's `modify_`. Several
fields of one vendor store keep one read-modify-write. Loading refuses an
entry whose arithmetic does not fit its field, a field that its part does
not read, modify and write back or that admits fewer values than its width,
a field without a native setter, a name used twice, and an entry without a
description or sources.

A fixed-sequence step that names a template with `first` and `count`
(`{ register = "WIFI_MAC.HE_SCRATCH%s", first = 0, count = 120, value = 0 }`,
the spelling of a part's `elements`) is an element
range: it writes its image to `count` elements from `first`, in ascending
order. `count` may cover the whole array; a range outside the array, an
empty one, one over a single element or `first` without `count` is a load
error. An element range is its sequence's only step. Every element takes the rules of a sequence step below and one owner
holds them all.

A word containing a `read-observed` field admits only observation: no generic
write, read-modify-write, fixed image or sequence step reaches it, and none of
its other fields is written.

What a transaction may reach follows the field class and the word:

| Transaction | Fields it may write or read | Its word |
| --- | --- | --- |
| write from zero (zero-based, zero register) | `plain`, `write-only`, `write-trigger`; its `whole-word-bits` also `read-only` fields and undeclared bits | no FIFO, data port or command register, no `self-clearing`, `set-only`, `write-one-to-clear` or `hardware-written` field; at least one field a write gives a value |
| pointer OR (read-modify-write) | one `plain` pointer field | reads without a side effect; no command register, data port, `write-only`, `write-one-to-clear`, `self-clearing`, `set-only` or `hardware-written` field |
| fixed image or sequence step | sets bits of `plain`, `write-only`, `write-trigger`, `set-only`, `self-clearing`, `hardware-written`; with `whole-word` (every sequence step) also undeclared bits and `read-only` fields | no FIFO or command register; at least one writable field even for zero or `whole-word`; W1C only by a paired image with a proof, never a sequence step |

A non-whole-word fixed image of a readable hardware-updated register without a
generic modify accessor renders a named configuration operation. It replaces
the declared writable lanes and preserves undeclared and read-only bits. It
does not grant arbitrary writes to hardware-updated fields.

`record-words` is not a transaction: it names a register whose observation
a diagnostic record keeps as the hardware has it. Each entry names one
`register` (`INSTANCE.REGISTER`, an element or a register array's template,
whose elements share it), its `reason` (which record keeps the word, and why
its fields do not suffice) and `sources`. The register's read value `R` then
has `record_word(self) -> u32`: the whole word, with undeclared and reserved
bits, undecoded. The method reads nothing more, since the owner's ordinary
read gave `R`, and it grants no write, acknowledgement or other word. A
register not named has no such method. The word decides nothing: its fields
are decided on by their readers, and the layer tests hold the method to the
files that build records. The word must read without a side effect, some
owner must read it, and every declared field must have a defined
observational class: `plain`, `read-only`, `read-observed`, `set-only`,
`self-clearing`, `hardware-written` or `debug-only`. A `write-only`,
`write-trigger`, `write-one-to-clear`, `read-clears` or `unknown` field
rejects the register, including when other fields are readable. FIFO and
other read side effects also reject it. For example:

```toml
[[record-words]]
register = "TIMER.STATUS"
reason = "The timer's fault record keeps the status word beside its cause."
sources = ["SRC_TIMER_STATUS_CONSUMER"]
```

A `zero-based-field-write` stores fixed ones outside its fields,
`whole-word-bits = { value, sources }` (a vendor's store of a whole word):
nonzero, disjoint from its fields, only bits of `read-only` fields or of no
field, each field's value one its constraint admits, with their own
sources. The bits grant no setter and no read-modify-write; no other kind
takes them.

Every hardware pointer field (its type's pointer fact) is protected: it is
set only from a typed reference's image, by a `field-or-modify` of the one
field, a `zero-based-field-write` of its image, or to zero. No fixed image
or sequence step may forge it. Template and element spellings denote the
same lanes.

A field's `write-range` or `write-values-only` bounds every transaction:
every lane of a fixed image or step, and the zero a write from zero
leaves in its other fields, is a value its field takes. A snapshot's
acknowledgement may write any subset of its sampled mask and consumed
fields, including zero for retained events and lanes outside them; these
possible clear-field values must all satisfy the field's constraints. A
`zero-based-field-write` takes a field with named values only, not a
narrower range; a pointer OR replaces no constrained field.

A `write-one-to-clear` field is written only by its snapshot's
acknowledgement. A snapshot names its `status` element; its clear element
is the one the status register's type pairs with it (`[[interrupt-pairs]]`,
at the status element's index), or the status word itself when it holds only
`write-one-to-clear` fields; any other status is refused. Its status word
reads without a side effect, its clear word is one element of
`write-one-to-clear` or `write-trigger` fields (the vendor's `INT_CLR`
strobes) that acknowledge whole readable status fields; a `write-trigger`
clear field lies wholly inside the sampled bits or wholly outside them.
`events` (`INSTANCE.REGISTER.FIELD` of the status word) narrows the sample
to those fields, each acknowledged by the clear word (the console's
USB Serial/JTAG events). A snapshot may name
`consumed-event` (the event the caller consumed elsewhere) with
`consumed-fields`, one-bit `write-one-to-clear` or `write-trigger` fields
of its clear word: the acknowledgement writes the sample and the one
consumed field the caller selects, and every lane it may write satisfies
its field's constraints. The part holding the clear
word takes the snapshot and holds or observes the status word. No other
transaction writes a clear word or a `write-one-to-clear` field except a
fixed image naming one proof. A word consisting entirely of W1C fields is
its own implicit status/clear pair even without a named snapshot. A fixed
image on that word preserves undeclared bits and does not derive its W1C set
from a sample. Its proof is `masks` (an enable word of `plain` fields of
the same part, holding a field for every bit the image acknowledges,
cleared first) or `consumed-event`. A sequence step never writes a clear
word.

Every transaction reaches the words of one part:
a template reference needs every element held by that part, and a write to
a split trigger word reaches the part holding the fields its value sets,
with no bit outside them, `whole-word` or not. A transaction on an
unclaimed word or field, or on words of two parts, fails. Clock, reset and
mux links and shared controls of the root grant no ownership: the part
holding a control field's word writes it, whichever instances use it.
Every check runs on load and fails with a typed `chip_policy::Error` that
names the file and the entity.

## The thin PAC

`chip_render::render(model, policy)` renders the PAC of a loaded
`ChipModel` and `ChipPolicy`, over `oer-portable-machine-mmio` and without `unsafe`.
The PAC is the exact model: field accessors by
class, value domains, typed pointers, ownership parts, layouts and the
analog-I2C dictionary, and no logic. A register's module and the accessors
of one word are the shape's render (`oer_build_registers_shape::mmio`); the
model adds the instances, the owners and the policy's items.

### Field accessors

A field's class (the table under
[Block type file](#block-type-file)) fixes which accessors it has;
the only others are the generated controls of the root's links (below).

| Accessor | Given to |
| --- | --- |
| `read_<register>(&self) -> <register>::R`, a getter `<field>()` per readable field | a register read without a side effect |
| `modify_<register>(&mut self, change)`; `change` takes `&mut <register>::W`, whose `set_<field>(value)` sets one field (a one-bit field without values: `set_<field>()`, `clear_<field>()`, `assign_<field>(value)`) | a readable register whose write-back replays nothing: every other bit keeps the value read, every trigger, command bit and zero-only field is zero |
| `store_<register>(&mut self, fields: <register>::Whole)`: every field given, the word not read | beside `modify_<register>`, a register that states `store-without-read` ([block types](../shape/README.md)) |
| `write_<register>(&mut self, <required>..., change)`, the same `W` from zero | a register with writable fields and no readable one, or a readable one with `write-only` lanes and only `plain`, `read-only`, trigger and write-one-to-clear fields beside them; the fields no write may leave zero are arguments |
| `trigger_<register>_<field>(&mut self)`, or with `value` for a wider field | each `write-trigger` field whose writes are not zero only, and each doorbell |
| `trigger_<register>(&mut self, change)`; `change` takes `&mut <register>::T`, whose `<field>()` (or `<field>(value)`) sets one trigger | a word whose every field is `write-trigger` or `read-only`, at least two triggers settable: several triggers in one write |
| `<register>_<doorbell>_pending(&self) -> bool` | each doorbell |
| `start_<register>_<command>(&mut self, <qualifier>: bool, ...) -> Result<(), CommandBusy>` and `<register>_<command>_busy(&self) -> bool` | each command of a `[[commands]]` register |
| `sample_<register>(&self) -> <register>::Snapshot` and `acknowledge_<register>(&mut self, snapshot)`; the snapshot's `drop_<field>()` leaves a field unacknowledged and `retain_<field>_if(keep)` keeps it when the caller's value says so | a register of only `write-one-to-clear` fields |
| `pop_<register>(&mut self)`, `push_<register>(&mut self, value)` | a FIFO port |
| `write_<register>(&mut self, value)` | a data port's word, stored whole |
| `trigger_<register>_<field>(&self)`, `store_<register>(&self, value)` (one bit: `store_set_<register>()`, `store_clear_<register>()`, `store_assign_<register>(value)`) | the strobes and whole-word stores of a `shared` part, per element of an array |
| `lend(&mut self) -> <Part>Views` with `<instance>: <Part><Instance>`, each with `set_<role>_clock(&self, gate: Values)` and `set_<role>_reset(&self, reset: Values)` | the clock and reset links of a `lent` part, which has none of the next row's |
| `ResetLine<<unit>::resets::<Role>>` on the view of a unit's instance, and `Resets<<unit>::resets::<Role>>` on the instance, whose `Line` is that view | the reset links of a `lent` part to units' instances: the unit's code pulses the reset by the line of its own instance and by no other (`oer_portable_machine_mmio::ResetBy`). The field names its values `ASSERTED` and `RELEASED`. A reset in a part that is not lent is its owner's to write, and its instance has no line |
| `set_<instance>_<role>_clock(&mut self, gate: Values)`, `set_<instance>_<role>_reset(&mut self, reset: Values)` | each clock or reset link of the root (a fact: which field gates or resets which instance) whose one-bit `plain` field lies in a word the part holds with a `modify_<register>` that needs no index; it takes the field's named values (its own or a dictionary's: `CLOCK_GATE`, `RESET`), whose numbers, each sourced, are the link's polarity; a linked one-bit `plain` field without named values is refused; a field in `[[shared-controls]]` takes one `set_<shared control>_clock` or `_reset` instead of one per user; muxes and other links have none |

Names are the model's in snake case (`r#` before a keyword). A repeated
register takes `index: oer_portable_values_bounded::Index<COUNT>` first. A one-bit
field without named values has no setter of a `bool`: `set_<field>()`
writes one, `clear_<field>()` zero, and `assign_<field>(value)` a value the
caller holds from elsewhere; a literal has the pair. Its getter reads
`bool`. A layout's builder has `with_<field>()`, `without_<field>()` and
`with_<field>_assigned(value)` the same way. A one-bit field with named
values (its own or a dictionary's) has the values' setter and getter alone.
A field value is the native integer for 8, 16 and 32 bits,
`oer_portable_values_bounded::bits::U32<WIDTH>` otherwise. A layout's field
narrower than its storage type takes `oer_portable_values_bounded::bits::U8`,
`U16` or `U32` of its width, as its storage type, and its
`with_<field>(value)` answers the layout, as a register's setter does: a
caller with a raw number makes the bounded value where the number
appears, and `with_<field>_constant::<VALUE>()` checks a constant at
compile time. A field limited to its `values` by
`write-values-only`, or one whose `values` cover its width, takes its enum
unless a narrower `write-range` bounds it: then it takes a bounded
`<Field>Range`. A field whose `values` cover its width reads as its enum:
its getter returns the name, and no getter returns its number. A field with a
few named values reads as its number, and its `<field>_variant()` getter
returns `Option` of the name. A reader that wants one fact writes
`matches!`; no predicate getter is generated. A field with named values that stays open
for writing (its setter takes the number, or a write range that holds every
name) has `From` of its enum into the setter's type, so a writer passes a
name without converting it to a number; a name outside the write range has
no conversion. A
field with a `pointer` fact takes `oer_portable_memory_dma::DmaRef<Layout>` of its target
layout, or the window's `DmaWindowAddress` for a raw buffer, and stores its
encoding (`member-offset` added, shifted, its width kept), and
`clear_<field>()` stores its zero image, no address; a high field has
`set_<field>_prefix()` alone and a write from zero starts from its prefix. A
register a read changes has no accessor, and a field whose class gives no
setter has none.
A field that `carries` a range has, beside its own accessors,
`set_<field>_<range>(value: Range)` on a writer and `<field>_<range>()`
returning `Range` on a reader, so the range's word reaches the field
without passing through a number. A layout range has `ZERO`, the value a
word is built from.

What a write does with the lanes it does not set:

- a read-modify-write and a readable word's trigger keep the value read in
  `plain`, `read-only`, `debug-only` fields, doorbells, reserved bits and
  the bits of no field, and write zero to triggers, command bits and
  zero-only fields; a readable mixed word's explicit trigger additionally
  writes zero to every write-one-to-clear or set-only lane. Such a trigger
  exists only when each field can safely be replayed or zeroed by its class
  and write constraints. It grants no generic modify of that word;
- a command start keeps the same lanes and writes zero to triggers,
  write-one-to-clear and set-only lanes; a lane it can neither keep nor
  zero (`write-only`, `hardware-written`, `read-observed`, `unknown`) is a render error;
- a write from zero stores the reserved bits at their reset value, each
  high field's prefix and zero elsewhere; a field no write may leave zero
  (a `write-range` above zero, `write-values-only` without zero, a pointer)
  is an argument, and a word with an `unknown` or `debug-only` lane has no
  writer from zero;
- an acknowledgement writes one to each sampled bit and zero to every
  other field, keeping the bits of no field as read now (or at their reset
  value in a clear word that does not read back); a lane whose constraint
  forbids that zero is a render error.

### Owners, names and policy items

- **Modules.** Each MMIO block type is one module holding a register module
  per template (its masks, offsets, `R`, `W`, `Snapshot` and value types)
  and the owners of the parts on its instances. `instances` holds each
  instance as a type (`Timg0`, an `oer_portable_machine_mmio::Instance` with its
  base), whose device registers are the place `oer_portable_machine_mmio::At<Timg0>`
  its owners default to, and its base and bound interrupt sources, and `Interrupt` lists every
  source of the root. `ownership` holds the partitions, `Claims`,
  `partition` and the check that no two claimed blocks share a word. A partition takes the place of its
  blocks as a parameter (`oer_portable_machine_mmio::Places`, the chip's where it is left out), but for one with a
  part of the hart that runs. `Claims` gives the chip's alone; under the crate's `test-support` a partition
  has `hooked`, the same parts over a test's hook.
  `layouts` holds the memory layouts and `analog_i2c` the analog-I2C
  dictionary.
- **Names.** A type's vendor prefix is cut from its register, group and
  field names. The prefix is the longest run of whole `_` segments that
  every named (not `_OPAQUE`) top-level register and group starts with.
  The cut never applies when a type has fewer than two such names, and a
  name that would become empty or start with a digit keeps its prefix. A
  `%s` template whose stem is also a single register's keeps its index
  place as `_n` (`STATUS%s` beside `STATUS` is `status_n`). A part that
  holds every element of an even array gets indexed accessors; one that
  holds only some elements gets one accessor per element, named after the
  element (`ch4_event`, `t1_config`). Two generated names in one Rust
  namespace (a module's types or values, a type's associated items) are a
  render error naming both.
- **Owners.** A part is one owner type: a block of its own, or one part
  of an instance's division when its parts observe or split each other's
  words (two to four parts). `<block>_divide` makes the block into its
  parts and `<block>_join` takes them all and gives the block back.
  `shared` parts reach their words through
  `&self`, and a `read-only` part only reads; with `copy` it is `Copy` and
  alone on its block, since no copy is ever given back. A
  snapshot's clear word is written only by its acknowledgement. A part
  naming one `interrupt` implements `InterruptSource` with that source
  (`oer_portable_machine_mmio::SourceNumber`); a
  part naming several implements only `InterruptSources` with them, so it
  never stands where one source is expected. A
  byte register (`width = 8`, a register of its own inside a word, such as
  a CLIC line's pending, enable, attribute and control bytes) is reached
  by its own byte access (`oer_portable_machine_mmio`'s `read_byte`,
  `write_byte`): its owner lists it in `BYTES` (`OWNED_BYTES`,
  `OBSERVED_BYTES`) apart from its words, and no byte lies in a word a
  block lists. A byte's record word is the byte, zero-extended. A part
  that reaches a 16-bit register, or splits a byte by field, is refused:
  nothing uses one.
- **Observing a shared part's bytes.** A `shared` part's register is
  reached from every context, so a part of the same instance that only
  reads it needs no division with it: it lists such a byte in
  `OBSERVED_SHARED_BYTES` (its block too, which claims it not), reads it
  without a side effect and never writes it. The policy admits an
  observation only of a register that reads freely (`observes`), of the
  part's own instance; only a shared part's byte registers are observed
  so, and an observation of its 32-bit word is refused. On a hart-local
  instance an observation reads the accessing hart's register, as an
  observer of any word does, while a store through the shared part takes
  the hart's proof (below).
- **Claims by bytes.** The claims' check takes each claimed block's base,
  words and bytes, and refuses one place claimed twice: a word two blocks
  list, a byte two blocks list, or a word one lists that holds a byte
  another lists. Two blocks share one word only as disjoint bytes of it.
  An observed shared byte is no claim: its shared part's block lists it.
- **Hart-local claims.** A part or division on a `hart-local` instance is
  claimed once per hart, and each owner of it is one type a hart,
  `Owner<H>`: its partition member is a tuple, `(Owner<0>, Owner<1>,)`,
  element `h` hart `h`'s own copy, accessed only on hart `h`. So what waits
  for one hart's part takes no other's, whether one owner holds it or every
  context. `Claims` lists its claim once per hart, hart 0 first. The
  ownership module then has one `disjoint_blocks` check per hart context,
  over every other block and that hart's hart-local blocks, so two harts'
  copies at one address are never compared. A `shared` part on a
  hart-local instance names the proof of a hart its stores take
  (`hart-proof`, a type path generic over the hart, such as
  `oer_portable_machine_riscv::OnHart`), and is refused without one; a proof on any
  other part is refused. It reads nothing and has no generic store: its only stores are its
  `whole-word` fixed images of a byte array it holds whole, one method an
  image, `name(&self, index, &Proof<H>)`, each storing the whole byte
  through `&self` (the CLIC's pending bytes, `pend_line` and
  `clear_line`).
- **Policy items.** The policy holds only items field accessors cannot
  express, and each renders: `whole-word` fixed images, each step of a
  fixed sequence
  (one method per image, `<sequence>_<element>`; the block's code orders the
  steps), an element range (one method named after its sequence that
  stores every element of the range in ascending order through an indexed
  word array of exactly those elements, its order and count from the
  geometry, so its owner holds the range and need not hold the rest of the
  array), fixed images with a `masks` (masked first, whole-word or not) or
  `consumed-event` proof, interrupt snapshots (with the consumed field as
  an `Option` argument; the token reads back its sampled `bits()` and has
  no constructor), configurations of a readable hardware-updated word
  without a modify accessor,
  zero-based writes with `whole-word-bits` and field-or-modifies of a
  pointer field (a typed reference's image ORed
  into a fresh read).
  Each becomes a method of the part that owns it; every
  other write is the block's code over the accessors, with no policy record.

## Byte-register spaces

Byte-register types (`space = "byte-registers"`) have 8-bit registers
addressed by index. Two transports place them, and one renderer of the
shape writes each register in both: a module per register holding its
`ADDRESS` and a `Field` per field and view (a field with named `values` is
a `Field<D>`, typed with its dictionary `D`: an enum of the values, each
with its `SOURCE:`, whose `code()` places without a refusal; no bare code
stands beside it), and `Placed`, a value placed in one field: it names its
field and so the byte register it is written to. The shape's value types
are `portable/bus/byte-registers`, a crate below the PAC; each
transport's address type is its own. The shape's reading and render are
`oer-build-registers-shape` ([the tool's cut](#the-tools-cut)).

### Analog-I2C

The root's `[[analog-i2c.instances]]` place a byte-register type by its
block `code` with its `routes` (`profile`, `request-code`, `host` 0 or 1,
`slave-bit`, `read-mask-bits`, `sources`). A read's selection is not written: it is the
slave's bit, `[analog-i2c] read-select-shift` places up, or nothing for a block without a bit,
and one bit is one block's. A route's command code is its
instance's code, so two request codes may reach the same bytes. An
analog-I2C instance is reached through its I2C master's words and is not
partitioned.

The PAC's `analog_i2c` module is the dictionary of these facts and performs
no access: `blocks` (each code), `Profile`, `route(profile, code)`,
`Request` (an original request code kept apart from the byte it reaches),
a module per instance with the shape's modules, `READ_SAFE` (the bytes a
finite reviewed epoch admits to a read) and `CAPTURE` (those with an
explicit comparison mask). Its transport's types are
`ip/espressif/i2c-ana-mst/block`'s (`space`), the unit of the master that serves them. `AnalogAddress { block, index }` is a
transport identity, never a CPU address.

### Command ports

A device beside the SoC (the part's in-package PSRAM, the module's flash)
is reached through a memory controller's user transactions. The root's
`[[command-port.instances]]` names each such controller: its name, its
`port` (an MMIO instance) and its `sources`. The facts' layers attach
each device to a port (`attach.port` of a layer's `devices`) and name its
unit (`device = "ip/<vendor>/<unit>"`), whose type the model reads by the
shape. Loading refuses a port that is no MMIO instance or is named
twice, a device attached to no command port, and a unit whose type does
not load. The PAC renders nothing of a device: its crate renders its
type.

### The tool's cut

| Crate | Reads | Depends on |
| --- | --- | --- |
| `oer-build-registers-shape` | a block type's text, its symbols resolved; a device's directory (`facts/type.toml`, `facts/sources.toml`); byte registers by index, their fields and dictionaries, a device's commands, its mapped access, its chip select's times and its speed rows; their render | `portable/values/bounded`, `portable/values/address-space`, `host-os/files`, `build/registers/evidence`: no chip, no `build/chip` crate |
| `oer-build-registers-model` | a chip's register model and facts, and the devices its facts name, through the shape | the shape, `build/chip/*` |
| a unit's block crate recipe (`ip/<vendor>/<unit>/block/build.rs`), a block's or a part's beside the SoC | its own directory | the shape alone |

The chip reads a device's type to check its instance; a device reads
nothing of a chip. A unit reads nothing of a chip either.

## Register bit states

Each register or memory-layout bit has one of four states:

| State | Meaning | Evidence |
| --- | --- | --- |
| Described | Named in an open vendor source, or its meaning is otherwise established | A cited source establishes the name or meaning |
| Opaque | Absent from open sources; a use is observed, meaning unknown | A cited source establishes the use |
| Reserved | A hardware source explicitly marks the bit reserved | The register records a cited reserved mask; no field is published |
| Absent | No use is observed in the examined corpus and no source marks the bit reserved | No field or reserved annotation is published |

A use is a write of a value different from reset, an explicit masked set in
a read-modify-write, or a read whose value changes behaviour. Carrying bits
unchanged through a read-modify-write is not a use; neither is writing their
reset value as part of a whole-word store. A whole-word access alone does not
justify an opaque field. Both described and opaque fields require source
evidence (`SOURCE` in the implementation, `sources` in the reviewed model).
Absence is relative to the examined corpus, whose inputs and coverage limits
must accompany a vendor-use check. A use of either a reserved or absent bit
is an error; the checker reports these two cases separately. A bit named in
an open vendor source is never opaque.

Reserved means reserved in the hardware: a manual, SVD, register header or
other description of the hardware marks the bit. A software interface that
leaves a bit of its own structure unnamed or comments it reserved, such as a
public C ABI over a hardware-written memory layout, reserves the bit for
that interface only and does not make it Reserved here. A behavioural reader
or writer of the bit in a pinned vendor library is then a use, and the bit
is a Described or Opaque field by that evidence; its review cites both the
interface's reservation and the use. A value the evidence does not
distinguish stays unnamed, and a joint decode in a diagnostic does not merge
fields that have their own uses.

Code preserves reserved and absent bits or writes their reset value, and the
PAC exposes no field accessor for them. Layouts follow the same rule: CPU operations
preserve the exact image of unassigned bits, including bits hardware writes.
An existing layout unit can declare `fields = []`: its cited position, size,
whole image and storage remain, with no bit accessors. The `fields` property
is still required. Encoded pointer fields can copy their pointer from another
word image with `with_<field>_from`, preserving all other bits without naming
unassigned lanes.

A whole-register initialization image written by the vendor as an exact
constant remains one cited image operation even where reset is unknown.
The image alone grants no bit accessor and establishes no reset value or
absence of hardware use. Independent masked uses or behaviour-dependent
reads still qualify their own fields. Keep the unresolved lanes in the
unknown-reset report; callers cannot supply an arbitrary replacement image.

A type's register states its reserved bits as `reserved = { mask,
sources }` ([Block type file](#block-type-file)); no field or
accessor exists for them.

## Name origin

A register or field review also records where its name comes from with
`naming`:

| `naming` | Meaning | Requirement |
| --- | --- | --- |
| `vendor` | The vendor's own name | Cites the header, SVD or manual in `sources` |
| `descriptive` | A name this project assigned from established behavior | Published description starts with "Project-assigned name." |
| `opaque` | The meaning is not established | The name ends in `_OPAQUE`; published description starts with "Opaque: meaning not established." |

Every register and field of a type and every layout entity carries
`naming`; the loader rejects one that lacks it. An `_OPAQUE` name and `naming = "opaque"` require each
other, and no published name spells unknown meaning as `UNKNOWN`, `UNNAMED`,
`UNCLASSIFIED` or `OPAQUE` inside the name, so an unreviewed name cannot claim
or hide it. A `descriptive` name states meaning, not position or the vendor's
write: a trailing register offset (`CONFIG_0088`), bit positions alone
(`BITS_5_9`), a write action (`SET_BY_…`, `FORCE_ZERO`, `FORCE_ONE`) or a
complete written image (`IMAGE`, `INIT_IMAGE`) is opaque instead. An opaque
name is its position and nothing else, so it carries no unproven hint of
meaning: a register is `WORD_<offset>_OPAQUE` with its four-digit hexadecimal
offset in its parent, a field `BIT_<n>_OPAQUE` or `BITS_<low>_<high>_OPAQUE`,
and an array inserts `_%s` before the suffix and names its first element's
position. Validation computes the name from the geometry and refuses any
other. The whole content of a register whose meaning is established is its
`VALUE` field. Vendor names keep their
source's spelling. `naming` applies only
to registers and fields.

### Hart-sized families and the facts' symbols

The model takes a chip's facts through `oer-build-chip-facts`, resolved
through their layers (`Chip::load`; a chip without facts has none): from
`[interrupts]`, the harts (a nonempty contiguous list from zero), the boot
hart, the CLIC's `lines` and its `control-bits`. A file names them by
symbol, never by number, and the symbols resolve before model validation:

- in an inline `dim`, `count = "harts"`, `"secondary-harts"` or `"lines"`;
- in a register's `reset`, `fields = { NUM_INT = "lines", CTLBITS =
  "control-bits" }`: each named field's value is the fact, placed at the
  field's bits into `value`, whose bits there are zero (the fact is stated
  once); a fact wider than its field is refused.
The generated PAC exposes the facts renderer's `HARTS`, `Hart` and
`SecondaryHart`; fixed IDs are checked inside inline const, raw conversion
returns an error and enum-based array selection has no dynamic bounds check.

A register `dim` also accepts `first` (default zero), the first label, distinct
from its zero-based array index. `first = "first-secondary-hart"` derives the
first nonboot label from the same fact and requires contiguous secondary
labels; a noncontiguous family is rejected. `element-resets` may list the
complete reset images of a top-level register family; list length and reset
geometry must agree with the family. The common reset still governs reserved-bit writes.
An instance may have `dim`, expanding its `%s` name and base by the given
count and byte stride before overlap and ownership validation.

An instance may be `hart-local = { sources = [...] }`: each hart reaches
its own copy of the instance's words at the same address (the S31 CLIC).
The sources are checked like the instance's others and may not be empty;
the chip must have facts, and an instance with `dim` is refused.
Overlap validation is unchanged: one instance, one address range. The
PAC claims each of its parts and divisions once per hart
([Owners](#owners-names-and-policy-items)).

A native plain/read-only field may have `dim = { count = "harts", stride = -8 }`:
its `%s` name expands from zero, its `bits` select the first lane, and the
signed stride is in bits. Every lane must fit its register and remain
disjoint. Readers and writers take one `Index<count>` and preserve every
other lane and unassigned bit. The bus operation remains a whole-word access.
Its `values` have one type for all lanes, named after the family without `%s`, or
their dictionary's; its readers and its writer are those of
[a field alone](#field-accessors), by an index.
A field with a write range, a pointer or an action does not admit `dim`.

## Tests

The renderer's tests run on a synthetic chip (`src/chip_render/fixture/`),
held in memory and edited per case by `synthetic`, which the `test-support`
feature exposes. The model's own tests check what renders and what is
refused. `oer-build-registers-model-rendered` renders each variant its tests
need in its build script, then compiles and runs the programs over it as
tests on host memory. Its `tests/refused.rs` hands the programs no owner
may build to the pinned rustc, on its standard input.
