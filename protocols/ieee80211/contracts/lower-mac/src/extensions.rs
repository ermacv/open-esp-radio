//! What a port aggregates: the limits of its A-MPDU transmission.

use core::num::NonZeroU32;

use oer_protocols_ieee80211_wire::phy::{HeGiLtf, PpduBandwidth};

use oer_portable_values_bounded::Set;
use oer_protocols_ieee80211_wire::ampdu::PsduOctets;

use crate::{AmpduPhy, ChainLength, PhyFormat};

/// The limits of A-MPDU attempts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AmpduCapabilities {
    /// Subframes of one A-MPDU attempt: one at least, which is a backend that aggregates
    /// nothing. An engine over a backend that says none does not build.
    pub max_subframes: ChainLength,
    /// The PPDU formats an A-MPDU attempt is sent in; an attempt at a rate
    /// of another format has no checked aggregate rate.
    pub formats: Set<PhyFormat>,
    /// The longest A-MPDU in octets, delimiters and padding included, that
    /// the backend sends at each rate of `formats`. The caller sizes an
    /// aggregate within it at the aggregate's rate, and within the
    /// recipient's own Maximum A-MPDU Length and the TXOP limit of the
    /// attempt's access category, before it takes the aggregate's frames;
    /// a backend refuses no aggregate by the recipient's length or the
    /// TXOP limit.
    pub max_length: &'static AmpduLengthTable,
}

impl AmpduCapabilities {
    /// No A-MPDU at any rate.
    pub const NONE: Self = Self {
        max_subframes: ChainLength::constant::<1>(),
        formats: Set::EMPTY,
        max_length: &AmpduLengthTable::uniform(None),
    };
}

/// The longest A-MPDU a backend sends at a rate, with its delimiters and padding: an octet at
/// least.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct LongestAmpdu(NonZeroU32);

impl LongestAmpdu {
    /// `OCTETS` octets.
    pub const fn constant<const OCTETS: u32>() -> Self {
        Self(
            const {
                match NonZeroU32::new(OCTETS) {
                    Some(octets) => octets,
                    None => panic!("the longest A-MPDU has an octet"),
                }
            },
        )
    }

    /// The octets.
    pub const fn octets(self) -> PsduOctets {
        PsduOctets::new(self.0.get())
    }
}

/// The longest A-MPDU a backend sends at each rate: compile-time tables keyed by format, width,
/// guard interval and MCS. No entry is a rate the backend sends no A-MPDU at.
#[derive(Debug, Eq, Hash, PartialEq)]
pub struct AmpduLengthTable {
    /// HT, `ht[width][guard][mcs]`: 20 and 40 MHz; the long (800 ns) and
    /// the short (400 ns) guard interval; MCS 0 to 31.
    pub ht: [[[Option<LongestAmpdu>; 32]; 2]; 2],
    /// HE SU, `he[width][guard][mcs]`: 20, 40, 80 and 160 MHz; the 0.8,
    /// 1.6 and 3.2 µs guard intervals; MCS 0 to 11. One length holds for
    /// every stream count, HE-LTF size, coding and DCM of its entry.
    pub he: [[[Option<LongestAmpdu>; 12]; 3]; 4],
}

impl AmpduLengthTable {
    /// Every HT and HE rate at `length`.
    pub const fn uniform(length: Option<LongestAmpdu>) -> Self {
        Self {
            ht: [[[length; 32]; 2]; 2],
            he: [[[length; 12]; 3]; 4],
        }
    }

    /// Whether it states none longer than `chip` does, rate by rate.
    pub(crate) const fn within(&self, chip: &Self) -> bool {
        // Both tables have one shape, so each is walked as its lengths in one row.
        let pairs = [
            (
                self.ht.as_flattened().as_flattened(),
                chip.ht.as_flattened().as_flattened(),
            ),
            (
                self.he.as_flattened().as_flattened(),
                chip.he.as_flattened().as_flattened(),
            ),
        ];
        let mut pairs: &[_] = &pairs;
        while let Some(((own, most), rest)) = pairs.split_first() {
            let (mut own, mut most): (&[_], &[_]) = (own, most);
            while let (Some((length, others)), Some((longest, beyond))) =
                (own.split_first(), most.split_first())
            {
                let is_within = match (length, longest) {
                    (None, _) => true,
                    (Some(_), None) => false,
                    (Some(length), Some(longest)) => length.0.get() <= longest.0.get(),
                };
                if !is_within {
                    return false;
                }
                (own, most) = (others, beyond);
            }
            pairs = rest;
        }
        true
    }

    /// The longest A-MPDU at `rate`; `None` at a rate the backend sends none
    /// at.
    #[optimize(speed)] pub(crate) fn at(&self, rate: AmpduPhy) -> Option<LongestAmpdu> {
        let length = match rate {
            AmpduPhy::Ht(ht) => {
                let width = match ht.bandwidth() {
                    PpduBandwidth::Mhz20 => Some(0),
                    PpduBandwidth::Mhz40 => Some(1),
                    PpduBandwidth::Mhz80 | PpduBandwidth::Mhz160 => None,
                };
                width
                    .and_then(|width| self.ht.get(width))
                    .and_then(|width| width.get(usize::from(ht.short_gi())))
                    .and_then(|guard| guard.get(usize::from(ht.mcs().index())))
            }
            AmpduPhy::He(he) => {
                let width = match he.bandwidth() {
                    PpduBandwidth::Mhz20 => 0,
                    PpduBandwidth::Mhz40 => 1,
                    PpduBandwidth::Mhz80 => 2,
                    PpduBandwidth::Mhz160 => 3,
                };
                let guard = match he.gi_ltf() {
                    HeGiLtf::Ltf1xGi800Ns | HeGiLtf::Ltf2xGi800Ns => 0,
                    HeGiLtf::Ltf2xGi1600Ns => 1,
                    HeGiLtf::Ltf4xGi3200Ns => 2,
                };
                self.he
                    .get(width)
                    .and_then(|width| width.get(guard))
                    .and_then(|guard| guard.get(usize::from(he.mcs().index())))
            }
        };
        length.copied().flatten()
    }
}

