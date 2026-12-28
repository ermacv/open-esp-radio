//! The cases, and what they say to the evaluator: each is a call of a function by its name.

/// The count begins and ends here: 1 a frame's begin, 2 its end. The evaluator reads the number.
#[inline(never)]
pub(crate) fn mark(of: u32) {
    core::hint::black_box(of);
}

/// The case to run. The evaluator answers in its place.
#[inline(never)]
pub(crate) fn chosen() -> u32 {
    core::hint::black_box(0)
}

/// The case is over. The evaluator ends here.
#[inline(never)]
pub(crate) fn over() -> ! {
    loop {
        core::hint::spin_loop();
    }
}

#[inline(never)]
fn first_reset() {
    core::hint::black_box(());
}

// USED-BY: `oer-tools-test-passes-count` reads both tables from the ELF by their names.
#[used]
static CASES: [fn(); 1] = [first_reset];
/// The frames of each case between two marks.
// USED-BY: `oer-tools-test-passes-count`, as the table above.
#[used]
static FRAMES: [u32; 1] = [1];
