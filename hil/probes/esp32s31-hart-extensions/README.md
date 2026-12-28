# esp32s31-hart-extensions

Which of the ISA extensions the chip facts name (`isa` in
`soc/espressif/esp32s31/facts/chip.toml`) the S31's hart 1 executes. The image
pipeline compiles the whole image with the facts' extensions
(`build/image/build/README.md`, "The harts' extensions"); the cases write
each instruction themselves in their own assembly (`.option arch`), so
that each is checked whatever the compiler chooses to emit. No radio is
started. The host program, its cases'
expectations and the verdict are the scenario
[`hart-extensions`](../../scenarios/hart-extensions/README.md); the
messages are the service `oer-hil-services-hart-extensions`.

The image is a staged boot with the boot hart's thread-mode executor, the
RTC watchdog's feed and the HIL console (`console = "hil"`), whose one
endpoint, `hart-extensions/run-case`, runs one case and answers with its
record: the value the case left, four words, how it ended (returned, or
trapped with `mcause`, `mepc` and `mtval`) and the interrupts it took.

Hart 1 runs every case. It adopts its own interrupt context, binds the
software line `FROM_CPU2` (its line 41, level 1) and looks for the boot hart's
questions (`oer_portable_memory_hand_over::exchange`) in a loop, without an
executor and with `mstatus.MIE` clear. The boot hart's owner asks the
case and waits for the record by its executor's timer, 1 ms at a time, up
to 100 ms; a case hart 1 does not answer in that bound is refused as
`Unanswered`, and so is a later one while hart 1 is held in it. An answer that
comes late is let go, and the next case runs.

A case runs between `ext_mask` (`MIE` cleared) and `ext_unmask`. It saves
its registers, installs the probe's trap handler (`mtvec`, and `mtvt` with
every entry naming the same handler, `mscratch` its record), runs its
instruction and puts the three CSRs back. A trap ends the case and is
recorded: an exception, or an interrupt, which is also counted and
returned from with `MIE` clear. The record's `mcause` is the CSR's whole
word; the host reads its interrupt bit and its exception code.

| Case | Instruction |
|---|---|
| `misa` | `csrr misa` |
| `zba-sh1add` | `sh1add` of 3 and 5 |
| `zbb-clz` | `clz` of `0x10000` |
| `zbs-bset` | `bset` of bit 31 in 0 |
| `zcb-c.mul`, `zcb-c.lbu` | `c.mul` 7 × 6; `c.lbu` of byte 1 of `0x11223344` |
| `zcmp-push-order` | `cm.push {ra, s0-s2}, -16`, the four words read at `sp + 0, 4, 8, 12`, then `cm.pop` |
| `zcmp-popret`, `zcmp-popretz` | a callee's `cm.popret {ra, s0}, 16`; `cm.popretz` over `a0` = `0x1234` |
| `zcmp-mva01s`, `zcmp-mvsa01` | `cm.mva01s s0, s1`; `cm.mvsa01 s0, s1` |
| `zifencei-fence.i` | `fence.i` |
| `control-take` | `FROM_CPU2` raised, `MIE` set for two instructions: the interrupt ends the case |
| `zcmp-push-masked` | the line raised, `MIE` = 0, `cm.push {ra, s0}, -16`, `mstatus` read, `cm.pop` |
| `mtvt-low-bits` | at `MIE` = 0, `mtvt` read (the probe's table), written with bits 0 to 11 set, read back, written back and read again |

`mtvt-low-bits` answers which of `mtvt`'s low bits the hart keeps: CLIC v0.9
(`clic.adoc:815-825`) has bits 0 to 5 WARL-zero; the rest is the chip's.
With `MIE` clear no interrupt is vectored while the ones stand, and an
exception enters through `mtvec`.

`control-take` and `zcmp-push-masked` answer the vendor's flag on sibling chips: "executing
cm.push may re-enable interrupts even when global interrupts are disabled"
(ESP-IDF `Kconfig`, `COMPILER_ENABLE_RISCV_ZCMP`). The raised line is
lowered before `MIE` returns, so its table entry's handler is never
entered.

`hart-extensions/read-register` reads one register of the service's table (`registers!`) by one
`csrr`, on either hart: hart 1 as it runs a case, hart 0 by itself while hart 1 has none. A
register that the hart has not ends in an illegal instruction. The table begins with two that
are there and a number that is no register's.

`hart-extensions/reach` makes one load or store of a half, a word or an `f32` at an address that
the host names, on either hart, under the same trap handler; a store only into the probe's two
buffers, one in SRAM and one that lies over the end of a page of the mapping in the PSRAM
(`hart-extensions/buffers/get` tells where). It reads the octets around the place one by one
behind the access, and times 32 such accesses in a row. A refused access is told some instructions
late, so 32 instructions pass behind it before the case ends. For comparison it makes the
same by octets, as our compiler does where it holds a misaligned access for none.

The probe executes no Zcmt table jump (`cm.jt`, `cm.jalt`): the image
pipeline refuses an image that holds one.

```console
cargo hil run hart-extensions --board <board>
```
