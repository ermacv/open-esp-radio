//! How much memory each seat has: the composition's numbers, whose sum the
//! build compares with the pool.

use core::marker::PhantomData;

use oer_protocols_network_core::{Holds, NewPool, Pool, WindowBlocks};

/// The blocks of one seat: its connection has them from the start, whatever
/// anybody else does.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Share {
    given: usize,
    window: WindowBlocks,
    read: usize,
}

impl Share {
    /// `given` blocks to write in, and given and not acknowledged, together;
    /// `window` of the window, what a peer may have under way or unread; and
    /// `read` texts out of it, on their way to the reader and in its hands.
    /// `None` if any is none.
    #[must_use]
    pub const fn new(given: usize, window: usize, read: usize) -> Option<Self> {
        match WindowBlocks::new(window) {
            Some(window) if given != 0 && read != 0 => Some(Self {
                given,
                window,
                read,
            }),
            _ => None,
        }
    }

    #[optimize(speed)] pub(super) const fn given(&self) -> usize {
        self.given
    }

    pub(super) const fn window(&self) -> WindowBlocks {
        self.window
    }

    #[optimize(speed)] pub(super) const fn read(&self) -> usize {
        self.read
    }
}

/// The connections strangers opened that no seat has taken yet.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Waiting {
    connections: usize,
    window: WindowBlocks,
}

impl Waiting {
    /// Nobody listens.
    pub const NONE: Self = Self {
        connections: 0,
        window: WindowBlocks::ONE,
    };

    /// `connections` of them, over every listener, each with a window of
    /// `window` blocks until a seat takes it. It never shrinks, so a seat that
    /// takes one has at least as many. `None` if either is none.
    #[must_use]
    pub const fn new(connections: usize, window: usize) -> Option<Self> {
        match WindowBlocks::new(window) {
            Some(window) if connections != 0 => Some(Self {
                connections,
                window,
            }),
            _ => None,
        }
    }

    pub(super) const fn connections(&self) -> usize {
        self.connections
    }

    pub(super) const fn window(&self) -> WindowBlocks {
        self.window
    }
}

/// A composition's memory for its connections. A service whose pool does not
/// hold the sum does not build:
///
/// ```compile_fail,E0080
/// # use oer_protocols_network_runtime::{Kept, Plan, Share, Waiting};
/// # use oer_protocols_network_core::{Holds, NewPool};
/// struct Two;
/// impl Plan<2> for Two {
///     const SEATS: [Share; 2] = [Share::new(2, 2, 1).unwrap(); 2];
///     const WAITING: Waiting = Waiting::new(1, 1).unwrap();
///     const DATAGRAMS: usize = 2;
/// }
/// fn f(pool: NewPool<'_, (), 64, 12>, holds: Holds<(), 3, 2, 2>) {
///     let _kept = Kept::<_, Two, 2>::of(pool, holds);
/// }
/// # let _: fn(NewPool<'_, (), 64, 12>, Holds<(), 3, 2, 2>) = f;
/// ```
///
/// One block more, and it does:
///
/// ```
/// # use oer_protocols_network_runtime::{Kept, Plan, Share, Waiting};
/// # use oer_protocols_network_core::{Holds, NewPool};
/// struct Two;
/// impl Plan<2> for Two {
///     const SEATS: [Share; 2] = [Share::new(2, 2, 1).unwrap(); 2];
///     const WAITING: Waiting = Waiting::new(1, 1).unwrap();
///     const DATAGRAMS: usize = 2;
/// }
/// fn f(pool: NewPool<'_, (), 64, 13>, holds: Holds<(), 3, 2, 2>) {
///     let _kept = Kept::<_, Two, 2>::of(pool, holds);
/// }
/// # let _: fn(NewPool<'_, (), 64, 13>, Holds<(), 3, 2, 2>) = f;
/// ```
pub trait Plan<const SEATS: usize> {
    /// Each seat's share, in the order the service gives the seats in.
    const SEATS: [Share; SEATS];
    /// What waits for a seat.
    const WAITING: Waiting;
    /// The blocks left for datagrams and everything else, at least.
    const DATAGRAMS: usize;
}

