//! What the extensions share beside the registers: an immediate, and the
//! reading of an immediate's bits from an encoding. An immediate is RV32's:
//! the 32-bit value the instruction uses.

/// An immediate of an instruction: the value it uses, sign-extended where
/// the instruction sign-extends it and shifted where it is an upper
/// immediate (`lui`, `auipc`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Imm(u32);

impl Imm {
    /// The immediate 0.
    pub const ZERO: Self = Self(0);

    /// The immediate of `value`, as signed.
    pub const fn new_i32(value: i32) -> Self {
        Self(value.cast_unsigned())
    }

    /// The immediate of `value`.
    pub const fn new_u32(value: u32) -> Self {
        Self(value)
    }

    /// Its value, unsigned.
    pub const fn as_u32(self) -> u32 {
        self.0
    }

    /// Its value, signed.
    pub const fn as_i32(self) -> i32 {
        self.0.cast_signed()
    }
}

/// The `WIDTH` bits of `word` from bit `AT` up, one to 32 of them, placed
/// at bit `TO`: an immediate's piece as the encoding scatters it.
pub(crate) const fn bits<const AT: u32, const WIDTH: u32, const TO: u32>(word: u32) -> u32 {
    let mask = const {
        if WIDTH == 0 || WIDTH > u32::BITS || AT > u32::BITS - WIDTH || TO > u32::BITS - WIDTH {
            panic!("an immediate's piece is one to 32 bits inside its word");
        }
        u32::MAX >> (u32::BITS - WIDTH)
    };
    ((word >> AT) & mask) << TO
}

/// `value`'s low `BITS` bits, sign-extended from the highest of them.
pub(crate) const fn signed<const BITS: u32>(value: u32) -> Imm {
    let spare = const {
        if BITS == 0 || BITS > u32::BITS {
            panic!("a signed immediate is one to 32 bits");
        }
        u32::BITS - BITS
    };
    Imm::new_i32((value << spare).cast_signed() >> spare)
}
