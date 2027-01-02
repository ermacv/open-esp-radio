# ESP32-S31: what its code runs on

The harts, their interrupts, the clock every context reads and the chip's reset, over the PAC and
the blocks, as the family's platform contract
([contracts/platform](../../family/contracts/platform)) asks for them. It stands below the root,
which gives it its parts once (the [root](../root/README.md)), and below every driver; it knows
neither. It holds atoms: no wait but the counted confirmation of a stall, no policy, no start's order.

| Module | What it has |
| --- | --- |
| the crate's root | the hart geometry of the PAC (`Hart`, `HARTS`, `BOOT_HART`) and `Port`, the family's contracts on this chip |
| `core_control` | the words that hold, run and reset a hart, and UART0's clock, which the chip's reset needs |
| `cores` | the fatal path's mask and proof, the stop of the other hart, the software reset, the start of hart 1 |
| `interrupt_controller` | each hart's grant, its controller, the handle that pends a line, the entry of a line nobody serves |
| `observed` | what the record of a fatal path reads of the interrupt blocks |
| `software_interrupt` | the lines between the harts, those of the two executors as the contract asks for them |
| `counter` | the system timer's counter: its place, its rate, its type |
| `cycles` | the harts' cycle counter as a settle counts it |
| `rights` | the program's rights that the root spends on the places and cells of this package |

The interrupt lines' geometry and the registers of a refused access are rendered from the chip's facts at
the package's build.

`cycles` names nothing of this chip. It stays here, and not in `portable/`, for as long as its one
reader is this chip's side: every settle of it is a driver's or the composition's of the ESP32-S31.

## Interrupts

The CLIC is context-relative: each hart reaches its own at one address
(`HW1_S31_CLIC_20261026`), and the PAC claims its parts once per hart, each a type of its hart. It is
the unit `ip/riscv/clic`, which writes a line's bytes; a bank's routes are written by the chip's block
`ip/interrupt-core`. What is added here is the pairing. The
root above gives the parts, and `InterruptBlocks::new` and `LaunchPermit::new` pair each hart's CLIC parts with that hart's route bank in one
`InterruptGrant` (hart 0's in `InterruptBlocks`, hart 1's in the
`LaunchPermit`, which the launch hands to hart 1). A grant reads and writes
nothing until `into_controller`, which takes the proof of its own hart
(`OnHart`); the controller (`InterruptController`, hart 1's
`Hart1Controller`) is `!Send`. The staged runtime calls it in each hart's
handoff. Hart 0's level bits are set when the root splits the partition on
the boot hart, hart 1's when hart 1 makes its controller. Each hart's
pending bytes lie in one static place that its grant holds for its
controller; the image reaches them only as hart 0's `PendLines` (in `Hardware`), which gives the pend
handle of a line fixed at build (`LinePend`) and nothing else: no clear,
no index made at run time, no access to the part. Beside them lies hart 1's way to hart 0's
pending bytes, its window (`CLIC_OTHER`), by which a level's task of hart 0 is woken from hart 1.

## The harts

`cores::steps` has what the core-control words do in an order or behind a wait: status,
park, run and stall with their confirmation, the stop of the other hart and the
preparation of a reset. `cores` has the affine owner, the
CAS election, the seal of a `ClaimCell`, the masked fatal proof and the final system-reset
trigger. The containment only clears ROM entries; the launch
(`release_into`, boot word last, and `retire_boot_address`) is
reached only through `Cores::start_secondary`, which consumes the runtime
root's one-shot `LaunchPermit` and gives the hart's grant. Confirmation counts at most 10,000 completed status reads, with a fence
before sampling and after success, and no peripheral takeover authority.

`unsafe` lies in `interrupt_controller` alone: the two implementations by which a task's line is
opened and closed ([docs/unsafe.md](../../../../docs/unsafe.md)).
