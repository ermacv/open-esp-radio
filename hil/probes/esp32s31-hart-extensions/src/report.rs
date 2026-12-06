//! What each case expects, its verdict and its console line, checked on
//! the host. The assembly (`cases.rs`) and these expectations share the
//! marks below through `const` operands.

/// The value a case loads into `s0` before its instruction.
pub const S0_MARK: u32 = 0x5a00_0008;
/// The value a case loads into `s1`.
pub const S1_MARK: u32 = 0x5a00_0009;
/// The value a case loads into `s2`.
pub const S2_MARK: u32 = 0x5a00_0012;
/// The value a case loads into `ra` before a push.
pub const RA_MARK: u32 = 0x5a00_0001;
/// What the returning pops' callee leaves in `a0` before its pop.
pub const CALLEE_A0: u32 = 0x1234;
/// The byte array `c.lbu` reads its second byte from.
pub const LBU_WORD: u32 = 0x1122_3344;
/// What the `cm.jt` target writes.
pub const JT_MARK: u32 = 0x6a;
/// What the `cm.jalt` target writes.
pub const JALT_MARK: u32 = 0x6b;
/// `mstatus.MIE`.
pub const MSTATUS_MIE: u32 = 1 << 3;
/// `mcause` of an illegal instruction (privileged ISA, table 3.6).
pub const ILLEGAL_INSTRUCTION: u32 = 2;

/// One case: one extension's instruction, or the order or masking a
/// sibling chip's flag names.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Case {
    /// `csrr misa`: reported, nothing expected.
    Misa,
    /// Zba `sh1add`: 3 << 1 + 5.
    Zba,
    /// Zbb `clz` of bit 16 alone.
    Zbb,
    /// Zbs `bset` of bit 31 in zero.
    Zbs,
    /// Zcb `c.mul` 7 × 6.
    ZcbMul,
    /// Zcb `c.lbu` of byte 1 of [`LBU_WORD`].
    ZcbLbu,
    /// `cm.push {ra, s0-s2}, -16`, its four words read at `sp + 0, 4, 8,
    /// 12`, then `cm.pop` back: the value is 1 when the pop restored the
    /// three registers and `sp`.
    Push,
    /// A callee's `cm.popret {ra, s0}, 16`: the value is its `a0`, word 0
    /// the caller's `s0` after the return.
    PopRet,
    /// A callee's `cm.popretz {ra, s0}, 16` over `a0` = [`CALLEE_A0`].
    PopRetZ,
    /// `cm.mva01s s0, s1`: words 0 and 1 are `a0` and `a1`.
    MoveToArguments,
    /// `cm.mvsa01 s0, s1`: words 0 and 1 are `s0` and `s1`.
    MoveToSaved,
    /// Zcmt: `cm.jt 0` and `cm.jalt 32` through the probe's table, `jvt`
    /// restored: words 0 and 1 are the targets' marks, word 2 `jvt` read
    /// back after its restore, word 3 `jvt` before the case.
    TableJump,
    /// Zifencei `fence.i`: the value is 1 past it.
    FenceI,
    /// The control of the two below: a raised line is taken while `MIE`
    /// is set for two instructions, so the probe sees a take.
    Control,
    /// `cm.push` at `MIE` = 0 with the line raised: the value is `mstatus`
    /// read after the push; word 0 whether the line was still raised.
    PushMasked,
}

impl Case {
    /// Every case, in the order the probe runs them.
    pub const ALL: [Case; 15] = [
        Case::Misa,
        Case::Zba,
        Case::Zbb,
        Case::Zbs,
        Case::ZcbMul,
        Case::ZcbLbu,
        Case::Push,
        Case::PopRet,
        Case::PopRetZ,
        Case::MoveToArguments,
        Case::MoveToSaved,
        Case::TableJump,
        Case::FenceI,
        Case::Control,
        Case::PushMasked,
    ];

    /// The case's name on its line.
    pub const fn name(self) -> &'static str {
        match self {
            Case::Misa => "misa",
            Case::Zba => "zba-sh1add",
            Case::Zbb => "zbb-clz",
            Case::Zbs => "zbs-bset",
            Case::ZcbMul => "zcb-c.mul",
            Case::ZcbLbu => "zcb-c.lbu",
            Case::Push => "zcmp-push-order",
            Case::PopRet => "zcmp-popret",
            Case::PopRetZ => "zcmp-popretz",
            Case::MoveToArguments => "zcmp-mva01s",
            Case::MoveToSaved => "zcmp-mvsa01",
            Case::TableJump => "zcmt-jt-jalt",
            Case::FenceI => "zifencei-fence.i",
            Case::Control => "control-take",
            Case::PushMasked => "zcmp-push-masked",
        }
    }
}

/// A trap the probe's handler took in place of the case's end.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Trap {
    pub cause: u32,
    pub pc: u32,
    pub value: u32,
}

/// What one case left.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Run {
    pub value: u32,
    pub words: [u32; 4],
    /// The exception that ended the case, if one did.
    pub trap: Option<Trap>,
    /// Interrupts the probe's handler took during the case.
    pub interrupts: u32,
}

