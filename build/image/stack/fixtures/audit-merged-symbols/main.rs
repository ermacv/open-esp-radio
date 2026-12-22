
#![no_std]
#![no_main]
use core::hint::black_box;

#[repr(C)]
pub struct Callbacks { marker: u32, run: fn(u32) -> u32 }
#[unsafe(no_mangle)]
#[inline(never)]
pub fn target(value: u32) -> u32 { black_box(value.wrapping_add(1)) }
#[inline(never)]
fn different(value: u16) -> u16 { black_box(value.wrapping_add(2)) }
#[unsafe(no_mangle)]
pub static mut CALLBACKS: Callbacks = Callbacks { marker: 7, run: target };
#[unsafe(no_mangle)]
pub static ALIAS: fn(i32) -> i32 = alias;
#[unsafe(no_mangle)]
pub static OTHER: fn(u16) -> u16 = different;
#[unsafe(no_mangle)]
pub extern "C" fn _start(value: u32, callbacks: &Callbacks) -> u32 {
    (callbacks.run)(value).wrapping_add(callbacks.marker)
}
#[unsafe(no_mangle)]
pub extern "C" fn keep() -> *const Callbacks {
    black_box(global as extern "C" fn(u32) -> u32); black_box(&OTHER); black_box(&ALIAS); black_box(alias as *const () as usize);
    core::ptr::addr_of!(CALLBACKS)
}
#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! { loop {} }

#[unsafe(no_mangle)]
pub extern "C" fn global(value: u32) -> u32 {
    (unsafe { core::ptr::read_volatile(core::ptr::addr_of!(CALLBACKS.run)) })(value)
}

#[unsafe(no_mangle)]
#[inline(never)]
pub fn alias(value: i32) -> i32 { black_box(value.wrapping_add(1)) }
