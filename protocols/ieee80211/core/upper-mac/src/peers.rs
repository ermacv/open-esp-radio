//! Tables of a radio's peers: a set of their places, and a table that says at whom a pass has to look.

use oer_portable_memory_placement::Occupied;
use oer_portable_values_bounded::Index;

/// A set of places of a table of `COUNT` peers, a bit each. A walk over it costs what lies in it and
/// not what the table has places for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PeerSet<const COUNT: usize>(u32);

impl<const COUNT: usize> PeerSet<COUNT> {
    pub const EMPTY: Self = {
        if COUNT > u32::BITS as usize {
            panic!("a table of peers has a bit a place in one word");
        }
        Self(0)
    };

    /// Every place of the table.
    pub const ALL: Self = {
        let Self(none) = Self::EMPTY;
        // The table has a place, or no index of it is made.
        Self(!none >> (u32::BITS as usize - COUNT))
    };

    /// Those whose bit of `bits` is set, of the places of the table alone.
    pub const fn from_bits(bits: u32) -> Self {
        let Self(every) = Self::ALL;
        Self(bits & every)
    }

    fn bit(place: Index<COUNT>) -> u32 {
        1_u32.wrapping_shl(u32::from(place.to_u8()))
    }

    pub fn insert(&mut self, place: Index<COUNT>) {
        self.0 |= Self::bit(place);
    }

    pub fn remove(&mut self, place: Index<COUNT>) {
        self.0 &= !Self::bit(place);
    }

