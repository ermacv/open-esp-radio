//! Shared exact arithmetic leaves from the ESP32-S31 rev0 PHY ROM.
//!
//! These functions are kept separate from protocol state machines because
//! they neither access hardware nor retain vendor parameter-image state.

/// Exact signed bounds selection of complete rev0 ROM `phy_get_data_sat` at
/// `0x2f82_6024`.
///
/// Vendor callers pass `(value, upper, lower)`. The comparisons deliberately
/// retain ROM order, including its deterministic behavior for inverted
/// bounds: an input above `upper` selects `upper` before `lower` is examined.
pub const fn saturate_signed(value: i32, upper: i32, lower: i32) -> i32 {
    if upper < value {
        upper
    } else if value >= lower {
        value
    } else {
        lower
    }
}

/// The low byte of a 32-bit result: what the ROM's byte store keeps.
pub const fn low_u8(value: i32) -> u8 {
    let [byte, ..] = value.to_le_bytes();
    byte
}

/// [`low_u8`] read as a signed byte, the ROM's `int8_t` store.
pub const fn low_i8(value: i32) -> i8 {
    low_u8(value).cast_signed()
}

/// The low halfword of a 32-bit result: what the ROM's halfword store
/// keeps.
pub const fn low_u16(value: i32) -> u16 {
    let [b0, b1, ..] = value.to_le_bytes();
    u16::from_le_bytes([b0, b1])
}

/// [`low_u16`] read as a signed halfword, the ROM's `int16_t` store.
pub const fn low_i16(value: i32) -> i16 {
    low_u16(value).cast_signed()
}

/// The low word of a 64-bit result: what the ROM's 32-bit register keeps.
pub const fn low_i32(value: i64) -> i32 {
    let [b0, b1, b2, b3, ..] = value.to_le_bytes();
    i32::from_le_bytes([b0, b1, b2, b3])
}

/// [`saturate_signed`] into a signed byte: the bounds are bytes, so the
/// saturated value is one and its low byte is all of it.
pub const fn saturate_i8(value: i32, upper: i8, lower: i8) -> i8 {
    low_i8(saturate_signed(value, upper as i32, lower as i32))
}

/// [`saturate_signed`] into a signed halfword, as [`saturate_i8`].
pub const fn saturate_i16(value: i32, upper: i16, lower: i16) -> i16 {
    low_i16(saturate_signed(value, upper as i32, lower as i32))
}

/// [`saturate_signed`] into an unsigned byte between two unsigned byte
/// bounds, as [`saturate_i8`].
pub const fn saturate_u8(value: i32, upper: u8, lower: u8) -> u8 {
    low_u8(saturate_signed(value, upper as i32, lower as i32))
}

#[cfg(test)]
mod tests;
