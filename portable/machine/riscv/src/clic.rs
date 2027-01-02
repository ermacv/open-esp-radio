//! The values of RISC-V's CLIC in a hart, as its draft gives them: no ratified
//! text has them, and the task group replaced that draft in 2025. They are
//! independent of any chip's line count or chosen MNLBITS.
//!
//! SOURCE: [RISC-V CLIC specification](https://github.com/pulp-platform/clic/blob/master/doc/clic.adoc),
//! §4.2.2 "Specifying Interrupt Level", §4.5 "CLIC Interrupt Enable",
//! §4.6 "CLIC Interrupt Attribute" and §4.7 "CLIC Interrupt Input Control".
//! A line's enable, attributes and trigger are the register model's values,
//! which the block writes by the PAC's generated names; this module holds the
//! CSR numbers and the arithmetic of a line's control byte.
#![forbid(unsafe_code)]

use core::num::NonZeroU16;

use oer_portable_values_bounded::Index;

/// `mtvt`: base of the table of hardware-vectored handler addresses.
///
/// SOURCE: RISC-V Core-Local Interrupt Controller (CLIC) specification,
/// "CLIC CSRs", `mtvt` (CSR 0x307).
pub const MTVT: u16 = 0x307;

/// `mnxti`: takes the next pending interrupt above the current level (a
/// write form lowers `mintstatus.mil` to that interrupt's level).
///
/// SOURCE: RISC-V CLIC specification, "CLIC CSRs", `mnxti` (CSR 0x345).
pub const MNXTI: u16 = 0x345;

/// `mintstatus`: read-only machine interrupt status (`mil`).
///
/// SOURCE: RISC-V CLIC specification, "CLIC CSRs", `mintstatus`
/// (CSR 0xFB1).
pub const MINTSTATUS: u16 = 0xfb1;

/// `mintstatus.mil`, bits 31:24: the machine interrupt level the hart
/// runs at, 0 outside every interrupt handler.
///
/// SOURCE: RISC-V CLIC specification, "CLIC CSRs", `mintstatus` (field
/// `mil`, bits 31:24).
pub const MINTSTATUS_MIL_START: u32 = 24;
/// The width of `mintstatus.mil`: a level is a byte.
pub const MINTSTATUS_MIL_WIDTH: u32 = 8;

/// `mintstatus.mil` of the CSR's value `mintstatus`, cut by its geometry.
pub const fn mil(mintstatus: usize) -> HartLevel {
    HartLevel(
        oer_portable_values_bounded::bits::U8::<MINTSTATUS_MIL_WIDTH>::field_usize::<
            MINTSTATUS_MIL_START,
        >(mintstatus)
        .get(),
    )
}

/// `mcause.mpil`, bits 23:16: the level that a trap interrupted.
///
/// SOURCE: RISC-V CLIC specification, "CLIC CSRs", `mcause` (field `mpil`, bits 23:16).
const MCAUSE_MPIL_START: u32 = 16;

/// `mcause.mpil` of the CSR's value `mcause`, cut by its geometry.
pub const fn mpil(mcause: usize) -> HartLevel {
    HartLevel(
        oer_portable_values_bounded::bits::U8::<MINTSTATUS_MIL_WIDTH>::field_usize::<
            MCAUSE_MPIL_START,
        >(mcause)
        .get(),
    )
}

/// A level as a hart has it, in `mintstatus`, `mcause` and `mintthresh`: a byte whose upper
/// NLBITS tell the level and whose other bits are ones, and zero outside every handler. It is
/// not the level that an image's table counts from one ([`Level`]): [`Control::hart_level`]
/// takes the one to the other.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
#[repr(transparent)]
pub struct HartLevel(u8);

impl HartLevel {
    /// Outside every interrupt handler; as a threshold, it admits every level.
    pub const THREAD: Self = Self(0);
    /// The highest there is; as a threshold, it admits none.
    pub const HIGHEST: Self = Self(u8::MAX);

    /// The level whose byte a register or a record held.
    pub const fn of_byte(byte: u8) -> Self {
        Self(byte)
    }

    /// Its byte, for a register or a record.
    pub const fn byte(self) -> u8 {
        self.0
    }
}