#[cfg(test)]
mod tests {
    use crate::{AmpduRate, PhyRate, PortRate};
    use oer_protocols_ieee80211_wire::phy::{
        FecCoding, HeMcs, HeRate, HtMcs, HtRate, LegacyRate, SpatialStreams,
    };

    use super::*;

    /// An HT rate's guard interval.
    #[derive(Clone, Copy)]
    enum Gi {
        Long,
        Short,
    }

    fn ht(mcs: u8, bandwidth: PpduBandwidth, gi: Gi) -> AmpduPhy {
        let short_gi = matches!(gi, Gi::Short);
        AmpduPhy::Ht(
            HtRate::new(
                HtMcs::new(mcs).unwrap(),
                bandwidth,
                if short_gi {
                    oer_protocols_ieee80211_wire::phy::HtGuardInterval::Short
                } else {
                    oer_protocols_ieee80211_wire::phy::HtGuardInterval::Normal
                },
            )
            .unwrap(),
        )
    }

    fn he(mcs: u8, bandwidth: PpduBandwidth, gi_ltf: HeGiLtf) -> AmpduPhy {
        AmpduPhy::He(
            HeRate::new(
                HeMcs::new(mcs).unwrap(),
                SpatialStreams::new(2).unwrap(),
                bandwidth,
                gi_ltf,
                FecCoding::Ldpc,
                oer_protocols_ieee80211_wire::phy::Dcm::NotUsed,
            )
            .unwrap(),
        )
    }

    #[test]
    fn a_rate_finds_its_own_entry() {
        let mut table = AmpduLengthTable::uniform(None);
        table.ht[1][1][7] = Some(LongestAmpdu::constant::<65_535>());
        table.ht[0][0][0] = Some(LongestAmpdu::constant::<6_490>());
        table.he[2][1][11] = Some(LongestAmpdu::constant::<1_000>());
        assert_eq!(
            table
                .at(ht(7, PpduBandwidth::Mhz40, Gi::Short))
                .map(|longest| longest.octets().get()),
            Some(65_535)
        );
        assert_eq!(
            table
                .at(ht(0, PpduBandwidth::Mhz20, Gi::Long))
                .map(|longest| longest.octets().get()),
            Some(6_490)
        );
        // One length for every stream count, LTF size, coding and DCM.
        assert_eq!(
            table
                .at(he(11, PpduBandwidth::Mhz80, HeGiLtf::Ltf2xGi1600Ns))
                .map(|longest| longest.octets().get()),
            Some(1_000)
        );
    }

    #[test]
    fn a_rate_without_an_entry_sends_no_ampdu() {
        let table = AmpduLengthTable::uniform(None);
        assert_eq!(table.at(ht(7, PpduBandwidth::Mhz20, Gi::Long)), None);
    }

    /// A checked rate says its format and carries the port's length there; a
    /// rate of another format, of no format an A-MPDU goes in, or without a
    /// length has none.
    #[test]
    fn a_checked_rate_carries_the_port_s_length_at_it() {
        static LENGTHS: AmpduLengthTable = {
            let mut table = AmpduLengthTable::uniform(None);
            let [[[_, _, _, _, _, _, _, seven, ..], _], _] = &mut table.ht;
            *seven = Some(LongestAmpdu::constant::<6_490>());
            table.he = [[[Some(LongestAmpdu::constant::<9_000>()); 12]; 3]; 4];
            table
        };
        let offers = |formats| AmpduCapabilities {
            max_subframes: ChainLength::constant::<8>(),
            formats,
            max_length: &LENGTHS,
        };
        let both = offers(PhyFormat::Ht.set().union(PhyFormat::He.set()));
        let checked = |rate, port: &AmpduCapabilities| {
            AmpduRate::<()>::checked(PortRate::checked(rate), port)
                .map(|rate| (rate.phy(), rate.longest().get()))
        };
        let of = |rate: AmpduPhy| match rate {
            AmpduPhy::Ht(rate) => PhyRate::Ht(rate),
            AmpduPhy::He(rate) => PhyRate::He(rate),
        };
        let seven = ht(7, PpduBandwidth::Mhz20, Gi::Long);
        let eleven = he(11, PpduBandwidth::Mhz20, HeGiLtf::Ltf2xGi800Ns);
        assert_eq!(checked(of(seven), &both), Some((seven, 6_490)));
        assert_eq!(checked(of(eleven), &both), Some((eleven, 9_000)));
        assert_eq!(checked(of(eleven), &offers(PhyFormat::Ht.set())), None);
        assert_eq!(
            checked(of(ht(6, PpduBandwidth::Mhz20, Gi::Long)), &both),
            None
        );
        assert_eq!(checked(PhyRate::Legacy(LegacyRate::Ofdm54M), &both), None);
    }
}
