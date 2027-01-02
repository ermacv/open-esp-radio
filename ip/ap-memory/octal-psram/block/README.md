# AP Memory octal PSRAM (block)

`oer-ip-ap-memory-octal-psram-block` is the AP Memory octal PSRAM die a package,
a module or a board carries beside the SoC. It names no chip.

| Part | Holds |
| --- | --- |
| `../facts/type.toml` | the register model's type `AP_OCT_PSRAM`: the mode registers by index (MR0, MR1, MR2, MR4, MR6, MR8), their fields and values, and the two commands that reach them (`MODE_REGISTER_READ`, `MODE_REGISTER_WRITE`, 8D-8D-8D); the cache's mapped read and write (`SYNC_READ`, `SYNC_WRITE`); the chip select's times; the latencies by bus clock (`MHZ_250`, `MHZ_200`) |
| `../facts/sources.toml` | the sources the type cites |
| `build.rs` | the recipe: `oer_build_registers_shape::device::render_into` renders the type into the crate (`Address`, `Field`, `Placed`, `registers`, `commands`, `mapped`, `CHIP_SELECT`, `speeds`) |
| `src/lib.rs` | the pair read and write over an 8D-8D-8D command port (`oer-portable-bus-contracts-command-port`'s `CommandPort`), and MR2's density |

A command renders as a function that builds its transaction
(`oer-portable-bus-contracts-command-port`): its address, the caller's dummy cycles and
its output word are its parameters where it has them. A mode register
read's dummy cycles follow the read latency at the clock the caller
chose, so they are the caller's.

The mapped access (`mapped::access`) is the value a cache-side port
takes (`MappedAccess`): the die states its commands, its mode and its
address, and the port writes them and names no die. Its dummy cycles
are the caller's too. A speed row (`speeds::MHZ_250`) holds every value
that follows the clock: the mode registers' latency codes and the dummy
cycles of the mode register read and of the mapped read and write, so
that the die and the port read the same cycles. The driver chooses the
row by its clock.

The operations run over `oer-portable-bus-contracts-command-port`'s `CommandPort` of
the `OctalDdr` mode. A chip's driver implements it over its port block,
with one bounded wait for each transaction.

The facts of a part that holds the die name this directory in its device
list (`[[part.devices]]`, `role = "psram"`, `device =
"ip/ap-memory/octal-psram"`, with its size and its chip select); the
chip's register model reads the type from it to check the command port's
instance.
