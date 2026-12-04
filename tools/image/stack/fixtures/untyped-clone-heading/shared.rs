
#![no_std]
use core::task::{RawWaker, RawWakerVTable, Waker};

pub static VTABLE: RawWakerVTable = RawWakerVTable::new(clone, nothing, nothing, nothing);

unsafe fn clone(data: *const ()) -> RawWaker {
    RawWaker::new(data, &VTABLE)
}
unsafe fn nothing(_: *const ()) {
    unsafe { core::ptr::write_volatile(0x1000 as *mut u32, 7) }
}

#[inline(never)]
pub fn waker() -> Waker {
    unsafe { Waker::from_raw(RawWaker::new(core::ptr::null(), &VTABLE)) }
}
