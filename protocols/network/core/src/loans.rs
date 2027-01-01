//! What receive loans may hold of a driver's buffers.
//!
//! A socket in the lending mode holds frames in the radio's own buffers, up to
//! its credit, for as long as its application likes. A credit bounds memory and
//! nothing else: it limits neither the work per turn nor the air. What is
//! granted, the radio's reserve and the loans of earlier installations together
//! fit the pool; [`Loans::grant`] refuses more. That is needed for a slow
//! consumer to leave the others their buffers, and not sufficient for it.
//!
//! A loan held for ever hangs nothing: a stop refuses new loans at once and
//! says what is still out. Its memory stays with its holder until it comes
//! back, and no expiry frees it.
//!
//! A brand's pool holds its one [`Loans`], from its claim on, across every run
//! of its core. So a core's end loses no debt: it begins the next
//! installation, and an old loan pays only what is owed for it. Another network's
//! loan does not compile here:
//!
//! ```compile_fail,E0521
//! # use oer_protocols_network_core::{BlockStorage, claim, with_local_network};
//! # fn f<'m>(a: &'m mut BlockStorage<'m, 64, 1>, b: &'m mut BlockStorage<'m, 64, 1>) {
//! with_local_network(|first| {
//!     with_local_network(|second| {
//!         let (first, _) = claim(first, a);
//!         let (second, _) = claim(second, b);
//!         let (mut first, mut second) = (first.plain(), second.plain());
//!         let lender = second.loans().grant(1).unwrap();
//!         let loan = second.loans().lend(lender).unwrap();
//!         first.loans().give_back(loan);
//!     });
//! });
//! # }
//! ```

use core::cell::Cell;
use core::marker::PhantomData;
use core::num::NonZeroUsize;

use oer_portable_memory_hand_over::one_context::Bell;
use oer_portable_values_bounded::Index;

use crate::block::GROUPS;

/// The lending sockets that an account has at once: as many as a pool has groups.
pub const LENDERS: usize = GROUPS;

/// A lending socket's place in the [`Loans`] that gave it its credit. It is no socket's number: an
/// account has [`LENDERS`] places, however many sockets there are.
#[derive(Debug)]
pub struct Lender<B> {
    place: Index<LENDERS>,
    brand: PhantomData<fn(B) -> B>,
}

impl<B> Clone for Lender<B> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<B> Copy for Lender<B> {}

impl<B> PartialEq for Lender<B> {
    fn eq(&self, other: &Self) -> bool {
        self.place == other.place
    }
}

impl<B> Eq for Lender<B> {}

/// Why [`Loans`] cannot be, or a credit cannot be granted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LoansRefused {
    /// The reserve does not fit the pool.
    Reserve,
    /// Every place of the account has its lender, or loans of one that closed: until a lending
    /// socket closes and its loans are back.
    NoPlace,
    /// A stop refuses new credit until the next installation.
    Stopping,
    /// The credits, the reserve and old loans would pass the pool: `room` fits.
    Pool { room: usize },
}

/// Why a frame was not lent. Its buffer goes back to the radio at once.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotLent {
    /// The socket holds all its credit.
    NoCredit,
    /// The installation is stopping.
    Stopping,
}

/// The right to one lent buffer. It is not `Copy`, so a buffer comes back once. Let go, wherever
/// that is, it counts itself back to the [`Loans`] that gave it: so whoever holds a buffer lets
/// that go first, and its loan after it.
#[derive(Debug)]
pub struct Loan<'m, B> {
    lender: Index<LENDERS>,
    installation: u32,
    back: &'m LoansBack,
    brand: PhantomData<fn(B) -> B>,
}

impl<B> Drop for Loan<'_, B> {
    fn drop(&mut self) {
        let LoansBack {
            installation,
            held,
            old,
            bell,
        } = self.back;
        let count = if self.installation == installation.get() {
            self.lender.entry(held)
        } else {
            old
        };
        count.set(count.get().saturating_add(1));
        bell.ring();
    }
}

