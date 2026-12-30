//! A poll in a frame of its own.

/// Await `$future` pinned in place, polled by [`poll_apart`] in a frame of
/// its own: inlined into one poll, its temporaries would lie beside the
/// PHY's deepest calls on the radio executor's interrupt stack. `Ready` is handed on, so it is
/// not polled after its end.
macro_rules! apart {
    ($future:expr) => {{
        oer_portable_memory_placement::pinned!(mut future = $future);
        core::future::poll_fn(|context| $crate::apart::poll_apart(future.as_mut(), context)).await
    }};
}
pub(crate) use apart;

/// Poll `future` in this function's frame, never inlined into its caller's.
#[inline(never)]
pub(crate) fn poll_apart<F: core::future::Future>(
    future: core::pin::Pin<&mut F>,
    context: &mut core::task::Context<'_>,
) -> core::task::Poll<F::Output> {
    future.poll(context)
}
