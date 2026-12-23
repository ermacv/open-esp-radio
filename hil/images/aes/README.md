# HIL AES image

The image of the radio-free scenario ([AES](../../scenarios/aes/README.md)). It depends on
[`oer`](../../../oer/README.md) with the feature `console`. Its start (`start.rs`), which
alone names the chip, makes the AES accelerator the program's synchronous engine, opens the
USB Serial/JTAG console and gives the executor one future: the HIL agent. No entry of the
interrupt table binds the AES interrupt, which stays silent. The image starts no radio and
transmits nothing on air, and runs on hart 0.

| Service | Handler |
| --- | --- |
| HIL base module | The [agent](../../agent/README.md); the boot evidence is what the start read before it took the chip over: hart 0's reset cause, the previous boot's panic, and its CPU exception as the post-mortem (`Fault::Exception`) |
| [AES](../../services/aes/README.md) | The engine answers the requests in order, each unwrapped to completion in its call (`oer_hil_services_aes::Engine` over `AesEngine`); a request while one waits is refused as `Busy` |

## Faults

A step of the start that refuses is recorded under its name and the chip reset. After it
the image has no fault of its own: the agent ends by a trap a command asked for, or never.
The image builds in no credentials.

`cargo fw build hil-aes` builds it; the scenario's harness builds
and flashes it.