/// The way home of loans: how many were let go since the account looked last. The account takes
/// them; a loan let go counts here and enters no account.
pub(crate) struct LoansBack {
    /// The account's present installation.
    installation: Cell<u32>,
    /// Of that installation, by lender, and of earlier ones.
    held: [Cell<usize>; LENDERS],
    old: Cell<usize>,
    /// Rung for each, and for each block beside them.
    bell: Bell,
}

impl core::fmt::Debug for LoansBack {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str("LoansBack")
    }
}

impl LoansBack {
    pub(crate) const fn new() -> Self {
        Self {
            installation: Cell::new(0),
            held: [const { Cell::new(0) }; LENDERS],
            old: Cell::new(0),
            bell: Bell::new(),
        }
    }

    #[optimize(speed)] pub(crate) const fn bell(&self) -> &Bell {
        &self.bell
    }
}

/// A place of the account.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Place {
    /// No lender's: the next grant takes it.
    Free,
    /// A lender's of `credit`, with `held` of it out.
    Lends { credit: usize, held: usize },
    /// Of a lender whose credit was taken back, with `held` still out: free once they are home.
    Closes { held: NonZeroUsize },
}

impl Place {
    /// One without a lender, `held` out of the last.
    fn closing(held: usize) -> Self {
        NonZeroUsize::new(held).map_or(Self::Free, |held| Self::Closes { held })
    }

    /// The loans out.
    #[optimize(speed)] const fn held(self) -> usize {
        match self {
            Self::Free => 0,
            Self::Lends { held, .. } => held,
            Self::Closes { held } => held.get(),
        }
    }

    /// What it keeps from the pool: a lender's whole credit, of which what is out is a part.
    const fn claims(self) -> usize {
        match self {
            Self::Free => 0,
            Self::Lends { credit, .. } => credit,
            Self::Closes { held } => held.get(),
        }
    }

    /// `back` of its loans are home.
    #[optimize(speed)] fn returned(self, back: usize) -> Self {
        let held = self.held().saturating_sub(back);
        match self {
            Self::Free => Self::Free,
            Self::Lends { credit, .. } => Self::Lends { credit, held },
            Self::Closes { .. } => Self::closing(held),
        }
    }
}

/// The loans of a pool of driver buffers, by lender.
#[derive(Debug)]
pub struct Loans<'m, B> {
    buffers: usize,
    reserve: usize,
    places: [Place; LENDERS],
    /// Loans of earlier installations still out.
    old: usize,
    back: &'m LoansBack,
    stopping: bool,
    brand: PhantomData<fn(B) -> B>,
}

impl<'m, B> Loans<'m, B> {
    /// No pool yet: every credit is refused until [`Self::pool`].
    pub(crate) const fn new(back: &'m LoansBack) -> Self {
        Self {
            buffers: 0,
            reserve: 0,
            places: [Place::Free; LENDERS],
            old: 0,
            back,
            stopping: false,
            brand: PhantomData,
        }
    }

    /// Lend from a pool of `buffers`, of which loans never reach `reserve`: the
    /// radio's ring and what needs no loan live on those.
    ///
    /// # Errors
    /// [`LoansRefused::Reserve`], or [`LoansRefused::Pool`] when what is
    /// claimed already would not fit; what was set stays.
    pub fn pool(&mut self, buffers: usize, reserve: usize) -> Result<(), LoansRefused> {
        self.take_back();
        if reserve > buffers {
            return Err(LoansRefused::Reserve);
        }
        let claimed = self.claimed();
        let room = buffers.saturating_sub(reserve);
        if claimed > room {
            return Err(LoansRefused::Pool { room });
        }
        self.buffers = buffers;
        self.reserve = reserve;
        Ok(())
    }

    /// What is kept from the pool: by each place, and by the loans of earlier installations.
    fn claimed(&self) -> usize {
        self.places
            .iter()
            .fold(self.old, |sum, place| sum.saturating_add(place.claims()))
    }

