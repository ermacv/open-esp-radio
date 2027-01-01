//! Whose a staged unit is once it left the table of the port's places: the engine's, that took it, or on
//! loan to the network or the controller. It lies in a buffer of the ring's, or was joined in a long place.

use core::marker::PhantomData;

use crate::walk::Place;
use oer_portable_memory_dma::arena::{Held, Home, Loan};
use oer_portable_values_bounded::Length;
use oer_protocols_ieee80211_contracts_lower_mac::{Elsewhere, Exchange, UnitOffset};
use oer_soc_espressif_family_radio_ieee80211_transmit_book::Room;

use crate::received::HEADER;

/// The owner of a taken unit's octets.
pub enum HeldUnit<H: Home, const L: usize> {
    /// Its buffer's.
    Buffer(Held<H>),
    /// Its long place's.
    Long(LongHeld<L>),
}

/// A long place with a joined unit in it, which finds its own way home: let go, it is handed in to the
/// port's next round, which gives it to the ring's server. Whoever is to be told that it came home is told
/// by who lets it go, as of a [`Held`].
#[must_use = "a long place that is let go is on its way home"]
pub struct LongHeld<const L: usize> {
    /// There until the destructor takes it, which cannot give it by value.
    place: Option<Place<'static, L>>,
}

impl<const L: usize> LongHeld<L> {
    pub(super) const fn of(place: Place<'static, L>) -> Self {
        Self { place: Some(place) }
    }

    /// The unit's frame of `octets`, behind its header.
    pub(super) fn frame(&self, octets: Length<{ u16::MAX as usize }>) -> &[u8] {
        let octets = octets.get();
        self.place
            .as_ref()
            .and_then(|place| place.get(HEADER..)?.get(..octets))
            .unwrap_or(&[])
    }
}

impl<const L: usize> Drop for LongHeld<L> {
    fn drop(&mut self) {
        #[expect(
            clippy::disallowed_methods,
            reason = "its destructor gives the place away"
        )]
        if let Some(place) = self.place.take() {
            place.hand_in();
        }
    }
}

/// Says that a long place is on its way home, as it is dropped.
struct Came<H: Home>(PhantomData<fn() -> H>);

impl<H: Home> Drop for Came<H> {
    fn drop(&mut self) {
        // Whoever waits for a buffer waits for it.
        H::SET.tell();
    }
}

/// A joined unit on loan.
pub struct LongLoan<H: Home, const L: usize> {
    held: LongHeld<L>,
    /// Its frame's octets, behind the header.
    octets: Length<{ u16::MAX as usize }>,
    /// Behind the place, so that it says so once that is handed in: fields are dropped in their order.
    _came: Came<H>,
}

impl<H: Home, const L: usize> LongLoan<H, L> {
    pub(super) const fn new(held: LongHeld<L>, octets: Length<{ u16::MAX as usize }>) -> Self {
        Self {
            held,
            octets,
            _came: Came(PhantomData),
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
    #[optimize(speed)] fn as_ref(&self) -> &[u8] {
        match self {
            Self::Buffer(loan) => loan.bytes(),
            Self::Long(LongLoan { held, octets, .. }) => held.frame(*octets),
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
