//! What one attempt of the network's data costs on the air, by the declared
//! model ([`TxEstimate`]), which the fair queues charge.
//!
//! The model: each transmission an attempt made costs the control exchange that
//! protects it, its own PPDU at the
//! rate it went at, one SIFS and the response it solicits at the lowest
//! mandatory rate of its modulation class. An exchange that drew no CTS costs the
//! same without what it was to protect: its RTS went, and the medium was held for the
//! answer. So a peer that is gone is charged for every attempt. AIFS, backoff and CCA waits are
//! not in it, nor a transmission that never reached the air: it is not a
//! measured medium occupancy or a frame's service time. A single's
//! transmissions go at the rates of its plan's stages in order, as many as
//! the outcome's [`Air`] counts; an aggregate's at its rate. Where a rate
//! cannot be timed, or the outcome does not say whether the air was
//! reached, the cost is unknown, never zero.

use oer_portable_time_values::Duration;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AggregateEnd, AggregateOutcome, AggregateWent, PhyRate, Protection, SingleEnd, SingleOutcome,
    SingleWent, TxEstimate, TxOutcome, TxResponse,
};
use oer_protocols_ieee80211_core_upper_mac::protection::Txop;
use oer_protocols_ieee80211_wire::{
    ampdu::PsduOctets, extensions::wmm::TxopLimit, phy::LegacyRate,
};

/// SIFS at 2.4 GHz.
///
/// SOURCE: IEEE Std 802.11-2024 Table 15-5 (DSSS), Table 18-5 (ERP) and
/// Table 19-25 (HT, 2.4 GHz) give aSIFSTime 10 us; Table 27-61 keeps it for
/// HE at 2.4 GHz.
pub const SIFS: Duration = Duration::from_micros(10);

/// An Ack, its FCS included.
///
/// SOURCE: IEEE Std 802.11-2024 9.3.1.4 (Frame Control, Duration, RA, FCS).
const ACK: PsduOctets = PsduOctets::new(14);

/// An RTS, its FCS included.
///
/// SOURCE: IEEE Std 802.11-2024 9.3.1.2 (Frame Control, Duration, RA, TA,
/// FCS).
const RTS: PsduOctets = PsduOctets::new(20);

/// A CTS, its FCS included.
///
/// SOURCE: IEEE Std 802.11-2024 9.3.1.3 (Frame Control, Duration, RA, FCS).
const CTS: PsduOctets = PsduOctets::new(14);

/// A compressed BlockAck of a 64-frame window, its FCS included.
///
/// SOURCE: IEEE Std 802.11-2024 9.3.1.8.2 (Frame Control, Duration, RA, TA,
/// BA Control, Starting Sequence Control, an 8-octet bitmap, FCS).
const BLOCK_ACK: PsduOctets = PsduOctets::new(32);

/// A SIFS and the frame `$psdu` behind it at `$rate`, counted at the build.
macro_rules! response {
    ($rate:expr, $psdu:expr) => {
        const {
            match PhyRate::Legacy($rate).max_ppdu_duration($psdu) {
                Some(air) => air.saturating_add(SIFS),
                None => panic!("a response's time is counted"),
            }
        }
    };
}

/// The response's SIFS and frame, at the lowest mandatory rate of the
/// eliciting PPDU's modulation class: 1 Mb/s DSSS long preamble after
/// DSSS/CCK, 6 Mb/s OFDM non-HT after OFDM, HT and HE. The access point's
/// real response rate is at least that, so the model errs long.
///
/// SOURCE: IEEE Std 802.11-2024 10.6.6.5.2 (a control response goes at a
/// basic rate of the eliciting frame's modulation class), 15.4.3 and 17.4.3
/// (TXTIME).
#[optimize(speed)] pub const fn response_air(rate: PhyRate, solicited: TxResponse) -> Duration {
    const DSSS: LegacyRate = LegacyRate::Dsss1M;
    const OFDM: LegacyRate = LegacyRate::Ofdm6M;
    match (rate, solicited) {
        (_, TxResponse::None) => Duration::ZERO,
        (PhyRate::Legacy(rate), TxResponse::Ack) if !rate.is_ofdm() => response!(DSSS, ACK),
        (PhyRate::Legacy(rate), TxResponse::BlockAck) if !rate.is_ofdm() => {
            response!(DSSS, BLOCK_ACK)
        }
        (_, TxResponse::Ack) => response!(OFDM, ACK),
        (_, TxResponse::BlockAck) => response!(OFDM, BLOCK_ACK),
    }
}

