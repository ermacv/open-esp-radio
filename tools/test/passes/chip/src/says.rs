//! What a program of the chip's port says to the evaluator, each by a call of an empty function by its name: where the
//! count begins and ends, and what the air and the MAC do. And the table of a program's cases.

/// The evaluator reads the number: 1 a go begins, 2 it ends, 3 a round of the level; over the bridge 4 a wake
/// of the data's level and 5 one of the network, 6 the network's own turn begins and 7 it ends.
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

/// The case that the evaluator asks for: of `ways`, or behind them of the points of what `grows`, by what `makes` it.
#[allow(
    dead_code,
    reason = "two of the programs have an application, and ask for it too"
)]
pub(crate) fn asked<W: Copy>(ways: &[W], grows: &[Grows], makes: &[fn(u32, u32) -> W]) -> W {
    case(chosen(), ways, grows, makes)
}

/// As [`asked`], or what a scenario `is`, whose steps the application is told one by one.
#[allow(dead_code, reason = "two of the programs have an application")]
pub(crate) fn asked_or_told<W: Copy>(
    ways: &[W],
    grows: &[Grows],
    makes: &[fn(u32, u32) -> W],
    is: impl FnOnce() -> W,
) -> W {
    match chosen() {
        u32::MAX => is(),
        at => case(at, ways, grows, makes),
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

fn case<W: Copy>(at: u32, ways: &[W], grows: &[Grows], makes: &[fn(u32, u32) -> W]) -> W {
    let Ok(at) = usize::try_from(at) else {
        panic!("the evaluator names a case");
    };
    if let Some(way) = ways.get(at) {
        return *way;
    }
    let point = point(grows, at - ways.len());
    let Some((makes, many, together)) =
        point.and_then(|(way, many, together)| Some((makes.get(way)?, many, together)))
    else {
        panic!("the evaluator names a case");
    };
    makes(many, together)
}

#[path = "../../program/src/grows.rs"]
mod axes;
use axes::point;
pub(crate) use axes::{Axis, Grows};

/// So many clients.
#[inline(never)]
pub(crate) fn clients() {
    core::hint::black_box("clients");
}

/// So many frames that go together.
#[inline(never)]
pub(crate) fn frames() {
    core::hint::black_box("frames");
}

/// So many clients, as many as the image has places for.
#[allow(dead_code, reason = "a station has none")]
pub(crate) const fn of_clients(most: usize) -> Axis {
    Axis::of(clients, most, &[1, 2, 4, 8, 15])
}

/// The ways that grow: each by the function of its name, its two axes, and what makes the case of a point.
macro_rules! grows {
    ($($name:ident: $many:expr, $together:expr => $makes:expr;)*) => {
        $(#[inline(never)]
        fn $name(_: u32, _: u32) {
            core::hint::black_box(stringify!($name));
        })*

        // USED-BY: `oer-tools-test-passes-count` reads the table from the ELF by its name.
        #[used]
        static GROWS: [$crate::says::Grows; [$(stringify!($name)),*].len()] = [
            $($crate::says::Grows { name: $name, axes: [$many, $together] }),*
        ];
        const MAKES: [fn(u32, u32) -> (Way, u8); GROWS.len()] = [$($makes),*];
    };
}
pub(crate) use grows;

/// The cases by the names of functions that nobody calls, each with its way and the clients that are linked;
/// `$together` frames of each lie between two marks. An `_n_` in a name is that number, where it
/// follows from the image, and a `_` at its end is for two whose names differ by it alone.
macro_rules! cases {
    ($($name:ident: $way:expr, $linked:literal, $together:expr;)*) => {
        $(#[inline(never)]
        fn $name() {
            core::hint::black_box(stringify!($name));
        })*

        const WAYS: [(Way, u8); [$($linked),*].len()] = [$(($way, $linked)),*];
        // USED-BY: `oer-tools-test-passes-count` reads both tables from the ELF by their names.
        #[used]
        static CASES: [fn(); WAYS.len()] = [$($name),*];
        /// The frames of each case between two marks.
        // USED-BY: `oer-tools-test-passes-count`, as the table above.
        #[used]
        static FRAMES: [u32; WAYS.len()] = [$($together as u32),*];
    };
}
pub(crate) use cases;
