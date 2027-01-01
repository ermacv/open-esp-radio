# Register shape (oer-build-registers-shape)

The shape of a register space bound to no chip: a block reached by MMIO and
a unit made of one, byte registers by index, their fields and dictionaries,
a device's commands, and the structures in RAM whose format the hardware
defines (`layouts`); their reading and their render.

| Reader | What it takes |
| --- | --- |
| `oer-build-registers-model` | `mmio`: every block type of a chip's root, read, checked and rendered, and the rules of a name's review (`review`); the byte registers' render, for a chip's analog blocks; `layouts`: the memory layouts of the root; a device's type, read from the directory a chip's facts name, to check the command port's instance |
| the block crate recipe of a part beside the SoC (`ip/<vendor>/<unit>/block/build.rs`) | `device::render_into`: the device's type read from its directory and written into the crate's `OUT_DIR` |
| a unit's block crate recipe (`ip/<vendor>/<unit>/block/build.rs`) | `unit::render_into`: the unit's registers and divisions read from its directory and written into the crate's `OUT_DIR` |
| `cargo registers unit` | a unit of either kind checked by itself, its render printed for a review; `space` says the kind |

A device's directory holds its facts, `facts/type.toml` and `facts/sources.toml`.
The type has no format version: `[type]` (its name, description, space
`byte-registers` and sources), `[review]`, its `[[registers]]` (8 bits,
by index, each field within its byte) and its `[[commands]]`: the mode
(`8D-8D-8D`), the opcode (1 to 16 bits), the address bits (1 to 32), the
dummy cycles (0 to 64, or `"caller"`) and the data (out up to 32 bits,
in up to 512). Each cited source is one of `facts/sources.toml`.

A command renders as a `const fn` that builds its
`oer_portable_bus_contracts_command_port::Transaction`, its address, the caller's dummy
cycles and its output word its parameters where it has them.

A block type (`mmio`) is one hardware block with every register at an
offset from the block's base; its file's format is the register model's
([block type file](../model/README.md#block-type-file)). What a
chip adds comes in as values: the numbers its facts give a symbol are in
the text before `BlockType::read`, the dictionaries its types share are
`Definitions`, and the memory its addresses lie in and the layouts' ranges a
field names are `TypePlan::new`'s arguments. The render gives a register's module and the
accessors of an owner's words, and an owner's type (`mmio::owner`): a part
of a chip's policy and a division of a unit alike. Four access forms no field
accessor expresses (`mmio::forms`) are the same in both: an interrupt snapshot,
a fixed sequence of whole words, a publication of zero, and a vendor's
narrowing. Where an instance lies, the policy's other transactions and what a
form may reach are the model's.

A register the hardware also changes states `stored-whole`, with its reason
and sources: its one write is `store_<register>`, whose argument is a struct
of every field software writes, so a store that leaves one out does not
compile, and which keeps the read-only fields and the reserved bits as read.
The type is refused when a bit is neither a field nor reserved, when a store
can give a field no value, when a one-bit field of the struct does not name
both its values, and when the hardware changes none of the fields it takes.

A word whose vendor stores it without reading it first states
`store-without-read`, with its sources: beside `modify_<register>` it has
`store_<register>`, which reads nothing and whose argument is a struct of every
field, the opaque ones too. It is the other half of `stored-whole`: there the
hardware changes the word, so nothing may write back what was read, and the
bits no store gives are kept; here nothing is kept, so the type is refused when
a bit is no field or a field is not a plain one. A bit without named values is
a `U32<1>` of the struct. A shared word has no such store.

A word that a board's record showed to stand through its block's reset states
`stands-through-reset`, with its sources: the tests' journal keeps it there.

## A unit's directory

A unit (`unit`) is a block inside a SoC that names no chip. Its directory,
`ip/<vendor>/<unit>`, holds in `facts/`:

- `type.toml`, its registers, a block type file as above, with its
  `[[interrupt-outputs]]`;
- `unit.toml`:
  - `[inputs]`, the roles of the `clocks`, the `resets`, the `powers` of its memories and the
    `conditions` that its registers stand on and no one bit switches, that it asks for; each is rendered as a type of the module of that name;
  - `[[divisions]]`, each one owner's words: `registers`, held whole (`TARGET%s_HI`
    is every element of an array, `TARGET0_HI` one of them), and
    `triggers`, its fields of a word of one-bit write triggers that divisions
    split; `interrupt` names the output its owner, a handler, serves;
    `shared = true` is for words more than one context reaches through
    `&self`, by the rule of a chip's `shared` parts, with the reason in its
    `description`;
    `observes` names byte registers of a `shared` division that the owner reads and never
    stores;
  - `hart-local = true`, for a block that each hart reaches its own of at one address: every
    division is one type a hart, `Owner<H, P>`. A `shared` division of it stores by
    `[[images]]` alone, each a whole byte of an array that it holds, for the proof of its hart
    (`name`, `register`, `value`, `sources`);
  - `[undivided]`, the words no division holds, with the reason. Each word
    lies in one division or is named here;
  - `[[snapshots]]`, `[[sequences]]`, `[[narrowings]]` and `[[zero-based-field-writes]]`,
    the access forms of its words, as a chip's policy states them
    ([the policy](../model/README.md)) but with registers named as the type
    names them. Each is a method of the one division that holds every word it
    names, a narrowing one of its field's writer. A snapshot's clear word is
    then written by its acknowledgement alone. The classes, the constraints and
    the owner of what a form reaches are checked with the chip that has the
    unit, at each instance whose division a part takes;
  - `[[record-words]]`, the registers whose observation a diagnostic record keeps
    whole, each with its `reason`, by the rule of the policy's kind of that name;
- `layouts/`, the structures in RAM it reads or writes, a file a layout in the
  format of the register model's
  ([memory layouts](../model/README.md)); every file there is one, no list
  names them. They render as the module `layouts` of the unit's registers. A
  field's `carries` names a range of the unit's own layouts. The one memory a
  unit names is its instance's, `dma-window`: the `placement` of a layout, of an
  address in it and of a register's `pointer`, whose target is a layout of the
  unit placed there. A chip's region, and an index of a chip's memory in place
  of an address, are refused;
- `sources.toml`, what these cite.

The render gives the registers, a type a division, generic over the place of
its instance, and `Outputs`, a trait of the instance with a constant an
output: a handler's division has its interrupt source only at an instance
that gives them. What
holds an address names its memory by a parameter `M`: a layout placed for one, its
words that hold one, and the writer of a register that takes one or its high bits,
whose accessor asks that the placement reaches `M` (`Reaches` of
`oer-portable-machine-mmio`). The high bits are the start of `M`'s range, and the
build refuses a memory they do not cover. Divisions that split a word are divided from one block
(`<unit>_divide`); a unit has at most one such set.

This crate reads no file of a chip and depends on no `build/chip` crate.
