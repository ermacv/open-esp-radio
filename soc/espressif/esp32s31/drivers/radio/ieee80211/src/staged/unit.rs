//! Whose a staged unit is once it left the table of the port's places: the engine's, that took it, or on
//! loan to the network or the controller. It lies in a buffer of the ring's, or was joined in a long place.

use oer_portable_memory_dma::arena::{Held, Home, Loan};
use oer_portable_values_bounded::Length;
use oer_protocols_ieee80211_contracts_lower_mac::{Elsewhere, Exchange, UnitOffset};
use oer_soc_espressif_family_radio_ieee80211_receive_keeper::Place;
use oer_soc_espressif_family_radio_ieee80211_transmit_book::Room;

use crate::received::HEADER;

/// The owner of a taken unit's octets.
pub enum HeldUnit<H: Home> {
    /// Its buffer's, which finds its way home by itself.
    Buffer(Held<H>),
    /// A joined unit's: it stays in the port's table until the unit goes back or is lent, and at the
    /// stop the table gives it back.
    Long,
}

/// A long place with the joined unit in it.
pub(super) struct Joined<const L: usize> {
    pub(super) place: Place<'static, L>,
    /// Its frame's octets, behind the header.
    pub(super) octets: Length<{ u16::MAX as usize }>,
}

impl<const L: usize> Joined<L> {
    pub(super) fn bytes(&self) -> &[u8] {
        let frame = self.place.get(HEADER..).unwrap_or(&[]);
        frame.get(..self.octets.get()).unwrap_or(frame)
    }
}

/// A joined unit on loan: let go, its place is on its way to the ring, by the port's next round, which frees
/// the staging place with it.
pub struct LongLoan<H: Home, const L: usize> {
    /// There until the destructor takes it, which cannot give it by value.
    joined: Option<Joined<L>>,
    home: core::marker::PhantomData<fn() -> H>,
}

impl<H: Home, const L: usize> LongLoan<H, L> {
    pub(super) const fn new(joined: Joined<L>) -> Self {
        Self {
            joined: Some(joined),
            home: core::marker::PhantomData,
        }
    }

    /// Of no unit: no octets, and nothing goes home.
    pub(super) const fn nothing() -> Self {
        Self {
            joined: None,
            home: core::marker::PhantomData,
        }
    }
}

impl<H: Home, const L: usize> Drop for LongLoan<H, L> {
    fn drop(&mut self) {
        if let Some(Joined { place, .. }) = self.joined.take() {
            place.hand_in();
            // Whoever waits for a buffer waits for it.
            H::SET.tell();
        }
    }
}

/// A unit on loan.
pub enum LentUnit<H: Home, const BYTES: usize, const L: usize> {
    /// Its buffer.
    Buffer(Loan<H, BYTES>),
    /// Its long place.
    Long(LongLoan<H, L>),
}

impl<H: Home, const BYTES: usize, const L: usize> AsRef<[u8]> for LentUnit<H, BYTES, L> {
    fn as_ref(&self) -> &[u8] {
        match self {
            Self::Buffer(loan) => loan.bytes(),
            Self::Long(LongLoan { joined, .. }) => joined.as_ref().map_or(&[], Joined::bytes),
        }
    }
}

/// A buffer is given for a room's as it is; a long place is no buffer of the arena's.
impl<M, H, const N: usize, const BYTES: usize, const L: usize> Exchange<LentUnit<H, BYTES, L>>
    for Room<M, N>
where
    H: Home,
    Self: Exchange<Loan<H, BYTES>>,
{
    fn exchange(
        &mut self,
        held: &mut LentUnit<H, BYTES, L>,
        payload: UnitOffset,
    ) -> Result<(), Elsewhere> {
        match held {
            LentUnit::Buffer(loan) => self.exchange(loan, payload),
            LentUnit::Long(_) => Err(Elsewhere),
        }
    }
}