    pub fn has(self, place: Index<COUNT>) -> bool {
        self.0 & Self::bit(place) != 0
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Those of either.
    pub const fn or(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Those of both.
    pub const fn and(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    /// Those that `other` has not.
    pub const fn less(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    /// The places, in their order. Each step takes out the very bit that it found, so the walk ends
    /// whatever the word holds.
    pub fn each(self) -> impl Iterator<Item = Index<COUNT>> {
        let mut left = self;
        core::iter::from_fn(move || {
            let first = left.first()?;
            left = left.less(left.lowest());
            Some(first)
        })
    }

    /// The set of its first alone. Without it a set has one less, whatever its word holds: so a walk
    /// that takes it out ends.
    pub const fn lowest(self) -> Self {
        Self(self.0 & self.0.wrapping_neg())
    }

    /// The first of them.
    pub fn first(self) -> Option<Index<COUNT>> {
        // Below `COUNT`: no other bit is set.
        let place = usize::try_from(self.0.trailing_zeros()).unwrap_or(0);
        (!self.is_empty()).then(|| Index::residue(place))
    }
}

/// What a table of peers lies in.
pub trait Places<const COUNT: usize> {
    type Place;

    fn place(&self, at: Index<COUNT>) -> &Self::Place;

    fn place_mut(&mut self, at: Index<COUNT>) -> &mut Self::Place;
}

impl<P, const COUNT: usize> Places<COUNT> for [P; COUNT] {
    type Place = P;

    fn place(&self, at: Index<COUNT>) -> &P {
        at.entry(self)
    }

    fn place_mut(&mut self, at: Index<COUNT>) -> &mut P {
        at.slot(self)
    }
}

/// The whole table in one place.
impl<P, const COUNT: usize> Places<COUNT> for Occupied<'_, [P; COUNT]> {
    type Place = P;

    fn place(&self, at: Index<COUNT>) -> &P {
        at.entry(self)
    }

    fn place_mut(&mut self, at: Index<COUNT>) -> &mut P {
        at.slot(self)
    }
}

/// A table of `COUNT` peers, and the peers at whom a pass has to look.
///
/// Of nearly all peers nearly always the plain is so: the peer listens, and is owed nothing. A pass asks those of
/// [`Self::looks`] alone.
///
/// **`looks` decides nothing.** It says where a look may be left out, and never what is there: one who is not in it is plain,
/// and one who is in it may be plain too. So nothing is stored twice, and nobody reads an answer from it.
///
/// **No peer can be passed over by mistake.** Its place is changed through [`Self::change`] alone, which puts the peer in;
/// the fields are this module's. It leaves by [`Self::plain`] alone, which looks at it.
///
/// A table of one peer leaves nothing out: to look at it costs what it would to know that one need not.
#[derive(Debug)]
pub struct PeerTable<T, const COUNT: usize> {
    places: T,
    /// Those whom the last look found plain, and nobody changed since. Of a table that nobody looked at it is nought.
    plain: PeerSet<COUNT>,
}

impl<T: Places<COUNT>, const COUNT: usize> PeerTable<T, COUNT> {
    /// Whether a look may be left out.
    const LEAVES_OUT: bool = COUNT > 1;

    /// The table of `places`, at each of which a pass looks once.
    pub const fn new(places: T) -> Self {
        Self {
            places,
            plain: PeerSet::EMPTY,
        }
    }

    pub fn place(&self, at: Index<COUNT>) -> &T::Place {
        self.places.place(at)
    }

    /// The place, to be changed: the peer is looked at from now on.
    pub fn change(&mut self, at: Index<COUNT>) -> &mut T::Place {
        if Self::LEAVES_OUT {
            self.plain.remove(at);
        }
        self.places.place_mut(at)
    }

    /// The place of the first `among` them of which `is` says so, to be changed as by [`Self::change`].
    pub fn change_first(
        &mut self,
        among: PeerSet<COUNT>,
        is: impl Fn(&T::Place) -> bool,
    ) -> Option<(Index<COUNT>, &mut T::Place)> {
        let at = among.each().find(|at| is(self.places.place(*at)))?;
        Some((at, self.change(at)))
    }

    /// At whom a pass looks.
    pub const fn looks(&self) -> PeerSet<COUNT> {
        if !Self::LEAVES_OUT {
            return PeerSet::ALL;
        }
        PeerSet::ALL.less(self.plain)
    }

    /// Those of whom `is_plain` says so are not looked at any more, until one changes.
    pub fn plain(&mut self, is_plain: impl Fn(&T::Place) -> bool) {
        if !Self::LEAVES_OUT {
            return;
        }
        for at in self.looks().each() {
            if is_plain(self.places.place(at)) {
                self.plain.insert(at);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whoever was changed is looked at, until the look finds it plain; who was not changed is not.
    #[test]
    fn a_peer_that_was_changed_is_looked_at_until_it_is_plain() {
        let looks = |table: &PeerTable<[u8; 5], 5>| {
            let peers = table.looks().each().map(|at| at.to_u8());
            peers.collect::<std::vec::Vec<_>>()
        };
        let at = |number: usize| Index::<5>::new(number).unwrap();
        let mut table = PeerTable::new([0_u8, 7, 0, 0, 0]);
        assert_eq!(
            looks(&table),
            [0, 1, 2, 3, 4],
            "a table that nobody looked at"
        );
        table.plain(|place| *place == 0);
        assert_eq!(looks(&table), [1]);
        *table.change(at(3)) = 9;
        assert_eq!(*table.place(at(3)), 9);
        // One that is changed back was changed.
        *table.change(at(4)) = 0;
        assert_eq!(looks(&table), [1, 3, 4]);
        *table.change(at(1)) = 0;
        table.plain(|place| *place == 0);
        assert_eq!(looks(&table), [3]);
        // The first of those that are asked, and it alone is looked at.
        let first = table.change_first(PeerSet::ALL, |place| *place == 0);
        assert_eq!(first, Some((at(0), &mut 0)));
        assert_eq!(looks(&table), [0, 3]);
        assert_eq!(table.change_first(PeerSet::EMPTY, |_| true), None);
        assert_eq!(looks(&table), [0, 3]);
    }

    #[test]
    fn of_a_table_of_one_nothing_is_left_out() {
        let mut table = PeerTable::new([0_u8]);
        table.plain(|_| true);
        assert!(!table.looks().is_empty());
    }

    #[test]
    fn a_set_of_peers_gives_what_was_put_in_and_in_its_order() {
        let at = |place| Index::<32>::residue(place);
        let mut set = PeerSet::<32>::EMPTY;
        assert!(set.is_empty());
        for place in [31, 4, 0, 17, 4] {
            set.insert(at(place));
        }
        assert!(set.each().eq([0, 4, 17, 31].map(at)));
        set.remove(at(17));
        set.remove(at(5));
        assert!(set.has(at(4)) && !set.has(at(17)));
        let mut other = PeerSet::EMPTY;
        other.insert(at(4));
        other.insert(at(9));
        assert!(set.and(other).each().eq([at(4)]));
        assert!(set.or(other).each().eq([0, 4, 9, 31].map(at)));
        assert!(set.less(other).each().eq([0, 31].map(at)));
        assert_eq!(PeerSet::<32>::ALL.each().count(), 32);
        assert!(PeerSet::<3>::ALL.each().eq(Index::every()));
    }

    /// A walk over a full set, of a table of any size, has as many steps as the set has bits.
    #[test]
    fn a_walk_has_as_many_steps_as_its_set_has_bits() {
        fn walk<const COUNT: usize>() {
            // One step more would show a walk that goes on.
            let steps = PeerSet::<COUNT>::ALL.each().take(COUNT + 1);
            assert!(steps.eq(Index::every()), "{COUNT} places");
            // Bits that no place has end it too.
            let bits = PeerSet::<COUNT>(u32::MAX).each().take(33).count();
            assert_eq!(bits, 32, "{COUNT} places");
        }
        walk::<1>();
        walk::<5>();
        walk::<17>();
    }
}
