//! The values of the lower-MAC port's optional features: A-MPDU
//! transmission, beacon timing (each interface's TSF and TBTT schedule)
//! and monitor reception, with their parametric limits. Why a backend
//! lacks a feature is recorded in its documentation, not in code.

use core::num::NonZeroU32;

use oer_protocols_ieee80211_wire::phy::{HeGiLtf, PpduBandwidth};

use oer_protocols_ieee80211_wire::tsf::{Ieee80211Tsf, TsfDuration, TsfInstant};

use crate::control::VifRole;
use crate::{AmpduPhy, PhyFormat};
use oer_portable_values_bounded::Set;

/// The limits of A-MPDU attempts.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct AmpduCapabilities {
    /// Subframes of one A-MPDU attempt.
    pub max_subframes: u16,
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

/// The longest A-MPDU, in octets with delimiters and padding, a backend
/// sends at each rate: compile-time tables keyed by format, width, guard
/// interval and MCS. A zero entry is a rate the backend sends no A-MPDU at.
#[derive(Debug, Eq, Hash, PartialEq)]
pub struct AmpduLengthTable {
    /// HT, `ht[width][guard][mcs]`: 20 and 40 MHz; the long (800 ns) and
    /// the short (400 ns) guard interval; MCS 0 to 31.
    pub ht: [[[u32; 32]; 2]; 2],
    /// HE SU, `he[width][guard][mcs]`: 20, 40, 80 and 160 MHz; the 0.8,
    /// 1.6 and 3.2 µs guard intervals; MCS 0 to 11. One length holds for
    /// every stream count, HE-LTF size, coding and DCM of its entry.
    pub he: [[[u32; 12]; 3]; 4],
}

impl AmpduLengthTable {
    /// Every HT and HE rate at `length` octets.
    pub const fn uniform(length: u32) -> Self {
        Self {
            ht: [[[length; 32]; 2]; 2],
            he: [[[length; 12]; 3]; 4],
        }
    }

    /// The longest A-MPDU at `rate`; `None` at a rate the backend sends none
    /// at.
    pub(crate) fn at(&self, rate: AmpduPhy) -> Option<NonZeroU32> {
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
        length.copied().and_then(NonZeroU32::new)
    }
}

/// A value of one interface's TSF. Two interfaces count different TSFs (a
/// station follows its access point's, an access point keeps its own), so
/// arithmetic between values of different interfaces is an error.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct VifTsf {
    /// The interface whose TSF this value belongs to.
    pub vif: VifRole,
    /// The reading in that interface's TSF epoch.
    pub at: TsfInstant,
}

/// Two TSF values of different interfaces were combined.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct TsfVifMismatch {
    /// The interface of the left-hand operand.
    pub left: VifRole,
    /// The interface of the right-hand operand.
    pub right: VifRole,
}

/// Failure of arithmetic between interface-scoped TSF values.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TsfArithmeticError {
    /// The operands refer to different interfaces.
    VifMismatch(TsfVifMismatch),
    /// The purported earlier value lies after the later one.
    ReversedTime,
}

impl VifTsf {
    /// Associate a TSF reading with its interface.
    pub const fn new(vif: VifRole, at: TsfInstant) -> Self {
        Self { vif, at }
    }

    /// The same interface's TSF `duration` later; `None` beyond its epoch.
    pub const fn checked_add(self, duration: TsfDuration) -> Option<Self> {
        match self.at.checked_add(duration) {
            Some(at) => Some(Self { vif: self.vif, at }),
            None => None,
        }
    }

    /// Same-interface elapsed radio time. Interface mismatch and reversal
    /// are explicit errors; neither produces a fabricated duration.
    pub const fn checked_duration_since(
        self,
        earlier: Self,
    ) -> Result<TsfDuration, TsfArithmeticError> {
        if self.vif as u8 != earlier.vif as u8 {
            return Err(TsfArithmeticError::VifMismatch(TsfVifMismatch {
                left: self.vif,
                right: earlier.vif,
            }));
        }
        match self.at.checked_duration_since(earlier.at) {
            Some(elapsed) => Ok(elapsed),
            None => Err(TsfArithmeticError::ReversedTime),
        }
    }
}

