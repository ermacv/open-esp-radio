# Serial NOR flash (device)

`oer-devices-spi-nor-flash-device`: a serial NOR flash as a package, a
module or a board carries it beside the SoC. It names no chip; the driver
that joins it to a chip's blocks is the chip's.

| File | Holds |
|---|---|
| `../facts/type.toml` | the register model's type `SPI_NOR_FLASH`: the six reads of one clock edge (`READ`, `FAST_READ`, `DUAL_OUTPUT_READ`, `DUAL_IO_READ`, `QUAD_OUTPUT_READ`, `QUAD_IO_READ`), each with its mode, opcode, address and dummy cycles, and each a read the cache may map by |
| `../facts/sources.toml` | what the type cites: the S31 ROM's flash read and its cache side's read, by Blobray's records |
| `build.rs` | renders the type by `oer-tools-registers-shape` |
| `src/lib.rs` | the rendered module: `commands::<read>(address, last_bit)`, a transaction of `SpiMode`, and `mapped::<read>()`, the cache's access by it, with no write |

The DIO and QIO reads carry their continuous-mode bits in the address
phase, as the ROM counts them: 28 and 32 bits. Which read a chip sends is
its boot's mode, a fact of the chip (`[rom.boot] first-image-mode`).

The type is named by the commands it is sent, not by a part: no source
names the part a module carries. What was read of the stand's boards, and
that its parameter table agrees with these reads, is said in
`../facts/type.toml`. No code reads the identifier or the table. A
module's facts name this directory in their device list
(`[[module.devices]]`, `role = "flash"`, `device =
"devices/spi-nor-flash"`).
