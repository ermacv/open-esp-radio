
#![no_std]
#![no_main]

#[repr(align(64))]
pub struct Aligned([u8; 64]);

#[unsafe(no_mangle)]
#[inline(never)]
pub extern "C" fn realigned(x: u8) -> u8 {
    let mut aligned = Aligned([x; 64]);
    core::hint::black_box(&mut aligned);
    aligned.0[3]
}

#[unsafe(no_mangle)]
pub extern "C" fn keep() {}

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    core::hint::black_box(realigned(1));
    loop {}
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {}
}
