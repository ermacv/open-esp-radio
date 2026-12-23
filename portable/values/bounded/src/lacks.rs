//! What a type must not have.

/// Refuses the build where `Type` has any of the traits named after it:
/// `lacks!(Type: Clone, Copy);` beside a type on which the reason of an
/// `unsafe` block rests.
///
/// The type is a concrete one, so that a bound is asked as it is used: a proof
/// `P<T>` with `Clone` for each `T: Clone` is found by `P<()>`, and a cell
/// that asks no `Send` of its value by `C<*mut ()>`. It costs the image
/// nothing.
///
/// ```
/// use oer_portable_values_bounded::lacks;
/// struct Right<T>(core::marker::PhantomData<T>);
/// lacks!(Right<()>: Clone, Copy, Default);
/// lacks!(core::cell::Cell<u8>: Sync);
/// ```
///
/// One of the traits is enough to refuse it:
///
/// ```compile_fail,E0283
/// use oer_portable_values_bounded::lacks;
/// #[derive(Clone)]
/// struct Right<T>(core::marker::PhantomData<T>);
/// lacks!(Right<()>: Default, Clone);
/// ```
#[macro_export]
macro_rules! lacks {
    ($type:ty: $($absent:path),+ $(,)?) => {
        // A type that has a trait of the list has two ways to be `Asked`, and
        // the compiler, which is not told which of them, refuses to choose.
        const _: fn() = || {
            trait Asked<By> {
                fn asked() {}
            }
            impl<T: ?Sized> Asked<()> for T {}
            $({
                struct Has;
                impl<T: ?Sized + $absent> Asked<Has> for T {}
            })+
            <$type as Asked<_>>::asked();
        };
    };
}
