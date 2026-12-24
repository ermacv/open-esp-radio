//! The cost model's figures, by hand from the standard's TXTIME.

use super::*;
use crate::model::installed;
use core::num::NonZeroU16;
use oer_protocols_ieee80211_contracts_lower_mac::{
    IndeterminateCause, PortRates, Protection, SingleResponse, TxResponse, TxStage,
};
use oer_protocols_ieee80211_wire::he::BssColor;

/// TXTIME by hand, IEEE Std 802.11-2020 15.4.3 and 17.4.3: DSSS long
/// preamble 192 us and 8 us an octet at 1 Mb/s; 6 Mb/s OFDM 20 us preamble,
/// 4 us symbols of 24 bits after 16 SERVICE and 6 tail bits, 6 us signal
/// extension at 2.4 GHz.
const ACK_AT_1M: u64 = 192 + 14 * 8;
const ACK_AT_6M: u64 = 20 + 4 * (16 + 14 * 8 + 6_u64).div_ceil(24) + 6;
const BLOCK_ACK_AT_6M: u64 = 20 + 4 * (16 + 32 * 8 + 6_u64).div_ceil(24) + 6;

/// A 30-octet MPDU and its FCS.
const PSDU: PsduOctets = PsduOctets::new(30 + 4);

/// The PPDU of [`PSDU`] at an OFDM rate of `bits_per_symbol`.
const fn ppdu(bits_per_symbol: u64) -> u64 {
    20 + 4 * (16 + 8 * PSDU.get() as u64 + 6).div_ceil(bits_per_symbol) + 6
}

const fn air(transmissions: u16, rate: PhyRate) -> Air {
    Air {
        transmissions: match NonZeroU16::new(transmissions) {
            Some(count) => count,
            None => panic!("a transmission"),
        },
        rate,
    }
}

const fn legacy(rate: LegacyRate) -> PhyRate {
    PhyRate::Legacy(rate)
}

#[test]
fn a_response_is_its_sifs_and_its_frame_at_the_declared_rate() {
    let dsss = legacy(LegacyRate::Cck11M(
        oer_protocols_ieee80211_wire::phy::DsssPreamble::Long,
    ));
    let ofdm = legacy(LegacyRate::Ofdm54M);
    let micros = |rate, response| response_air(rate, response).map(Duration::as_micros);
    assert_eq!(micros(dsss, TxResponse::Ack), Some(10 + ACK_AT_1M));
    assert_eq!(micros(ofdm, TxResponse::Ack), Some(10 + ACK_AT_6M));
    assert_eq!(
        micros(ofdm, TxResponse::BlockAck),
        Some(10 + BLOCK_ACK_AT_6M)
    );
    assert_eq!(micros(ofdm, TxResponse::None), Some(0));
}

#[test]
fn a_publication_costs_its_own_ppdu_and_response_only() {
    installed(|model| {
        let rate = model.port.rate(legacy(LegacyRate::Ofdm24M)).unwrap();
        let plan = TxStage {
            rate: rate.in_bss(BssColor::ZERO),
            protection: Protection::None,
            response: TxResponse::Ack,
        };
        let outcome: SingleOutcome<(), ()> = TxOutcome::Ended(SingleEnd::Delivered {
            air: air(1, rate.get()),
            response: SingleResponse::Ack(()),
        });
        // 24 Mb/s: 96 bits a symbol; 16 + 8000 + 6 bits take 84 symbols.
        let ppdu = 20 + 4 * 84 + 6;
        assert_eq!(
            single_cost(&plan, PsduOctets::new(1_000), &outcome),
            TxEstimate::Estimated(Duration::from_micros(ppdu + 10 + ACK_AT_6M))
        );
    });
}