/// The longest PSDU at `rate` whose exchange, the PPDU, a SIFS and what `solicited` names at
/// `answered`, ends before `threshold`: the TXOP without what goes ahead of it. `None` where no
/// PSDU's does.
pub fn longest_below(
    rate: PhyRate,
    (solicited, answered): (TxResponse, LegacyRate),
    threshold: Duration,
) -> Option<PsduOctets> {
    const STEP: Duration = Duration::from_micros(1);
    let answer = match solicited {
        TxResponse::None => Duration::ZERO,
        TxResponse::Ack => answer_air(answered, ACK)?,
        TxResponse::BlockAck => answer_air(answered, BLOCK_ACK)?,
    };
    let left = threshold.checked_sub(answer)?.checked_sub(STEP)?;
    rate.max_psdu_within(left)
}

/// A SIFS and `psdu` behind it at `rate`.
fn answer_air(rate: LegacyRate, psdu: PsduOctets) -> Option<Duration> {
    ppdu_air(PhyRate::Legacy(rate), psdu)?.checked_add(SIFS)
}

/// How the exchange of a PPDU of `psdu` lasts against `threshold`: by its length, against
/// [`longest_below`]. Where no PSDU's ends sooner, the shortest reaches it.
pub(crate) fn txop(
    rate: PhyRate,
    psdu: PsduOctets,
    answer: (TxResponse, LegacyRate),
    threshold: Duration,
) -> Txop {
    match longest_below(rate, answer, threshold) {
        Some(longest) if psdu <= longest => Txop::Shorter,
        Some(_) | None => Txop::Reaches,
    }
}

/// The PPDU that carries `psdu` at `rate`, the wire's own bound of it.
#[optimize(speed)] fn ppdu_air(rate: PhyRate, psdu: PsduOctets) -> Option<Duration> {
    rate.max_ppdu_duration(psdu)
}

/// The control exchange that `protection` puts ahead of a PPDU, each of its
/// frames with the SIFS after it: an RTS and its CTS, or a CTS to the sender
/// itself, at the protection's own rate. `None` for a rate the model cannot
/// time.
///
/// SOURCE: IEEE Std 802.11-2024 10.3.2.9 (RTS, SIFS, CTS, SIFS), 10.3.2.15
/// (CTS-to-self and a SIFS).
#[optimize(speed)] fn protection_air(protection: Protection) -> Option<Duration> {
    let frame = |rate, psdu| ppdu_air(PhyRate::Legacy(rate), psdu)?.checked_add(SIFS);
    match protection {
        Protection::None => Some(Duration::ZERO),
        Protection::RtsCts { rate } => frame(rate, RTS)?.checked_add(frame(rate, CTS)?),
        Protection::CtsToSelf { rate } => frame(rate, CTS),
    }
}

/// The longest an A-MPDU's PPDU at `rate` lasts in one TXOP of `limit`: the
/// TXOP holds the exchange of `protection`, the PPDU, and its BlockAck a
/// SIFS after it. The rate's own longest PPDU bounds it too
/// ([`PhyRate::max_txtime`]). A limit of zero is no bound of time: the TXOP
/// holds one A-MPDU of any length. `None` where nothing bounds the time.
///
/// SOURCE: IEEE Std 802.11-2024 10.23.2.9 (the TXOP limit covers the
/// frame exchange sequence; a limit of 0 is one MSDU, A-MSDU or A-MPDU with
/// its control exchange).
///
/// The exchange lasts no longer than `within` either, where something other than the TXOP ends it.
#[optimize(speed)] pub(crate) fn aggregate_air(
    rate: PhyRate,
    protection: Protection,
    limit: TxopLimit,
    within: Option<Duration>,
) -> Option<Duration> {
    let txop = (limit != TxopLimit::ONE_FRAME).then(|| limit.span());
    let txop = [txop, within].into_iter().flatten().min().map(|longest| {
        // What the model cannot time, or what the exchange alone fills,
        // leaves no time for the PPDU.
        protection_air(protection)
            .and_then(|protection| protection.checked_add(response_air(rate, TxResponse::BlockAck)))
            .and_then(|around| longest.checked_sub(around))
            .unwrap_or(Duration::ZERO)
    });
    match (txop, rate.max_txtime()) {
        (Some(txop), Some(longest)) => Some(txop.min(longest)),
        (txop, longest) => txop.or(longest),
    }
}