/// `mintthresh`: machine interrupt-level threshold.
///
/// SOURCE: RISC-V CLIC specification, "CLIC CSRs", `mintthresh`
/// (CSR 0x347).
pub const MINTTHRESH: u16 = 0x347;

/// An NLBITS value outside the architectural range 0..=8.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InvalidLevelBits {
    pub bits: u8,
}

/// A line's level as a table counts them, the lowest 1. It is not a hart's byte
/// ([`HartLevel`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(transparent)]
pub struct Level(NonZeroU16);

impl Level {
    /// Level `level` of a table; none is 0.
    pub const fn new(level: u16) -> Option<Self> {
        match NonZeroU16::new(level) {
            Some(level) => Some(Self(level)),
            None => None,
        }
    }
}

/// A level outside the configured level range.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InvalidLevel {
    pub level: Level,
    pub level_bits: LevelBits,
}

/// Validated NLBITS; the chip facts choose its value, not this crate.
///
/// SOURCE: RISC-V CLIC specification §4.2.2: 0..=8 upper control bits
/// encode level; any remaining bits of the effective level read as ones.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(transparent)]
pub struct LevelBits(u8);

impl LevelBits {
    /// Validate a dynamically observed or supplied NLBITS value.
    pub const fn new(bits: u8) -> Result<Self, InvalidLevelBits> {
        if bits <= 8 {
            Ok(Self(bits))
        } else {
            Err(InvalidLevelBits { bits })
        }
    }

    /// Validate fixed chip facts at compile time.
    ///
    /// ```compile_fail,E0080
    /// let _ = oer_portable_machine_riscv::clic::LevelBits::constant::<9>();
    /// ```
    pub const fn constant<const BITS: u8>() -> Self {
        const {
            match Self::new(BITS) {
                Ok(bits) => bits,
                Err(_) => panic!("CLIC NLBITS must be in 0..=8"),
            }
        }
    }

    pub const fn bits(self) -> u8 {
        self.0
    }

    /// Number of distinct levels (one when NLBITS is zero, 256 at eight).
    pub const fn levels(self) -> u16 {
        1u16.wrapping_shl(self.0 as u32)
    }

    /// Encode a level with all lower priority bits set to one.
    /// Implemented control bits are a chip fact: if fewer than NLBITS are
    /// implemented, hardware aliases levels by reading missing bits as ones.
    ///
    /// SOURCE: RISC-V CLIC specification §4.2.2 and §4.7 (`clicintctl`).
    pub const fn control(self, level: Level) -> Result<Control, InvalidLevel> {
        let counted = level.0.get();
        if counted > self.levels() {
            return Err(InvalidLevel {
                level,
                level_bits: self,
            });
        }
        let low = 8u8.wrapping_sub(self.0) as u32;
        let byte =
            counted.wrapping_sub(1).wrapping_shl(low) | 1u16.wrapping_shl(low).wrapping_sub(1);
        // A counted level is no more than `1 << bits`, so the byte holds it and the ones below.
        Ok(Control(
            oer_portable_values_bounded::bits::U8::<8>::field_u16::<0>(byte).get(),
        ))
    }
}

/// How many exception codes `mcause` has: more than any controller has lines.
pub const CODES: usize = 1 << 12;

/// The line whose interrupt `mcause` names; none where it names an exception.
///
/// SOURCE: RISC-V CLIC specification §5.7: the exception code is `mcause` bits 11:0, bit
/// `MXLEN-1` tells an interrupt.
pub fn line_of_cause(mcause: usize) -> Option<Index<CODES>> {
    if mcause.cast_signed() < 0 {
        Some(Index::residue(mcause))
    } else {
        None
    }
}

/// A `clicintctl` byte, including raw observations of all eight bits.
///
/// SOURCE: RISC-V CLIC specification §4.7: implemented bits are left
/// justified and unimplemented bits read as ones.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(transparent)]
pub struct Control(u8);

impl Control {
    /// The byte the control is: what a write stores in the line's
    /// `clicintctl`, or a record keeps.
    pub const fn byte(self) -> u8 {
        self.0
    }

