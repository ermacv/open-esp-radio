# RV32 instruction decoding

`oer-tools-analysis-riscv-decode` turns instruction bytes into a typed instruction and its
length (2 or 4 bytes), and prints it as assembler text. It has no I/O and no
ELF knowledge and builds for the host and `no_std`; its only dependency is the
pinned rv-asm 0.2.1, which is itself `no_std` and dependency-free. Blobray's
RV32 backend decodes through it.

`decode(bytes, extensions)` returns a `Decoded`, the instruction and its
`Length`, or an `Undecoded` that says why not: no bytes (`Empty`), fewer
bytes than the length the first byte encodes (`Truncated`), an encoding
longer than 32 bits (`LongerThan32Bits`), a reserved encoding or one no
extension of the crate defines (`Outside`), or an encoding whose extensions
lie outside the selected set (`NotSelected`, with the set it `needs`).
`Undecoded::length()` is the length wherever the encoding gives one, so a
reader steps over what it does not decode. A register is `Reg` in the
integer file and `FReg` in the float file, each an
`oer_portable_bounded::Index<32>` made only from the encoding: a five-bit
field is the residue of the shifted word by 32, a compressed form's
three-bit field names `x8`..`x15` (or `f8`..`f15`), a Zcmp saved-register
field `s0`..`s7`, and rv-asm's register, the one boundary to that crate,
enters in the `base` module. `Reg::SP`, `Reg::RA`, `Reg::A0`, `Reg::A1` and
`constant::<N>()` are checked by the build; `get()` indexes a table of 32.
`Extensions::ALL` is
`rv32imafc_zicsr_zifencei_zba_zbb_zbs_zcb_zcmp` without Zcmt; `Extensions::RV32IMAC` is the
base with M, A and C.

`Instruction` has a variant an extension: `I`, `M`, `A`, `F`, `Zicsr`,
`Zba`, `Zbb`, `Zbs`, `Zcmp` and `Zifencei` (`fence.i`, which writes no
register and no memory), and `Unimp` for the encodings guaranteed to
trap. A 16-bit encoding has no variant of its own: a C or Zcb form decodes
to the operation it encodes (`c.lbu` to `I(Lbu)`, `c.zext.b` to
`I(Andi 255)`, `c.not` to `I(Xori -1)`, `c.mul` to `M(Mul)`, `c.sext.b`,
`c.sext.h` and `c.zext.h` to their `Zbb` forms), and its length says it was
compressed. The extensions an encoding needs are named where it is matched,
never derived from the decoded value: a 16-bit `andi` is C's `c.andi` or
Zcb's `c.zext.b`.

rv-asm decodes RV32I with M, A and C; its one type also admits the RV64
forms. The `base` module translates its RV32 forms once into the crate's own
`Base`, `Multiply` and `Atomic`, with the crate's own fields (`fields`:
`Imm`, RV32's 32-bit value, `Fence`, `FenceSet`, `AmoOp` and
`AmoOrdering`), and back to rv-asm's type for the text. The
crate corrects rv-asm's unsigned C.ANDI immediate to the ISA's signed
six-bit value and rejects the reserved C.ADDI16SP with a zero immediate,
which rv-asm decodes, as the
[C extension](https://docs.riscv.org/reference/isa/v20260120/unpriv/c-st-ext.html)
defines them. The `extensions` module decodes the forms rv-asm lacks: the
Zba, Zbb and Zbs integer forms (`Integer<AddressOp>`, `Integer<BasicOp>`,
`Integer<SingleBitOp>`), the Zcb loads, stores and arithmetic, the Zcmp
`cm.push`, `cm.pop`, `cm.popret`, `cm.popretz`, `cm.mvsa01` and `cm.mva01s`
(`Stack`), and the
[Zicsr](https://docs.riscv.org/reference/isa/unpriv/zicsr.html) `csrrw`,
`csrrs`, `csrrc` and their immediate forms (`Csr`; `mret` and `wfi` stay
undecoded). It classifies the Zcmp and Zcb encoding spaces before rv-asm,
which would read the Zcmp space as the D-extension C.FSDSP. `c.sext.b`,
`c.zext.h` and `c.sext.h` also need Zbb, and `c.mul` M. Zcmt table jumps
need the `jvt` CSR and stay undecoded.

The `float` module decodes the single-precision F extension
(`Instruction::F`): `flw`/`fsw` with `C.FLW`, `C.FSW`, `C.FLWSP` and
`C.FSWSP`, the fused multiply-adds and every OP-FP form. Other formats (D, Q,
Zfh), `C.FLD`/`C.FSD` and the reserved rounding modes 5 and 6 stay undecoded.

An instruction answers what it does, each extension's type in its own
module and `Instruction` by one exhaustive match. `writes()` is every
register it writes (`Registers`, both files, never `x0`): the empty set is
"writes nothing", and a Zcmp form names its whole list, `sp` and, for
`cm.popretz`, `a0`. `memory()` is its access (`Memory`): one `Access` at
`base + displacement` whose kind names the register it loads into or
stores from (an AMO and `sc.w` name both), a Zcmp `cm.push` or `cm.pop`
with its list and frame, or none. `Csr::writes_csr()` says whether a CSR
access writes its CSR.

The text of a 16-bit form is the operation it encodes, one rule for C and
Zcb: rv-asm's for base forms, which prints compressed forms expanded and uses
its aliases (`li`, `mv`, `ret`, `j`, `nop`), and the assembler's for the
other forms. It is versioned with the crate, not a parsing interface:
consumers read the typed instruction.

The `llvm_reference` test checks the accepted encoding space against the
`llvm-objdump` of the pinned toolchain's `llvm-tools`: every 16-bit encoding,
and every major opcode, `funct3` and bits 31:20 with sampled register fields.
It runs with the crate's tests, in a few seconds. It compares which encodings
decode, not their text, so a Zcb form printed as its operation reads as
before. It names the expected differences: privileged instructions
(`mret`, `wfi`, …) are not decoded, FENCE decodes with the reserved `rd`,
`rs1` and `fm` values base implementations ignore, FENCE.I with the
reserved `imm`, `rs1` and `rd` values they ignore, and `cm.mvsa01` with equal registers
is reserved.

```console
cargo test -p oer-tools-analysis-riscv-decode
```
