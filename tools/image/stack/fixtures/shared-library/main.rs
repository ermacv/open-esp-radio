
#![no_std]
#![no_main]
use shared::Payload;

static mut HOOK: Option<fn(&mut Payload<u32>, Option<&u8>) -> u32> = None;

mod local {
    #[inline(never)]
    pub fn replace(payload: &mut shared::Payload<u32>, _: Option<&u8>) -> u32 {
        payload.value = 0;
        1
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn keep(on: bool) {
    unsafe { HOOK = Some(if on { shared::consume } else { local::replace }) };
}

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let mut payload = Payload { value: 7, tag: 0 };
    if let Some(hook) = unsafe { HOOK } {
        core::hint::black_box(hook(&mut payload, None));
    }
    loop {}
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {}
}
