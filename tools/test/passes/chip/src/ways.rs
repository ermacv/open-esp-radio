//! The table of a program's cases, of one whose cases are written in Rust: the parts of a radio by themselves, which have no application
//! that a scenario could tell.

/// The case to run. The evaluator answers in its place.
#[inline(never)]
pub(crate) fn chosen() -> u32 {
    core::hint::black_box(0)
}

/// The case that the evaluator asks for: of `ways`, or behind them of the points of what `grows`, by what `makes` it.
pub(crate) fn asked<W: Copy>(ways: &[W], grows: &[Grows], makes: &[fn(u32, u32) -> W]) -> W {
    case(chosen(), ways, grows, makes)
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
        static GROWS: [$crate::ways::Grows; [$(stringify!($name)),*].len()] = [
            $($crate::ways::Grows { name: $name, axes: [$many, $together] }),*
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
