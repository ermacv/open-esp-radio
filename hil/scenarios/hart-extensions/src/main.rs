//! Which of the ISA extensions the chip facts name (`isa` in
//! `soc/espressif/esp32s31/facts/chip.toml`) the S31's hart 1 executes, over the
//! probe `esp32s31-hart-extensions`: one case of each instruction, run on
//! hart 1 under the probe's own trap handler. Each case's record is its
//! measure; the case passes when the record is the one the specification
//! gives, and `misa` passes when it is read. A failed case refutes the
//! chip facts' claim for its extension, or, for the two masking cases, the
//! order the vendor's flag warns of.
#![forbid(unsafe_code)]

mod misaligned;

use std::time::Duration;

use oer_hil_host_harness::{Case, Cx, Failure, Scenario};
use oer_hil_services_hart_extensions::{
    CALLEE_A0, Case as Instruction, End, LBU_WORD, MSTATUS_MIE, RA_MARK, REGISTERS, Ran,
    ReadRegister, Record, Request, RunCase, S0_MARK, S1_MARK, S2_MARK, Which,
};
use oer_protocols_host_link_wire::Service as _;

const SCENARIO: Scenario = Scenario::new(
    "hart-extensions",
    "esp32s31-hart-extensions",
    &[Request::KEYS],
);

/// One case's answer: a case runs in microseconds on hart 1.
const ANSWER: Duration = Duration::from_secs(5);

/// `mcause`'s interrupt bit (privileged ISA, `mcause`).
const INTERRUPT: u32 = 1 << 31;
/// `mcause`'s exception code: its low 12 bits (privileged ISA, `mcause`;
/// CLIC, `mcause.exccode`).
const CODE: u32 = 0xfff;
/// The exception code of an illegal instruction (privileged ISA, table
/// 3.6).
const ILLEGAL_INSTRUCTION: u32 = 2;

/// Each scenario case, with its instruction.
macro_rules! cases {
    ($($function:ident: $name:literal => $instruction:expr;)*) => {
        $(
            fn $function(cx: &mut Cx<'_>) -> Result<(), Failure> {
                run($name, $instruction, cx)
            }
        )*
        const CASES: &[Case] = &[
            $(Case { name: $name, run: $function },)*
            Case { name: "data-bus-windows", run: windows },
            Case { name: "registers-hart-0", run: |cx| registers(cx, Which::Hart0) },
            Case { name: "registers-hart-1", run: |cx| registers(cx, Which::Hart1) },
            Case { name: "misaligned-hart-0", run: |cx| misaligned::run(cx, Which::Hart0) },
            Case { name: "misaligned-hart-1", run: |cx| misaligned::run(cx, Which::Hart1) },
        ];
    };
}

cases! {
    misa: "misa" => Instruction::Misa;
    zba: "zba-sh1add" => Instruction::Zba;
    zbb: "zbb-clz" => Instruction::Zbb;
    zbs: "zbs-bset" => Instruction::Zbs;
    zcb_mul: "zcb-c.mul" => Instruction::ZcbMul;
    zcb_lbu: "zcb-c.lbu" => Instruction::ZcbLbu;
    push: "zcmp-push-order" => Instruction::Push;
    popret: "zcmp-popret" => Instruction::PopRet;
    popretz: "zcmp-popretz" => Instruction::PopRetZ;
    mva01s: "zcmp-mva01s" => Instruction::MoveToArguments;
    mvsa01: "zcmp-mvsa01" => Instruction::MoveToSaved;
    fence_i: "zifencei-fence.i" => Instruction::FenceI;
    control: "control-take" => Instruction::Control;
    push_masked: "zcmp-push-masked" => Instruction::PushMasked;
    mtvt_low: "mtvt-low-bits" => Instruction::MtvtLowBits;
}

fn main() -> oer_hil_host_harness::Main {
    oer_hil_host_harness::main(&SCENARIO, &[oer_hil_host_harness::Group::any(CASES)])
}

/// What a read of a register showed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Register {
    There(u32),
    Absent,
    /// Neither: another exception, or an interrupt.
    Unknown,
}

fn seen(record: &Record) -> Register {
    match record.end {
        End::Returned if record.interrupts == 0 => Register::There(record.value),
        End::Trapped { cause, .. }
            if cause & INTERRUPT == 0 && cause & CODE == ILLEGAL_INSTRUCTION =>
        {
            Register::Absent
        }
        End::Returned | End::Trapped { .. } => Register::Unknown,
    }
}

/// Why the reads of hart `hart` say nothing of the others; none where the known ones are right.
fn unsound(hart: Which, registers: &[(&str, Register)]) -> Option<String> {
    let number = match hart {
        Which::Hart0 => 0,
        Which::Hart1 => 1,
    };
    let right = |(name, seen): &(&str, Register)| match (*name, seen) {
        ("misa", seen) => matches!(seen, Register::There(isa) if *isa != 0),
        ("mhartid", seen) => *seen == Register::There(number),
        ("absent", seen) => *seen == Register::Absent,
        (_, seen) => *seen != Register::Unknown,
    };
    let wrong: Vec<_> = registers.iter().filter(|read| !right(read)).collect();
    (!wrong.is_empty() || registers.len() != REGISTERS.len()).then(|| format!("{wrong:?}"))
}