/// The numbers that a plan implies, for the storages of a composition that says it: every plan has
/// them. The build compares the storages with the plan all the same ([`Kept`]).
///
/// ```
/// use oer_protocols_network_runtime::{Plan, Share, Sizes, Waiting};
/// struct Two;
/// impl Plan<2> for Two {
///     const SEATS: [Share; 2] = [Share::new(4, 3, 1).unwrap(), Share::new(2, 5, 1).unwrap()];
///     const WAITING: Waiting = Waiting::new(1, 1).unwrap();
///     const DATAGRAMS: usize = 6;
/// }
/// assert_eq!((Two::PLACES, Two::GIVEN, Two::WINDOW, Two::SEGMENTS), (3, 4, 5, 8));
/// assert_eq!(Two::POOL, (4 + 3 + 1) + (2 + 5 + 1) + 1 + 6);
/// ```
pub trait Sizes<const SEATS: usize>: Plan<SEATS> {
    /// The connections that the table has places for: every seat's, and those that wait.
    const PLACES: usize = SEATS + Self::WAITING.connections;
    /// The most blocks that one of them is given.
    const GIVEN: usize = most(&Self::SEATS, &Self::WAITING).0;
    /// The largest window of one of them, in blocks.
    const WINDOW: usize = most(&Self::SEATS, &Self::WAITING).1;
    /// The segments that one of them may have under way: two for each block given, for a peer whose
    /// segments are smaller than a block.
    const SEGMENTS: usize = 2 * Self::GIVEN;
    /// The blocks of the pool.
    const POOL: usize = sum(&Self::SEATS, &Self::WAITING) + Self::DATAGRAMS;
}

impl<W: Plan<SEATS>, const SEATS: usize> Sizes<SEATS> for W {}

/// The most given blocks and the largest window of a plan's connections.
const fn most(seats: &[Share], waiting: &Waiting) -> (usize, usize) {
    let (mut given, mut window) = (0, waiting.window.get());
    let mut rest = seats;
    while let [share, others @ ..] = rest {
        if share.given > given {
            given = share.given;
        }
        if share.window.get() > window {
            window = share.window.get();
        }
        rest = others;
    }
    (given, window)
}

/// The blocks of a plan: every seat's, and those of who waits for one.
const fn sum(seats: &[Share], waiting: &Waiting) -> usize {
    let mut sum = waiting.connections.saturating_mul(waiting.window.get());
    let mut rest = seats;
    while let [share, others @ ..] = rest {
        // What a seat takes of a stranger's brings the window it had.
        let window = if share.window.get() > waiting.window.get() {
            share.window.get()
        } else {
            waiting.window.get()
        };
        sum = sum
            .saturating_add(share.given)
            .saturating_add(window)
            .saturating_add(share.read);
        rest = others;
    }
    sum
}

/// What of a plan is past what a table of `places` holds, each with `blocks`
/// given and a window of `cells`: a check of the build.
const fn misfit(
    seats: &[Share],
    waiting: &Waiting,
    places: usize,
    blocks: usize,
    cells: usize,
) -> Option<&'static str> {
    let mut rest = seats;
    while let [share, others @ ..] = rest {
        if share.given > blocks {
            return Some("a seat has no more given blocks than the table's BLOCKS");
        }
        if share.window.get() > cells {
            return Some("a seat's window is no larger than the table's CELLS");
        }
        rest = others;
    }
    if waiting.connections != 0 && waiting.window.get() > cells {
        return Some("who waits has a window of the table's CELLS at most");
    }
    if seats.len().saturating_add(waiting.connections) > places {
        return Some("the table has a place for each seat, and for each who waits");
    }
    None
}

/// The plan of a network without connections: it has the type of its
/// neighbors, keeps no block, and its storage takes none either.
pub struct NoSeats;

impl Plan<0> for NoSeats {
    const SEATS: [Share; 0] = [];
    const WAITING: Waiting = Waiting::NONE;
    const DATAGRAMS: usize = 0;
}

