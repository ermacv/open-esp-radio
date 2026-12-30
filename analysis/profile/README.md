# oer-analysis-profile

Which functions a hart was in: the samples of a program counter and the ELF
files they fell into, as a table. It names no vendor, no chip and no sampler.

| In | What |
|---|---|
| `Sample` | an interrupted address, the interrupted return address where it is told, the level |
| `Account` | the ticks of the session and how many of them left no sample |
| `Images` | the ELF files the hart ran, the first that holds an address naming it: an image, its loader, the ROM. A name marks the functions of all but the one asked about |

`Table::of` gives one row a function and level, the most samples first: the
samples in it with what was inlined into it, those of its own source, the
chains inlined into it by DWARF, and who called it. Its `Display` is the text
a program prints.

`Table::owned` counts the samples by owner, where its caller says whose the function of a path
is. A sample is of the innermost function that is somebody's, through what was inlined, and
else of its caller. `names` has a function's path without generic arguments, by which it asks.

**The shares are refused when more than one tick in a hundred left no sample**
(`Table::shares`). A sample is left out when its queue is full, and a queue is
full when the hart is busiest, so what is left out is no random part, and the
table would show the busiest function too small. The counts are printed then
in place of shares, and the reason above them.

**A caller is a guess of the return address register.** It is right in a
function that called nothing since its entry. A return into the function itself is that of
its own last call, and counts as no caller.

```console
cargo test -p oer-analysis-profile
```
