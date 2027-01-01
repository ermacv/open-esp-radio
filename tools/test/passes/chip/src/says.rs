//! What a program of the chip's port says to the evaluator, each by a call of an empty function by its name: where the
//! count begins and ends, and what the air and the MAC do.

/// The evaluator reads the number: 1 a go begins, 2 it ends, 3 a round of the level; over the bridge 4 a wake
/// of the data's level and 5 one of the network, 6 the network's own turn begins and 7 it ends.
#[inline(never)]
pub(crate) fn mark(of: u32) {
    core::hint::black_box(of);
}

/// The case is over. The evaluator ends here.
#[inline(never)]
pub(crate) fn over() -> ! {
    loop {
        core::hint::spin_loop();
    }
}

/// `frame` lands: the evaluator has the MAC write it behind its receive header.
#[inline(never)]
pub(crate) fn lands(frame: &[u8]) {
    core::hint::black_box(frame);
}

/// The MAC interrupts for what landed or ended: the evaluator enters its handler.
#[inline(never)]
pub(crate) fn interrupts() {
    core::hint::black_box(());
}

/// How many chains the air took and acknowledged. The evaluator has the MAC end them and answers in its place.
#[inline(never)]
pub(crate) fn aired() -> u32 {
    core::hint::black_box(0)
}

/// Whether the air had something to take.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum Air {
    Ended,
    Nothing,
}

/// The air takes what is published, and it is acknowledged.
pub(crate) fn airs() -> Air {
    match aired() {
        0 => Air::Nothing,
        _ => Air::Ended,
    }
}

/// A part of the next thing that the application of a scenario does ([`oer_tools_test_passes_told`]). The evaluator answers in its place.
#[allow(dead_code, reason = "two of the programs have an application")]
#[inline(never)]
pub(crate) fn told(part: u32) -> u32 {
    core::hint::black_box(part)
}

/// What the program says of itself to the evaluator: the thing by its number, and what it is.
#[allow(dead_code, reason = "two of the programs have an application")]
#[inline(never)]
pub(crate) fn fact(of: u32, is: u32) {
    core::hint::black_box((of, is));
}
