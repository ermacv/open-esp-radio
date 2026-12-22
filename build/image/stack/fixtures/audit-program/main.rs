
#![no_std]
#![no_main]
use core::hint::black_box;

#[repr(C)]
pub struct Callbacks { marker: u32, run: fn(u32) -> u32 }
#[inline(never)]
fn target(value: u32) -> u32 { black_box(value.wrapping_add(1)) }
#[inline(never)]
fn different(value: u16) -> u16 { black_box(value.wrapping_add(2)) }
#[unsafe(no_mangle)]
pub static CALLBACKS: Callbacks = Callbacks { marker: 7, run: target };
#[unsafe(no_mangle)]
pub static OTHER: fn(u16) -> u16 = different;
#[unsafe(no_mangle)]
pub extern "C" fn _start(value: u32, callbacks: &Callbacks) -> u32 {
    (callbacks.run)(value).wrapping_add(callbacks.marker)
}
#[unsafe(no_mangle)]
pub extern "C" fn keep() -> *const Callbacks {
    black_box(&OTHER);
    &CALLBACKS
}
#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! { loop {} }
