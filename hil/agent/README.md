# oer-hil-agent

The HIL agent: what every image under a hardware test serves over the host link
besides the handlers of its services, a probe and a test image on `oer` alike. A probe
differs from a scenario only in what it is allowed to use; the work between the device and
the host is done through this agent. It stands over the chip's composition, so an image
hands it what it has: its console, its boot's identity and how the last start ended
(`Last`).

```rust
let boot = oer_hil_agent::boot_identity(&mut Entropy::new(chip.entropy, chip.cycles))?;
let host = pin!(async {
    oer_hil_agent::serve::<Request, _, _>(
        &mut console,
        boot,
        &last,
        IMAGE,
        Mount { writer, observer: &mut (), commander: &mut commander },
    )
    .await
});
```

| Part | What it does |
| --- | --- |
| `serve` | Runs the [device's half of the host link](../../protocols/host-link/device/README.md) over the chip's USB console until the chip resets, calling the image's handlers. It says who the image is (its keys, the stage-two payload CRC-32, the name of its table of texts), answers the boot's evidence and the image's observations in the step that heard them, and runs its commands one at a time. It ends for nothing but a trap a command asked for: the stream (`link::Transport`) refuses nothing. |
| `boot_identity` | This boot's identity from the generator, never zero. A generator whose health test failed ends the image at once under the name `boot-identity`: its flag is cleared by the next boot alone. |
| `Image` | What the image is to the agent: its keys, and who says that a start is well. With `SaysWell::Agent` the agent says it with each request it answers, so that what fails in one case is the first of its row and the console stays through its reset; an image whose case is the row itself says it alone (`SaysWell::Program`). |
| `Writer`, `Mount` | The link's state, the image's place in ordinary memory since only the link's task touches it, and what observes and what commands, two values split once at the image's composition, handed to `serve` together (`Mount`). |
| `After::Trap` | For a service set that serves the fault service: its command returns `(answer, After::Trap(Trap))`, after whose write `serve` traps on an illegal instruction (`oer_portable_machine_riscv::illegal_instruction`). An answer that is not written whole gives no trap. |

How the last start ended is what the image's start was told (`Chip::last`), before it took
the chip over, which prints and clears the records: hart 0's reset cause with its raw code and
hart 1's, where each hart stood, with the two exceptions of one that locked, the end as one
value, and how many starts came in a row. Of an exception it has the trap's
registers as the runtime retained them before the stop, apart from what the exception hook
read after it.

What the early USB writer dropped
before the console took the peripheral is reported once the link runs.
