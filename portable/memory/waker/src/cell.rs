//! The atomics and the cell, from `core` or from the model checker: this crate's, and those of
//! `oer-portable-memory-hand-over`, whose words and slots the checker has to see too.

#[cfg(not(feature = "loom"))]
pub use core::sync::atomic::{AtomicU8, AtomicU32, AtomicUsize, fence};
#[cfg(feature = "loom")]
pub use model::{AtomicU8, AtomicU32, AtomicUsize, UnsafeCell, fence};

/// `core`'s cell under the model checker's access method.
#[cfg(not(feature = "loom"))]
#[derive(Debug)]
pub struct UnsafeCell<T>(core::cell::UnsafeCell<T>);

#[cfg(not(feature = "loom"))]
impl<T> UnsafeCell<T> {
    /// A cell of `value`.
    pub const fn new(value: T) -> Self {
        Self(core::cell::UnsafeCell::new(value))
    }

    /// Read what lies in the cell.
    #[inline(always)]
    #[optimize(speed)] pub fn with<R>(&self, access: impl FnOnce(*const T) -> R) -> R {
        access(self.0.get())
    }

    /// Write what lies in the cell.
    #[inline(always)]
    #[optimize(speed)] pub fn with_mut<R>(&self, access: impl FnOnce(*mut T) -> R) -> R {
        access(self.0.get())
    }
}

/// The checker's own have no constant constructor, and a place is made by one. So each is made at
/// its first use, by the thread that uses it, which the checker takes for a release of all that
/// the thread did before. A model therefore uses each place once, from its first thread, before
/// it spawns another.
#[cfg(feature = "loom")]
mod model {
    use core::sync::atomic::Ordering;
    use std::sync::OnceLock;

    pub use loom::sync::atomic::fence;

    macro_rules! atomics {
        ($($name:ident: $word:ty;)*) => {$(
            /// An atomic word of the model.
            pub struct $name {
                first: $word,
                word: OnceLock<loom::sync::atomic::$name>,
            }

            impl $name {
                /// A word of `first`.
                pub const fn new(first: $word) -> Self {
                    Self { first, word: OnceLock::new() }
                }
                fn word(&self) -> &loom::sync::atomic::$name {
                    self.word.get_or_init(|| loom::sync::atomic::$name::new(self.first))
                }
                pub fn load(&self, order: Ordering) -> $word {
                    self.word().load(order)
                }
                pub fn store(&self, value: $word, order: Ordering) {
                    self.word().store(value, order);
                }
                pub fn swap(&self, value: $word, order: Ordering) -> $word {
                    self.word().swap(value, order)
                }
                pub fn fetch_or(&self, value: $word, order: Ordering) -> $word {
                    self.word().fetch_or(value, order)
                }
                pub fn fetch_and(&self, value: $word, order: Ordering) -> $word {
                    self.word().fetch_and(value, order)
                }
                /// # Errors
                /// The word was another than `current`.
                pub fn compare_exchange(
                    &self,
                    current: $word,
                    new: $word,
                    success: Ordering,
                    failure: Ordering,
                ) -> Result<$word, $word> {
                    self.word().compare_exchange(current, new, success, failure)
                }
            }
        )*};
    }

    atomics! {
        AtomicU8: u8;
        AtomicU32: u32;
        AtomicUsize: usize;
    }

    /// `core`'s cell, each access of which the checker compares with the others.
    pub struct UnsafeCell<T> {
        value: core::cell::UnsafeCell<T>,
        seen: OnceLock<loom::cell::UnsafeCell<()>>,
    }

    impl<T> UnsafeCell<T> {
        pub const fn new(value: T) -> Self {
            Self {
                value: core::cell::UnsafeCell::new(value),
                seen: OnceLock::new(),
            }
        }
        fn seen(&self) -> &loom::cell::UnsafeCell<()> {
            self.seen.get_or_init(|| loom::cell::UnsafeCell::new(()))
        }
        pub fn with<R>(&self, access: impl FnOnce(*const T) -> R) -> R {
            self.seen().with(|_| access(self.value.get()))
        }
        pub fn with_mut<R>(&self, access: impl FnOnce(*mut T) -> R) -> R {
            self.seen().with_mut(|_| access(self.value.get()))
        }
    }
}
