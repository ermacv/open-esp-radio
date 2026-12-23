# oer-hil-agent

The HIL agent: what every image that speaks the HIL protocol serves
besides the handlers of its services, a probe and a test image on `oer` alike. A probe
differs from a scenario only in what it is allowed to use; the work between the device and
the host is done through this agent. It stands over the chip's composition, so an image
hands it what it has: its console, its boot's identity and what it read before it took the
chip over (`Records`).

```rust
let boot = oer_hil_agent::boot_identity(&mut Entropy::new(chip.entropy, chip.cycles))?;
let host = pin!(async {
    oer_hil_agent::serve::<Request, _, _>(
        &mut console,
        boot,
        &records,
        IMAGE,
        Mount { writer, observer: &mut (), commander: &mut commander },
    )
    .await
});
```

| Part | What it does |
| --- | --- |
| `serve` | Runs the HIL console over the chip's USB console until the chip resets, calling the image's handlers. The console answers the base module (Hello with the image's keys and the stage-two payload CRC-32, the boot evidence and link health) and the image's observations in the step that decoded them, and runs its commands one at a time. It ends for nothing but a trap a command asked for: the console's transport (`console::Transport`) refuses nothing. |
| `boot_identity` | This boot's identity from the generator, never zero. A generator whose health test failed ends the image at once under the name `boot-identity`: its flag is cleared by the next boot alone. |
| `Writer`, `Mount` | The console's state, the image's place in ordinary memory since only the console's task touches it, and what observes and what commands, two values split once at the image's composition, handed to `serve` together (`Mount`). |
| `After::Trap` | For a service set that serves the fault service: its command returns `(answer, After::Trap(Trap))`, after whose write `serve` traps on an illegal instruction (`oer_portable_machine_riscv::illegal_instruction`). An answer that is not written whole gives no trap. |

The records are what the image's start read: hart 0's reset cause, with its raw code, the
previous boot's panic, and the previous boot's CPU exception as the post-mortem
(`Fault::Exception`, one boot, no checkpoints): the trap's registers as the runtime retained
them before the stop, apart from what the exception hook read after it. Taking the chip over
prints and clears each record, so a start asks for them before (`Chip::previous`);
checkpoint pages are empty.

What the early USB writer dropped
before the console took the peripheral is reported once the console runs.
