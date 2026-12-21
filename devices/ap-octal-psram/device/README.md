# AP Memory octal PSRAM (ap-octal-psram)

`oer-devices-ap-octal-psram-device` is the AP Memory octal PSRAM die a package,
a module or a board carries beside the SoC. It names no chip.

| Part | Holds |
| --- | --- |
| `../facts/type.toml` | the register model's type `AP_OCT_PSRAM`: the mode registers by index (MR0, MR1, MR2, MR4, MR8), their fields and values, and the two commands that reach them (`MODE_REGISTER_READ`, `MODE_REGISTER_WRITE`, 8D-8D-8D) |
| `../facts/sources.toml` | the sources the type cites |
| `build.rs` | the recipe: `oer_tools_registers_shape::device::render_into` renders the type into the crate (`Address`, `Field`, `Placed`, `registers`, `commands`) |
| `src/lib.rs` | the port it runs over (`CommandPort`, `Input`), the pair read and write, and MR2's density |

A command renders as a function that builds its transaction
(`oer-portable-command-port`): its address, the caller's dummy cycles and
its output word are its parameters where it has them. A mode register
read's dummy cycles follow the read latency at the clock the caller
chose, so they are the caller's.

`CommandPort` lies here with its one reader until a second device reads
it; it then enters `portable/` beside the transaction. A chip's driver
implements it over its port block, with one bounded wait for each
transaction.

The facts of a part that holds the die name this directory in its device
list (`[[part.devices]]`, `role = "psram"`, `device =
"devices/ap-octal-psram"`, with its size and its chip select); the
chip's register model reads the type from it to check the command port's
instance.
