# esp32s31-ecc-facts

The facts of the ESP32-S31's ECC accelerator on the stand: how long each
calculation on P-256 takes from the crystal and from the 240 MHz reference,
what it answers, what cuts it, and its interrupt; beside it the `p256` crate
on the hart and one AES block, so that their times come from one session.

The image is a staged boot with the boot hart's thread executor and the HIL
console and agent. It runs one calculation a request, with the operands the
host sends, and answers with what the hardware showed. A calculation is
started with the hart's interrupts masked and polled by `CONF.START`; its time
is the hart's cycles from the start's store to the read that saw it clear.
The host program holds the expected results and the verdict
([`ecc-facts`](../../scenarios/ecc-facts/README.md)).

## Access

The accelerator's parts and AES's are the root's (`Hardware::ecc`,
`Hardware::aes`), and so are the crypto clocks they run on
(`Hardware::crypto_clocks`). Clocks that are on have no other source, so a
command that asks for another takes them down and sets them up. The 240 MHz
reference comes from the BBPLL, as the USB console's clock does; its gate
stays open.

The software curve is the `p256` crate itself (`src/software.rs` says why not
`oer-portable-curve-software`).

## Endpoints

| Endpoint | What |
|---|---|
| `ecc-facts/find` | the words around the accelerator before the image's first write to them |
| `ecc-facts/calculate` | one calculation: its time, the verdict, the memories |
| `ecc-facts/cut` | a calculation cut in the middle by the clock word's reset or by its start cleared; when the start clears, or a multiplication started at once |
| `ecc-facts/interrupted` | a calculation whose end is the interrupt |
| `ecc-facts/chain` | a root modulo p by the accelerator's multiplications |
| `ecc-facts/compute` | the same operations by `p256` |
| `ecc-facts/encrypt` | AES blocks, one after another |

Run it with `cargo hil run ecc-facts --board <board>` under a lease.
