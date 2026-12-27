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
//! A brand's pool holds its one [`Loans`], from its claim on, across every core
//! that holds the pool. So a core's retirement loses no debt: it begins the next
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
//!         let loan = second.loans().lend(0).unwrap();
//!         first.loans().give_back(loan);
//!     });
//! });
//! # }
//! ```

use core::cell::Cell;
use core::marker::PhantomData;

use oer_portable_memory_hand_over::one_context::Bell;
use oer_portable_values_bounded::Index;

use crate::block::GROUPS;

/// The sockets that may lend: as many as a pool has groups.
const SOCKETS: usize = GROUPS;

/// Why [`Loans`] cannot be, or a credit cannot be granted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LoansRefused {
    /// The reserve does not fit the pool.
    Reserve,
    /// No such socket.
    Socket,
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
    /// No such socket.
    Socket,
    /// The installation is stopping.
    Stopping,
}

/// The right to one lent buffer. It is not `Copy`, so a buffer comes back once. Let go, wherever
/// that is, it counts itself back to the [`Loans`] that gave it: so whoever holds a buffer lets
/// that go first, and its loan after it.
#[derive(Debug)]
pub struct Loan<'m, B> {
    socket: Index<SOCKETS>,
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
            self.socket.entry(held)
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
    /// Of that installation, by socket, and of earlier ones.
    held: [Cell<usize>; SOCKETS],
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
            held: [const { Cell::new(0) }; SOCKETS],
            old: Cell::new(0),
            bell: Bell::new(),
        }
    }

    pub(crate) const fn bell(&self) -> &Bell {
        &self.bell
    }
}