/// One target beacon transmission time of an interface's schedule.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct TbttEvent {
    /// The TBTT the event announces, in its interface's TSF.
    pub tbtt: VifTsf,
}

/// The largest rate difference between an interface's TSF and the port's
/// radio clock, in parts per million.
///
/// IEEE 802.11-2020 11.1.3 bounds every station's timer at ±0.01 %
/// (100 ppm). A station's TSF follows the access point's timer while the
/// radio clock runs on the station's own crystal, and the two may err in
/// opposite directions: the bound is the sum of both sides. A narrower
/// bound needs a cited tolerance of the station's crystal.
pub const TSF_DRIFT: oer_portable_time_values::PartsPerMillion =
    oer_portable_time_values::PartsPerMillion::new(200);

/// One paired reading of an interface's TSF and the port's radio clock,
/// taken back to back by the backend, in the generation of their relation.
///
/// The relation breaks, and the generation changes, when the TSF jumps (a
/// new BSS, a reassociation, a channel change, a TSF set beyond the
/// backend's tolerance, an access point's TSF restart) and with every break
/// of the radio clock itself (its stamp's generation).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TsfSample {
    /// The interface's TSF reading beside `local`.
    pub tsf: VifTsf,
    /// The port's radio clock beside it.
    pub local: crate::Ieee80211Stamp,
    /// How far apart the two readings may lie, on the port's radio clock.
    pub uncertainty: crate::Ieee80211Duration,
    /// The TSF relation the sample belongs to.
    pub generation: TsfGeneration,
}

/// The generation of a TSF relation: the epoch its owner took when it was
/// created, from a source shared by every owner of one radio start, and the
/// jumps since. Two owners never share an epoch, so a generation names one
/// stretch of one relation. Only the owner of the interface's TSF writes
/// makes one.
pub type TsfGeneration = oer_portable_time_values::Generation<Ieee80211Tsf, crate::Ieee80211Radio>;

/// How an interface's TSF advances against the port's radio clock: at its
/// rate within [`TSF_DRIFT`] (the access point's timer and the
/// station's crystal).
pub const TSF_RELATION: oer_portable_time_values::ClockRelation<
    Ieee80211Tsf,
    crate::Ieee80211Radio,
> = oer_portable_time_values::ClockRelation::affine(TSF_DRIFT);

/// Why a TSF projection has no value.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum TsfProjectionError {
    /// The radio stamp belongs to another generation of the radio clock.
    StaleStamp,
    /// The sample belongs to another generation of the TSF relation.
    StaleSample,
    /// The projected value lies outside the representable range.
    OutOfRange,
}

/// The sample is one reading of the relation between its interface's TSF
/// (the source) and the port's radio clock (the target); its projections
/// are those of [`TSF_RELATION`], with the interface and the radio clock's
/// own generation checked on top.
impl TsfSample {
    /// The relation sample of this reading, without its interface.
    fn relation(
        &self,
    ) -> oer_portable_time_values::RelationSample<Ieee80211Tsf, crate::Ieee80211Radio> {
        oer_portable_time_values::RelationSample {
            source: self.tsf.at,
            target: self.local.at,
            uncertainty: self.uncertainty,
            generation: self.generation,
        }
    }

    /// The TSF of this sample's interface when the port's radio clock read
    /// `local`, with the sample's uncertainty plus the drift over the
    /// distance from the sample; `current` is the relation's generation now.
    pub fn tsf_at(
        &self,
        local: crate::Ieee80211Stamp,
        current: TsfGeneration,
    ) -> Result<oer_portable_time_values::Projected<VifTsf, TsfDuration>, TsfProjectionError> {
        self.check(current)?;
        if local.generation != self.local.generation {
            return Err(TsfProjectionError::StaleStamp);
        }
        let projected = TSF_RELATION.project_back(local.at, &self.relation())?;
        Ok(oer_portable_time_values::Projected {
            at: VifTsf::new(self.tsf.vif, projected.at.at),
            uncertainty: projected.uncertainty,
        })
    }

