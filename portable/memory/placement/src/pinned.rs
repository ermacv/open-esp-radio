//! A value pinned where it is made.

/// Pin a value where it is made: `pinned!(name = value);` lays the value in a
/// local and gives `name` as its pin, a `Pin<&mut _>`; `pinned!(mut name =
/// value);` gives a pin that is itself mutable, to poll it more than once.
///
/// The value is written into its local and not moved again, so a future of any
/// size costs what it captured. [`core::pin::pin!`] is not that since Rust 1.99:
/// it makes the value beside its place and moves it in, whole, which the
/// optimizer removes in some places and not in others.
///
/// It is a statement, not an expression: the local lies in the block where the
/// statement stands, and is dropped, still pinned, at that block's end. The
/// value's own temporaries end with the statement.
///
/// ```
/// use core::future::Future;
///
/// fn ready<F: Future>(future: F) -> bool {
///     oer_portable_memory_placement::pinned!(future = future);
///     let waker = core::task::Waker::noop();
///     future.poll(&mut core::task::Context::from_waker(waker)).is_ready()
/// }
/// assert!(ready(async {}));
/// ```
///
/// What is pinned is the value itself. Of a `&mut T` it is that reference,
/// never the `T` behind it, which its owner may still move: the statement takes
/// no type from its caller, so nothing asks the reference to be seen through.
#[macro_export]
macro_rules! pinned {
    ($name:ident = $value:expr $(,)?) => {
        let mut $name = $value;
        // SAFETY: the local holds the value until the end of its block, which
        // drops it there. Its name is taken by the pin in this statement, so no
        // code can name the local again, to move its value or to reach it but
        // through the pin; and between the two statements stands none of the
        // caller's code, whose expression ended with the first.
        let $name = unsafe { ::core::pin::Pin::new_unchecked(&mut $name) };
    };
    (mut $name:ident = $value:expr $(,)?) => {
        $crate::pinned!($name = $value);
        let mut $name = $name;
    };
}