/// One transmission of `psdu` at `rate` and its response.
#[optimize(speed)] pub fn transmission_air(rate: PhyRate, psdu: PsduOctets, response: TxResponse) -> Option<Duration> {
    ppdu_air(rate, psdu)?.checked_add(response_air(rate, response))
}

/// `air` as an estimate: unknown when the model could not time it.
#[optimize(speed)] const fn estimate(air: Option<Duration>) -> TxEstimate {
    match air {
        Some(air) => TxEstimate::Estimated(air),
        None => TxEstimate::Unknown,
    }
}

/// The exchange that drew no CTS, once: what `protection` puts ahead of the PPDU. A plan
/// without an RTS waits for no CTS, so what such an end cost is not known.
fn unanswered(protection: Protection) -> TxEstimate {
    match protection {
        Protection::RtsCts { .. } => estimate(protection_air(protection)),
        Protection::None | Protection::CtsToSelf { .. } => TxEstimate::Unknown,
    }
}

/// One transmission of `psdu` at `rate` behind `protection`, with its `response`.
#[optimize(speed)] pub(crate) fn transmission(
    went: (PhyRate, Protection),
    psdu: PsduOctets,
    response: TxResponse,
) -> TxEstimate {
    estimate(exchange(went, psdu, response))
}

/// The time of the same; none of one that the model cannot time.
#[optimize(speed)] pub(crate) fn exchange(
    (rate, protection): (PhyRate, Protection),
    psdu: PsduOctets,
    response: TxResponse,
) -> Option<Duration> {
    protection_air(protection)?.checked_add(transmission_air(rate, psdu, response)?)
}

/// The longest exchange of `psdu` that goes alone, whatever its rate and what goes ahead of it: at the
/// slowest rate there is, behind an RTS at the same.
pub(crate) fn longest_alone(psdu: PsduOctets) -> Option<Duration> {
    const SLOWEST: LegacyRate = LegacyRate::Dsss1M;
    protection_air(Protection::RtsCts { rate: SLOWEST })?.checked_add(transmission_air(
        PhyRate::Legacy(SLOWEST),
        psdu,
        TxResponse::BlockAck,
    )?)
}

/// What a single of `psdu` cost, by the `stage` it went at and
/// its outcome: its transmission at the stage's rate, with the
/// response the stage solicits.
#[optimize(speed)] pub fn single_cost<A, D>(
    stage: &SingleWent,
    psdu: PsduOctets,
    outcome: &SingleOutcome<A, D>,
) -> TxEstimate {
    match outcome {
        TxOutcome::Ended(SingleEnd::Delivered(_) | SingleEnd::AckTimeout) => {
            let single = stage.single;
            transmission((single.rate(), stage.protection), psdu, single.response())
        }
        TxOutcome::Ended(SingleEnd::CtsTimeout) => unanswered(stage.protection),
        TxOutcome::Ended(SingleEnd::ContentionLimit | SingleEnd::AirDenied(_))
        | TxOutcome::Withdrawn => TxEstimate::NONE,
        TxOutcome::Indeterminate(_) => TxEstimate::Unknown,
    }
}

/// What an aggregate of `psdu` cost, as it `went` and by its outcome: its
/// transmission at its rate, with its BlockAck.
#[optimize(speed)] pub fn aggregate_cost<B, D>(
    went: &AggregateWent,
    psdu: PsduOctets,
    outcome: &AggregateOutcome<B, D>,
) -> TxEstimate {
    match outcome {
        TxOutcome::Ended(AggregateEnd::Delivered { .. } | AggregateEnd::AckTimeout) => {
            transmission((went.rate, went.protection), psdu, TxResponse::BlockAck)
        }
        TxOutcome::Ended(AggregateEnd::CtsTimeout) => unanswered(went.protection),
        TxOutcome::Ended(AggregateEnd::ContentionLimit | AggregateEnd::AirDenied(_))
        | TxOutcome::Withdrawn => TxEstimate::NONE,
        TxOutcome::Indeterminate(_) => TxEstimate::Unknown,
    }
}

#[cfg(test)]
mod tests;
