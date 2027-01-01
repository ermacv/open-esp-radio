# RISC-V's core-local interrupt controller (block)

`oer-ip-riscv-clic-block`: what a hart does to its own CLIC. The unit names no chip: it stands on
`portable/` alone, and its registers come from its own facts.

| File | Holds |
|---|---|
| `../facts/type.toml` | the register model's type `CLIC`: the configuration and the four bytes of each of 48 lines |
| `../facts/unit.toml` | the clock that it asks for, its four divisions, the stored images of a pending and of an enable byte |
| `../facts/sources.toml` | what they cite, and the chips whose configuration word is laid out otherwise |
| `build.rs` | renders `registers` from them by `oer-build-registers-shape` |
| `src/lib.rs` | `Parts`: a hart's lines and level bits, at rest; `Clic`: the same on its hart, which wires a line; `Bytes`, `EnableByte`: the bytes that every context of the hart stores |

Each hart reaches its own controller at one address, so every type here has its hart as its first argument, and
a part of one hart's is not taken for another's. What writes asks for the proof that the code runs on the hart
(`OnHart<H>`).

## What a chip adds

- **Its instance**, hart-local, and each hart's clock.
- **The level bits** and **the level of a line that nobody serves**: a program's choice and no fact of the block.
- **The way to the other hart's controller**, where a hart has one: a second instance of the type.
- **What routes a source to a line**: another block.
