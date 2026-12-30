# What a start leaves

`oer-soc-espressif-family-starts`: the words of reset-retained memory that a start of the chip writes, for whoever comes
after it. It has no hardware access and no `unsafe`: who has the memory writes and reads the words, and this says what
they are.

| Module | Holds |
|---|---|
| `stage` | `BootStage`: the last stage that the boot reached, one word at an address of the chip's facts. The bootstrap writes it, then the runtime; the next bootstrap reads it, and so does the computer by JTAG (`board/device`) |
| `words` | `StartWords`, right below it: the count of the starts and the stage that was found, where each hart stood as it was reset, the slow clock's rate and the PSRAM's read point as this start measured them, what was said on the console, and the step and the reason of a start that refused. The bootstrap alone writes them |

The places are the facts' (`oer-build-chip-boot-chain`'s `second_stage`), and the statics at them are placed by
`retained_static!` of the [staged layout](../contracts/layout/README.md).
