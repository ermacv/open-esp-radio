//! Who asks for the addresses of a name, and the service's half of it.
//!
//! Between them lie the memory of one name and two words: what the asker wants, and how its last question ended. The name's
//! memory goes from hand to hand: each side takes it, writes or reads it, and gives it back in the same call, so it is there
//! for whoever comes next.

use core::cell::Cell;
use core::mem::MaybeUninit;

use oer_portable_values_bounded::{Entries, Filled, Row};
use oer_protocols_network_core::{
    Asker, CoreBrand, Looked, Looks, NameStorage, Names, NoAddresses, NoNames, Secret, Servers,
};
use oer_protocols_network_wire::dns::{KeptName, Name};

use crate::boundary::{Back, Bell, until};

/// What an asker wants, since a turn heard the last of it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Wants {
    Nothing,
    /// The addresses of the name that lies in the lane, and of none that it asked for before.
    Asks,
    /// Nothing that it asked for.
    GivesUp,
}

/// How an asker's question stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Stands {
    /// There is none, or it goes on.
    Open,
    Ended(Looked),
}

/// Whether the service still has its half.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Half {
    Here,
    Gone,
}

/// What lies between one asker and the service.
struct Lane<'m> {
    name: Back<&'m mut KeptName>,
    wants: Cell<Wants>,
    /// Rung at each want.
    spoke: Bell,
    stands: Cell<Stands>,
    service: Cell<Half>,
    /// Rung as the question ends, and as the service goes.
    told: Bell,
}

impl Lane<'_> {
    fn says(&self, wants: Wants) {
        self.wants.set(wants);
        self.spoke.ring();
    }

    fn tells(&self, looked: Looked) {
        self.stands.set(Stands::Ended(looked));
        self.told.ring();
    }
}

/// The memory of `PLACES` askers of a network, the core's table of their questions among it. It holds nothing until
/// [`Self::open`].
#[derive(bytemuck::Zeroable)]
#[zeroable(bound = "")]
pub struct ResolverStorage<'m, B, const PLACES: usize> {
    table: NameStorage<'m, B, PLACES>,
    lanes: [Memory<'m>; PLACES],
    askers: MaybeUninit<[Asker<B>; PLACES]>,
    row: MaybeUninit<[&'m Lane<'m>; PLACES]>,
}

/// One lane's, each part by itself.
#[derive(bytemuck::Zeroable)]
#[zeroable(bound = "")]
struct Memory<'m> {
    name: MaybeUninit<KeptName>,
    lane: MaybeUninit<Lane<'m>>,
}

/// What [`ResolverStorage::open`] gives: the right to the core with its questions, the service's half, and the askers.
pub type Resolving<'m, B, const PLACES: usize> = (
    CoreBrand<B, &'m mut Names<'m, B>>,
    Resolvers<'m, B>,
    [Resolver<'m>; PLACES],
);

impl<B, const PLACES: usize> ResolverStorage<'_, B, PLACES> {
    /// With nobody in it.
    #[must_use]
    pub const fn uninit() -> Self {
        Self {
            table: NameStorage::uninit(),
            lanes: [const {
                Memory {
                    name: MaybeUninit::uninit(),
                    lane: MaybeUninit::uninit(),
                }
            }; PLACES],
            askers: MaybeUninit::uninit(),
            row: MaybeUninit::uninit(),
        }
    }
}