/// A case's verdict.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Verdict {
    /// The instruction ran and left what the specification says.
    Expected,
    /// The instruction ran and left something else.
    Unexpected,
    /// The hart refused the instruction as illegal.
    Illegal,
    /// Another exception ended the case.
    Fault,
    /// Reported only: the case expects nothing.
    Reported,
}

impl Verdict {
    pub const fn name(self) -> &'static str {
        match self {
            Verdict::Expected => "expected",
            Verdict::Unexpected => "unexpected",
            Verdict::Illegal => "illegal",
            Verdict::Fault => "fault",
            Verdict::Reported => "reported",
        }
    }
}

/// The verdict of `run` for `case`.
pub fn verdict(case: Case, run: &Run) -> Verdict {
    match run.trap {
        Some(trap) if trap.cause == ILLEGAL_INSTRUCTION => return Verdict::Illegal,
        Some(_) => return Verdict::Fault,
        None => {}
    }
    let [w0, w1, w2, w3] = run.words;
    let expected = match case {
        Case::Misa => return Verdict::Reported,
        Case::Zba => run.value == 11,
        Case::Zbb => run.value == 15,
        Case::Zbs => run.value == 0x8000_0000,
        Case::ZcbMul => run.value == 42,
        Case::ZcbLbu => run.value == (LBU_WORD >> 8) & 0xff,
        // Zc 1.0.4, `cm.push`: the list is stored from `sp - 4` down, the
        // highest saved register first and `ra` last.
        Case::Push => run.value == 1 && run.words == [RA_MARK, S0_MARK, S1_MARK, S2_MARK],
        Case::PopRet => run.value == CALLEE_A0 && w0 == S0_MARK,
        Case::PopRetZ => run.value == 0 && w0 == S0_MARK,
        Case::MoveToArguments => w0 == S0_MARK && w1 == S1_MARK,
        Case::MoveToSaved => w0 == S0_MARK && w1 == S1_MARK,
        Case::TableJump => w0 == JT_MARK && w1 == JALT_MARK && w2 == w3,
        Case::FenceI => run.value == 1,
        Case::Control => run.interrupts >= 1,
        Case::PushMasked => run.value & MSTATUS_MIE == 0 && run.interrupts == 0 && w0 == 1,
    };
    if expected {
        Verdict::Expected
    } else {
        Verdict::Unexpected
    }
}

/// The case's console line.
pub fn line(case: Case, run: &Run, line: &mut Line) {
    line.text("OER-PROBE hart-extensions ")
        .text(case.name())
        .text(" ")
        .text(verdict(case, run).name());
    match run.trap {
        Some(trap) => {
            line.text(" mcause=")
                .hex(trap.cause)
                .text(" mepc=")
                .hex(trap.pc)
                .text(" mtval=")
                .hex(trap.value);
        }
        None => {
            line.text(" value=").hex(run.value).text(" words=");
            let [w0, w1, w2, w3] = run.words;
            line.hex(w0)
                .text(",")
                .hex(w1)
                .text(",")
                .hex(w2)
                .text(",")
                .hex(w3);
        }
    }
    line.text(" interrupts=").number(u64::from(run.interrupts));
}

/// One console line, cut at its capacity.
pub struct Line {
    bytes: [u8; 192],
    length: usize,
}

impl Line {
    pub const fn new() -> Self {
        Self {
            bytes: [0; 192],
            length: 0,
        }
    }

    pub fn text(&mut self, text: &str) -> &mut Self {
        for &byte in text.as_bytes() {
            self.push(byte);
        }
        self
    }

    pub fn number(&mut self, value: u64) -> &mut Self {
        let mut digits = [0_u8; 20];
        let mut rest = value;
        let mut count = 0_usize;
        loop {
            if let Some(digit) = digits.get_mut(count) {
                *digit = b'0'.wrapping_add((rest % 10) as u8);
            }
            count = count.saturating_add(1);
            rest /= 10;
            if rest == 0 || count == digits.len() {
                break;
            }
        }
        for &digit in digits.iter().take(count).rev() {
            self.push(digit);
        }
        self
    }

    /// `0x` and eight lower-case hexadecimal digits.
    pub fn hex(&mut self, value: u32) -> &mut Self {
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        self.push(b'0');
        self.push(b'x');
        for shift in [28, 24, 20, 16, 12, 8, 4, 0] {
            let nibble = value.wrapping_shr(shift) & 0xf;
            self.push(DIGITS.get(nibble as usize).copied().unwrap_or(b'?'));
        }
        self
    }

    /// The line ended with CR LF.
    pub fn end(&mut self) -> &[u8] {
        self.push(b'\r');
        self.push(b'\n');
        self.as_bytes()
    }

    pub fn as_bytes(&self) -> &[u8] {
        self.bytes.get(..self.length).unwrap_or(&[])
    }

    fn push(&mut self, byte: u8) {
        if let Some(slot) = self.bytes.get_mut(self.length) {
            *slot = byte;
            self.length = self.length.saturating_add(1);
        }
    }
}

#[cfg(test)]
mod tests;
