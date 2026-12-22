# RV32 instruction decoding

`oer-analysis-riscv-decode` turns instruction bytes into a typed instruction and its
length (2 or 4 bytes), and prints it as assembler text. It has no I/O and no
ELF knowledge and builds for the host and `no_std`; it decodes every form
itself (its dependencies are the workspace's bounded index and ISA
constants, and `oer-portable-values-address-space` for the positions a value
reads: an instruction's `Length` is the `Offset` of the next one). Blobray's RV32 backend decodes through it.

`decode(bytes, extensions)` returns a `Decoded`, the instruction and its
`Length`, or an `Undecoded` that says why not: no bytes (`Empty`), fewer
bytes than the length the first byte encodes (`Truncated`), an encoding
longer than 32 bits (`LongerThan32Bits`), a reserved encoding or one no
extension of the crate defines (`Outside`), or an encoding whose extensions
lie outside the selected set (`NotSelected`, with the set it `needs`).
`Undecoded::length()` is the length wherever the encoding gives one, so a
reader steps over what it does not decode. A register is `Reg` in the
integer file and `FReg` in the float file, each an
`oer_portable_values_bounded::Index<32>` made only from the encoding: a five-bit
field is the residue of the shifted word by 32, a compressed form's
three-bit field names `x8`..`x15` (or `f8`..`f15`), a Zcmp saved-register
field `s0`..`s7`. `Reg::SP`, `Reg::RA`, `Reg::A0`, `Reg::A1` and
`constant::<N>()` are checked by the build; `get()` indexes a table of 32.
An extension is a member of `Extension`, made a set's member by
`oer_portable_values_bounded::members!`; a set of them is `Extensions`
(`Set<Extension>`), the base alone the empty set, and a reader names the
members (`Extension::C`, `set.contains(Extension::Zcmt)`). The crate
names no set of its own: a reader decodes by the set of the file it reads
(`FileSet::read`), and a file that declares none is read by the set its
caller names.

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

Each extension is a module with its forms, its encodings and their
sources, its text and its effects, and no module names another
extension's encodings:
- `base` (RV32I's `Base`, with `Fence` and `FenceSet`), `multiply` (M's
  `Multiply`), `atomic` (A's `Atomic`, `AmoOp`, `AmoOrdering`);
- `compressed` (C, whose forms expand into `Base`: C.ANDI's immediate is
  signed and C.ADDI16SP, C.ADDI4SPN and C.LUI with a zero immediate are
  reserved, as the
  [C extension](https://docs.riscv.org/reference/isa/v20260120/unpriv/c-st-ext.html)
  defines them; the all-zero half is its illegal instruction, `unimp`);
- `float` (F, below);
- `zba`, `zbb` and `zbs` (`Integer<AddressOp>`, `Integer<BasicOp>`,
  `Integer<SingleBitOp>`);
- `zicsr` ([Zicsr](https://docs.riscv.org/reference/isa/unpriv/zicsr.html)'s
  `csrrw`, `csrrs`, `csrrc` and their immediate forms, `Csr`; and the
  assembler's `unimp`, a write of the read-only `cycle`);
- `zifencei` (`fence.i`);
- `zcb` (the 16-bit loads, stores and arithmetic, each decoded to the base,
  Zbb or M form it encodes: `c.sext.b`, `c.zext.h` and `c.sext.h` also need
  Zbb, and `c.mul` M);
- `zcmp` (`cm.push`, `cm.pop`, `cm.popret`, `cm.popretz`, `cm.mvsa01` and
  `cm.mva01s`, `Stack`);
- `zcmt` (the table jumps, recognised and not decoded: they need the `jvt`
  CSR's table);
- `privileged` (the trap returns `mret`, `sret`, `dret`, and `wfi`, whose
  flow is the next instruction's; none needs an extension).

What they share is named as shared: `fields` (`Imm`, RV32's 32-bit value,
and the reading of an immediate's scattered bits), `integer` (the
`dest = left op right` shape of the three bit-manipulation parts and its
text), `reg` (the registers and their ABI names) and `extensions`, the order
in which the extensions are asked. That order sorts the Zcb, Zcmt and Zcmp
spaces out before C, whose map gives them to other forms (the Zcmp space to
the D extension's C.FSDSP); the dispatch names no encoding.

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
Zcb: for base forms the crate's own spelling, which prints compressed forms
expanded and uses the aliases `li`, `mv`, `ret`, `j`, `nop`, `fence.tso` and
`pause`, and the assembler's for the other forms. It is versioned with the crate, not a parsing interface:
consumers read the typed instruction.

The `llvm_reference` test checks the accepted encoding space against the
`llvm-objdump` of the pinned toolchain's `llvm-tools`: every 16-bit encoding,
and every major opcode, `funct3` and bits 31:20 with sampled register fields.
It runs with the crate's tests, in a few seconds. It compares which encodings
decode, not their text, so a Zcb form printed as its operation reads as
before. It names the expected differences: privileged instructions but
the trap returns and `wfi` (`sfence.vma`, …) are not decoded, FENCE decodes with the reserved `rd`,
`rs1` and `fm` values base implementations ignore, FENCE.I with the
reserved `imm`, `rs1` and `rd` values they ignore, and `cm.mvsa01` with equal registers
is reserved.

```console
cargo test -p oer-analysis-riscv-decode
```

Under `test-support` the crate encodes the base, M and A forms
(`Instruction::encode`, `Base::encode`, `Multiply::encode`,
`Atomic::encode`), for the tests of other packages that write programs
(`oer-analysis-riscv-execute`'s). An immediate's format is stated once,
as its pieces (`immediate!`), and read and written from that statement. The
`encoder` unit test holds the encoder by the pinned `llvm-objdump`: one word
of every form, whose text LLVM prints from it (`-M no-aliases`) is written
from the form's fields, and which decodes back to the form. Both tests reach
`llvm-objdump` through `tests/support/objdump.rs`.
