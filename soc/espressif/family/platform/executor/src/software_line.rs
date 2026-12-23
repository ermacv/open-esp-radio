//! A software interrupt line: one level bit that wakers raise from every
//! context and the line's handler lowers. The line stays raised until its
//! handler lowers it, so the handler lowers it before it takes the work
//! the raises announced ([`serve`]): a raise that lands while the handler
//! takes the work raises the line again, and the handler runs another round.
//!
//! The line is the announcement of facts in memory, which the raiser may
//! publish on another hart than the handler's. A device write is ordered
//! against memory accesses only by a fence with the I/O bits, so both sides
//! fence, and the line's owner does both: a raise is `fence w, o`, then the
//! store ([`SoftwareLine::raise`]); a lower is the store, then `fence o, rw`
//! ([`SoftwareLine::lower`]), after which the handler takes the facts
//! ([`serve`]). Across harts the order rests on two facts of the hardware:
//! the core honors the I/O bits of FENCE and both harts' writes of one
//! `HP_CPU_INT_FROM_CPU_n` word are serialized (H1), and a level last written
//! 1 eventually pends on the receiving hart (H2). No text of the vendor's
//! states them; a million wakes each way at once lost none
//! (SOURCE: HW_S31_FROM_CPU_ACROSS_HARTS_20261223). On one hart the line
//! already orders behind program order.

/// One software interrupt line, shared by every context that raises it: the
/// platform port's contract.
pub(crate) use oer_soc_espressif_family_contracts_platform::SoftwareLine;

/// One handler round: lower the line, then take the work (`drain`). A raise
/// during `drain` leaves the line raised for the next round.
#[inline(always)]
pub(crate) fn serve<R>(line: &impl SoftwareLine, drain: impl FnOnce() -> R) -> R {
    line.lower();
    drain()
}

#[cfg(test)]
mod tests;

/// One of the four software interrupt identities used by an executor.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum SoftwareInterrupt {
    Zero,
    One,
    Two,
    Three,
}
impl SoftwareInterrupt {
    pub const fn from_index(index: u8) -> Option<Self> {
        match index {
            0 => Some(Self::Zero),
            1 => Some(Self::One),
            2 => Some(Self::Two),
            3 => Some(Self::Three),
            _ => None,
        }
    }
    /// A fixed source, checked during monomorphization.
    pub const fn constant<const SWI: u8>() -> Self {
        const {
            match Self::from_index(SWI) {
                Some(swi) => swi,
                None => panic!("software interrupt is out of range"),
            }
        }
    }
    /// Select from the four source slots without a runtime bounds path.
    #[cfg(feature = "chip")]
    pub(crate) const fn at<T>(self, entries: &[T; 4]) -> &T {
        let [zero, one, two, three] = entries;
        match self {
            Self::Zero => zero,
            Self::One => one,
            Self::Two => two,
            Self::Three => three,
        }
    }
    pub const fn index(self) -> usize {
        self as usize
    }
}
