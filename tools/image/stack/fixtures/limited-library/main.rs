
#![no_std]
#![no_main]

static mut HOOK: Option<fn(u32) -> u32> = None;

#[inline(never)]
fn local(value: u32) -> u32 {
    value >> 3
}

#[unsafe(no_mangle)]
pub extern "C" fn keep(on: bool) {
    unsafe { HOOK = Some(if on { shared::limited } else { local }) };
}

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    if let Some(hook) = unsafe { HOOK } {
        core::hint::black_box(hook(1));
    }
    loop {}
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {}
}