/// Of this brand's pool alone, and of this plan.
type PlanOf<B, W> = PhantomData<(fn(B) -> B, W)>;

/// The proof that a pool keeps the blocks of plan `W` for its connections.
/// Only [`Self::of`] and [`Self::again`] make one, and [`Seats::open`] takes it.
/// The plan is within what the table holds, or it does not build:
///
/// ```compile_fail,E0080
/// # use oer_protocols_network_runtime::{Kept, Plan, Share, Waiting};
/// # use oer_protocols_network_core::{Holds, NewPool};
/// struct Two;
/// impl Plan<2> for Two {
///     const SEATS: [Share; 2] = [Share::new(2, 3, 1).unwrap(); 2];
///     const WAITING: Waiting = Waiting::NONE;
///     const DATAGRAMS: usize = 2;
/// }
/// fn f(pool: NewPool<'_, (), 64, 20>, holds: Holds<(), 2, 2, 2>) {
///     let _kept = Kept::<_, Two, 2>::of(pool, holds);
/// }
/// # let _: fn(NewPool<'_, (), 64, 20>, Holds<(), 2, 2, 2>) = f;
/// ```
///
/// With three blocks for a window it does:
///
/// ```
/// # use oer_protocols_network_runtime::{Kept, Plan, Share, Waiting};
/// # use oer_protocols_network_core::{Holds, NewPool};
/// struct Two;
/// impl Plan<2> for Two {
///     const SEATS: [Share; 2] = [Share::new(2, 3, 1).unwrap(); 2];
///     const WAITING: Waiting = Waiting::NONE;
///     const DATAGRAMS: usize = 2;
/// }
/// fn f(pool: NewPool<'_, (), 64, 20>, holds: Holds<(), 2, 2, 3>) {
///     let _kept = Kept::<_, Two, 2>::of(pool, holds);
/// }
/// # let _: fn(NewPool<'_, (), 64, 20>, Holds<(), 2, 2, 3>) = f;
/// ```
///
/// [`Seats::open`]: crate::Seats::open
#[must_use = "a service with streams is made with it"]
pub struct Kept<B, W, const SEATS: usize> {
    of: PlanOf<B, W>,
}

impl<B, W: Plan<SEATS>, const SEATS: usize> Kept<B, W, SEATS> {
    /// The blocks of the plan, which a pool of `POOL` holds with
    /// [`Plan::DATAGRAMS`] beside them, for a table of `PLACES`, `BLOCKS` and
    /// `CELLS`: known when this compiles.
    const fn blocks<
        const POOL: usize,
        const PLACES: usize,
        const BLOCKS: usize,
        const CELLS: usize,
    >() -> usize {
        const {
            if let Some(why) = misfit(&W::SEATS, &W::WAITING, PLACES, BLOCKS, CELLS) {
                panic!("{}", why);
            }
            let sum = sum(&W::SEATS, &W::WAITING);
            if sum.saturating_add(W::DATAGRAMS) > POOL {
                panic!("the pool holds every seat's blocks, and the datagrams'");
            }
            sum
        }
    }

    /// Keep the plan's blocks in a pool that was just claimed, for a table that
    /// `holds` as much. That it does, and that the pool holds the blocks with
    /// [`Plan::DATAGRAMS`] beside them, is known when this compiles, and nobody has
    /// a block of a new pool: there is nothing to refuse.
    pub fn of<
        'm,
        const SIZE: usize,
        const POOL: usize,
        const PLACES: usize,
        const BLOCKS: usize,
        const CELLS: usize,
        const NAMED: usize,
    >(
        pool: NewPool<'m, B, SIZE, POOL, NAMED>,
        _: Holds<B, PLACES, BLOCKS, CELLS>,
    ) -> (Self, Pool<'m, B, SIZE>) {
        let pool = pool.keeping(Self::blocks::<POOL, PLACES, BLOCKS, CELLS>());
        (Self { of: PhantomData }, pool)
    }
}
