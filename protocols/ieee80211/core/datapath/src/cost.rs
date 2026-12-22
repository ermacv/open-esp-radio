//! What one attempt of the network's data costs on the air, by the declared
//! model ([`TxEstimate`]), which the fair queues charge.
//!
//! The model: each transmission an attempt made costs its own PPDU at the
//! rate it went at, one SIFS and the response it solicits at the lowest
//! mandatory rate of its modulation class. AIFS, backoff and CCA waits are
//! not in it, nor a transmission that never reached the air: it is not a
//! measured medium occupancy or a frame's service time. A single's
//! transmissions go at the rates of its plan's stages in order, as many as
//! the outcome's [`Air`] counts; an aggregate's at its rate. Where a rate
//! cannot be timed, or the outcome does not say whether the air was
//! reached, the cost is unknown, never zero.

use oer_portable_time::Duration;
use oer_protocols_ieee80211_contracts_port::{
    AggregateEnd, AggregateOutcome, Air, PhyRate, PortRate, Protection, SingleEnd, SingleOutcome,
    TxEstimate, TxOutcome, TxResponse, TxStage,
};
use oer_protocols_ieee80211_wire::{extensions::wmm::TxopLimit, phy::LegacyRate};

/// SIFS at 2.4 GHz.
///
/// SOURCE: IEEE Std 802.11-2020 Table 15-5 (DSSS), Table 18-5 (ERP) and
/// Table 19-25 (HT, 2.4 GHz) give aSIFSTime 10 us; Table 27-54 keeps it for
/// HE at 2.4 GHz.
pub const SIFS_MICROS: u32 = 10;

/// An Ack, its FCS included.
///
/// SOURCE: IEEE Std 802.11-2020 9.3.1.4 (Frame Control, Duration, RA, FCS).
const ACK_OCTETS: u32 = 14;

/// An RTS, its FCS included.
///
/// SOURCE: IEEE Std 802.11-2020 9.3.1.2 (Frame Control, Duration, RA, TA,
/// FCS).
const RTS_OCTETS: u32 = 20;

/// A CTS, its FCS included.
///
/// SOURCE: IEEE Std 802.11-2020 9.3.1.3 (Frame Control, Duration, RA, FCS).
const CTS_OCTETS: u32 = 14;

/// A compressed BlockAck of a 64-frame window, its FCS included.
///
/// SOURCE: IEEE Std 802.11-2020 9.3.1.8.2 (Frame Control, Duration, RA, TA,
/// BA Control, Starting Sequence Control, an 8-octet bitmap, FCS).
const BLOCK_ACK_OCTETS: u32 = 32;

/// The response's SIFS and frame, at the lowest mandatory rate of the
/// eliciting PPDU's modulation class: 1 Mb/s DSSS long preamble after
/// DSSS/CCK, 6 Mb/s OFDM non-HT after OFDM, HT and HE. The access point's
/// real response rate is at least that, so the model errs long. `None`
/// for a rate the model cannot time.
///
/// SOURCE: IEEE Std 802.11-2020 10.6.6.5.2 (a control response goes at a
/// basic rate of the eliciting frame's modulation class), 15.4.3 and 17.4.3
/// (TXTIME).
pub fn response_micros(rate: PhyRate, response: TxResponse) -> Option<u32> {
    let octets = match response {
        TxResponse::None => return Some(0),
        TxResponse::Ack => ACK_OCTETS,
        TxResponse::BlockAck => BLOCK_ACK_OCTETS,
    };
    let basic = match rate {
        PhyRate::Legacy(rate) if !rate.is_ofdm() => LegacyRate::Dsss1M,
        PhyRate::Legacy(_) | PhyRate::Ht(_) | PhyRate::He(_) => LegacyRate::Ofdm6M,
    };
    PhyRate::Legacy(basic)
        .max_ppdu_duration(octets)
        .and_then(micros)?
        .checked_add(SIFS_MICROS)
}

