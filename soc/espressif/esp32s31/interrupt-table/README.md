# ESP32-S31 interrupt table

The one interrupt table of the images on [`oer`](../../../../oer/README.md), with what
stands on its rows:

| Part | What |
| --- | --- |
| `InterruptTable`, `Interrupts` | the table and its tokens: each entry's line, level, hart, part, handler and class, which the build compares with the [chip facts](../facts/README.md) |
| `console::open` (`console`) | the USB Serial/JTAG console, its interrupt bound on hart 0 |
| `HartAlarm1` (`second-hart`) | the alarm of hart 1's executor, as it is lent; with the feature the table has hart 1's rows, its own line and that alarm |
| `radio::start` (`station`, `access-point` or `station-and-access-point`) | the [radio](../ieee80211/README.md) in the image's role, or both, on its rows: the data's level and its timer, the MAC's handler, the curve's engine |
| `sampler` (the class `profile`) | the [sampler](../composition/README.md) of the program counter on TIMG1 T0, above every other row, for an image that declares the class: any other has no row of it |
| `radio::Table` | where the network behind the radio runs, among the rest: below the data's level on hart 0, or with `network-on-hart-1` on that hart. A port of the first cannot be lent to hart 1 |
| `radio::Heard` | what the data's level hears of the engine's decisions: in an image of the class `trace` the chains that it sent, in any other nothing |
| `Cycles` (`network`) | the hart's cycle counter as the clock of what a network counts |

A table's symbols have fixed names, so an image has one. This crate lies apart from the
[composition](../composition/README.md) for that reason: every probe links the composition
and declares a table of its own.
