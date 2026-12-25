# ESP32-S31 interrupt table

The one interrupt table of the images on [`oer`](../../../../oer/README.md), with what
stands on its rows:

| Part | What |
| --- | --- |
| `InterruptTable`, `Interrupts` | the table and its tokens. The rows' lines, levels and harts come from `[interrupt-layout]` in the [chip facts](../facts/README.md); each entry's part, handler and class from `src/interrupt_table.in` |
| `console::open` (`console`) | the USB Serial/JTAG console, its interrupt bound on hart 0 |
| `HartAlarm1` (`second-hart`) | the alarm of hart 1's executor, as it is lent; with the feature the table has hart 1's rows, its own line and that alarm |
| `Cycles` (`network`) | the hart's cycle counter as the clock of what a network counts |

A table's symbols have fixed names, so an image has one. This crate lies apart from the
[composition](../composition/README.md) for that reason: every probe links the composition
and declares a table of its own.
