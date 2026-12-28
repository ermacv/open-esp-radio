# ecc-facts

The host program over the probe
[`esp32s31-ecc-facts`](../../probes/esp32s31-ecc-facts/README.md). Every
result of the accelerator is compared with the host's own `p256`, and AES's
with the `aes` crate, the hashes with `sha1` and `sha2`. The operands are random, the same each run.

| Case | What it runs | Passes when |
|---|---|---|
| `words-before-the-first-write` | the words around the accelerator as the ROM and the loader leave them, at the start and after a reset | answered |
| `times` | 256 runs each of a multiplication (plain and constant-time), a check, an addition, a modular multiplication and a division, from both clock sources | every result the host's |
| `operands` | a modular multiplication of ten chosen pairs of the field, from both sources, its raw status read once a run at moments a cycle apart | the ends of all pairs are one moment, to a cycle of the block from the crystal |
| `scalars` | eleven chosen products, sixteen times each, in the plain mode and in the constant-time mode, from both sources: whether the time tells of the scalar or of the point | answered; the times are the result |
| `points` | a product in the constant-time mode of one random scalar by 64 random points, eight of a small x and four of a small y, four times each, from both sources | from the crystal all take one time, to the cycle |
| `borders` | scalars around zero and n, equal and opposite points, infinity, points off the curve, a division by zero | answered |
| `software` | the `p256` crate on the hart | every result the host's |
| `root-by-multiplications` | a root by 260 modular multiplications, an inverse by one division | every result the host's |
| `driver` | 64 each of the contract's five operations by the driver, from both sources | every result the host's; a map by the crate's own map of RFC 9380 |
| `driver-roots` | 300 decompressions from the reference, one after another: with `--profile`, where a multiplication's time goes | every result the host's |
| `driver-borders` | a point added to itself and to its opposite, coordinates off the curve, an x from p on | each the contract's answer |
| `driver-let-go` | a product and a map let go at seven places, a known product after each | the known one right |
| `aes` | 256 AES-128 blocks from both sources | the last block the host's |
| `hashes` | 256 blocks of SHA-1 and of SHA-256 from both sources at the four protection levels, a block of the other hash between every two | both states the host's |
| `hashes-in-software` | the same by the crates on the hart | the state the host's |
| `rounds-of-a-key` | 256 rounds of a password's key from both sources: of a block the digest's five words written alone, of a state five | the last words the host's, which they are only where the rest of the block stays |

Every answer is a measure of the results file. Times are the hart's cycles;
`cycles-a-micro` converts them. A whole run takes some three minutes.

Run it with `cargo hil run ecc-facts --board <board>` under a lease.
