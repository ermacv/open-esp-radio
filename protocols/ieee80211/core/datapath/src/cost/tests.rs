//! The cost model's figures, by hand from the standard's TXTIME.

use super::*;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AggregateWent, IndeterminateCause, Protection, SingleResponse, SingleWent, TxResponse,
};
use oer_protocols_ieee80211_wire::ampdu::SubframeDistance;
use oer_protocols_ieee80211_wire::phy::{
    Dcm, FecCoding, HeGiLtf, HeMcs, HeRate, PpduBandwidth, SpatialStreams,
};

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

/// An aggregate as it went at `rate` behind `protection`.
const fn aggregate(rate: PhyRate, protection: Protection) -> AggregateWent {
    AggregateWent {
        rate,
        minimum: SubframeDistance::ZERO,
        protection,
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
    let micros = |rate, response| response_air(rate, response).as_micros();
    assert_eq!(micros(dsss, TxResponse::Ack), 10 + ACK_AT_1M);
    assert_eq!(micros(ofdm, TxResponse::Ack), 10 + ACK_AT_6M);
    assert_eq!(micros(ofdm, TxResponse::BlockAck), 10 + BLOCK_ACK_AT_6M);
    assert_eq!(micros(ofdm, TxResponse::None), 0);
}

#[test]
fn a_publication_costs_its_own_ppdu_and_response_only() {
    let rate = legacy(LegacyRate::Ofdm24M);
    let plan = SingleWent {
        rate,
        protection: Protection::None,
        response: TxResponse::Ack,
    };
    let outcome: SingleOutcome<(), ()> =
        TxOutcome::Ended(SingleEnd::Delivered(SingleResponse::Ack(())));
    // 24 Mb/s: 96 bits a symbol; 16 + 8000 + 6 bits take 84 symbols.
    let ppdu = 20 + 4 * 84 + 6;
    assert_eq!(
        single_cost(&plan, PsduOctets::new(1_000), &outcome),
        TxEstimate::Estimated(Duration::from_micros(ppdu + 10 + ACK_AT_6M))
    );
}

#[test]
fn a_publication_the_model_cannot_time_is_unknown() {
    // At 1 Mb/s a PSDU of `u32::MAX` octets leaves a `u32` of
    // microseconds.
    let slow = legacy(LegacyRate::Dsss1M);
    let plan = SingleWent {
        rate: slow,
        protection: Protection::None,
        response: TxResponse::Ack,
    };
    let outcome: SingleOutcome<(), ()> = TxOutcome::Ended(SingleEnd::AckTimeout);
    assert_eq!(
        single_cost(&plan, PsduOctets::new(u32::MAX), &outcome),
        TxEstimate::Unknown
    );
    let outcome: AggregateOutcome<(), ()> = TxOutcome::Ended(AggregateEnd::AckTimeout);
    assert_eq!(
        aggregate_cost(
            &aggregate(slow, Protection::None),
            PsduOctets::new(u32::MAX),
            &outcome
        ),
        TxEstimate::Unknown
    );
}

/// A publication whose MPDU never went costs nothing, whatever kept it.
#[test]
fn a_publication_that_never_reached_the_air_costs_nothing() {
    let rate = legacy(LegacyRate::Ofdm24M);
    let plan = SingleWent {
        rate,
        protection: Protection::None,
        response: TxResponse::Ack,
    };
    for end in [SingleEnd::ContentionLimit, SingleEnd::AirDenied(())] {
        let outcome: SingleOutcome<(), ()> = TxOutcome::Ended(end);
        assert_eq!(single_cost(&plan, PSDU, &outcome), TxEstimate::NONE);
    }
    for end in [AggregateEnd::ContentionLimit, AggregateEnd::AirDenied(())] {
        let outcome: AggregateOutcome<(), ()> = TxOutcome::Ended(end);
        let went = aggregate(rate, Protection::None);
        assert_eq!(aggregate_cost(&went, PSDU, &outcome), TxEstimate::NONE);
    }
}

/// A transmission costs the exchange ahead of it too, and one that drew no CTS costs that
/// exchange alone, once: an RTS and the time of its CTS, each with its SIFS. A plan without
/// an RTS waits for no CTS: what that would cost is unknown, and never nothing.
#[test]
fn an_exchange_that_draws_no_cts_is_charged() {
    // At 6 Mb/s, 24 bits a symbol: an RTS of 20 octets and a CTS of 14.
    const RTS_AT_6M: u64 = 20 + 4 * (16 + 20 * 8 + 6_u64).div_ceil(24) + 6;
    const EXCHANGE: u64 = RTS_AT_6M + 10 + ACK_AT_6M + 10;
    let rate = legacy(LegacyRate::Ofdm24M);
    let plan = |protection| SingleWent {
        rate,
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
    let sent = EXCHANGE + ppdu(96) + 10 + ACK_AT_6M;
    assert_eq!(single(rts, SingleEnd::CtsTimeout), micros(EXCHANGE));
    assert_eq!(single(rts, SingleEnd::AckTimeout), micros(sent));
    assert_eq!(
        single(Protection::None, SingleEnd::CtsTimeout),
        TxEstimate::Unknown
    );
    let outcome: AggregateOutcome<(), ()> = TxOutcome::Ended(AggregateEnd::CtsTimeout);
    assert_eq!(
        aggregate_cost(&aggregate(rate, rts), PSDU, &outcome),
        micros(EXCHANGE)
    );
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
    let rate = legacy(LegacyRate::Ofdm24M);
    let plan = SingleWent {
        rate,
        protection: Protection::None,
        response: TxResponse::Ack,
    };
    let aborted: SingleOutcome<(), ()> = TxOutcome::Indeterminate(IndeterminateCause::KeyRefused);
    assert_eq!(single_cost(&plan, PSDU, &aborted), TxEstimate::Unknown);
    let outcome: AggregateOutcome<(), ()> =
        TxOutcome::Indeterminate(IndeterminateCause::KeyRefused);
    assert_eq!(
        aggregate_cost(&aggregate(rate, Protection::None), PSDU, &outcome),
        TxEstimate::Unknown
    );
    let withdrawn: SingleOutcome<(), ()> = TxOutcome::Withdrawn;
    assert_eq!(single_cost(&plan, PSDU, &withdrawn), TxEstimate::NONE);
}

/// An aggregate's transmission costs its PPDU at the aggregate's rate,
/// a SIFS and a BlockAck.
#[test]
fn an_aggregate_costs_its_transmission_with_its_block_ack() {
    let rate = legacy(LegacyRate::Ofdm24M);
    let outcome: AggregateOutcome<(), ()> = TxOutcome::Ended(AggregateEnd::AckTimeout);
    assert_eq!(
        aggregate_cost(&aggregate(rate, Protection::None), PSDU, &outcome),
        TxEstimate::Estimated(Duration::from_micros(ppdu(96) + 10 + BLOCK_ACK_AT_6M))
    );
}

/// An exchange that lasts exactly as long as the threshold reaches it, and one that a microsecond
/// more would still hold does not (IEEE Std 802.11-2024, 26.2.1): against its time counted forward,
/// of each format, with an ACK and with a BlockAck.
#[test]
fn an_exchange_reaches_a_threshold_as_long_as_itself() {
    let he = |mcs| {
        PhyRate::He(
            HeRate::new(
                HeMcs::new(mcs).unwrap(),
                SpatialStreams::ONE,
                PpduBandwidth::Mhz20,
                HeGiLtf::Ltf2xGi800Ns,
                FecCoding::Bcc,
                Dcm::NotUsed,
            )
            .unwrap(),
        )
    };
    let legacy = PhyRate::Legacy;
    let rates = [
        legacy(LegacyRate::Dsss1M),
        legacy(LegacyRate::Ofdm6M),
        he(0),
        he(9),
    ];
    for rate in rates {
        for octets in [14, 100, 1_538, 6_000] {
            let psdu = PsduOctets::new(octets);
            for (response, answered, answer) in [
                (TxResponse::Ack, LegacyRate::Ofdm6M, ACK_AT_6M),
                (TxResponse::Ack, LegacyRate::Dsss1M, ACK_AT_1M),
                (TxResponse::BlockAck, LegacyRate::Ofdm6M, BLOCK_ACK_AT_6M),
                // 278 bits in three symbols of 96.
                (TxResponse::BlockAck, LegacyRate::Ofdm24M, 20 + 4 * 3 + 6),
            ] {
                let ppdu = rate.max_ppdu_duration(psdu).unwrap();
                let lasts = ppdu.saturating_add(Duration::from_micros(10 + answer));
                let step = Duration::from_micros(1);
                let of = |threshold| txop(rate, psdu, (response, answered), threshold);
                assert_eq!(of(lasts), Txop::Reaches, "{rate:?} {octets}");
                assert_eq!(of(lasts.saturating_sub(step)), Txop::Reaches);
                assert_eq!(of(lasts.saturating_add(step)), Txop::Shorter);
                assert_eq!(of(step), Txop::Reaches, "no PPDU ends so soon");
            }
        }
    }
}
