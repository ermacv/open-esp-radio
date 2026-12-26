//! The F extension in part: single-precision loads and stores, the conversion of a signed word, a
//! subtraction, a division and the comparison `flt.s`. Every other operation stops the run by its
//! name.
//!
//! **A rounding is the instruction's.** Its field names a mode, or leaves it to the register
//! `frm`, which is the bus's as every control register is. The one mode modelled is `rne`, to
//! nearest, ties to even: the arithmetic of Rust's `f32` and its conversion of an integer are
//! defined to round so, on every host. Another mode stops the run by its name, whether or not this
//! result needed rounding. The exception flags are not kept: a read of `fflags` or `fcsr` is the
//! bus's to answer, as `frm` is, and a bus without them stops the run.
//!
//! SOURCE: <https://docs.riscv.org/reference/isa/unpriv/f-st-ext.html>.

use crate::{Bus, Machine, Stop};
use oer_analysis_riscv_decode::{FReg, Register, Rounding};

/// The control register `frm`, the dynamic rounding mode.
pub const FRM: u16 = 0x002;

/// The one NaN that an operation gives.
const CANONICAL_NAN: u32 = 0x7fc0_0000;

/// A value's word: a NaN is the canonical one, whatever the host's has in its payload.
fn word(value: f32) -> u32 {
    if value.is_nan() {
        CANONICAL_NAN
    } else {
        value.to_bits()
    }
}

impl Machine {
    /// Run the operation `mnemonic` over `operands`, its destination first.
    pub(crate) fn float(
        &mut self,
        mnemonic: &'static str,
        operands: [Option<Register>; 4],
        rounding: Option<Rounding>,
        bus: &mut impl Bus,
    ) -> Result<(), Stop> {
        use Register::{Float, Integer};
        let registers = self.registers;
        let read = |register: FReg| registers.read_float(register).map(f32::from_bits);
        match (mnemonic, operands) {
            ("fcvt.s.w", [Some(Float(dest)), Some(Integer(from)), ..]) => {
                self.rounds(rounding, bus)?;
                let value = registers.read(from)?.cast_signed();
                #[expect(
                    clippy::cast_precision_loss,
                    reason = "the rounding is the instruction's"
                )]
                let value = value as f32;
                self.registers.set_float(dest, word(value));
            }
            ("fsub.s", [Some(Float(dest)), Some(Float(left)), Some(Float(right)), _]) => {
                self.rounds(rounding, bus)?;
                self.registers
                    .set_float(dest, word(read(left)? - read(right)?));
            }
            ("fdiv.s", [Some(Float(dest)), Some(Float(left)), Some(Float(right)), _]) => {
                self.rounds(rounding, bus)?;
                self.registers
                    .set_float(dest, word(read(left)? / read(right)?));
            }
            // False where either is a NaN.
            (
                "flt.s",
                [
                    Some(Integer(dest)),
                    Some(Float(left)),
                    Some(Float(right)),
                    _,
                ],
            ) => {
                self.registers
                    .set(dest, u32::from(read(left)? < read(right)?));
            }
            _ => return Err(Stop::FloatOperation { mnemonic }),
        }
        Ok(())
    }

    /// The instruction rounds as the machine does: to nearest, ties to even.
    fn rounds(&self, stated: Option<Rounding>, bus: &mut impl Bus) -> Result<(), Stop> {
        let rounding = match stated {
            Some(rounding) => rounding,
            None => {
                let frm = bus.read_csr(FRM, self.pc).ok_or(Stop::NoCsr { csr: FRM })?;
                match frm {
                    0 => Rounding::NearestEven,
                    1 => Rounding::TowardZero,
                    2 => Rounding::Down,
                    3 => Rounding::Up,
                    4 => Rounding::NearestMaxMagnitude,
                    frm => return Err(Stop::ReservedRounding { frm }),
                }
            }
        };
        match rounding {
            Rounding::NearestEven => Ok(()),
            rounding => Err(Stop::Rounding { rounding }),
        }
    }
}
