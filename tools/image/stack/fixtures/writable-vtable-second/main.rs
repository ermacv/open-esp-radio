
#![no_std]
#![no_main]
use core::task::{RawWaker, RawWakerVTable, Waker};

static VTABLE: RawWakerVTable = RawWakerVTable::new(clone, wake, by_ref, drop);

fn mark(value: u32) {
    unsafe { core::ptr::write_volatile(0x1000 as *mut u32, value) }
}
unsafe fn clone(data: *const ()) -> RawWaker {
    mark(1);
    RawWaker::new(data, &VTABLE)
}
unsafe fn wake(_: *const ()) {
    let mut buffer = [0_u32; 32];
    for (i, word) in buffer.iter_mut().enumerate() {
        unsafe { core::ptr::write_volatile(word, i as u32) };
    }
    mark(buffer[3]);
}
unsafe fn by_ref(_: *const ()) {
    mark(3);
}
unsafe fn drop(_: *const ()) {
    mark(4);
}

#[unsafe(no_mangle)]
pub extern "C" fn _start(waker: &Waker) {
    waker.wake_by_ref();
}

#[unsafe(no_mangle)]
pub extern "C" fn keep() -> *const RawWakerVTable {
    &VTABLE
}

static mut OTHER: RawWakerVTable = RawWakerVTable::new(other_clone, by_ref, by_ref, drop);
unsafe fn other_clone(data: *const ()) -> RawWaker {
    mark(5);
    RawWaker::new(data, unsafe { &*&raw const OTHER })
}

#[unsafe(no_mangle)]
pub extern "C" fn keep_other() -> *const RawWakerVTable {
    unsafe { &*&raw const OTHER }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    loop {}
}
