//! The vendor's signed division as its CPU computes it.
//!
//! SOURCE: the RISC-V unprivileged ISA, "Division Operations": `div`
//! rounds toward zero, a division by zero gives -1, and the overflow of
//! the most negative dividend by -1 gives that dividend. The vendor's
//! code divides with `div`; these give its results on every input.

/// The 32-bit `div` of `dividend` by `divisor`.
pub(crate) const fn divide_i32(dividend: i32, divisor: i32) -> i32 {
    match dividend.checked_div(divisor) {
        Some(quotient) => quotient,
        None if divisor == 0 => -1,
        None => dividend,
    }
}

/// The 64-bit `div` of `dividend` by `divisor`.
pub(crate) const fn divide_i64(dividend: i64, divisor: i64) -> i64 {
    match dividend.checked_div(divisor) {
        Some(quotient) => quotient,
        None if divisor == 0 => -1,
        None => dividend,
    }
}

#[cfg(test)]
mod tests {
    use super::{divide_i32, divide_i64};

    #[test]
    fn the_quotient_rounds_toward_zero_and_the_edges_are_the_isa_s() {
        assert_eq!(divide_i32(7, 2), 3);
        assert_eq!(divide_i32(-7, 2), -3);
        assert_eq!(divide_i32(7, -2), -3);
        assert_eq!(divide_i32(5, 0), -1);
        assert_eq!(divide_i32(i32::MIN, -1), i32::MIN);
        assert_eq!(divide_i64(-9, 4), -2);
        assert_eq!(divide_i64(5, 0), -1);
        assert_eq!(divide_i64(i64::MIN, -1), i64::MIN);
    }
}
