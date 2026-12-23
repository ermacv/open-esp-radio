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
    AggregateEnd, AggregateOutcome, Air, PhyRate, Protection, SingleEnd, SingleOutcome, SinglePpdu,
    TxEstimate, TxOutcome, TxResponse,
};
use oer_protocols_ieee80211_wire::{extensions::wmm::TxopLimit, phy::LegacyRate};

/// SIFS at 2.4 GHz.
///
/// SOURCE: IEEE Std 802.11-2020 Table 15-5 (DSSS), Table 18-5 (ERP) and
/// Table 19-25 (HT, 2.4 GHz) give aSIFSTime 10 us; Table 27-54 keeps it for
/// HE at 2.4 GHz.
pub const SIFS: Duration = Duration::from_micros(10);

/// A PSDU's octets, its MPDUs' FCS included.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PsduOctets(pub u32);

/// An Ack, its FCS included.
///
/// SOURCE: IEEE Std 802.11-2020 9.3.1.4 (Frame Control, Duration, RA, FCS).
const ACK: PsduOctets = PsduOctets(14);

/// An RTS, its FCS included.
///
/// SOURCE: IEEE Std 802.11-2020 9.3.1.2 (Frame Control, Duration, RA, TA,
/// FCS).
const RTS: PsduOctets = PsduOctets(20);

/// A CTS, its FCS included.
///
/// SOURCE: IEEE Std 802.11-2020 9.3.1.3 (Frame Control, Duration, RA, FCS).
const CTS: PsduOctets = PsduOctets(14);

/// A compressed BlockAck of a 64-frame window, its FCS included.
///
/// SOURCE: IEEE Std 802.11-2020 9.3.1.8.2 (Frame Control, Duration, RA, TA,
/// BA Control, Starting Sequence Control, an 8-octet bitmap, FCS).
const BLOCK_ACK: PsduOctets = PsduOctets(32);

/// The response's SIFS and frame, at the lowest mandatory rate of the
/// eliciting PPDU's modulation class: 1 Mb/s DSSS long preamble after
/// DSSS/CCK, 6 Mb/s OFDM non-HT after OFDM, HT and HE. The access point's
/// real response rate is at least that, so the model errs long. `None`
/// for a rate the model cannot time.
///
/// SOURCE: IEEE Std 802.11-2020 10.6.6.5.2 (a control response goes at a
/// basic rate of the eliciting frame's modulation class), 15.4.3 and 17.4.3
/// (TXTIME).
pub fn response_air(rate: PhyRate, response: TxResponse) -> Option<Duration> {
    let psdu = match response {
        TxResponse::None => return Some(Duration::ZERO),
        TxResponse::Ack => ACK,
        TxResponse::BlockAck => BLOCK_ACK,
    };
    let basic = match rate {
        PhyRate::Legacy(rate) if !rate.is_ofdm() => LegacyRate::Dsss1M,
        PhyRate::Legacy(_) | PhyRate::Ht(_) | PhyRate::He(_) => LegacyRate::Ofdm6M,
    };
    ppdu_air(PhyRate::Legacy(basic), psdu)?.checked_add(SIFS)
}

/// The PPDU that carries `psdu` at `rate`, the wire's own bound of it.
fn ppdu_air(rate: PhyRate, psdu: PsduOctets) -> Option<Duration> {
    rate.max_ppdu_duration(psdu.0)
}