#[test]
fn a_publication_the_model_cannot_time_is_unknown() {
    installed(|model| {
        // At 1 Mb/s a PSDU of `u32::MAX` octets leaves a `u32` of
        // microseconds.
        let slow = model.port.rate(legacy(LegacyRate::Dsss1M)).unwrap();
        let plan = TxStage {
            rate: slow.in_bss(BssColor::ZERO),
            protection: Protection::None,
            response: TxResponse::Ack,
        };
        let outcome: SingleOutcome<(), ()> =
            TxOutcome::Ended(SingleEnd::AckTimeout(air(1, slow.get())));
        assert_eq!(
            single_cost(&plan, PsduOctets::new(u32::MAX), &outcome),
            TxEstimate::Unknown
        );
        let aggregate: AggregateOutcome<(), ()> =
            TxOutcome::Ended(AggregateEnd::AckTimeout(air(1, slow.get())));
        assert_eq!(
            aggregate_cost(Protection::None, PsduOctets::new(u32::MAX), &aggregate),
            TxEstimate::Unknown
        );
    });
}

/// A publication's cost is the transmissions its end reports at its
/// stage's rate: one PPDU, SIFS and Ack.
#[test]
fn a_publication_that_never_reached_the_air_adds_no_cost_and_keeps_the_earlier() {
    installed(|model| {
        let rate = model.port.rate(legacy(LegacyRate::Ofdm24M)).unwrap();
        let plan = TxStage {
            rate: rate.in_bss(BssColor::ZERO),
            protection: Protection::None,
            response: TxResponse::Ack,
        };
        let outcome: SingleOutcome<(), ()> =
            TxOutcome::Ended(SingleEnd::ContentionLimit(Some(air(1, rate.get()))));
        assert_eq!(
            single_cost(&plan, PSDU, &outcome),
            TxEstimate::Estimated(Duration::from_micros(ppdu(96) + 10 + ACK_AT_6M))
        );
    });
}

/// A transmission costs the exchange ahead of it too, and one that drew no CTS costs that
/// exchange alone, once: an RTS and the time of its CTS, each with its SIFS. A plan without
/// an RTS waits for no CTS: what that would cost is unknown, and never nothing.
#[test]
fn an_exchange_that_draws_no_cts_is_charged() {
    // At 6 Mb/s, 24 bits a symbol: an RTS of 20 octets and a CTS of 14.
    const RTS_AT_6M: u64 = 20 + 4 * (16 + 20 * 8 + 6_u64).div_ceil(24) + 6;
    const EXCHANGE: u64 = RTS_AT_6M + 10 + ACK_AT_6M + 10;
    installed(|model| {
        let rate = model.port.rate(legacy(LegacyRate::Ofdm24M)).unwrap();
        let plan = |protection| TxStage {
            rate: rate.in_bss(BssColor::ZERO),
            protection,
            response: TxResponse::Ack,
        };
        let rts = Protection::RtsCts {
            rate: LegacyRate::Ofdm6M,
        };
        let single = |protection, end| {
            let outcome: SingleOutcome<(), ()> = TxOutcome::Ended(end);
            single_cost(&plan(protection), PSDU, &outcome)
        };
        let micros = |micros| TxEstimate::Estimated(Duration::from_micros(micros));
        let once = Some(air(1, rate.get()));
        let sent = EXCHANGE + ppdu(96) + 10 + ACK_AT_6M;
        assert_eq!(single(rts, SingleEnd::CtsTimeout(None)), micros(EXCHANGE));
        assert_eq!(
            single(rts, SingleEnd::CtsTimeout(once)),
            micros(sent + EXCHANGE)
        );
        assert_eq!(
            single(rts, SingleEnd::AckTimeout(air(1, rate.get()))),
            micros(sent)
        );
        assert_eq!(
            single(Protection::None, SingleEnd::CtsTimeout(None)),
            TxEstimate::Unknown
        );
        let aggregate: AggregateOutcome<(), ()> = TxOutcome::Ended(AggregateEnd::CtsTimeout(None));
        assert_eq!(aggregate_cost(rts, PSDU, &aggregate), micros(EXCHANGE));
    });
}

