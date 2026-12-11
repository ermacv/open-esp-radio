
#![no_std]
#![no_main]

#[unsafe(no_mangle)]
pub extern "C" fn _start(waker: &core::task::Waker) {
    waker.wake_by_ref();
}

#[unsafe(no_mangle)]
pub extern "C" fn keep() {
    core::mem::forget(shared::waker());
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    loop {}
}