/// The control exchange that `protection` puts ahead of a PPDU, each of its
/// frames with the SIFS after it: an RTS and its CTS, or a CTS to the sender
/// itself, at the protection's own rate. `None` for a rate the model cannot
/// time.
///
/// SOURCE: IEEE Std 802.11-2020 10.3.2.9 (RTS, SIFS, CTS, SIFS), 10.3.2.14
/// (CTS-to-self and a SIFS).
fn protection_air(protection: Protection) -> Option<Duration> {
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
/// SOURCE: IEEE Std 802.11-2020 10.23.2.9 (the TXOP limit covers the
/// frame exchange sequence; a limit of 0 is one MSDU, A-MSDU or A-MPDU with
/// its control exchange).
pub(crate) fn aggregate_air(
    rate: PhyRate,
    protection: Protection,
    limit: TxopLimit,
) -> Option<Duration> {
    let txop = (limit != TxopLimit::ONE_FRAME).then(|| {
        // What the model cannot time, or what the exchange alone fills,
        // leaves no time for the PPDU.
        protection_air(protection)
            .and_then(|protection| {
                protection.checked_add(response_air(rate, TxResponse::BlockAck)?)
            })
            .and_then(|around| limit.span().checked_sub(around))
            .unwrap_or(Duration::ZERO)
    });
    match (txop, rate.max_txtime()) {
        (Some(txop), Some(longest)) => Some(txop.min(longest)),
        (txop, longest) => txop.or(longest),
    }
}

/// One transmission of `psdu` at `rate` and its response.
pub fn transmission_air(rate: PhyRate, psdu: PsduOctets, response: TxResponse) -> Option<Duration> {
    ppdu_air(rate, psdu)?.checked_add(response_air(rate, response)?)
}

/// `air` as an estimate: unknown when the model could not time it.
const fn estimate(air: Option<Duration>) -> TxEstimate {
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

/// The transmissions of `air`, none without it, of `psdu` at `rate`, each behind `protection` and with its
/// `response`.
fn transmissions(
    air: Option<Air>,
    (rate, protection): (PhyRate, Protection),
    psdu: PsduOctets,
    response: TxResponse,
) -> TxEstimate {
    let Some(air) = air else {
        return TxEstimate::NONE;
    };
    let once = protection_air(protection)
        .and_then(|ahead| ahead.checked_add(transmission_air(rate, psdu, response)?));
    estimate(once.and_then(|once| once.checked_mul(u64::from(air.transmissions.get()))))
}

/// What a single's publication of `psdu` cost, by its `stage` and
/// its outcome: its transmissions at the stage's rate, each with the
/// response the stage solicits.
pub fn single_cost<K, A, D>(
    stage: &SinglePpdu<'_, K>,
    psdu: PsduOctets,
    outcome: &SingleOutcome<A, D>,
) -> TxEstimate {
    let went = |air| {
        let sent = (stage.rate.get(), stage.protection);
        transmissions(air, sent, psdu, stage.response)
    };
    match outcome {
        TxOutcome::Ended(SingleEnd::Delivered { air, .. } | SingleEnd::AckTimeout(air)) => {
            went(Some(*air))
        }
        TxOutcome::Ended(SingleEnd::ContentionLimit(air) | SingleEnd::AirDenied { air, .. }) => {
            went(*air)
        }
        TxOutcome::Ended(SingleEnd::CtsTimeout(air)) => {
            went(*air).add(unanswered(stage.protection))
        }
        TxOutcome::Expired { .. } | TxOutcome::Withdrawn(_) => TxEstimate::NONE,
        TxOutcome::Indeterminate(_) => TxEstimate::Unknown,
    }
}

/// What an aggregate's attempt of `psdu` behind `protection` cost, by its outcome: its
/// transmissions at its rate, each with its BlockAck.
pub fn aggregate_cost<B, D>(
    protection: Protection,
    psdu: PsduOctets,
    outcome: &AggregateOutcome<B, D>,
) -> TxEstimate {
    let went = |air: Option<Air>| {
        air.map_or(TxEstimate::NONE, |air| {
            transmissions(
                Some(air),
                (air.rate, protection),
                psdu,
                TxResponse::BlockAck,
            )
        })
    };
    match outcome {
        TxOutcome::Ended(AggregateEnd::Delivered { air, .. } | AggregateEnd::AckTimeout(air)) => {
            went(Some(*air))
        }
        TxOutcome::Ended(
            AggregateEnd::ContentionLimit(air) | AggregateEnd::AirDenied { air, .. },
        ) => went(*air),
        TxOutcome::Ended(AggregateEnd::CtsTimeout(air)) => went(*air).add(unanswered(protection)),
        TxOutcome::Expired { .. } | TxOutcome::Withdrawn(_) => TxEstimate::NONE,
        TxOutcome::Indeterminate(_) => TxEstimate::Unknown,
    }
}

#[cfg(test)]
mod tests;
