# esp32s31-hart-extensions

Which of the ISA extensions the chip facts name (`isa` in
`chips/esp32s31/facts/chip.toml`) the S31's boot hart executes. The image is
built for the pinned target (`riscv32imafc`); the cases name their
extensions in their own assembly (`.option arch`), so nothing else in the
image uses them. No radio is started.

The image is a staged boot with the boot hart's thread-mode executor, the
system timer and the RTC watchdog's feed. Its one other task runs the cases
in order, each between `ext_mask` (`mstatus.MIE` cleared) and `ext_unmask`.
A case saves its registers, installs the probe's trap handler (`mtvec`, and
`mtvt` with every entry naming the same handler, `mscratch` its record),
runs its instruction and puts the three CSRs back. An exception ends the
case and is its result (`mcause`, `mepc`, `mtval`): an illegal instruction
is the verdict `illegal`, never a fault of the run. An interrupt is counted
and returned from with `MIE` clear.

| Case | Instruction | Expected |
|---|---|---|
| `misa` | `csrr misa` | reported only |
| `zba-sh1add` | `sh1add` of 3 and 5 | 11 |
| `zbb-clz` | `clz` of `0x10000` | 15 |
| `zbs-bset` | `bset` of bit 31 in 0 | `0x80000000` |
| `zcb-c.mul`, `zcb-c.lbu` | `c.mul` 7 × 6; `c.lbu` of byte 1 of `0x11223344` | 42; `0x33` |
| `zcmp-push-order` | `cm.push {ra, s0-s2}, -16`, the four words read at `sp + 0, 4, 8, 12`, then `cm.pop` | `ra`, `s0`, `s1`, `s2` (Zc 1.0.4: stored from `sp - 4` down, the highest saved register first); `s0`–`s2` and `sp` restored |
| `zcmp-popret` | a callee's `cm.popret {ra, s0}, 16` | returns, with its `a0` and the caller's `s0` |
| `zcmp-popretz` | a callee's `cm.popretz {ra, s0}, 16` over `a0` = `0x1234` | returns with `a0` = 0 and the caller's `s0` |
| `zcmp-mva01s`, `zcmp-mvsa01` | `cm.mva01s s0, s1`; `cm.mvsa01 s0, s1` | the pair moved |
| `zcmt-jt-jalt` | `jvt` read, set to the probe's table, `cm.jt 0`, `cm.jalt 32`, `jvt` restored | both targets ran; `jvt` read back equal to its value before |
| `zifencei-fence.i` | `fence.i` | executes |
| `control-take` | the software line `FromCpu1` (CPU line 18, level 1) raised, `MIE` set for two instructions | the handler counts the take: the case below can see one |
| `zcmp-push-masked` | the line raised, `MIE` = 0, `cm.push {ra, s0}, -16`, `mstatus` read, `cm.pop` | `MIE` still 0, no take, the line still raised |

The last two answer the vendor's flag on sibling chips: "executing
cm.push may re-enable interrupts even when global interrupts are disabled"
(ESP-IDF `Kconfig`, `COMPILER_ENABLE_RISCV_ZCMP`). The raised line is lowered
before `MIE` returns, so its table entry's handler is never entered.

Each case prints one line:

```text
OER-PROBE hart-extensions zba-sh1add expected value=0x0000000b words=0x00000000,0x00000000,0x00000000,0x00000000 interrupts=0
OER-PROBE hart-extensions zcmp-popret illegal mcause=0x00000002 mepc=0x42001234 mtval=0x0000be42 interrupts=0
```

The verdict is one of `expected`, `unexpected`, `illegal`, `fault` (any
other exception) or `reported`. `OER-RESULT: pass hart-extensions` means
every case ran to its line and the control saw its take; it states nothing
about the hart's extensions, which are the lines.

```console
cargo fw build esp32s31-hart-extensions
cargo fw run esp32s31-hart-extensions --board <board>
```