impl<'m, B, const PLACES: usize> ResolverStorage<'m, B, PLACES> {
    /// The askers of the network of `brand`, for its life, and the service's half for its [`Opening`](crate::Opening).
    /// `secret` and `by_hand` are [`CoreBrand::with_names`]'s.
    pub fn open(
        &'m mut self,
        brand: CoreBrand<B>,
        secret: Secret,
        by_hand: Servers,
    ) -> Resolving<'m, B, PLACES>
    where
        Entries<PLACES>: Filled<PLACES>,
    {
        let Self {
            table,
            lanes,
            askers,
            row,
        } = self;
        let (brand, each) = brand.with_names(table, secret, by_hand);
        let lanes = lanes.each_mut().map(|Memory { name, lane }| {
            let lane: &'m Lane<'m> = lane.write(Lane {
                name: Back::new(),
                wants: Cell::new(Wants::Nothing),
                spoke: Bell::new(),
                stands: Cell::new(Stands::Open),
                service: Cell::new(Half::Here),
                told: Bell::new(),
            });
            lane.name.give(name.write(KeptName::NONE));
            lane
        });
        let resolvers = Resolvers {
            askers: Row::new(askers.write(each)),
            lanes: Row::new(row.write(lanes)),
        };
        (brand, resolvers, lanes.map(|lane| Resolver { lane }))
    }
}

/// An application's handle to ask for the addresses of names, one at a time, for as long as its network is there.
pub struct Resolver<'m> {
    lane: &'m Lane<'m>,
}

impl Resolver<'_> {
    /// The IPv4 addresses of `name`, four at most, in the order of the server that said them. It waits for the interface's
    /// address where there is none yet, and then for the servers of its lease: how long that may take is the caller's to
    /// say, who drops the wait. What was asked is given up with it.
    ///
    /// # Errors
    /// [`NoAddresses`].
    pub async fn addresses(&mut self, name: Name<'_>) -> Looked {
        let lane = self.lane;
        // Whoever takes the name's memory gives it back in the same call, so it is missing for nobody.
        let Some(kept) = lane.name.take() else {
            return Err(NoAddresses::Retired);
        };
        kept.keep(name);
        lane.name.give(kept);
        lane.stands.set(Stands::Open);
        lane.says(Wants::Asks);
        let gives_up = GivesUp { lane };
        let looked = until(&lane.told, || match lane.stands.get() {
            Stands::Ended(looked) => Some(looked),
            Stands::Open if lane.service.get() == Half::Gone => Some(Err(NoAddresses::Retired)),
            Stands::Open => None,
        })
        .await;
        drop(gives_up);
        looked
    }
}

/// A question that goes on: dropped before its end, it is given up.
struct GivesUp<'a> {
    lane: &'a Lane<'a>,
}

impl Drop for GivesUp<'_> {
    fn drop(&mut self) {
        if self.lane.stands.get() == Stands::Open {
            self.lane.says(Wants::GivesUp);
        }
    }
}

/// The service's half of a network's askers. As it goes, each hears that the network ended.
pub struct Resolvers<'m, B> {
    askers: Row<'m, Asker<B>>,
    lanes: Row<'m, &'m Lane<'m>>,
}

impl<'m, B> Resolvers<'m, B> {
    fn each(&self) -> impl Iterator<Item = (&Asker<B>, &'m Lane<'m>)> {
        self.askers.iter().zip(self.lanes.iter().copied())
    }
}

impl<B> Drop for Resolvers<'_, B> {
    fn drop(&mut self) {
        for (_, lane) in self.each() {
            lane.service.set(Half::Gone);
            lane.told.ring();
        }
    }
}

/// Whether a service's network looks names up: [`NoNames`] is without, at no cost, and [`WithNames`] with.
pub trait Naming<'m, B> {
    /// What the core has: the lent table, or [`NoNames`].
    type Table: Looks;
    /// The service's half of its askers, or `()`.
    type Half: sealed::Answers<'m, B, Self::Table>;
}

impl<B> Naming<'_, B> for NoNames {
    type Table = Self;
    type Half = ();
}

/// A service whose applications ask for names: a table that it is lent, and [`Resolvers`] over it. The type does not say how
/// many there are.
pub enum WithNames {}

impl<'m, B: 'm> Naming<'m, B> for WithNames {
    type Table = &'m mut Names<'m, B>;
    type Half = Resolvers<'m, B>;
}

pub(crate) mod sealed {
    use core::task::{Context, Poll};

