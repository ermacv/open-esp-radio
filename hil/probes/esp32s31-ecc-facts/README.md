# esp32s31-ecc-facts

The facts of the ESP32-S31's ECC accelerator on the stand: how long each
calculation on P-256 takes from the crystal and from the 240 MHz reference,
what it answers; beside it the `p256` crate
on the hart, the driver, one AES block and one block of a hash, so that their times come
from one session.

The image is a staged boot with the boot hart's thread executor and the HIL
console and agent. It runs one calculation a request, with the operands the
host sends, and answers with what the hardware showed. A calculation is
started with the hart's interrupts masked and polled by its raw status; its
time is the hart's cycles from the start's store to the read that saw the end.
An operation of the contract goes through the product's driver instead
(`ip/espressif/ecc/driver`), which is set up for it and taken down.
The host program holds the expected results and the verdict
([`ecc-facts`](../../scenarios/ecc-facts/README.md)).

## Access

The accelerator is made with the right to its handler, the line the image's
table gives, which each calculation of the driver opens; a calculation the
probe polls itself leaves it closed. The parts are the root's (`Hardware::ecc`,
`Hardware::aes`, `Hardware::sha`), and so are the crypto clocks they run on
(`Hardware::crypto_clocks`). Each command switches them on from
its source, and they go off with its end. The 240 MHz
reference comes from the BBPLL, as the USB console's clock does; its gate
stays open.

The software curve is the `p256` crate itself (`src/software.rs` says why not
`oer-portable-crypto-software-curve`).

## Endpoints

| Endpoint | What |
|---|---|
| `ecc-facts/find` | the words around the accelerator before the image's first write to them |
| `ecc-facts/calculate` | one calculation: its time, the verdict, the memories |
| `ecc-facts/look` | a multiplication modulo p over and over, its raw status read once each time and a cycle later than the last |
| `ecc-facts/operate` | one operation by the driver, with its interrupt; to its end, or let go in the middle |
| `ecc-facts/chain` | a root modulo p by the accelerator's multiplications |
| `ecc-facts/compute` | the same operations by `p256` |
| `ecc-facts/encrypt` | AES blocks, one after another |
| `ecc-facts/hash` | a message by the SHA accelerator at a protection level of the clock, a block of another between every two of its |
| `ecc-facts/compress` | the same message by the crates `sha1` and `sha2` |
| `ecc-facts/step` | rounds of a password's key by the SHA accelerator, of a block and of a state five words written alone |
| `profile/sampler/*` | [the sampler](../../services/profile/README.md), for `--profile` |

Run it with `cargo hil run ecc-facts --board <board>` under a lease.

What cuts a calculation (a cleared start does not, the clock word's reset does)
and when `CONF.START` clears was measured by this probe at `a7c74b1f0`
(`ip/espressif/ecc/facts/sources.toml`, `HW718_S31_ECC_20261222`).
