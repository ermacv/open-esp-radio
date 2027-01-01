//! The A-MPDU values of a station's data.
//!
//! - [`AmpduRate`]: a rate the backend aggregates at, with the longest A-MPDU
//!   it sends there, which an A-MPDU publication takes ([`AmpduRate::in_bss`]) and only
//!   [`OnChannel::ampdu_rate`](crate::OnChannel::ampdu_rate) checks.
//! - [`MinimumSubframe`]: what the recipient's Minimum MPDU Start Spacing is
//!   in octets at that rate.

use core::marker::PhantomData;

use oer_portable_values_bounded::bits::U32;
use oer_protocols_ieee80211_wire::ampdu::{PsduOctets, SubframeDistance};
use oer_protocols_ieee80211_wire::ht::MinimumMpduStartSpacing;
use oer_protocols_ieee80211_wire::phy::{HeRate, HtRate, PhyRate};

use super::{Ieee80211Capabilities, PortRate};
use crate::{AmpduCapabilities, PhyFormat};

/// A rate the backend aggregates at, checked by
/// [`OnChannel::ampdu_rate`](crate::OnChannel::ampdu_rate).
#[derive(Debug)]
pub struct AmpduRate<'p, K> {
    phy: AmpduPhy,
    longest: PsduOctets,
    brand: PhantomData<PortRate<'p, K>>,
}

/// A rate of a format an A-MPDU goes in: a non-HT PPDU carries none. `He`
/// is an HE SU PPDU's: its rate, or with the color it is published with
/// ([`HeSu`](super::HeSu)).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AmpduPhy<He = HeRate> {
    /// An HT PPDU's.
    Ht(HtRate),
    /// An HE SU PPDU's.
    He(He),
}

impl<K> Copy for AmpduRate<'_, K> {}
impl<K> Clone for AmpduRate<'_, K> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<'p, K> AmpduRate<'p, K> {
    /// A rate a port checked, when the port of `capabilities` sends an
    /// A-MPDU at it; nothing outside this crate mints one.
    #[optimize(speed)] pub(crate) fn checked(rate: PortRate<'p, K>, capabilities: &AmpduCapabilities) -> Option<Self> {
        let phy = match rate.get() {
            PhyRate::Legacy(_) => return None,
            PhyRate::Ht(rate) => AmpduPhy::Ht(rate),
            PhyRate::He(rate) => AmpduPhy::He(rate),
        };
        if !capabilities
            .formats
            .contains(PhyFormat::of_rate(rate.get()))
        {
            return None;
        }
        Some(Self {
            phy,
            longest: capabilities.max_length.at(phy)?.octets(),
            brand: PhantomData,
        })
    }

    /// The rate as its format's.
    pub const fn phy(&self) -> AmpduPhy {
        self.phy
    }

    /// The longest A-MPDU the port sends at the rate, with its delimiters and padding.
    pub const fn longest(&self) -> PsduOctets {
        self.longest
    }

    /// The rate.
    #[optimize(speed)] pub const fn rate(&self) -> PortRate<'p, K> {
        PortRate::checked(match self.phy {
            AmpduPhy::Ht(rate) => PhyRate::Ht(rate),
            AmpduPhy::He(rate) => PhyRate::He(rate),
        })
    }

    /// The least octets from one subframe's start to the next's in an
    /// aggregate at this rate for a recipient of `spacing`.
    #[optimize(speed)] pub const fn minimum_subframe(&self, spacing: MinimumMpduStartSpacing) -> MinimumSubframe<K> {
        MinimumSubframe {
            distance: match self.phy {
                AmpduPhy::Ht(rate) => rate.minimum_subframe(spacing),
                AmpduPhy::He(rate) => rate.minimum_subframe(spacing),
            },
            capabilities: PhantomData,
        }
    }
}

/// The least octets from one subframe's start to the next's in one
/// aggregate: its recipient's Minimum MPDU Start Spacing at the rate the
/// aggregate goes at, of the rates the capabilities `K` name. A shorter
/// subframe that is not the last is filled to it with empty delimiters
/// (IEEE Std 802.11-2024, 10.12.3).
pub struct MinimumSubframe<K> {
    distance: SubframeDistance,
    capabilities: PhantomData<fn(K) -> K>,
}

impl<K> Copy for MinimumSubframe<K> {}
impl<K> Clone for MinimumSubframe<K> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<K> core::fmt::Debug for MinimumSubframe<K> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_tuple("MinimumSubframe")
            .field(&self.distance.get())
            .finish()
    }
}

impl<K> MinimumSubframe<K> {
    /// The distance.
    pub const fn distance(self) -> SubframeDistance {
        self.distance
    }
}

impl<K: Ieee80211Capabilities> MinimumSubframe<K> {
    /// The octets as a backend's field of `BITS` bits holds them: that the
    /// largest minimum of the rates `K` names fits is checked as the
    /// program is built, so a field too narrow for them does not compile.
    #[optimize(speed)] pub const fn field<const BITS: u32>(self) -> U32<BITS> {
        const {
            if U32::<BITS>::new(K::CAPS.largest_minimum_subframe().get()).is_err() {
                panic!("the field holds every rate's minimum subframe");
            }
        }
        // Every bit past the field is zero, by the check above.
        U32::field::<0>(self.distance.get())
    }
}