    use oer_portable_time_values::Instant;
    use oer_protocols_network_core::{
        Hears, Looks, Names, NetworkOwner, NoAddresses, NoNames, Serves, Streams,
    };

    use super::{Resolvers, Wants};
    use crate::streams::Words;

    /// What a turn of the service asks of the askers' half.
    pub trait Answers<'m, B, N: Looks> {
        /// Whether an asker said something that no turn has taken.
        fn said(&self) -> Words;
        /// Whether something is there; `cx` hears the next.
        fn poll(&self, cx: &mut Context<'_>) -> Poll<()>;
        /// Take what the askers said.
        fn hears<
            const SIZE: usize,
            const SOCKETS: usize,
            const CREDITS: usize,
            const RECEIVED: usize,
            const NEIGHBORS: usize,
            T: Copy,
            S: Serves,
            X: Streams<'m, B, SIZE>,
            G: Hears,
        >(
            &mut self,
            now: Instant,
            owner: &mut NetworkOwner<
                'm,
                B,
                SIZE,
                SOCKETS,
                CREDITS,
                RECEIVED,
                NEIGHBORS,
                T,
                S,
                X,
                N,
                G,
            >,
        );
        /// Tell them how their questions ended.
        fn tells<
            const SIZE: usize,
            const SOCKETS: usize,
            const CREDITS: usize,
            const RECEIVED: usize,
            const NEIGHBORS: usize,
            T: Copy,
            S: Serves,
            X: Streams<'m, B, SIZE>,
            G: Hears,
        >(
            &mut self,
            owner: &mut NetworkOwner<
                'm,
                B,
                SIZE,
                SOCKETS,
                CREDITS,
                RECEIVED,
                NEIGHBORS,
                T,
                S,
                X,
                N,
                G,
            >,
        );
        /// The network ended, and every question with it, those among them that no turn took.
        fn ends<
            const SIZE: usize,
            const SOCKETS: usize,
            const CREDITS: usize,
            const RECEIVED: usize,
            const NEIGHBORS: usize,
            T: Copy,
            S: Serves,
            X: Streams<'m, B, SIZE>,
            G: Hears,
        >(
            &mut self,
            owner: &mut NetworkOwner<
                'm,
                B,
                SIZE,
                SOCKETS,
                CREDITS,
                RECEIVED,
                NEIGHBORS,
                T,
                S,
                X,
                N,
                G,
            >,
        );
    }

    impl<'m, B> Answers<'m, B, NoNames> for () {
        fn said(&self) -> Words {
            Words::None
        }

        fn poll(&self, _: &mut Context<'_>) -> Poll<()> {
            Poll::Pending
        }

        fn hears<
            const SIZE: usize,
            const SOCKETS: usize,
            const CREDITS: usize,
            const RECEIVED: usize,
            const NEIGHBORS: usize,
            T: Copy,
            S: Serves,
            X: Streams<'m, B, SIZE>,
            G: Hears,
        >(
            &mut self,
            _: Instant,
            _: &mut NetworkOwner<
                'm,
                B,
                SIZE,
                SOCKETS,
                CREDITS,
                RECEIVED,
                NEIGHBORS,
                T,
                S,
                X,
                NoNames,
                G,
            >,
        ) {
        }

        fn tells<
            const SIZE: usize,
            const SOCKETS: usize,
            const CREDITS: usize,
            const RECEIVED: usize,
            const NEIGHBORS: usize,
            T: Copy,
            S: Serves,
            X: Streams<'m, B, SIZE>,
            G: Hears,
        >(
            &mut self,
            _: &mut NetworkOwner<
                'm,
                B,
                SIZE,
                SOCKETS,
                CREDITS,
                RECEIVED,
                NEIGHBORS,
                T,
                S,
                X,
                NoNames,
                G,
            >,
        ) {
        }

