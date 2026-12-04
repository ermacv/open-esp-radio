
#![no_std]
#![no_main]

static mut LEVEL: u8 = 0;

#[inline(always)]
fn writer(value: u8) {
    unsafe { core::ptr::write_volatile(&raw mut LEVEL, value) };
}

#[inline(never)]
fn start_up() {
    writer(1);
}

#[inline(never)]
fn elsewhere(value: u8) {
    writer(value);
}

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    start_up();
    elsewhere(2);
    loop {}
}

#[unsafe(no_mangle)]
pub extern "C" fn keep() {}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {}
}
