#![no_std]
pub mod critical {
    pub mod hart {
        #[inline(always)]
        pub fn _critical_section_1_0_acquire(value: u32) -> u32 {
            value.wrapping_add(7)
        }
    }
}
#[inline(never)]
pub fn entry(value: u32) -> u32 {
    critical::hart::_critical_section_1_0_acquire(value)
}
