# ecc-facts

The host program over the probe
[`esp32s31-ecc-facts`](../../probes/esp32s31-ecc-facts/README.md). Every
result of the accelerator is compared with the host's own `p256`, and AES's
with the `aes` crate. The operands are random, the same each run.

| Case | What it runs | Passes when |
|---|---|---|
| `words-before-the-first-write` | the words around the accelerator as the ROM and the loader leave them, at the start and after a reset | answered |
| `times` | 256 runs each of a multiplication (plain and constant-time), a check, an addition, a modular multiplication and a division, from both clock sources | every result the host's |
| `borders` | scalars around zero and n, equal and opposite points, infinity, points off the curve, a division by zero | answered |
| `software` | the `p256` crate on the hart | every result the host's |
| `root-by-multiplications` | a root by 260 modular multiplications, an inverse by one division | every result the host's |
| `cut-in-the-middle` | a multiplication cut at ten places by the clock word's reset, and by its start cleared: when its start clears, and a known one started at once | the known one right after the clock word's reset |
| `interrupt` | each calculation with its interrupt | one interrupt each, the start clear by then |
| `aes` | 256 AES-128 blocks from both sources | the last block the host's |

Every answer is a measure of the results file. Times are the hart's cycles;
`cycles-a-micro` converts them. A whole run takes some two minutes.

Run it with `cargo hil run ecc-facts --board <board>` under a lease.
