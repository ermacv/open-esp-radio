
#![no_std]
#![no_main]

static mut HOOK: Option<fn(u32) -> u32> = None;
static mut OTHER: Option<fn(u8)> = None;
static mut NEGATE: Option<fn(i32) -> i32> = None;

#[inline(never)]
fn shallow(value: u32) -> u32 {
    value + 1
}

#[inline(never)]
fn twice(value: u32) -> u32 {
    value * 2
}

#[inline(never)]
fn negate(value: i32) -> i32 {
    -value
}

#[inline(never)]
fn halve(value: i32) -> i32 {
    value / 2
}

#[unsafe(no_mangle)]
#[inline(never)]
pub fn deep(value: u8) {
    let callback: fn() = unsafe { core::mem::transmute(usize::from(value)) };
    callback();
    let mut buffer = [0u32; 64];
    for (i, word) in buffer.iter_mut().enumerate() {
        unsafe { core::ptr::write_volatile(word, i as u32 + u32::from(value)) };
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn keep(on: bool) {
    unsafe {
        HOOK = Some(if on { shallow } else { twice });
        if on {
            OTHER = Some(deep);
        }
        if let Some(other) = OTHER {
            other(1);
        }
        NEGATE = Some(if on { negate } else { halve });
        if let Some(negate) = NEGATE {
            core::hint::black_box(negate(1));
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn _start(value: u32) -> u32 {
    match unsafe { HOOK } {
        Some(hook) => hook(value),
        None => 0,
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    loop {}
}
