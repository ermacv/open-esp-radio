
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
    mark(2);
}
unsafe fn by_ref(_: *const ()) {
    mark(3);
}
unsafe fn drop(_: *const ()) {
    mark(4);
}

pub struct Bound {
    closed: Option<Waker>,
    unsent: Option<Waker>,
}

impl Bound {
    #[inline(always)]
    fn answer(&mut self) {
        if let Some(waker) = self.closed.take() {
            mark(20);
            waker.wake();
        }
    }
    #[inline(always)]
    fn ended(&mut self) {
        if let Some(waker) = self.unsent.take() {
            mark(30);
            waker.wake();
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn _start(bound: &mut Bound, kind: u32) {
    match kind {
        0 => bound.answer(),
        1 => bound.ended(),
        _ => mark(40),
    }
    mark(50);
}

#[unsafe(no_mangle)]
pub extern "C" fn keep() -> *const RawWakerVTable {
    &VTABLE
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    loop {}
}