/// The control exchange that `protection` puts ahead of a PPDU, each of its
/// frames with the SIFS after it: an RTS and its CTS, or a CTS to the sender
/// itself, at the protection's own rate. `None` for a rate the model cannot
/// time.
///
/// SOURCE: IEEE Std 802.11-2020 10.3.2.9 (RTS, SIFS, CTS, SIFS), 10.3.2.14
/// (CTS-to-self and a SIFS).
fn protection_micros(protection: Protection) -> Option<u32> {
    let frame = |rate, octets| {
        PhyRate::Legacy(rate)
            .max_ppdu_duration(octets)
            .and_then(micros)?
            .checked_add(SIFS_MICROS)
    };
    match protection {
        Protection::None => Some(0),
        Protection::RtsCts { rate } => {
            frame(rate, RTS_OCTETS)?.checked_add(frame(rate, CTS_OCTETS)?)
        }
        Protection::CtsToSelf { rate } => frame(rate, CTS_OCTETS),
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
        protection_micros(protection)
            .and_then(|protection| {
                protection.checked_add(response_micros(rate, TxResponse::BlockAck)?)
            })
            .and_then(|around| {
                limit
                    .span()
                    .checked_sub(Duration::from_micros(u64::from(around)))
            })
            .unwrap_or(Duration::ZERO)
    });
    match (txop, rate.max_txtime()) {
        (Some(txop), Some(longest)) => Some(txop.min(longest)),
        (txop, longest) => txop.or(longest),
    }
}

/// One transmission of `psdu_octets` at `rate` and its response.
pub fn transmission_micros(rate: PhyRate, psdu_octets: u32, response: TxResponse) -> Option<u32> {
    micros(rate.max_ppdu_duration(psdu_octets)?)?.checked_add(response_micros(rate, response)?)
}

/// The microseconds of `span`: the model's sums stay within a `u32`, as
/// [`PhyRate::max_ppdu_duration`] bounds its own; `None` past it.
fn micros(span: Duration) -> Option<u32> {
    u32::try_from(span.as_micros()).ok()
}

/// `micros` as an estimate: unknown when the model could not time it.
const fn estimate(micros: Option<u32>) -> TxEstimate {
    match micros {
        Some(micros) => TxEstimate::Estimated(Duration::from_micros(micros as u64)),
        None => TxEstimate::Unknown,
    }
}

/// What a single's publication of `psdu_octets` cost, by its `stage` and
/// its outcome: its transmissions at the stage's rate, each with the
/// response the stage solicits.
pub fn single_cost<K, A, D>(
    stage: &TxStage<PortRate<'_, K>>,
    psdu_octets: u32,
    outcome: &SingleOutcome<A, D>,
) -> TxEstimate {
    let air = match outcome {
        TxOutcome::Ended(
            SingleEnd::Delivered { air, .. }
            | SingleEnd::AckTimeout(air)
            | SingleEnd::CtsTimeout(Some(air))
            | SingleEnd::ContentionLimit(Some(air))
            | SingleEnd::AirDenied { air: Some(air), .. },
        ) => *air,
        TxOutcome::Ended(
            SingleEnd::CtsTimeout(None)
            | SingleEnd::ContentionLimit(None)
            | SingleEnd::AirDenied { air: None, .. },
        )
        | TxOutcome::Expired { .. }
        | TxOutcome::Withdrawn(_) => return TxEstimate::NONE,
        TxOutcome::Indeterminate(_) => return TxEstimate::Unknown,
    };
    core::iter::repeat_n(stage.rate.get(), usize::from(air.transmissions.get())).fold(
        TxEstimate::NONE,
        |cost, rate| {
            cost.add(estimate(transmission_micros(
                rate,
                psdu_octets,
                stage.response,
            )))
        },
    )
}

/// What an aggregate's attempt of `psdu_octets` cost, by its outcome: its
/// transmissions at its rate, each with its BlockAck.
pub fn aggregate_cost<B, D>(psdu_octets: u32, outcome: &AggregateOutcome<B, D>) -> TxEstimate {
    let air: Air = match outcome {
        TxOutcome::Ended(
            AggregateEnd::Delivered { air, .. }
            | AggregateEnd::AckTimeout(air)
            | AggregateEnd::CtsTimeout(Some(air))
            | AggregateEnd::ContentionLimit(Some(air))
            | AggregateEnd::AirDenied { air: Some(air), .. },
        ) => *air,
        TxOutcome::Ended(
            AggregateEnd::CtsTimeout(None)
            | AggregateEnd::ContentionLimit(None)
            | AggregateEnd::AirDenied { air: None, .. },
        )
        | TxOutcome::Expired { .. }
        | TxOutcome::Withdrawn(_) => return TxEstimate::NONE,
        TxOutcome::Indeterminate(_) => return TxEstimate::Unknown,
    };
    let once = transmission_micros(air.rate, psdu_octets, TxResponse::BlockAck);
    estimate(once.and_then(|micros| micros.checked_mul(u32::from(air.transmissions.get()))))
}

#[cfg(test)]
mod tests;