/// The loans of a pool of driver buffers, by socket.
#[derive(Debug)]
pub struct Loans<'m, B> {
    buffers: usize,
    reserve: usize,
    credits: [usize; SOCKETS],
    held: [usize; SOCKETS],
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
            credits: [0; SOCKETS],
            held: [0; SOCKETS],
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
        let claimed = (0..SOCKETS).fold(self.old, |sum, socket| {
            sum.saturating_add(self.claimed(socket))
        });
        let room = buffers.saturating_sub(reserve);
        if claimed > room {
            return Err(LoansRefused::Pool { room });
        }
        self.buffers = buffers;
        self.reserve = reserve;
        Ok(())
    }

    /// What `socket` keeps from the pool: its credit, or what it holds if that
    /// is more, as a smaller credit takes nothing back.
    fn claimed(&self, socket: usize) -> usize {
        let credit = self.credits.get(socket).copied().unwrap_or(0);
        let held = self.held.get(socket).copied().unwrap_or(0);
        credit.max(held)
    }

    /// Give `socket` a credit of `credit`. A smaller credit than it holds
    /// takes nothing back: it lends again once it returned enough.
    ///
    /// # Errors
    /// [`LoansRefused`]; the old credit stays.
    pub fn grant(&mut self, socket: usize, credit: usize) -> Result<(), LoansRefused> {
        self.take_back();
        if self.stopping {
            return Err(LoansRefused::Stopping);
        }
        let others = (0..SOCKETS)
            .filter(|index| *index != socket)
            .fold(0_usize, |sum, index| {
                sum.saturating_add(self.claimed(index))
            });
        let taken = others.saturating_add(self.reserve).saturating_add(self.old);
        let room = self.buffers.saturating_sub(taken);
        let place = self.credits.get_mut(socket).ok_or(LoansRefused::Socket)?;
        if credit > room {
            return Err(LoansRefused::Pool { room });
        }
        *place = credit;
        Ok(())
    }

    /// Take `socket`'s credit back, at its close: what it holds still counts
    /// until it returns.
    pub fn revoke(&mut self, socket: usize) {
        if let Some(credit) = self.credits.get_mut(socket) {
            *credit = 0;
        }
    }

    /// A frame for `socket` arrived: lend it, or say why not, before any more
    /// work goes into it.
    ///
    /// # Errors
    /// [`NotLent`]; nothing changed.
    pub fn lend(&mut self, socket: usize) -> Result<Loan<'m, B>, NotLent> {
        self.take_back();
        if self.stopping {
            return Err(NotLent::Stopping);
        }
        let socket = Index::new(socket).map_err(|_| NotLent::Socket)?;
        let credit = *socket.entry(&self.credits);
        let held = socket.slot(&mut self.held);
        if *held >= credit {
            return Err(NotLent::NoCredit);
        }
        *held = held.saturating_add(1);
        Ok(Loan {
            socket,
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
    pub fn take_back(&mut self) -> usize {
        let mut loans = self.back.old.take();
        self.old = self.old.saturating_sub(loans);
        for (held, back) in self.held.iter_mut().zip(&self.back.held) {
            let back = back.take();
            *held = held.saturating_sub(back);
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
        self.held
            .iter()
            .fold(self.old, |sum, held| sum.saturating_add(*held))
    }

    /// Whether every buffer came back, so nothing keeps the pool from reuse.
    pub fn released(&mut self) -> bool {
        self.outstanding() == 0
    }

    /// Begin the next installation over the same pool: credits start at zero,
    /// and what is still out counts against them until it comes back.
    pub fn reinstall(&mut self) {
        self.old = self.outstanding();
        self.held = [0; SOCKETS];
        self.credits = [0; SOCKETS];
        let installation = &self.back.installation;
        installation.set(installation.get().wrapping_add(1));
        self.stopping = false;
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;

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
        loans.grant(0, 4).unwrap();
        assert_eq!(loans.grant(1, 3), Err(LoansRefused::Pool { room: 2 }));
        loans.grant(1, 2).unwrap();
        assert_eq!(loans.grant(SOCKETS, 1), Err(LoansRefused::Socket));
    }

    #[test]
    fn with_no_pool_nothing_is_granted() {
        let mut loans = none();
        assert_eq!(loans.grant(0, 1), Err(LoansRefused::Pool { room: 0 }));
    }

    #[test]
    fn a_reserve_past_the_pool_is_refused() {
        let mut loans = none();
        assert_eq!(loans.pool(3, 4), Err(LoansRefused::Reserve));
    }

    #[test]
    fn a_socket_lends_up_to_its_credit_and_again_after_a_return() {
        let mut loans = loans(4, 2);
        loans.grant(0, 1).unwrap();
        let loan = loans.lend(0).unwrap();
        assert_eq!(loans.lend(0).err(), Some(NotLent::NoCredit));
        loans.give_back(loan);
        assert!(loans.lend(0).is_ok());
    }

    #[test]
    fn a_smaller_credit_takes_nothing_back() {
        let mut loans = loans(4, 0);
        loans.grant(0, 2).unwrap();
        let first = loans.lend(0).unwrap();
        let second = loans.lend(0).unwrap();
        loans.grant(0, 1).unwrap();
        assert_eq!(loans.outstanding(), 2);
        loans.give_back(first);
        assert_eq!(loans.lend(0).err(), Some(NotLent::NoCredit));
        loans.give_back(second);
        assert!(loans.lend(0).is_ok());
    }

    #[test]
    fn a_lowered_credit_frees_only_what_came_back() {
        let mut loans = loans(2, 0);
        loans.grant(0, 2).unwrap();
        let first = loans.lend(0).unwrap();
        let second = loans.lend(0).unwrap();
        loans.grant(0, 0).unwrap();
        assert_eq!(loans.grant(1, 1), Err(LoansRefused::Pool { room: 0 }));
        loans.give_back(first);
        loans.grant(1, 1).unwrap();
        assert_eq!(loans.grant(1, 2), Err(LoansRefused::Pool { room: 1 }));
        loans.give_back(second);
        loans.grant(1, 2).unwrap();
    }

    #[test]
    fn a_pool_too_small_for_what_is_claimed_is_refused() {
        let mut loans = loans(4, 0);
        loans.grant(0, 3).unwrap();
        assert_eq!(loans.pool(4, 2), Err(LoansRefused::Pool { room: 2 }));
        loans.grant(0, 1).unwrap();
        let held = loans.lend(0).unwrap();
        loans.grant(0, 0).unwrap();
        assert_eq!(loans.pool(1, 1), Err(LoansRefused::Pool { room: 0 }));
        loans.give_back(held);
        loans.pool(1, 1).unwrap();
    }

    #[test]
    fn a_stop_refuses_new_loans_and_keeps_what_is_out() {
        let mut loans = loans(4, 0);
        loans.grant(0, 2).unwrap();
        let held = loans.lend(0).unwrap();
        loans.stop();
        assert_eq!(loans.lend(0).err(), Some(NotLent::Stopping));
        assert_eq!(loans.grant(0, 1), Err(LoansRefused::Stopping));
        assert!(!loans.released());
        loans.give_back(held);
        assert!(loans.released());
    }

    #[test]
    fn an_old_installations_loan_counts_until_it_comes_back() {
        let mut loans = loans(4, 1);
        loans.grant(0, 3).unwrap();
        let old = loans.lend(0).unwrap();
        let older = loans.lend(0).unwrap();
        loans.stop();
        loans.reinstall();
        assert_eq!(loans.grant(0, 2), Err(LoansRefused::Pool { room: 1 }));
        loans.grant(0, 1).unwrap();
        let new = loans.lend(0).unwrap();
        loans.give_back(old);
        assert_eq!(loans.outstanding(), 2);
        loans.give_back(older);
        loans.give_back(new);
        assert!(loans.released());
    }
}
