//! How much memory each seat has: the composition's numbers, whose sum the
//! build compares with the pool.

use core::marker::PhantomData;

use oer_protocols_network_core::{BlocksOut, Pool, WindowBlocks};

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

    pub(super) const fn given(&self) -> usize {
        self.given
    }

    pub(super) const fn window(&self) -> WindowBlocks {
        self.window
    }

    pub(super) const fn read(&self) -> usize {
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
/// # use oer_protocols_network_core::Pool;
/// struct Two;
/// impl Plan<2> for Two {
///     const SEATS: [Share; 2] = [Share::new(2, 2, 1).unwrap(); 2];
///     const WAITING: Waiting = Waiting::new(1, 1).unwrap();
///     const DATAGRAMS: usize = 2;
/// }
/// fn f<B>(pool: &mut Pool<'_, B, 64, 12>) {
///     let _kept = Kept::<B, Two, 2>::of(pool);
/// }
/// # oer_protocols_network_core::with_local_network(|right| {
/// #     let mut memory = [const { oer_protocols_network_core::BlockPlace::<64>::new() }; 12];
/// #     let (mut pool, _) = oer_protocols_network_core::claim(right, &mut memory);
/// #     f(&mut pool);
/// # });
/// ```
///
/// One block more, and it does:
///
/// ```
/// # use oer_protocols_network_runtime::{Kept, Plan, Share, Waiting};
/// # use oer_protocols_network_core::Pool;
/// struct Two;
/// impl Plan<2> for Two {
///     const SEATS: [Share; 2] = [Share::new(2, 2, 1).unwrap(); 2];
///     const WAITING: Waiting = Waiting::new(1, 1).unwrap();
///     const DATAGRAMS: usize = 2;
/// }
/// fn f<B>(pool: &mut Pool<'_, B, 64, 13>) {
///     let _kept = Kept::<B, Two, 2>::of(pool);
/// }
/// # oer_protocols_network_core::with_local_network(|right| {
/// #     let mut memory = [const { oer_protocols_network_core::BlockPlace::<64>::new() }; 13];
/// #     let (mut pool, _) = oer_protocols_network_core::claim(right, &mut memory);
/// #     f(&mut pool);
/// # });
/// ```
pub trait Plan<const SEATS: usize> {
    /// Each seat's share, in the order the service gives the seats in.
    const SEATS: [Share; SEATS];
    /// What waits for a seat.
    const WAITING: Waiting;
    /// The blocks left for datagrams and everything else, at least.
    const DATAGRAMS: usize;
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

/// What a table and its lanes hold at most.
pub(super) struct Most {
    pub(super) places: usize,
    pub(super) blocks: usize,
    pub(super) cells: usize,
    pub(super) read: usize,
}

/// What of a plan is past what a place and its lanes hold: a check of the
/// build.
pub(super) const fn misfit(
    seats: &[Share],
    waiting: &Waiting,
    most: &Most,
) -> Option<&'static str> {
    let mut rest = seats;
    while let [share, others @ ..] = rest {
        if share.given > most.blocks {
            return Some("a seat has no more given blocks than the table's BLOCKS");
        }
        if share.window.get() > most.cells {
            return Some("a seat's window is no larger than the table's CELLS");
        }
        if share.read > most.read {
            return Some("a seat has no more read texts than its lanes' READ");
        }
        rest = others;
    }
    if waiting.window.get() > most.cells {
        return Some("who waits has a window of the table's CELLS at most");
    }
    if seats.len().saturating_add(waiting.connections) > most.places {
        return Some("the table has a place for each seat, and for each who waits");
    }
    None
}

/// Of this brand's pool alone, and of this plan.
type PlanOf<B, W> = PhantomData<(fn(B) -> B, W)>;

/// The proof that a pool keeps the blocks of plan `W` for its connections.
/// Only [`Self::of`] makes one, and [`Service::with_streams`] takes it.
///
/// [`Service::with_streams`]: crate::Service::with_streams
#[must_use = "a service with streams is made with it"]
pub struct Kept<B, W, const SEATS: usize> {
    of: PlanOf<B, W>,
}

impl<B, W: Plan<SEATS>, const SEATS: usize> Kept<B, W, SEATS> {
    /// Keep the plan's blocks in `pool`. That it holds them all, and
    /// [`Plan::DATAGRAMS`] beside them, is known when this compiles.
    ///
    /// # Errors
    /// [`BlocksOut`]: some are still with an application, from before.
    pub fn of<const SIZE: usize, const BLOCKS: usize>(
        pool: &mut Pool<'_, B, SIZE, BLOCKS>,
    ) -> Result<Self, BlocksOut> {
        const {
            if sum(&W::SEATS, &W::WAITING).saturating_add(W::DATAGRAMS) > BLOCKS {
                panic!("the pool holds every seat's blocks, and the datagrams'");
            }
        };
        pool.keep(const { sum(&W::SEATS, &W::WAITING) })?;
        Ok(Self { of: PhantomData })
    }
}
