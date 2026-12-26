//! Per-PPDU selection of the protection exchange.
//!
//! Four independent sources can require a control frame before a PPDU:
//!
//! | Source | Owner | Mechanism |
//! | --- | --- | --- |
//! | ERP Use_Protection | BSS ERP element | CTS-to-self at a DSSS/HR rate, any receiver |
//! | HT Protection | BSS HT Operation element | RTS/CTS to an individual receiver, CTS-to-self to a group |
//! | HE TXOP Duration RTS Threshold | BSS HE Operation element | RTS/CTS to an individual receiver, before a PPDU of any format |
//! | dot11RTSThreshold | Local configuration | RTS/CTS before one long individual MPDU, never an A-MPDU, while the BSS names no TXOP threshold |
//!
//! An RTS/CTS exchange also sets the NAV of every station that hears the CTS,
//! so it supersedes CTS-to-self when both are required. Group-addressed PPDUs
//! never carry an RTS: they have no receiver that could answer it.
//!
//! [`ProtectionPolicy::select`] is total: every PPDU receives exactly one
//! [`Ahead`]. The ERP and HT rows follow IEEE Std 802.11-2024, 10.27.2 and 10.27.3, and the
//! Linux mac80211, mt76x02 and rt2800 implementations. The HE row hangs on how long the TXOP
//! lasts, which is known once the last frame of an aggregate joined: where nothing else asks for
//! an RTS, `Ahead` keeps the question and is answered then ([`Ahead::protection`]).
//!
//! A control frame at a DSSS or CCK rate is a 20 MHz frame, so nothing wider goes behind it
//! ([`Ahead::behind`]).

use oer_portable_time_values::Duration;
use oer_protocols_ieee80211_contracts_lower_mac::Protection;
use oer_protocols_ieee80211_wire::{
    ampdu::PsduOctets,
    he::{HePacketPadding, HeTxopDurationRtsThreshold},
    phy::{DsssPreamble, HeRate, LegacyRate, PhyRate, PpduBandwidth},
    protection::HtProtectionMode,
};

/// The largest HE SU APEP length whose TXOP stays below a TXOP duration
/// threshold: a transmitter's own PPDU duration estimate.
pub trait HeTxopRtsBudget {
    fn max_unprotected_apep_bytes(
        &self,
        threshold: HeTxopDurationRtsThreshold,
        padding: HePacketPadding,
        rate: HeRate,
    ) -> u16;
}

impl<B: HeTxopRtsBudget + ?Sized> HeTxopRtsBudget for &B {
    fn max_unprotected_apep_bytes(
        &self,
        threshold: HeTxopDurationRtsThreshold,
        padding: HePacketPadding,
        rate: HeRate,
    ) -> u16 {
        (**self).max_unprotected_apep_bytes(threshold, padding, rate)
    }
}

mod bss;
pub use bss::{BasicRates, BssProtection, ProtectedPpdu, RtsLengthThreshold, TxPsdu, TxReceiver};

/// The local dot11RTSThreshold: off, or the PSDU length above which an
/// individually addressed MPDU is protected (IEEE Std 802.11-2024, 10.3.1).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RtsThreshold {
    Off,
    At(RtsLengthThreshold),
}

impl RtsThreshold {
    /// Whether `psdu` exceeds the threshold.
    fn exceeded_by(self, psdu: PsduOctets) -> bool {
        match self {
            Self::Off => false,
            Self::At(threshold) => psdu.get() > u32::from(threshold.bytes()),
        }
    }
}

/// How long the TXOP of one PPDU lasts against a threshold.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Txop {
    /// It ends sooner.
    Shorter,
    /// It lasts as long as the threshold or longer.
    Reaches,
}

/// How wide a PPDU may be.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Widest {
    /// As the channel is.
    Channel,
    /// 20 MHz.
    Mhz20,
}

/// What goes ahead of one PPDU.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[must_use]
pub enum Ahead {
    /// This, however long the PPDU lasts.
    Settled(Protection),
    /// An RTS and its CTS at `rate` where the TXOP lasts `threshold` or longer, else what
    /// `shorter` says.
    ByTxop {
        /// The network's threshold.
        threshold: Duration,
        /// The rate of the RTS and its CTS.
        rate: LegacyRate,
        /// What goes ahead of a shorter one.
        shorter: Protection,
    },
}

impl Ahead {
    /// What goes ahead, `txop` telling how the TXOP lasts against the threshold it is given.
    pub fn protection(self, txop: impl FnOnce(Duration) -> Txop) -> Protection {
        match self {
            Self::Settled(protection) => protection,
            Self::ByTxop {
                threshold,
                rate,
                shorter,
            } => match txop(threshold) {
                Txop::Shorter => shorter,
                Txop::Reaches => Protection::RtsCts { rate },
            },
        }
    }

    /// The longest of what may go ahead: a TXOP that has room for it has room for what goes.
    pub const fn longest(self) -> Protection {
        match self {
            Self::Settled(protection) => protection,
            Self::ByTxop { rate, .. } => Protection::RtsCts { rate },
        }
    }

    /// How wide the PPDU behind it may be. A DSSS or CCK frame has 20 MHz, and before a PPDU of
    /// 40 a control frame goes on both halves, which only an OFDM one does (IEEE Std 802.11-2024,
    /// 10.27.3.1, Table 10-27).
    pub const fn behind(self) -> Widest {
        match self.longest().control_rate() {
            Some(rate) if !rate.is_ofdm() => Widest::Mhz20,
            Some(_) | None => Widest::Channel,
        }
    }
}

