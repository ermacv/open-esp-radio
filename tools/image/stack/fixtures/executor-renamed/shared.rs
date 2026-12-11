
#![no_std]
pub mod task {
    pub trait Body { fn run(); }
    #[derive(Clone, Copy)]
    pub struct PollBoundary;
    #[derive(Clone, Copy)]
    pub struct Unmarked;
    #[inline(never)]
    pub fn renamed_poll_task<F: Body>(_: PollBoundary) -> bool { F::run(); core::hint::black_box(false) }
    pub fn poll<F: Body>() -> bool { renamed_poll_task::<F>(PollBoundary) }
}
