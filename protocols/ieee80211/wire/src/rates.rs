//! Legacy rates of the Supported Rates and BSS Membership Selectors element
//! and the Extended Supported Rates and BSS Membership Selectors element.
//!
//! Each octet of either element body names a rate in 500-kb/s units or a
//! BSS membership selector, with bit seven marking a member of the
//! BSSBasicRateSet.

use crate::phy::{DsssPreamble, LegacyRate};
use oer_portable_values_bounded::Set;

oer_portable_values_wire::bitfield! {
    /// SOURCE: IEEE Std 802.11-2024, 9.4.2.3 (Supported Rates and BSS
    /// Membership Selectors element): the rate in 500-kb/s units in bits 0
    /// to 6 and the basic flag in bit 7.
    pub struct RateField[1] (little) {
        pub rate, with_rate: u8 = 0..7;
        pub basic, with_basic: bool = 7..8;
    }
}

oer_portable_values_bounded::members! {
    /// A rate the Supported Rates and BSS Membership Selectors element
    /// names: one of the non-HT rates of Clauses 15 to 18, its code the
    /// rate in 500-kb/s units in bits 0 to 6 of a rate field. A member's
    /// place is its position here, a set's bit.
    /// SOURCE: IEEE Std 802.11-2024, 9.4.2.3 (Supported Rates and BSS
    /// Membership Selectors element).
    #[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
    pub enum SupportedRate {
        Dsss1M,
        Dsss2M,
        Cck5M5,
        Cck11M,
        Ofdm6M,
        Ofdm9M,
        Ofdm12M,
        Ofdm18M,
        Ofdm24M,
        Ofdm36M,
        Ofdm48M,
        Ofdm54M,
    }
}

impl SupportedRate {
    /// Its code in a rate field: the rate in 500-kb/s units.
    pub const fn units(self) -> u8 {
        match self {
            Self::Dsss1M => 2,
            Self::Dsss2M => 4,
            Self::Cck5M5 => 11,
            Self::Cck11M => 22,
            Self::Ofdm6M => 12,
            Self::Ofdm9M => 18,
            Self::Ofdm12M => 24,
            Self::Ofdm18M => 36,
            Self::Ofdm24M => 48,
            Self::Ofdm36M => 72,
            Self::Ofdm48M => 96,
            Self::Ofdm54M => 108,
        }
    }

    /// Its rate field, not marked as a basic rate.
    pub const fn field(self) -> RateField {
        // A code has the low seven bits alone.
        RateField::from_bytes([self.units()])
    }

    /// The rate a rate field's code names; `None` for a membership selector
    /// or an encoding of no rate of these clauses.
    pub const fn of_units(units: u8) -> Option<Self> {
        Some(match units {
            2 => Self::Dsss1M,
            4 => Self::Dsss2M,
            11 => Self::Cck5M5,
            22 => Self::Cck11M,
            12 => Self::Ofdm6M,
            18 => Self::Ofdm9M,
            24 => Self::Ofdm12M,
            36 => Self::Ofdm18M,
            48 => Self::Ofdm24M,
            72 => Self::Ofdm36M,
            96 => Self::Ofdm48M,
            108 => Self::Ofdm54M,
            _ => return None,
        })
    }

    /// The rate, DSSS and CCK with their long preamble.
    pub const fn rate(self) -> LegacyRate {
        self.with_preamble(DsssPreamble::Long)
    }

    /// The rate, with `preamble` where it has a choice.
    pub const fn with_preamble(self, preamble: DsssPreamble) -> LegacyRate {
        match self {
            Self::Dsss1M => LegacyRate::Dsss1M,
            Self::Dsss2M => LegacyRate::Dsss2M(preamble),
            Self::Cck5M5 => LegacyRate::Cck5M5(preamble),
            Self::Cck11M => LegacyRate::Cck11M(preamble),
            Self::Ofdm6M => LegacyRate::Ofdm6M,
            Self::Ofdm9M => LegacyRate::Ofdm9M,
            Self::Ofdm12M => LegacyRate::Ofdm12M,
            Self::Ofdm18M => LegacyRate::Ofdm18M,
            Self::Ofdm24M => LegacyRate::Ofdm24M,
            Self::Ofdm36M => LegacyRate::Ofdm36M,
            Self::Ofdm48M => LegacyRate::Ofdm48M,
            Self::Ofdm54M => LegacyRate::Ofdm54M,
        }
    }
}

/// A rate that a device of ours names in its elements, with its mark.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AdvertisedRate {
    /// Every station of the BSS has it: a member of the BSSBasicRateSet.
    Basic(SupportedRate),
    /// The device has it, and nobody else must.
    Other(SupportedRate),
}

impl AdvertisedRate {
    /// The rate, whatever its mark.
    pub const fn rate(self) -> SupportedRate {
        match self {
            Self::Basic(rate) | Self::Other(rate) => rate,
        }
    }

    /// Its octet in either element.
    pub const fn octet(self) -> u8 {
        let field = match self {
            Self::Basic(rate) => rate.field().with_basic(true),
            Self::Other(rate) => rate.field(),
        };
        let [octet] = field.to_bytes();
        octet
    }
}

/// Which rate fields of the elements a set collects.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RateSelection {
    /// Every named rate.
    All,
    /// Only the rates marked basic.
    Basic,
}

/// The rates `selection` admits in Supported Rates and Extended Supported
/// Rates element bodies. Membership selectors and unknown encodings name no
/// rate.
pub fn of_rate_elements(
    supported: &[u8],
    extended: &[u8],
    selection: RateSelection,
) -> Set<SupportedRate> {
    supported
        .iter()
        .chain(extended)
        .map(|&octet| RateField::from_bytes([octet]))
        .filter(|field| selection == RateSelection::All || field.basic())
        .filter_map(|field| SupportedRate::of_units(field.rate()))
        .fold(Set::EMPTY, |set, rate| set.union(rate.set()))
}

/// What a BSS asks of each of its members, by a value of its rate elements that is marked basic and
/// names no rate.
///
/// SOURCE: IEEE Std 802.11-2024, 9.4.2.3, Table 9-131.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MembershipSelector(u8);

impl MembershipSelector {
    /// The mandatory features of the HT PHY.
    pub const HT: Self = Self(127);
    /// The same of the HE PHY.
    pub const HE: Self = Self(122);
    /// SAE by hash to element alone, where SAE is used.
    pub const SAE_HASH_TO_ELEMENT: Self = Self(123);

    /// Its number, without the basic mark.
    pub const fn number(self) -> u8 {
        self.0
    }
}

/// What a BSS of these Supported Rates and Extended Supported Rates element bodies asks of its members:
/// each value that is marked basic and is no rate, one that nobody knows among them
/// (IEEE Std 802.11-2024, 11.1.4.6).
pub fn membership_selectors<'a>(
    supported: &'a [u8],
    extended: &'a [u8],
) -> impl Iterator<Item = MembershipSelector> + 'a {
    supported
        .iter()
        .chain(extended)
        .map(|&octet| RateField::from_bytes([octet]))
        .filter(|field| field.basic() && SupportedRate::of_units(field.rate()).is_none())
        .map(|field| MembershipSelector(field.rate()))
}

#[cfg(test)]
mod tests;
