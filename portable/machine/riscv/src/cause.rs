use oer_portable_values_bounded::bits::U32;

/// Why a hart of 32 bits trapped, by the name of its code: a record's `mcause`, which the
/// computer reads too.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TrapCause {
    /// The interrupt of this line.
    Interrupt(u16),
    IllegalInstruction,
    /// A trigger of the hart's fires with it too.
    Breakpoint,
    LoadAccessFault,
    /// An exception of another code.
    Exception(u16),
}

impl TrapCause {
    /// The cause that `mcause` names, whole or its exception code alone.
    ///
    /// SOURCE: RISC-V CLIC specification §5.7: the exception code is `mcause` bits 11:0, bit
    /// `MXLEN-1` tells an interrupt. RISC-V Privileged ISA, table "Machine cause register
    /// (mcause) values after trap", for the codes.
    pub const fn of(mcause: u32) -> Self {
        let code = U32::<12>::field::<0>(mcause).to_u16();
        if U32::<1>::field::<31>(mcause).get() != 0 {
            return Self::Interrupt(code);
        }
        match code {
            2 => Self::IllegalInstruction,
            3 => Self::Breakpoint,
            5 => Self::LoadAccessFault,
            code => Self::Exception(code),
        }
    }

    /// Its number: an interrupt's line or an exception's code.
    pub const fn number(self) -> u16 {
        match self {
            Self::Interrupt(number) | Self::Exception(number) => number,
            Self::IllegalInstruction => 2,
            Self::Breakpoint => 3,
            Self::LoadAccessFault => 5,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::TrapCause;

    #[test]
    fn a_cause_is_its_code_whatever_the_controller_says_beside_it() {
        // The mode and the level that the CLIC keeps, and the code.
        for (mcause, cause) in [
            (0x3880_0002, TrapCause::IllegalInstruction),
            (3, TrapCause::Breakpoint),
            (0x3800_0005, TrapCause::LoadAccessFault),
            (0x3800_0007, TrapCause::Exception(7)),
            (0xb800_003a, TrapCause::Interrupt(58)),
            // A line of the number of an exception.
            (0x8000_0002, TrapCause::Interrupt(2)),
        ] {
            assert_eq!(TrapCause::of(mcause), cause, "{mcause:#x}");
            assert_eq!(u32::from(cause.number()), mcause & 0xfff);
        }
    }
}
