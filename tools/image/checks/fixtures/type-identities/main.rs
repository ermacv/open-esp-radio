#![no_std]
#![no_main]
mod alpha {
    pub struct State(pub [u8; 256]);
}
mod beta {
    pub struct State(pub [u8; 320]);
}
struct Generic<T>(T);
async fn future<const N: usize>() {
    let value = [1u8; N];
    core::future::pending::<()>().await;
    core::hint::black_box(value);
}
#[unsafe(no_mangle)]
pub fn keep() {
    core::hint::black_box(Generic(alpha::State([0; 256])));
    core::hint::black_box(Generic(beta::State([0; 320])));
    core::hint::black_box(future::<256>());
    core::hint::black_box(future::<320>());
}
#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    loop {}
}
