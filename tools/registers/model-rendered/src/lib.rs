//! The thin PAC renderer's synthetic chip (`oer-tools-registers-model`'s
//! `synthetic`) in each variant its tests need. The build script renders
//! every variant into `OUT_DIR/<variant>.rs`; each test file holds one
//! variant as its `pac` module and runs the programs over it on host
//! memory, and `tests/refused.rs` hands the programs no owner may build to
//! the pinned rustc on its standard input. Nothing rendered is committed,
//! and no test starts the programs it builds: they run as tests.
//!
//! The library keeps what a program prints, per test thread, for the test
//! that runs it: a test file imports [`println`] and [`print`] in place of
//! the standard ones.
#![forbid(unsafe_code)]

use std::cell::RefCell;

thread_local! {
    static PRINTED: RefCell<String> = const { RefCell::new(String::new()) };
}

/// Keep `text` as printed by this thread's program.
pub fn keep(text: &str) {
    PRINTED.with_borrow_mut(|printed| printed.push_str(text));
}

/// What this thread's program printed since the last call.
#[must_use]
pub fn printed() -> String {
    PRINTED.with_borrow_mut(std::mem::take)
}

/// [`std::println`], kept for the test.
#[macro_export]
macro_rules! println {
    ($($argument:tt)*) => {
        $crate::keep(&format!("{}\n", format_args!($($argument)*)))
    };
}

/// [`std::print`], kept for the test.
#[macro_export]
macro_rules! print {
    ($($argument:tt)*) => {
        $crate::keep(&format!($($argument)*))
    };
}
