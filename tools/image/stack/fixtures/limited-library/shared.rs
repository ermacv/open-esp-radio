
#![no_std]
#[inline(never)]
pub fn limited(value: u32) -> u32 {
    value.wrapping_mul(5) ^ 0x55
}