/// An A-MPDU's PPDU has what its TXOP limit leaves of the exchange around
/// it: its BlockAck a SIFS after it, and ahead of it an RTS and its CTS, or
/// a CTS to the sender itself, each a SIFS before the next. The rate's own
/// longest PPDU bounds it where it is shorter, a limit of zero bounds
/// nothing, and a limit the exchange fills leaves no time.
#[test]
fn an_aggregate_has_what_its_txop_leaves_of_the_exchange_around_it() {
    use oer_protocols_ieee80211_wire::phy::{Dcm, FecCoding, HeGiLtf, HeMcs};
    use oer_protocols_ieee80211_wire::phy::{HeRate, HtGuardInterval, HtMcs, HtRate};
    use oer_protocols_ieee80211_wire::phy::{PpduBandwidth, SpatialStreams};
    let ht = PhyRate::Ht(
        HtRate::new(
            HtMcs::new(7).unwrap(),
            PpduBandwidth::Mhz20,
            HtGuardInterval::Normal,
        )
        .unwrap(),
    );
    let he = PhyRate::He(
        HeRate::new(
            HeMcs::new(9).unwrap(),
            SpatialStreams::ONE,
            PpduBandwidth::Mhz20,
            HeGiLtf::Ltf2xGi800Ns,
            FecCoding::Bcc,
            Dcm::NotUsed,
        )
        .unwrap(),
    );
    let air = |rate, protection, units| {
        aggregate_air(rate, protection, TxopLimit::new(units)).map(Duration::as_micros)
    };
    let block_ack = 10 + BLOCK_ACK_AT_6M;
    let rts = 20 + 4 * (16 + 20 * 8 + 6_u64).div_ceil(24) + 6 + 10;
    let cts = ACK_AT_6M + 10;
    let rate = LegacyRate::Ofdm6M;
    for rated in [ht, he] {
        assert_eq!(air(rated, Protection::None, 47), Some(1_504 - block_ack));
        assert_eq!(
            air(rated, Protection::RtsCts { rate }, 47),
            Some(1_504 - block_ack - rts - cts)
        );
        assert_eq!(
            air(rated, Protection::CtsToSelf { rate }, 47),
            Some(1_504 - block_ack - cts)
        );
        assert_eq!(air(rated, Protection::None, 1), Some(0));
    }
    // Without a limit, or under one longer than any PPDU, the rate's own
    // longest PPDU is the bound.
    for rated in [ht, he] {
        assert_eq!(air(rated, Protection::None, 0), Some(5_484));
        assert_eq!(air(rated, Protection::None, u16::MAX), Some(5_484));
    }
    assert_eq!(air(legacy(LegacyRate::Ofdm54M), Protection::None, 0), None);
}

/// An attempt whose end is not known may have reached the air: its cost is
/// unknown, never zero; one withdrawn before the air costs nothing.
#[test]
fn an_aborted_publication_makes_its_attempt_s_cost_unknown() {
    installed(|model| {
        let rate = model.port.rate(legacy(LegacyRate::Ofdm24M)).unwrap();
        let plan = TxStage {
            rate: rate.in_bss(BssColor::ZERO),
            protection: Protection::None,
            response: TxResponse::Ack,
        };
        let aborted: SingleOutcome<(), ()> =
            TxOutcome::Indeterminate(IndeterminateCause::HardwareTimeout);
        assert_eq!(single_cost(&plan, PSDU, &aborted), TxEstimate::Unknown);
        let aggregate: AggregateOutcome<(), ()> =
            TxOutcome::Indeterminate(IndeterminateCause::HardwareTimeout);
        assert_eq!(
            aggregate_cost(Protection::None, PSDU, &aggregate),
            TxEstimate::Unknown
        );
        let withdrawn: SingleOutcome<(), ()> = TxOutcome::Withdrawn(
            oer_protocols_ieee80211_contracts_lower_mac::WithdrawCause::Disabled,
        );
        assert_eq!(single_cost(&plan, PSDU, &withdrawn), TxEstimate::NONE);
    });
}

/// An aggregate's transmissions each cost its PPDU at the aggregate's rate,
/// a SIFS and a BlockAck.
#[test]
fn an_aggregate_costs_each_transmission_with_its_block_ack() {
    let rate = legacy(LegacyRate::Ofdm24M);
    let outcome: AggregateOutcome<(), ()> =
        TxOutcome::Ended(AggregateEnd::AckTimeout(air(2, rate)));
    assert_eq!(
        aggregate_cost(Protection::None, PSDU, &outcome),
        TxEstimate::Estimated(Duration::from_micros(2 * (ppdu(96) + 10 + BLOCK_ACK_AT_6M)))
    );
}