/// BSS requirements plus the local length threshold of one transmitter.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProtectionPolicy {
    bss: BssProtection,
    rts_threshold: RtsThreshold,
}

impl ProtectionPolicy {
    /// A transmitter of `bss`, with its local length threshold.
    pub const fn new(bss: BssProtection, rts_threshold: RtsThreshold) -> Self {
        Self { bss, rts_threshold }
    }

    /// Select what goes ahead of one PPDU and its control-frame rate.
    pub fn select(&self, ppdu: ProtectedPpdu) -> Ahead {
        let (non_dsss, ht_protected) = match ppdu.rate {
            PhyRate::Legacy(rate) => (rate.is_ofdm(), false),
            PhyRate::Ht(rate) => (true, ht_protects(self.bss.ht, rate.bandwidth())),
            PhyRate::He(_) => (true, ht_protects(self.bss.ht, PpduBandwidth::Mhz20)),
        };
        // The length threshold applies to one MPDU; an aggregate is protected
        // only by the BSS rules above. The network's threshold of time stands in its place
        // (IEEE Std 802.11-2024, 10.3.5).
        let long = match ppdu.psdu {
            TxPsdu::Mpdu(psdu) => self.rts_threshold.exceeded_by(psdu),
            TxPsdu::Ampdu => false,
        };
        let rate = self.control_rate(ppdu.rate);
        let without_rts = if ht_protected || (self.bss.erp.use_protection() && non_dsss) {
            Protection::CtsToSelf { rate }
        } else {
            Protection::None
        };
        match (ppdu.receiver, self.bss.he_txop_rts_threshold) {
            (TxReceiver::Group, _) => Ahead::Settled(without_rts),
            (TxReceiver::Individual, _) if ht_protected => {
                Ahead::Settled(Protection::RtsCts { rate })
            }
            (TxReceiver::Individual, None) if long => Ahead::Settled(Protection::RtsCts { rate }),
            (TxReceiver::Individual, None) => Ahead::Settled(without_rts),
            (TxReceiver::Individual, Some(threshold)) => Ahead::ByTxop {
                threshold: threshold.span(),
                rate,
                shorter: without_rts,
            },
        }
    }

    /// Control-frame rate for one data rate.
    ///
    /// The fastest basic rate not faster than the data rate, or the slowest
    /// basic rate when all are faster, as in mac80211 `rate_control_*`. Under
    /// ERP protection only DSSS/HR rates are eligible so that non-ERP
    /// stations decode the NAV. A BSS whose basic set names no eligible rate
    /// falls back to the ERP mandatory set. DSSS/HR control frames use the
    /// short preamble only when the BSS allows it and does not require
    /// Barker long preambles; 1 Mb/s always uses the long preamble.
    fn control_rate(&self, data: PhyRate) -> LegacyRate {
        let dsss_only = self.bss.erp.use_protection();
        let eligible = |rate: &LegacyRate| !dsss_only || !rate.is_ofdm();
        let mut advertised = self.bss.basic_rates.rates().filter(eligible);
        let data_kbps = data.nominal_kbps();
        let rate = match advertised.next() {
            Some(first) => select_control_rate(first, advertised, data_kbps),
            None => select_control_rate(
                BasicRates::ERP_MANDATORY_HEAD,
                BasicRates::ERP_MANDATORY.rates().filter(eligible).skip(1),
                data_kbps,
            ),
        };
        let short = self.bss.short_preamble && !self.bss.erp.long_preamble_required();
        match (rate, short) {
            (LegacyRate::Dsss2M(_), true) => LegacyRate::Dsss2M(DsssPreamble::Short),
            (LegacyRate::Cck5M5(_), true) => LegacyRate::Cck5M5(DsssPreamble::Short),
            (LegacyRate::Cck11M(_), true) => LegacyRate::Cck11M(DsssPreamble::Short),
            (rate, _) => rate,
        }
    }
}

/// Select from a nonempty candidate sequence. A rate at or below the data
/// rate outranks every faster rate; within either class choose the fastest
/// admissible rate or the slowest rate above the data rate, respectively.
fn select_control_rate(
    first: LegacyRate,
    rest: impl Iterator<Item = LegacyRate>,
    data_kbps: u32,
) -> LegacyRate {
    rest.fold(first, |selected, candidate| {
        let selected_kbps = selected.kbps();
        let candidate_kbps = candidate.kbps();
        let prefer_candidate = match (candidate_kbps <= data_kbps, selected_kbps <= data_kbps) {
            (true, true) => candidate_kbps > selected_kbps,
            (false, false) => candidate_kbps < selected_kbps,
            (true, false) => true,
            (false, true) => false,
        };
        if prefer_candidate {
            candidate
        } else {
            selected
        }
    })
}

/// Whether an HT Protection mode protects one HT or HE PPDU of this width.
///
/// Nonmember and non-HT mixed modes protect every HT PPDU; 20-MHz mode
/// protects only 40-MHz PPDUs. HE PPDUs follow the HT rules, as in mt76x02
/// and rt2800, because non-HE stations cannot decode them either.
const fn ht_protects(mode: HtProtectionMode, bandwidth: PpduBandwidth) -> bool {
    match mode {
        HtProtectionMode::None => false,
        HtProtectionMode::TwentyMhz => matches!(bandwidth, PpduBandwidth::Mhz40),
        HtProtectionMode::Nonmember | HtProtectionMode::NonHtMixed => true,
    }
}

#[cfg(test)]
mod tests;
