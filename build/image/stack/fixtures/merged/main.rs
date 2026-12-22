
#![no_std]
#![no_main]

static mut UNSIGNED: Option<fn(u32) -> u32> = None;
static mut SIGNED: Option<fn(i32) -> i32> = None;

#[inline(never)]
#[unsafe(no_mangle)]
fn step_unsigned(value: u32) -> u32 {
    value.wrapping_mul(3).wrapping_add(1)
}

#[inline(never)]
#[unsafe(no_mangle)]
fn step_signed(value: i32) -> i32 {
    value.wrapping_mul(3).wrapping_add(1)
}

#[inline(never)]
fn halve_signed(value: i32) -> i32 {
    value / 2
}

#[inline(never)]
fn halve_unsigned(value: u32) -> u32 {
    value >> 1
}

#[unsafe(no_mangle)]
pub extern "C" fn keep(on: bool) {
    unsafe {
        UNSIGNED = Some(if on { step_unsigned } else { halve_unsigned });
        SIGNED = Some(if on { step_signed } else { halve_signed });
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    if let Some(signed) = unsafe { SIGNED } {
        core::hint::black_box(signed(1));
    }
    if let Some(unsigned) = unsafe { UNSIGNED } {
        core::hint::black_box(unsigned(1));
    }
    loop {}
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {}
}