    /// The level at which a hart runs the line's handler.
    ///
    /// SOURCE: RISC-V CLIC specification §4.2.2: the bits below NLBITS read as ones, in the
    /// line's level as in the hart's.
    pub const fn hart_level(self) -> HartLevel {
        HartLevel(self.0)
    }

    /// Encode a fixed level, counted from one, and NLBITS at compile time.
    ///
    /// ```compile_fail,E0080
    /// let _ = oer_portable_machine_riscv::clic::Control::level::<0, 3>();
    /// ```
    /// ```compile_fail,E0080
    /// let _ = oer_portable_machine_riscv::clic::Control::level::<9, 3>();
    /// ```
    pub const fn level<const LEVEL: u16, const BITS: u8>() -> Self {
        const {
            let Some(level) = Level::new(LEVEL) else {
                panic!("CLIC levels are counted from one");
            };
            match LevelBits::constant::<BITS>().control(level) {
                Ok(control) => control,
                Err(_) => panic!("CLIC level is outside NLBITS"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cause_names_its_line_whatever_else_it_holds_and_an_exception_none() {
        let interrupt = 1_usize << (usize::BITS - 1);
        // The previous level and privilege stand beside the code.
        assert_eq!(
            line_of_cause(interrupt | 0x38ff_0000 | 47),
            Some(Index::constant::<47>())
        );
        assert_eq!(line_of_cause(interrupt), Some(Index::constant::<0>()));
        assert_eq!(line_of_cause(0x3800_0002), None);
    }

    #[test]
    fn each_level_preserves_order_and_lower_priority_ones() {
        for bits in 0..=8 {
            let geometry = LevelBits::new(bits).expect("architectural NLBITS");
            let mut previous = None;
            for level in 1..=geometry.levels() {
                let control = geometry
                    .control(Level::new(level).expect("counted from one"))
                    .expect("level inside geometry");
                if let Some(previous) = previous {
                    assert!(control.byte() > previous);
                }
                let missing = 8u32.wrapping_sub(bits.into());
                assert_eq!(u16::from(control.byte()).wrapping_add(1), level << missing);
                previous = Some(control.byte());
            }
            assert_eq!(previous, Some(u8::MAX));
        }
    }

    #[test]
    fn the_interrupt_level_is_mintstatus_top_byte() {
        assert_eq!(mil(0), HartLevel::THREAD);
        assert_eq!(mil(0x0300_00ff), HartLevel::of_byte(3));
        assert_eq!(mil(0xff00_0000), HartLevel::HIGHEST);
        assert_eq!(mil(0x00ff_ffff), HartLevel::THREAD);
        assert_eq!(mpil(0xff5f_ffff), HartLevel::of_byte(0x5f));
    }

    /// Level 3 of eight is the byte 0x5f in the hart: never 3.
    #[test]
    fn a_table_s_level_is_told_in_the_hart_s_byte() {
        let third = Control::level::<3, 3>().hart_level();
        assert_eq!(third, HartLevel::of_byte(0x5f));
        assert_ne!(third, HartLevel::of_byte(3));
        assert!(HartLevel::THREAD < Control::level::<1, 3>().hart_level());
        assert_eq!(Control::level::<8, 3>().hart_level(), HartLevel::HIGHEST);
    }

    #[test]
    fn invalid_inputs_are_typed_refusals_including_zero_and_full_width() {
        for bits in 9..=u8::MAX {
            assert_eq!(LevelBits::new(bits), Err(InvalidLevelBits { bits }));
        }
        for bits in 0..=8 {
            let level_bits = LevelBits::new(bits).expect("architectural NLBITS");
            assert_eq!(Level::new(0), None);
            for level in [level_bits.levels() + 1, u16::MAX] {
                let level = Level::new(level).expect("counted from one");
                assert_eq!(
                    level_bits.control(level),
                    Err(InvalidLevel { level, level_bits })
                );
            }
        }
        assert_eq!(Control::level::<1, 0>().byte(), 255);
        assert_eq!(Control::level::<1, 8>().byte(), 0);
        assert_eq!(Control::level::<256, 8>().byte(), 255);
    }
}
