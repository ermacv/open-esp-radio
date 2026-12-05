//! The M extension: integer multiplication and division.

use crate::{Registers, Stop};
use oer_tools_analysis_riscv_decode::{Multiply, Reg};

/// The value of an M-extension instruction: its destination and value.
pub(crate) fn multiply(inst: Multiply, registers: &Registers) -> Result<(Reg, u32), Stop> {
    let r = |register| registers.read(register);
    let signed = |register| r(register).map(|value| i64::from(value.cast_signed()));
    Ok(match inst {
        Multiply::Mul { dest, src1, src2 } => (dest, r(src1)?.wrapping_mul(r(src2)?)),
        Multiply::Mulh { dest, src1, src2 } => {
            let product = signed(src1)?.wrapping_mul(signed(src2)?);
            (dest, high(product.cast_unsigned()))
        }
        Multiply::Mulhsu { dest, src1, src2 } => {
            let product = signed(src1)?.wrapping_mul(i64::from(r(src2)?));
            (dest, high(product.cast_unsigned()))
        }
        Multiply::Mulhu { dest, src1, src2 } => {
            let product = u64::from(r(src1)?).wrapping_mul(u64::from(r(src2)?));
            (dest, high(product))
        }
        Multiply::Div { dest, src1, src2 } => {
            let (dividend, divisor) = (r(src1)?, r(src2)?);
            // ISA, M: by zero all ones; MIN by -1 overflows to MIN.
            let value = match divisor {
                0 => u32::MAX,
                _ => dividend
                    .cast_signed()
                    .checked_div(divisor.cast_signed())
                    .map_or(dividend, i32::cast_unsigned),
            };
            (dest, value)
        }
        Multiply::Divu { dest, src1, src2 } => {
            (dest, r(src1)?.checked_div(r(src2)?).unwrap_or(u32::MAX))
        }
        Multiply::Rem { dest, src1, src2 } => {
            let (dividend, divisor) = (r(src1)?, r(src2)?);
            // ISA, M: by zero the dividend; MIN by -1 leaves zero.
            let value = match divisor {
                0 => dividend,
                _ => dividend
                    .cast_signed()
                    .checked_rem(divisor.cast_signed())
                    .map_or(0, i32::cast_unsigned),
            };
            (dest, value)
        }
        Multiply::Remu { dest, src1, src2 } => {
            let dividend = r(src1)?;
            (dest, dividend.checked_rem(r(src2)?).unwrap_or(dividend))
        }
    })
}

/// The high word of a 64-bit product.
const fn high(product: u64) -> u32 {
    let [_, _, _, _, a, b, c, d] = product.to_le_bytes();
    u32::from_le_bytes([a, b, c, d])
}
