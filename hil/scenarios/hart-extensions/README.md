# hart-extensions

The host program over the probe
[`esp32s31-hart-extensions`](../../probes/esp32s31-hart-extensions/README.md):
which of the ISA extensions the chip facts name the S31's hart 1
executes. Each case asks the image to run one instruction on hart 1 and
judges the record it answers.

A record that ended in an exception is `illegal` when its exception code
(the low 12 bits of `mcause`) is 2 and a `fault` otherwise; either fails the
case. An interrupt ends only `control-take` as expected.

| Case | Passes when |
|---|---|
| `misa` | answered (the value is `misa`) |
| `zba-sh1add` | 11 |
| `zbb-clz` | 15 |
| `zbs-bset` | `0x80000000` |
| `zcb-c.mul`, `zcb-c.lbu` | 42; `0x33` |
| `zcmp-push-order` | the words `ra`, `s0`, `s1`, `s2` (Zc 1.0.4: stored from `sp - 4` down, the highest saved register first), and `s0`–`s2` and `sp` restored |
| `zcmp-popret` | the callee's `a0` and the caller's `s0` |
| `zcmp-popretz` | `a0` = 0 and the caller's `s0` |
| `zcmp-mva01s`, `zcmp-mvsa01` | the pair moved |
| `zifencei-fence.i` | executed |
| `control-take` | ended by an interrupt, one taken |
| `zcmp-push-masked` | returned, `MIE` still 0 after the push, no interrupt, the line still raised |
| `registers-hart-0`, `registers-hart-1` | `misa` and `mhartid` read, the number that is no register's ends in an illegal instruction, and no read ends otherwise; what each register read, or that it is absent, is the record |
| `mtvt-low-bits` | returned, no interrupt, and `mtvt` after its restore equal to the address before; the value read back is a record (`reported`), the fact of which of its low bits `mtvt` keeps |
| `misaligned-hart-0`, `misaligned-hart-1` | each load gives the octets of its place and each store changes them alone, and none traps, at every misalignment inside a line of 64 octets and over the end of a word, a line and a page, in SRAM, the PSRAM and, loads alone, the flash; the cycles of 32 in a row, and what a word over the end of each memory left, are the record |

A failed case refutes the chip facts' claim for its extension or for its misaligned accesses (`misaligned-access`), or, for
`zcmp-push-masked`, shows the vendor's warning on hart 1. Every record is a
measure of the results file, with its verdict, and for a trap its code and
whether it was an interrupt.

Run it with `cargo hil run hart-extensions --board <board>` under a lease.
