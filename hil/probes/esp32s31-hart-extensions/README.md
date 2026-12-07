# esp32s31-hart-extensions

Which of the ISA extensions the chip facts name (`isa` in
`chips/esp32s31/facts/chip.toml`) the S31's hart 1 executes. The image is
built for the pinned target (`riscv32imafc`); the cases name their
extensions in their own assembly (`.option arch`), so nothing else in the
image uses them. No radio is started. The host program, its cases'
expectations and the verdict are the scenario
[`hart-extensions`](../../scenarios/hart-extensions/README.md); the
messages are the service `oer-hil-services-hart-extensions`.

The image is a staged boot with the boot hart's thread-mode executor, the
RTC watchdog's feed and the HIL console (`console = "hil"`), whose one
endpoint, `hart-extensions/run-case`, runs one case and answers with its
record: the value the case left, four words, how it ended (returned, or
trapped with `mcause`, `mepc` and `mtval`) and the interrupts it took.

Hart 1 runs every case. It adopts its own interrupt context, binds the
software line `FROM_CPU1` (its line 40, level 1) and serves the boot hart's
request slot (`oer_portable_memory::RequestSlot`) in a loop, without an
executor and with `mstatus.MIE` clear. The boot hart's owner posts the
case and waits for the record by its executor's timer, 1 ms at a time, up
to 100 ms; a case hart 1 does not answer in that bound is refused as
`Unanswered`, and so is every later one.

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
| `zcmt-jt-jalt` | `jvt` read, set to the probe's table, `cm.jt 0`, `cm.jalt 32`, `jvt` restored |
| `zifencei-fence.i` | `fence.i` |
| `control-take` | `FROM_CPU1` raised, `MIE` set for two instructions: the interrupt ends the case |
| `zcmp-push-masked` | the line raised, `MIE` = 0, `cm.push {ra, s0}, -16`, `mstatus` read, `cm.pop` |

The last two answer the vendor's flag on sibling chips: "executing
cm.push may re-enable interrupts even when global interrupts are disabled"
(ESP-IDF `Kconfig`, `COMPILER_ENABLE_RISCV_ZCMP`). The raised line is
lowered before `MIE` returns, so its table entry's handler is never
entered.

The Zcmt case's jump table lies in `.rodata` (`.rodata.ext_jvt`), read by
`cm.jt`/`cm.jalt` as data; the psABI places a linker-made table in an
executable section.

```console
cargo hil run hart-extensions --board <board>
```