    /// A new lender, with a credit of `credit`.
    ///
    /// # Errors
    /// [`LoansRefused`]; nothing changed.
    pub fn grant(&mut self, credit: usize) -> Result<Lender<B>, LoansRefused> {
        self.take_back();
        if self.stopping {
            return Err(LoansRefused::Stopping);
        }
        let taken = self.claimed().saturating_add(self.reserve);
        let room = self.buffers.saturating_sub(taken);
        // Loans of a closed one still count in their place: the next takes another.
        let place = Index::<LENDERS>::every()
            .find(|place| place.read(&self.places) == Place::Free)
            .ok_or(LoansRefused::NoPlace)?;
        if credit > room {
            return Err(LoansRefused::Pool { room });
        }
        *place.slot(&mut self.places) = Place::Lends { credit, held: 0 };
        Ok(Lender {
            place,
            brand: PhantomData,
        })
    }

    /// Take `lender`'s credit back, at its socket's close: what it holds still counts
    /// until it returns.
    pub fn revoke(&mut self, lender: Lender<B>) {
        let place = lender.place.slot(&mut self.places);
        *place = Place::closing(place.held());
    }

    /// A frame for `lender`'s socket arrived: lend it, or say why not, before any more
    /// work goes into it.
    ///
    /// # Errors
    /// [`NotLent`]; nothing changed.
    pub fn lend(&mut self, lender: Lender<B>) -> Result<Loan<'m, B>, NotLent> {
        self.take_back();
        if self.stopping {
            return Err(NotLent::Stopping);
        }
        let Lender { place, .. } = lender;
        match place.slot(&mut self.places) {
            Place::Lends { credit, held } if *held < *credit => *held = held.saturating_add(1),
            Place::Free | Place::Lends { .. } | Place::Closes { .. } => {
                return Err(NotLent::NoCredit);
            }
        }
        Ok(Loan {
            lender: place,
            installation: self.back.installation.get(),
            back: self.back,
            brand: PhantomData,
        })
    }

    /// The buffer of `loan` is back with the radio's pool: the loan is let go, and counted.
    pub fn give_back(&mut self, loan: Loan<'m, B>) {
        drop(loan);
        self.take_back();
    }

    /// Count the loans that were let go since the last look: how many they were.
    #[optimize(speed)] pub fn take_back(&mut self) -> usize {
        let mut loans = self.back.old.take();
        self.old = self.old.saturating_sub(loans);
        for (place, back) in self.places.iter_mut().zip(&self.back.held) {
            let back = back.take();
            *place = place.returned(back);
            loans = loans.saturating_add(back);
        }
        loans
    }

    /// Stop lending. The hardware's stop waits for nothing here.
    pub const fn stop(&mut self) {
        self.stopping = true;
    }

    /// Loans out, old installations' included.
    pub fn outstanding(&mut self) -> usize {
        self.take_back();
        self.places
            .iter()
            .fold(self.old, |sum, place| sum.saturating_add(place.held()))
    }

    /// Whether every buffer came back, so nothing keeps the pool from reuse.
    pub fn released(&mut self) -> bool {
        self.outstanding() == 0
    }

    /// Begin the next installation over the same pool: credits start at zero,
    /// and what is still out counts against them until it comes back.
    pub fn reinstall(&mut self) {
        self.old = self.outstanding();
        self.places = [Place::Free; LENDERS];
        let installation = &self.back.installation;
        installation.set(installation.get().wrapping_add(1));
        self.stopping = false;
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;

    #[derive(Debug)]
    struct Net;

    fn none() -> Loans<'static, Net> {
        Loans::new(std::boxed::Box::leak(
            std::boxed::Box::new(LoansBack::new()),
        ))
    }

    fn loans(buffers: usize, reserve: usize) -> Loans<'static, Net> {
        let mut loans = none();
        loans.pool(buffers, reserve).unwrap();
        loans
    }

    #[test]
    fn credits_and_the_reserve_fit_the_pool() {
        let mut loans = loans(10, 4);
        loans.grant(4).unwrap();
        assert_eq!(loans.grant(3), Err(LoansRefused::Pool { room: 2 }));
        loans.grant(2).unwrap();
    }

    /// The account has so many places, and one is a lender's until its credit is taken back and its
    /// last loan is home.
    #[test]
    fn a_place_is_one_lender_s_at_a_time() {
        let mut loans = loans(2 * LENDERS, 0);
        let lenders: [Lender<Net>; LENDERS] = core::array::from_fn(|_| loans.grant(1).unwrap());
        assert_eq!(loans.grant(1), Err(LoansRefused::NoPlace));
        let held = loans.lend(lenders[3]).unwrap();
        loans.revoke(lenders[3]);
        assert_eq!(
            loans.grant(1),
            Err(LoansRefused::NoPlace),
            "its loan is out"
        );
        loans.give_back(held);
        let next = loans.grant(1).unwrap();
        let _held = loans.lend(next).unwrap();
        assert_eq!(loans.lend(next).err(), Some(NotLent::NoCredit));
        assert!(loans.lend(lenders[7]).is_ok(), "each has its own credit");
    }

    #[test]
    fn with_no_pool_nothing_is_granted() {
        let mut loans = none();
        assert_eq!(loans.grant(1), Err(LoansRefused::Pool { room: 0 }));
    }

    #[test]
    fn a_reserve_past_the_pool_is_refused() {
        let mut loans = none();
        assert_eq!(loans.pool(3, 4), Err(LoansRefused::Reserve));
    }

    #[test]
    fn a_socket_lends_up_to_its_credit_and_again_after_a_return() {
        let mut loans = loans(4, 2);
        let lender = loans.grant(1).unwrap();
        let loan = loans.lend(lender).unwrap();
        assert_eq!(loans.lend(lender).err(), Some(NotLent::NoCredit));
        loans.give_back(loan);
        assert!(loans.lend(lender).is_ok());
    }

    #[test]
    fn a_credit_taken_back_frees_only_what_came_back() {
        let mut loans = loans(2, 0);
        let lender = loans.grant(2).unwrap();
        let first = loans.lend(lender).unwrap();
        let second = loans.lend(lender).unwrap();
        loans.revoke(lender);
        assert_eq!(loans.lend(lender).err(), Some(NotLent::NoCredit));
        assert_eq!(loans.grant(1), Err(LoansRefused::Pool { room: 0 }));
        loans.give_back(first);
        assert_eq!(loans.grant(2), Err(LoansRefused::Pool { room: 1 }));
        loans.give_back(second);
        loans.grant(2).unwrap();
    }

    #[test]
    fn a_pool_too_small_for_what_is_claimed_is_refused() {
        let mut loans = loans(4, 0);
        let lender = loans.grant(3).unwrap();
        assert_eq!(loans.pool(4, 2), Err(LoansRefused::Pool { room: 2 }));
        let held = loans.lend(lender).unwrap();
        loans.revoke(lender);
        assert_eq!(loans.pool(1, 1), Err(LoansRefused::Pool { room: 0 }));
        loans.give_back(held);
        loans.pool(1, 1).unwrap();
    }

    #[test]
    fn a_stop_refuses_new_loans_and_keeps_what_is_out() {
        let mut loans = loans(4, 0);
        let lender = loans.grant(2).unwrap();
        let held = loans.lend(lender).unwrap();
        loans.stop();
        assert_eq!(loans.lend(lender).err(), Some(NotLent::Stopping));
        assert_eq!(loans.grant(1), Err(LoansRefused::Stopping));
        assert!(!loans.released());
        loans.give_back(held);
        assert!(loans.released());
    }

    #[test]
    fn an_old_installations_loan_counts_until_it_comes_back() {
        let mut loans = loans(4, 1);
        let before = loans.grant(3).unwrap();
        let old = loans.lend(before).unwrap();
        let older = loans.lend(before).unwrap();
        loans.stop();
        loans.reinstall();
        assert_eq!(loans.grant(2), Err(LoansRefused::Pool { room: 1 }));
        let lender = loans.grant(1).unwrap();
        let new = loans.lend(lender).unwrap();
        loans.give_back(old);
        assert_eq!(loans.outstanding(), 2);
        loans.give_back(older);
        loans.give_back(new);
        assert!(loans.released());
    }
}