        fn ends<
            const SIZE: usize,
            const SOCKETS: usize,
            const CREDITS: usize,
            const RECEIVED: usize,
            const NEIGHBORS: usize,
            T: Copy,
            S: Serves,
            X: Streams<'m, B, SIZE>,
            G: Hears,
        >(
            &mut self,
            _: &mut NetworkOwner<
                'm,
                B,
                SIZE,
                SOCKETS,
                CREDITS,
                RECEIVED,
                NEIGHBORS,
                T,
                S,
                X,
                NoNames,
                G,
            >,
        ) {
        }
    }

    impl<'m, B> Answers<'m, B, &'m mut Names<'m, B>> for Resolvers<'m, B> {
        fn said(&self) -> Words {
            if self.each().all(|(_, lane)| lane.spoke.count() == 0) {
                Words::None
            } else {
                Words::Some
            }
        }

        fn poll(&self, cx: &mut Context<'_>) -> Poll<()> {
            // Each hears its next.
            let mut ready = Poll::Pending;
            for (_, lane) in self.each() {
                if lane.spoke.poll(cx).is_ready() {
                    ready = Poll::Ready(());
                }
            }
            ready
        }

        fn hears<
            const SIZE: usize,
            const SOCKETS: usize,
            const CREDITS: usize,
            const RECEIVED: usize,
            const NEIGHBORS: usize,
            T: Copy,
            S: Serves,
            X: Streams<'m, B, SIZE>,
            G: Hears,
        >(
            &mut self,
            now: Instant,
            owner: &mut NetworkOwner<
                'm,
                B,
                SIZE,
                SOCKETS,
                CREDITS,
                RECEIVED,
                NEIGHBORS,
                T,
                S,
                X,
                &'m mut Names<'m, B>,
                G,
            >,
        ) {
            for (asker, lane) in self.each() {
                lane.spoke.take();
                match lane.wants.replace(Wants::Nothing) {
                    Wants::Nothing => {}
                    Wants::Asks => {
                        if let Some(kept) = lane.name.take() {
                            owner.look_up(now, asker, kept.name());
                            lane.name.give(kept);
                        }
                    }
                    Wants::GivesUp => owner.look_no_more(asker),
                }
            }
        }

        fn tells<
            const SIZE: usize,
            const SOCKETS: usize,
            const CREDITS: usize,
            const RECEIVED: usize,
            const NEIGHBORS: usize,
            T: Copy,
            S: Serves,
            X: Streams<'m, B, SIZE>,
            G: Hears,
        >(
            &mut self,
            owner: &mut NetworkOwner<
                'm,
                B,
                SIZE,
                SOCKETS,
                CREDITS,
                RECEIVED,
                NEIGHBORS,
                T,
                S,
                X,
                &'m mut Names<'m, B>,
                G,
            >,
        ) {
            for (asker, lane) in self.each() {
                // What ended is of a question before the one that no turn took yet.
                if lane.wants.get() == Wants::Nothing
                    && let Some(looked) = owner.looked(asker)
                {
                    lane.tells(looked);
                }
            }
        }

        fn ends<
            const SIZE: usize,
            const SOCKETS: usize,
            const CREDITS: usize,
            const RECEIVED: usize,
            const NEIGHBORS: usize,
            T: Copy,
            S: Serves,
            X: Streams<'m, B, SIZE>,
            G: Hears,
        >(
            &mut self,
            owner: &mut NetworkOwner<
                'm,
                B,
                SIZE,
                SOCKETS,
                CREDITS,
                RECEIVED,
                NEIGHBORS,
                T,
                S,
                X,
                &'m mut Names<'m, B>,
                G,
            >,
        ) {
            self.tells(owner);
            for (asker, lane) in self.each() {
                lane.spoke.take();
                owner.look_no_more(asker);
                if lane.wants.replace(Wants::Nothing) == Wants::Asks {
                    lane.tells(Err(NoAddresses::Retired));
                }
            }
        }
    }
}