    /// The port's radio clock when this sample's interface's TSF reads
    /// `tsf`, in the sample's radio-clock generation; the inverse of
    /// [`Self::tsf_at`]. An error for a TSF of another interface.
    pub fn local_at(
        &self,
        tsf: VifTsf,
        current: TsfGeneration,
    ) -> Result<
        Result<
            oer_portable_time_values::Projected<crate::Ieee80211Stamp, crate::Ieee80211Duration>,
            TsfProjectionError,
        >,
        TsfVifMismatch,
    > {
        if tsf.vif as u8 != self.tsf.vif as u8 {
            return Err(TsfVifMismatch {
                left: tsf.vif,
                right: self.tsf.vif,
            });
        }
        Ok((|| {
            self.check(current)?;
            let projected = TSF_RELATION.project(tsf.at, current, &self.relation())?;
            Ok(oer_portable_time_values::Projected {
                at: crate::Ieee80211Stamp {
                    at: projected.at,
                    generation: self.local.generation,
                },
                uncertainty: projected.uncertainty,
            })
        })())
    }

    /// Whether the sample belongs to the relation's `current` generation.
    fn check(&self, current: TsfGeneration) -> Result<(), TsfProjectionError> {
        if self.generation == current {
            Ok(())
        } else {
            Err(TsfProjectionError::StaleSample)
        }
    }
}

impl From<oer_portable_time_values::ProjectionError> for TsfProjectionError {
    fn from(error: oer_portable_time_values::ProjectionError) -> Self {
        match error {
            oer_portable_time_values::ProjectionError::StaleSample => Self::StaleSample,
            oer_portable_time_values::ProjectionError::OutOfRange => Self::OutOfRange,
        }
    }
}

/// Which roles the beacon-timing operations serve.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct BeaconTimingCapabilities {
    /// Roles whose TSF `LowerMacBeaconTiming::tsf` reads.
    pub tsf_read: Set<VifRole>,
    /// Roles whose TSF `LowerMacBeaconTiming::set_tsf` sets to any value.
    pub tsf_set: Set<VifRole>,
    /// Roles whose TSF `LowerMacBeaconTiming::set_tsf` restarts from zero.
    pub tsf_restart: Set<VifRole>,
    /// Roles whose TBTT schedule `LowerMacBeaconTiming::set_tbtt`
    /// programs.
    pub tbtt: Set<VifRole>,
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
        let mut table = AmpduLengthTable::uniform(0);
        table.ht[1][1][7] = 65_535;
        table.ht[0][0][0] = 6_490;
        table.he[2][1][11] = 1_000;
        assert_eq!(
            table
                .at(ht(7, PpduBandwidth::Mhz40, Gi::Short))
                .map(NonZeroU32::get),
            Some(65_535)
        );
        assert_eq!(
            table
                .at(ht(0, PpduBandwidth::Mhz20, Gi::Long))
                .map(NonZeroU32::get),
            Some(6_490)
        );
        // One length for every stream count, LTF size, coding and DCM.
        assert_eq!(
            table
                .at(he(11, PpduBandwidth::Mhz80, HeGiLtf::Ltf2xGi1600Ns))
                .map(NonZeroU32::get),
            Some(1_000)
        );
    }

    #[test]
    fn a_zero_entry_sends_no_ampdu() {
        let table = AmpduLengthTable::uniform(0);
        assert_eq!(table.at(ht(7, PpduBandwidth::Mhz20, Gi::Long)), None);
    }

    /// A checked rate says its format and carries the port's length there; a
    /// rate of another format, of no format an A-MPDU goes in, or without a
    /// length has none.
    #[test]
    fn a_checked_rate_carries_the_port_s_length_at_it() {
        static LENGTHS: AmpduLengthTable = {
            let mut table = AmpduLengthTable::uniform(0);
            let [[[_, _, _, _, _, _, _, seven, ..], _], _] = &mut table.ht;
            *seven = 6_490;
            table.he = [[[9_000; 12]; 3]; 4];
            table
        };
        let offers = |formats| AmpduCapabilities {
            max_subframes: 8,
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
