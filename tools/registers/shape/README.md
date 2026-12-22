# Register shape (oer-tools-registers-shape)

The shape of a register space bound to no chip: a block reached by MMIO,
byte registers by index, their fields and dictionaries, and a device's
commands; their reading and their render.

| Reader | What it takes |
| --- | --- |
| `oer-tools-registers-model` | `mmio`: every block type of a chip's root, read, checked and rendered, and the rules of a name's review (`review`); the byte registers' render, for a chip's analog blocks; a device's type, read from the directory a chip's facts name, to check the command port's instance |
| a device's crate recipe (`devices/<device>/build.rs`) | `device::render_into`: the device's type read from its directory and written into the crate's `OUT_DIR` |
| `cargo registers device` | the device's type checked by itself, its render printed for a review |

A device's directory holds its facts, `facts/type.toml` and `facts/sources.toml`.
The type has no format version: `[type]` (its name, description, space
`byte-registers` and sources), `[review]`, its `[[registers]]` (8 bits,
by index, each field within its byte) and its `[[commands]]`: the mode
(`8D-8D-8D`), the opcode (1 to 16 bits), the address bits (1 to 32), the
dummy cycles (0 to 64, or `"caller"`) and the data (out up to 32 bits,
in up to 512). Each cited source is one of `facts/sources.toml`.

A command renders as a `const fn` that builds its
`oer_portable_command_port::Transaction`, its address, the caller's dummy
cycles and its output word its parameters where it has them.

A block type (`mmio`) is one hardware block with every register at an
offset from the block's base; its file's format is the register model's
([block type file](../model/README.md#block-type-file-schema--3)). What a
chip adds comes in as values: the numbers its facts give a symbol are in
the text before `BlockType::read`, the dictionaries its types share are
`Definitions`, and the RAM regions and the layouts' ranges a field names are
`TypePlan::new`'s arguments. The render gives a register's module and the
accessors of an owner's words; where an instance lies, which words an owner
holds and the policy's transactions are the model's.

This crate reads no file of a chip and depends on no `tools/chip` crate.
