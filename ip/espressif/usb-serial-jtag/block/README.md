# Espressif's USB Serial/JTAG controller (block)

`oer-ip-espressif-usb-serial-jtag-block`: the console's side of the controller, its FIFO, its
events and its pads. The unit names no chip: it stands on `portable/` alone, and its registers
come from its own facts.

| File | Holds |
|---|---|
| `../facts/type.toml` | the register model's type `USB_SERIAL_JTAG` |
| `../facts/unit.toml` | the two clocks and the reset it asks for, its three divisions and the words no division holds |
| `../facts/sources.toml` | what they cite, and what boards have shown of the block's reset |
| `build.rs` | renders `registers` from them by `oer-build-registers-shape` |
| `src/lib.rs` | `Fifo`: the task's atoms; `Handler`: the handler's; `Wiring`: how the host sees the device; `ShutEndpoint` and `ShutPads`: the task's words and the pads' behind the gate of the bus clock |

`../model` is the host model: the two FIFOs, the events, and the host that reads, sends and
resets the bus.

## The events' enables

The word is its owner's alone and holds sixteen lanes, of which the console uses three.
`Fifo::enable_events` gives every lane its value, so that none stays as the ROM, a loader or the
program before left it. The line to the hart is closed while it runs.

## What a chip adds

- **Its instance**, a type with a base, its interrupt source, and the clocks and the reset by
  role.
- **The set-up and the take-down**, whose steps lie half in the chip's clock words.
