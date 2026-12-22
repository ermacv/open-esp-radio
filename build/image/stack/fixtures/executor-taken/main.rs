
#![no_std]
#![no_main]
use oer_soc_espressif_family_platform_executor::task::{Body, poll};
struct First;
struct Second;
struct Third;
impl Body for First { #[inline(never)] fn run() { core::hint::black_box([1u8; 256]); } }
impl Body for Second { #[inline(never)] fn run() { core::hint::black_box([2u8; 32]); } }
impl Body for Third { #[inline(never)] fn run() { core::hint::black_box([3u8; 64]); } }
#[inline(never)]
fn polls(index: u8) {
    match index {
        0 => { poll::<First>(); }
        1 => { poll::<Second>(); }
        _ => {}
    }
}
#[inline(never)]
#[allow(dead_code)]
fn unpolled() { poll::<Third>(); }
#[unsafe(no_mangle)] pub extern "C" fn _start() -> ! {
    loop { polls(core::hint::black_box(0)); polls(core::hint::black_box(1)); }
}
#[unsafe(no_mangle)] pub fn keep() { core::hint::black_box(oer_soc_espressif_family_platform_executor::task::poll_task::<Third> as fn(oer_soc_espressif_family_platform_executor::task::PollBoundary) -> bool); }
#[panic_handler] fn panic(_: &core::panic::PanicInfo) -> ! { loop {} }
