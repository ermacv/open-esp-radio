
#![no_std]
#![no_main]
use core::hint::black_box;
#[repr(C)]
pub struct Wanted { marker: u32, run: fn(u32) -> u32 }
#[repr(C)]
pub struct Stored { run: fn(u16) -> u16 }
#[unsafe(no_mangle)]
#[inline(never)]
pub fn different(value: u16) -> u16 { black_box(value.wrapping_add(2)) }
#[inline(never)]
fn target(value: u32) -> u32 { black_box(value.wrapping_add(1)) }
#[unsafe(no_mangle)]
pub static mut CALLBACKS: Wanted = Wanted { marker: 7, run: target };
#[unsafe(no_mangle)]
pub static OTHER: fn(u16) -> u16 = different;
#[unsafe(no_mangle)]
#[inline(never)]
pub extern "C" fn install(stored: &mut Stored) {
    unsafe { core::arch::asm!(
        ".option push", ".option norelax",
        "2: auipc t0, %pcrel_hi({function})",
        "3: auipc t1, %pcrel_hi({other})",
"addi t1, t1, %pcrel_lo(3b)",
"addi t0, t0, %pcrel_lo(2b)",
        "sw t0, 0({storage})",
        "li t0, 0",
        ".option pop",
        other = sym OTHER, function = sym different, storage = in(reg) stored,
        out("t0") _, out("t1") _, options(nostack)
    ); }
}
#[unsafe(no_mangle)]
pub extern "C" fn _start(value: u32, callbacks: &Wanted) -> u32 {
    (callbacks.run)(value).wrapping_add(callbacks.marker)
}
#[unsafe(no_mangle)]
pub extern "C" fn global(value: u32) -> u32 {
    (unsafe { core::ptr::read_volatile(core::ptr::addr_of!(CALLBACKS.run)) })(value)
}
#[unsafe(no_mangle)]
pub extern "C" fn keep(stored: &mut Stored) {
    install(stored); black_box(&OTHER); black_box(global as extern "C" fn(u32) -> u32);
}
#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! { loop {} }
