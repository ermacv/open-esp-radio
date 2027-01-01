//! The rates a chain is published at.
//!
//! An HE PPDU names its BSS's color in its HE-SIG-A, which belongs to the
//! link the frames go on and not to the rate the rate control chose. So a
//! publication takes a [`PpduRate`]: a rate the port checked, by its format,
//! where the HE arm holds the color ([`HeSu`]) and no other format has one.
//! [`PortRate::in_bss`] and [`AmpduRate::in_bss`] alone make it.

use core::marker::PhantomData;

use oer_protocols_ieee80211_wire::he::BssColor;
use oer_protocols_ieee80211_wire::phy::{HeRate, HtRate, LegacyRate, PhyRate};

use super::{AmpduPhy, AmpduRate, PortRate};

/// An HE SU PPDU: its rate and the color its HE-SIG-A carries.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HeSu {
    /// The rate.
    pub rate: HeRate,
    /// The BSS's color; [`BssColor::ZERO`] where the BSS uses none.
    pub color: BssColor,
}

/// A single MPDU's PPDU, by its format.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SinglePhy {
    /// A non-HT PPDU.
    Legacy(LegacyRate),
    /// An HT PPDU.
    Ht(HtRate),
    /// An HE SU PPDU.
    He(HeSu),
}

/// A PPDU `P` ([`SinglePhy`] or an aggregate's [`AmpduPhy`]) at a rate the
/// port of capabilities `K` checked for the borrow `'t`.
pub struct PpduRate<'t, K, P> {
    phy: P,
    brand: PhantomData<PortRate<'t, K>>,
}

/// The rate a single is published at.
pub type SingleRate<'t, K> = PpduRate<'t, K, SinglePhy>;

/// The rate an A-MPDU is published at.
pub type AggregateRate<'t, K> = PpduRate<'t, K, AmpduPhy<HeSu>>;

impl<K, P: Copy> Copy for PpduRate<'_, K, P> {}
impl<K, P: Copy> Clone for PpduRate<'_, K, P> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<K, P: core::fmt::Debug> core::fmt::Debug for PpduRate<'_, K, P> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_tuple("PpduRate").field(&self.phy).finish()
    }
}

impl<K, P: Copy> PpduRate<'_, K, P> {
    /// The PPDU's format with its rate.
    #[optimize(speed)] pub const fn phy(&self) -> P {
        self.phy
    }
}

impl<K> SingleRate<'_, K> {
    /// The rate.
    #[optimize(speed)] pub const fn get(&self) -> PhyRate {
        match self.phy {
            SinglePhy::Legacy(rate) => PhyRate::Legacy(rate),
            SinglePhy::Ht(rate) => PhyRate::Ht(rate),
            SinglePhy::He(HeSu { rate, .. }) => PhyRate::He(rate),
        }
    }
}

impl<K> AggregateRate<'_, K> {
    /// The rate.
    #[optimize(speed)] pub const fn get(&self) -> PhyRate {
        match self.phy {
            AmpduPhy::Ht(rate) => PhyRate::Ht(rate),
            AmpduPhy::He(HeSu { rate, .. }) => PhyRate::He(rate),
        }
    }
}

impl<'t, K> PortRate<'t, K> {
    /// The rate of a single published in a BSS of `color`, which an HE PPDU
    /// alone carries.
    #[optimize(speed)] pub const fn in_bss(self, color: BssColor) -> SingleRate<'t, K> {
        PpduRate {
            phy: match self.get() {
                PhyRate::Legacy(rate) => SinglePhy::Legacy(rate),
                PhyRate::Ht(rate) => SinglePhy::Ht(rate),
                PhyRate::He(rate) => SinglePhy::He(HeSu { rate, color }),
            },
            brand: PhantomData,
        }
    }
}

impl<'t, K> AmpduRate<'t, K> {
    /// The rate of an A-MPDU published in a BSS of `color`, which an HE PPDU
    /// alone carries.
    pub const fn in_bss(self, color: BssColor) -> AggregateRate<'t, K> {
        PpduRate {
            phy: match self.phy() {
                AmpduPhy::Ht(rate) => AmpduPhy::Ht(rate),
                AmpduPhy::He(rate) => AmpduPhy::He(HeSu { rate, color }),
            },
            brand: PhantomData,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_protocols_ieee80211_wire::phy::{
        Dcm, FecCoding, HeGiLtf, HeMcs, HtGuardInterval, HtMcs, PpduBandwidth, SpatialStreams,
    };

    fn he() -> HeRate {
        HeRate::new(
            HeMcs::new(3).unwrap(),
            SpatialStreams::new(1).unwrap(),
            PpduBandwidth::Mhz20,
            HeGiLtf::Ltf2xGi800Ns,
            FecCoding::Bcc,
            Dcm::NotUsed,
        )
        .unwrap()
    }

    fn ht() -> HtRate {
        HtRate::new(
            HtMcs::new(3).unwrap(),
            PpduBandwidth::Mhz20,
            HtGuardInterval::Normal,
        )
        .unwrap()
    }

    /// The color goes into the HE arm alone, and the rate stays the one the
    /// port checked.
    #[test]
    fn a_published_rate_carries_the_color_in_its_he_arm() {
        let color = BssColor::new(37).unwrap();
        let published = |rate| PortRate::<()>::checked(rate).in_bss(color);
        for (rate, phy) in [
            (
                PhyRate::Legacy(LegacyRate::Ofdm24M),
                SinglePhy::Legacy(LegacyRate::Ofdm24M),
            ),
            (PhyRate::Ht(ht()), SinglePhy::Ht(ht())),
            (PhyRate::He(he()), SinglePhy::He(HeSu { rate: he(), color })),
        ] {
            assert_eq!(published(rate).phy(), phy);
            assert_eq!(published(rate).get(), rate);
        }
    }
}