/// Read every register once on `hart`.
fn windows(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut kinds = vec![0xff_u8];
    // Off, at each arbitration; forward and jumping.
    for arbitration in 0..3_u8 {
        kinds.extend([arbitration << 3, arbitration << 3 | 1]);
    }
    // On at 0, by each value of the bits.
    for bits in 0..8_u8 {
        kinds.extend([bits << 5 | 4, bits << 5 | 5]);
    }
    // On at 1: four rounds, then a hundred; and a hundred at 0 beside.
    kinds.extend([
        6,
        7,
        1 << 3 | 4,
        1 << 3 | 5,
        1 << 3 | 6,
        1 << 3 | 7,
        1 << 3 | 6,
        1 << 3 | 7,
    ]);
    for kind in kinds {
        let window = cx.call(oer_hil_services_hart_extensions::AskWindow { kind }, ANSWER)?;
        cx.measure(format!("ahead-{kind}"), serde_json::json!(window.numbers));
    }
    Ok(())
}

fn registers(cx: &mut Cx<'_>, hart: Which) -> Result<(), Failure> {
    let mut read = Vec::new();
    for ((name, _), at) in REGISTERS.iter().zip(0_u8..) {
        match cx.call(ReadRegister { hart, at }, ANSWER)? {
            Ran::Done(record) => read.push((*name, seen(&record))),
            Ran::Refused(refusal) => {
                return Err(Failure::Incomplete(format!("{name}: refused {refusal:?}")));
            }
        }
    }
    let told: serde_json::Map<_, _> = read
        .iter()
        .map(|(name, seen)| {
            let seen = match seen {
                Register::There(value) => format!("{value:#010x}"),
                other => format!("{other:?}").to_lowercase(),
            };
            ((*name).to_owned(), seen.into())
        })
        .collect();
    cx.measure(format!("registers-{hart:?}").to_lowercase(), told.into());
    unsound(hart, &read).map_or(Ok(()), |why| Err(Failure::Fail(why)))
}

/// A case's verdict.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Verdict {
    /// The instruction ran and left what the specification gives.
    Expected,
    /// The instruction ran and left something else.
    Unexpected,
    /// The hart refused the instruction as illegal.
    Illegal,
    /// Another exception ended the case.
    Fault,
    /// Read only: the case expects nothing.
    Reported,
}

/// The verdict of `record` for `instruction`.
fn verdict(instruction: Instruction, record: &Record) -> Verdict {
    let taken = match record.end {
        End::Trapped { cause, .. } if cause & INTERRUPT == 0 => {
            return if cause & CODE == ILLEGAL_INSTRUCTION {
                Verdict::Illegal
            } else {
                Verdict::Fault
            };
        }
        End::Trapped { .. } => true,
        End::Returned => false,
    };
    let value = record.value;
    let [w0, w1, w2, _] = record.words;
    let expected = match instruction {
        // An interrupt ends only the control: in any other case `MIE` was
        // set where the case holds it clear.
        Instruction::Control => taken && record.interrupts == 1,
        _ if taken => false,
        Instruction::Misa => return Verdict::Reported,
        Instruction::Zba => value == 11,
        Instruction::Zbb => value == 15,
        Instruction::Zbs => value == 0x8000_0000,
        Instruction::ZcbMul => value == 42,
        Instruction::ZcbLbu => value == (LBU_WORD >> 8) & 0xff,
        // Zc 1.0.4, `cm.push`: the list is stored from `sp - 4` down, the
        // highest saved register first and `ra` last.
        Instruction::Push => value == 1 && record.words == [RA_MARK, S0_MARK, S1_MARK, S2_MARK],
        Instruction::PopRet => value == CALLEE_A0 && w0 == S0_MARK,
        Instruction::PopRetZ => value == 0 && w0 == S0_MARK,
        Instruction::MoveToArguments | Instruction::MoveToSaved => w0 == S0_MARK && w1 == S1_MARK,
        Instruction::FenceI => value == 1,
        Instruction::PushMasked => value & MSTATUS_MIE == 0 && record.interrupts == 0 && w0 == 1,
        // What the hart keeps of the ones is the record; the address
        // written back is the case's own check.
        Instruction::MtvtLowBits if w2 == w0 => return Verdict::Reported,
        Instruction::MtvtLowBits => false,
    };
    if expected {
        Verdict::Expected
    } else {
        Verdict::Unexpected
    }
}

/// The record as measured: what the case left and, for a trap, its
/// exception code and whether it was an interrupt.
fn measured(record: &Record, verdict: Verdict) -> serde_json::Value {
    let end = match record.end {
        End::Returned => serde_json::json!("returned"),
        End::Trapped { cause, pc, value } => serde_json::json!({
            "mcause": format!("{cause:#010x}"),
            "interrupt": cause & INTERRUPT != 0,
            "code": cause & CODE,
            "mepc": format!("{pc:#010x}"),
            "mtval": format!("{value:#010x}"),
        }),
    };
    serde_json::json!({
        "verdict": format!("{verdict:?}").to_lowercase(),
        "value": format!("{:#010x}", record.value),
        "words": record.words.map(|word| format!("{word:#010x}")),
        "end": end,
        "interrupts": record.interrupts,
    })
}

/// Run `instruction` on hart 1, measure its record and judge it.
fn run(name: &str, instruction: Instruction, cx: &mut Cx<'_>) -> Result<(), Failure> {
    let record = match cx.call(RunCase { case: instruction }, ANSWER)? {
        Ran::Done(record) => record,
        Ran::Refused(refusal) => {
            return Err(Failure::Incomplete(format!("{name}: refused {refusal:?}")));
        }
    };
    let verdict = verdict(instruction, &record);
    cx.measure(name, measured(&record, verdict));
    match verdict {
        Verdict::Expected | Verdict::Reported => Ok(()),
        Verdict::Unexpected | Verdict::Illegal | Verdict::Fault => {
            Err(Failure::Fail(format!("{name}: {verdict:?}, {record:?}")))
        }
    }
}

#[cfg(test)]
mod tests;
