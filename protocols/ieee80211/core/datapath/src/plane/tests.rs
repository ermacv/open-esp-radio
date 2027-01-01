//! The plane over the model port.

use super::*;
use crate::cost::transmission_air;
use crate::engine::MSDU;
use crate::events::DataLoss;
use crate::model::{Installed, StationPort, installed, installed_on};
use crate::network::Grant;
use core::num::{NonZeroU8, NonZeroU16};
use oer_portable_time_values::Duration;
use oer_portable_values_bounded::Index;
use oer_portable_values_power::Dbm;
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_lower_mac::InterfaceProtection;
use oer_protocols_ieee80211_contracts_lower_mac::LinkMetric;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AggregateEnd, BackoffDraw, BackoffSource, ChainLength, CountsFrom, EdcaParameterSet, FrameSet,
    SingleResponse, Station, SupportedEdca, TxEstimate, TxOutcome, TxPort, TxResponse,
};
use oer_protocols_ieee80211_contracts_lower_mac::{
    GateNow, OnChannel, PairwiseAt, PhyRate, PortRate, PortRates, Protection, RetryPlan,
    RetryStage, TransmitGate,
};
use oer_protocols_ieee80211_core_upper_mac::phy_mode::PeerFormat;
use oer_protocols_ieee80211_core_upper_mac::protection::{
    BasicRates, BssProtection, RtsThreshold, Widest,
};
use oer_protocols_ieee80211_core_upper_mac::rate_control::BlockAckTally;
use oer_protocols_ieee80211_core_upper_mac::rate_control::{NegotiatedLegacyRates, RatePeer};
use oer_protocols_ieee80211_testing_model::ModelResponse;
use oer_protocols_ieee80211_testing_model::{
    Air, MODEL_TX_BUFFERS, MODEL_TX_BYTES, ModelCaps, Went,
};
use oer_protocols_ieee80211_wire::ccmp::CcmpPacketNumber;
use oer_protocols_ieee80211_wire::ccmp::{CCMP_HEADER_LEN, CcmpHeader, CcmpKeyId};
use oer_protocols_ieee80211_wire::data::{IEEE80211_QOS_DATA_HEADER_LEN, LLC_SNAP_HEADER_LEN};
use oer_protocols_ieee80211_wire::he::BssColor;
use oer_protocols_ieee80211_wire::protection::{ErpProtection, HtProtectionMode};
use oer_protocols_ieee80211_wire::security::Spp;
use oer_protocols_ieee80211_wire::{
    address::{Bssid, OwnAddress},
    frame::{FrameControlFields, sequence_control},
    phy::{HtMcs, HtRate, LegacyRate, PpduBandwidth},
};
use std::collections::VecDeque;
use std::vec::Vec;

const STATION: [u8; 6] = [2, 0, 0, 0, 0, 1];
const ACCESS_POINT: [u8; 6] = [2, 0, 0, 0, 0, 2];
const DESTINATION: [u8; 6] = [2, 0, 0, 0, 0, 0x10];
const PAYLOAD: usize = 100;
const BE: WmmUserPriority = WmmUserPriority::UP0;
const VIDEO: WmmUserPriority = WmmUserPriority::UP5;
const BEST_EFFORT: WmmAccessCategory = WmmAccessCategory::BestEffort;

/// A QoS data front without CCMP: the QoS header and LLC/SNAP.
const OPEN_FRONT: usize = IEEE80211_QOS_DATA_HEADER_LEN + LLC_SNAP_HEADER_LEN;

/// HT MCS 7 on 20 MHz.
fn ht_of(mcs: HtMcs, bandwidth: PpduBandwidth) -> PhyRate {
    let guard = oer_protocols_ieee80211_wire::phy::HtGuardInterval::Normal;
    PhyRate::Ht(HtRate::new(mcs, bandwidth, guard).unwrap())
}

fn ht() -> PhyRate {
    ht_of(HtMcs::new(7).unwrap(), PpduBandwidth::Mhz20)
}

/// The standard's contention with best effort's MSDUs living `lifetime`,
/// and every other category's the standard's default, so that a lifetime
/// taken of another category shows.
fn lives(lifetime: Duration) -> SupportedEdca<ModelCaps> {
    SupportedEdca::new(EdcaParameterSet::new(
        oer_protocols_ieee80211_wire::extensions::wmm::WmmParameterSet::WMM_DEFAULT,
        oer_protocols_ieee80211_contracts_lower_mac::ByCategory {
            best_effort: lifetime,
            background: EdcaParameterSet::DEFAULT_MSDU_LIFETIME,
            video: EdcaParameterSet::DEFAULT_MSDU_LIFETIME,
            voice: EdcaParameterSet::DEFAULT_MSDU_LIFETIME,
        },
    ))
    .expect("the standard's contention fits the model")
}

fn link() -> DataLink<ModelCaps> {
    DataLink {
        bss: BssData {
            edca: lives(Duration::from_millis(100)),
            ..BssData::unknown()
        },
        peer: PeerLink {
            ends: DataLinkEnds::to_access_point(
                OwnAddress::new(IndividualAddress::new(Eui48::new(STATION)).unwrap()),
                Bssid::new(IndividualAddress::new(Eui48::new(ACCESS_POINT)).unwrap()).unwrap(),
                PeerQos::Qos,
            ),
            retry: Some(AggregateRetry { attempts: 3 }),
            ht: Some(HtLimits {
                spacing: oer_protocols_ieee80211_wire::ht::MinimumMpduStartSpacing::NoRestriction,
                max_length: PsduOctets::new(65_535),
            }),
            windows: [None; 8],
            management: oer_protocols_ieee80211_wire::frame::FrameProtection::Unprotected,
            sleeps: Duration::ZERO,
        },
        rates: LinkRates {
            peer: RatePeer {
                legacy_rates: NegotiatedLegacyRates::from_rate_elements(&[12], &[]).unwrap(),
                format: PeerFormat::NonHt,
            },
            metric: LinkMetric::new(Dbm::new(-50), Dbm::new(-95)),
        },
    }
}

/// The Ethernet frame of MSDU `tag`: its header, then `payload` octets.
fn ethernet(tag: u8, payload: usize) -> Vec<u8> {
    let mut frame = Vec::new();
    frame.extend_from_slice(&DESTINATION);
    frame.extend_from_slice(&STATION);
    frame.extend_from_slice(&0x0800_u16.to_be_bytes());
    frame.extend((0..payload).map(|octet| octet as u8 ^ tag));
    frame
}

fn sequence(frame: &[u8]) -> u16 {
    SequenceNumber::from_sequence_control(sequence_control(frame).unwrap()).get()
}

fn retried(frame: &[u8]) -> bool {
    FrameControlFields::from_bytes(*frame.first_chunk::<2>().unwrap()).retry()
}

fn positions(positions: &[u8]) -> FrameSet {
    FrameSet::from_bits(positions.iter().fold(0, |bits, at| bits | 1 << at))
}

/// A single MPDU's plan of one transmission at `rate`.
fn once<R>(rate: R) -> RetryPlan<R> {
    RetryPlan::new(RetryStage {
        rate,
        transmissions: NonZeroU8::MIN,
    })
}

/// The rates a test's plane publishes at: the single's plan and the
/// aggregate's rate, each answering its own kind, and each at its MCS where 20 MHz is asked.
struct Both<'a, 'c> {
    on: &'a OnChannel<'c, ModelCaps>,
    single: RetryPlan<PhyRate>,
    aggregate: Option<PhyRate>,
}

impl<'c> Both<'_, 'c> {
    fn minted(&self, rate: PhyRate, widest: Widest) -> PortRate<'c, ModelCaps> {
        let rate = match (rate, widest) {
            (PhyRate::Ht(rate), Widest::Mhz20) => ht_of(rate.mcs(), PpduBandwidth::Mhz20),
            (rate, Widest::Mhz20 | Widest::Channel) => rate,
        };
        self.on.rate(rate).unwrap()
    }
}

impl<'c> PlanRates<'c, ModelCaps, (), 1> for Both<'_, 'c> {
    fn single(
        &mut self,
        _kept: &(),
        _plan: PpduPlan<1>,
        widest: Widest,
    ) -> DataPlan<'c, ModelCaps> {
        DataPlan::Peer(self.single.map(|rate| self.minted(*rate, widest)))
    }

    fn aggregate(
        &mut self,
        _kept: &(),
        _plan: PpduPlan<1>,
        widest: Widest,
    ) -> Option<AggregateRates<'c, ModelCaps>> {
        let rate = self.minted(self.aggregate?, widest);
        let rate = self.on.ampdu_rate(rate).unwrap();
        Some(AggregateRates { rate })
    }
}

/// What a test reads of a settlement: the plane's own and what it told.
struct Outcome {
    tid: WmmUserPriority,
    cost: TxEstimate,
    lesson: Option<RateLesson<ModelResponse, ModelResponse, ()>>,
    bar: Option<(WmmUserPriority, SequenceNumber)>,
    /// An aggregate's acknowledged, dropped and retried frames, as its
    /// settlement told them.
    counts: Option<(u8, u8, u8)>,
    /// Its holes, as it told them.
    holes: Option<FrameSet>,
    /// The losses it told.
    lost: Vec<DataLoss>,
    /// The frames before its BlockAck's start.
    ahead: Option<u8>,
}

/// The length of an Ethernet header: destination, source and EtherType.
const ETHERNET_HEADER_LEN: usize = 14;

/// The link `data` over the model, each of its sequence spaces from `first`.
fn linking(data: PeerLink, first: u16) -> NewLink {
    NewLink {
        first: SequenceNumber::new(first).unwrap(),
        data,
    }
}

/// The station's one peer.
const ACCESS_POINT_PEER: PeerOf<Station, 1> = PeerOf::ACCESS_POINT;

/// The events of one settlement.
#[derive(Default)]
struct Told {
    settled: Option<crate::events::AggregateSettled>,
    lost: Vec<DataLoss>,
    ahead: Option<u8>,
}

impl EventSink<DataEvent> for Told {
    const ENABLED: bool = true;
    fn event(&mut self, event: DataEvent) {
        match event {
            DataEvent::DataLost(loss) => self.lost.push(loss),
            DataEvent::AggregateSettled(settled) => self.settled = Some(settled),
            DataEvent::BlockAckStartsAhead { frames, .. } => self.ahead = Some(frames),
            DataEvent::MsduRefused(_)
            | DataEvent::BlockAckOverstated { .. }
            | DataEvent::NextChain(_)
            | DataEvent::AloneSettled { .. } => {}
        }
    }
}

/// The view of an open gate.
fn open_view<'g, 'id>(gate: &'g mut TransmitGate<'id>) -> OpenGate<'g, 'id> {
    match gate.now() {
        GateNow::Open(open) => open,
        GateNow::Shut(_) | GateNow::Closing(_) => panic!("the gate is open"),
    }
}

/// What became of an MSDU a test offers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Intake {
    /// It was laid as one MPDU of this TID.
    Taken(WmmUserPriority),
    /// The plane lets none be lent for it now.
    Wait(Waits),
    /// One may be, and the port has none free.
    NoBuffer,
    /// It was written and not laid.
    Refused(IntakeRefusal),
    /// Its link has nothing to seal it with.
    LeftBehind,
}

struct World<'id> {
    port: StationPort<'id>,
    gate: TransmitGate<'id>,
    plane: DataPlane<'static, ModelCaps, (), Station, 1>,
    single: PhyRate,
    /// The rate it answers for an aggregate; none while the selection
    /// sends none.
    aggregate: Option<PhyRate>,
    /// The plan the rate selection answers for a single: once at
    /// [`Self::single`] unless a test sets another.
    plan: RetryPlan<PhyRate>,
    /// The station's receive rule.
    rule: RuleIs,
    /// The station's pairwise key and its packet numbers.
    key: Option<KeyNumbers>,
    /// The numbers that left the port's book and were not read yet.
    left: Vec<u16>,
    /// The cost of each attempt that settled, in order.
    costs: Vec<TxEstimate>,
    /// The test answered the chain on the air.
    answered: bool,
    /// What each start's backoff is drawn from.
    draws: Draws,
    micros: u64,
}

/// The draws a test names, in order, and every bit set behind them: such a backoff is its window's
/// whole CW.
#[derive(Default)]
struct Draws(VecDeque<u32>);

impl BackoffSource for Draws {
    fn draw(&mut self) -> BackoffDraw {
        BackoffDraw(self.0.pop_front().unwrap_or(u32::MAX))
    }
}

impl<'id> World<'id> {
    fn new(model: Installed<'id>, link: DataLink<ModelCaps>) -> Self {
        Self::at(model, link, ht())
    }

    /// The plane of the model port, which go at `rate`, its singles at 24 Mb/s.
    fn at(model: Installed<'id>, link: DataLink<ModelCaps>, rate: PhyRate) -> Self {
        Self::under(model, link, rate, RtsThreshold::Off)
    }

    /// The same, its interface's dot11RTSThreshold `rts`.
    fn under(
        model: Installed<'id>,
        link: DataLink<ModelCaps>,
        rate: PhyRate,
        rts: RtsThreshold,
    ) -> Self {
        let Installed { port, gate } = model;
        let mut plane = DataPlane::new(
            std::boxed::Box::leak(std::boxed::Box::new(PlaneRoom::EMPTY)),
            link.bss,
            rts,
        );
        plane.link(ACCESS_POINT_PEER, linking(link.peer, 0), (), Instant::EPOCH);
        let single = PhyRate::Legacy(LegacyRate::Ofdm24M);
        Self {
            port,
            gate,
            plane,
            single,
            aggregate: Some(rate),
            plan: once(single),
            rule: RuleIs::Set(InterfaceProtection::Open),
            key: None,
            left: Vec::new(),
            costs: Vec::new(),
            answered: false,
            draws: Draws::default(),
            micros: 1,
        }
    }

    /// The access point announces the EDCA set `edca`.
    fn contends(&mut self, edca: SupportedEdca<ModelCaps>) {
        let bss = BssData {
            edca,
            ..*self.plane.bss()
        };
        self.plane.follow(bss, &mut self.port);
    }

    fn now(&self) -> Instant {
        Instant::from_micros(self.micros)
    }

    fn agree(&mut self, tid: WmmUserPriority, size: u16) {
        let head = self.next(tid);
        let window = TxWindow::new(head, BlockAckWindow::new(size).unwrap());
        let linked = self.plane.linked_mut(ACCESS_POINT_PEER).unwrap();
        linked.agreement(tid, window, &mut self.port);
    }

    fn linked(&mut self) -> &mut Linked<()> {
        self.plane.linked_mut(ACCESS_POINT_PEER).unwrap()
    }

    /// The number `tid`'s next MPDU takes.
    fn next(&self, tid: WmmUserPriority) -> SequenceNumber {
        let linked = self.plane.linked(ACCESS_POINT_PEER).unwrap();
        linked.numbers.next(tid).unwrap()
    }

    /// The numbers the port's book holds, every category's, oldest first.
    fn listed(&self) -> Vec<u16> {
        WmmAccessCategory::ALL
            .iter()
            .flat_map(|category| self.port.queued(*category))
            .map(|record| record.sequence.get())
            .collect()
    }

    /// Offer MSDU `tag` of `PAYLOAD` octets.
    fn take(&mut self, tag: u8, tid: WmmUserPriority) -> Intake {
        self.offer(&ethernet(tag, PAYLOAD), tid)
    }

    /// Offer the Ethernet frame `frame` of `priority` with the link's
    /// numbers and key: a buffer is lent for it when the plane lets one be, the frame is
    /// written there as the network does, and laid.
    fn offer(&mut self, frame: &[u8], priority: WmmUserPriority) -> Intake {
        let tid = self.plane.tid(ACCESS_POINT_PEER, priority);
        let queue = QueueOf::of_tid(tid.unwrap_or(priority));
        let id = queue.id();
        let its = QueueId::of_category(id.peer(), id.tid().access_category());
        if its
            .into_iter()
            .any(|other| other != id && crate::record::engaged(&self.port, other))
        {
            return Intake::Wait(Waits::Queue);
        }
        let front = match self.plane.may_lend(&self.port, queue, self.rule) {
            Ok(front) => front,
            Err(waits) => return Intake::Wait(waits),
        };
        let Ok(room) = self.port.lend(queue.id(), front) else {
            return Intake::NoBuffer;
        };
        let mut grant =
            Grant::<_, 1, MSDU>::new(crate::engine::ACCESS_POINT, Priorities::EMPTY, room);
        grant.frame()[..frame.len()].copy_from_slice(frame);
        let (.., room, _) = grant.unused().into_parts();
        let payload = Length::<MSDU>::new(frame.len() - ETHERNET_HEADER_LEN).unwrap();
        let (now, key) = (self.now(), self.key.as_mut());
        let laid = self.plane.lay(
            &mut self.port,
            ACCESS_POINT_PEER,
            room,
            payload,
            now,
            (
                ChainKey::Pairwise(PairwiseAt::at(Index::<1>::FIRST)),
                Seals::of(self.rule, || key),
            ),
        );
        match laid {
            Ok(()) => Intake::Taken(queue.tid()),
            Err(NotTaken::Refused(reason)) => Intake::Refused(reason),
            Err(NotTaken::LeftBehind) => Intake::LeftBehind,
        }
    }

    fn taken(&mut self, tag: u8, tid: WmmUserPriority) {
        assert_eq!(self.take(tag, tid), Intake::Taken(tid));
    }

    /// Publish what the book holds: what went last, and the MPDUs it sent.
    fn publish(&mut self) -> (Went, Vec<Vec<u8>>) {
        let (went, _) = self.publish_told();
        assert_eq!(went, Publishing::Went, "a chain went");
        let publication = self.port.published().last().unwrap();
        (publication.single, publication.frames.clone())
    }

    /// Publish what the book holds: whether a chain went, and the losses
    /// the publication told.
    fn publish_told(&mut self) -> (Publishing, Told) {
        // The chain stays on the air until the test answers it.
        self.port.set_air(BEST_EFFORT, Air::Hold);
        self.answered = false;
        let (single, aggregate) = (self.plan, self.aggregate);
        let now = self.now();
        let mut told = Told::default();
        let order = Order {
            form: Form::Fits,
            rule: self.rule,
            key: self.key.as_ref().map(KeyNumbers::serial),
        };
        let went = self.port.on_channel(|port, on| {
            let mut how = Both {
                on,
                single,
                aggregate,
            };
            self.plane.publish(
                port,
                &open_view(&mut self.gate),
                |_| Some(order),
                QueueSet::first,
                Starting {
                    now,
                    rates: &mut how,
                    draws: &mut self.draws,
                },
                &mut told,
            )
        });
        (went, told)
    }

    /// The rate the last publication went at.
    fn went_at(&self) -> PhyRate {
        self.port.published().last().unwrap().rate
    }

    /// The next aggregate's BlockAck acknowledges the frames of `acked`.
    fn block_ack(&mut self, acked: FrameSet) {
        self.port.acknowledge(acked);
        self.answer(Air::Ack);
    }

    fn answer(&mut self, air: Air) {
        self.port.set_air(BEST_EFFORT, air);
        self.answered = true;
    }

    /// The BlockAckReq the plane owes, sent: what a station does with it.
    fn bar(&mut self) -> Option<(WmmUserPriority, SequenceNumber)> {
        let (tid, head) = self.plane.bar_owed(PeerOf::ACCESS_POINT)?;
        self.linked().bar_written(tid);
        Some((tid, head))
    }

    /// Settle the chain that ended: what left the book is kept for
    /// [`Self::returned_sequences`].
    fn settle(&mut self) -> Outcome {
        let now = self.now();
        let before = self.listed();
        // A chain the test did not answer is acknowledged whole.
        if !self.answered {
            self.answer(Air::Ack);
        }
        let mut told = Told::default();
        let plan = self.plan;
        let ended = self
            .plane
            .completed(&mut self.port, now, |_| plan.transmissions(), &mut told)
            .unwrap();
        let after = self.listed();
        self.left
            .extend(before.into_iter().filter(|number| !after.contains(number)));
        self.costs.push(ended.cost);
        self.answered = false;
        Outcome {
            tid: ended.queue.tid(),
            cost: ended.cost,
            lesson: ended.lesson,
            bar: self.bar(),
            counts: told
                .settled
                .map(|settled| (settled.acknowledged, settled.dropped, settled.retried)),
            holes: told.settled.and_then(|settled| settled.holes),
            lost: told.lost,
            ahead: told.ahead,
        }
    }

    /// The numbers that left the book since the last read, in order.
    fn returned_sequences(&mut self) -> Vec<u16> {
        core::mem::take(&mut self.left)
    }
}

macro_rules! cases {
    ($($name:ident => $body:ident),* $(,)?) => {$(
        #[test]
        fn $name() {
            installed(|model| $body(model));
        }
    )*};
}

cases! {
    each_start_has_a_draw_of_its_own => draws_apart,
    a_failed_start_widens_its_categorys_window_and_a_delivery_takes_it_back_to_ecw_min => window_moves,
    a_set_changed_while_a_chain_is_on_the_air_governs_the_next_start => edca_while_on_air,
    a_draw_behind_a_failure_counts_from_its_start_and_so_does_one_behind_a_frame_given_up => counts_from,
    a_set_change_moves_each_window_inside_its_bounds_before_the_next_start => edca_holds_the_window,
    a_full_block_ack_releases_every_frame_in_order_and_moves_the_window => full_block_ack,
    a_partial_block_ack_keeps_the_missing_frames_first_in_the_book => partial_block_ack,
    a_block_ack_over_a_gap_names_frames_by_their_numbers => block_ack_over_a_gap,
    only_an_answered_first_transmission_reports_its_holes => holes_of_first_transmissions,
    frames_past_the_attempt_limit_are_dropped_and_owe_a_block_ack_request => attempt_limit,
    aged_frames_are_dropped_and_owe_a_block_ack_request => lifetime,
    a_sequence_number_past_the_window_waits => past_window,
    a_chain_that_nobody_answers_goes_again_before_what_lies_past_the_window => past_window_unanswered,
    a_member_given_up_owes_a_request_and_what_lies_past_the_window_goes => past_window_given_up,
    an_agreement_that_ends_sends_what_lies_past_its_window_in_order => past_window_unagreed,
    a_link_that_ends_takes_what_lies_past_the_window_and_its_numbers_back => past_window_unlinked,
    a_category_is_laid_while_fewer_wait_than_its_publication_takes_and_its_chain_is_on_the_air => laid_beside_the_air,
    a_frame_of_another_tid_goes_in_its_own_publication => other_tid,
    a_protected_link_numbers_each_frame_and_refuses_without_key_or_link => key_and_link,
    a_stop_withdraws_what_waits_and_the_next_link_has_its_own_numbers => round_trip,
    the_stations_own_frames_share_the_sequence_spaces => shared_spaces,
    a_key_whose_numbers_are_spent_refuses_the_msdu_and_lays_nothing => spent_key,
    withdrawing_unpublished_frames_keeps_the_link => withdraw_unpublished,
    a_tid_without_agreement_goes_one_mpdu_at_a_time => single,
    a_lone_frame_under_an_agreement_goes_alone_and_owes_a_block_ack_request_when_dropped => lone_frame,
    an_ended_agreement_drains_its_kept_frames_as_single_mpdus_without_drops => agreement_end,
    each_attempt_is_charged_once_whole_for_its_tid => cost_split,
    a_single_mpdu_s_attempt_is_charged_and_a_withdrawn_frame_charges_nothing => cost_single,
    an_attempt_whose_end_is_unknown_is_charged_unknown => cost_unknown,
    a_prefix_the_rate_admits_goes_and_the_rest_stays_with_no_attempt_spent => prefix,
    a_head_whose_next_frame_does_not_fit_the_rates_bound_goes_alone => second_does_not_fit,
    an_aggregate_is_bound_by_the_port_s_length_at_its_rate => port_length_of_the_rate,
    an_aggregate_at_the_port_s_shorter_rate_is_shorter => port_length_of_the_short_rate,
    an_aggregate_the_policy_gives_no_rate_sends_its_head_alone => no_aggregate_rate,
    an_aggregate_is_bound_by_its_category_s_txop_limit_and_a_limit_of_zero_bounds_none => txop_limit,
    a_set_announced_between_two_publications_bounds_the_second => txop_limit_changed,
    a_frame_before_a_block_acks_start_goes_again => before_the_start,
    a_number_whose_chain_was_denied_the_air_was_not_sent => bits_behind_denied,
    a_number_whose_chain_got_no_cts_was_not_sent => bits_behind_an_unanswered_rts,
    a_number_whose_chain_was_missed_was_sent => bits_behind_a_miss,
    short_frames_are_spaced_by_the_octets_a_fast_rate_sends_in_the_recipient_s_time => short_frames_fast,
    a_slow_rate_spaces_no_frame_apart_for_the_same_recipient => short_frames_slow,
    an_aggregate_that_reached_no_receiver_spends_no_attempt_of_its_frames => unreached,
    a_head_of_an_ended_link_is_withdrawn_and_the_next_link_publishes => ended_link_head,
    the_radio_s_stop_settles_each_chain_unknown_and_withdraws_the_rest => rest_at_stop,
    an_mpdu_is_its_front_and_its_payload => mpdu_lengths,
    a_single_goes_one_stage_a_publication_and_leaves_when_its_plan_s_transmissions_ran_out => single_stages,
    a_single_that_never_reaches_the_air_keeps_its_retry_bit_clear_and_ends_expired => single_unreached,
    an_aggregate_s_cts_timeout_leaves_its_members_retry_bit_clear => aggregate_unreached,
    a_single_that_waits_past_its_lifetime_is_withdrawn_expired => single_expired,
    a_member_that_goes_alone_starts_its_single_plan_at_the_first_stage => member_alone,
    a_head_whose_plan_shrank_below_its_transmissions_is_withdrawn_at_its_retry_limit => plan_shrank,
    a_chain_that_ends_with_no_link_releases_its_frames_as_an_ended_link_s => ended_unlinked,
    an_expired_head_withdrawn_at_publication_moves_its_window_and_owes_a_block_ack_req => expired_owes,
    an_exhausted_head_withdrawn_at_publication_moves_its_window_and_owes_a_block_ack_req => exhausted_owes,
}

fn expired_owes(model: Installed<'_>) {
    let mut world = World::new(model, link());
    world.agree(BE, 64);
    for tag in 0..3 {
        world.taken(tag, BE);
    }
    world.publish();
    world.block_ack(positions(&[0, 2]));
    let settled = world.settle();
    assert_eq!(settled.bar, None);
    assert_eq!(
        world.plane.window(QueueOf::of_tid(BE)).unwrap().head.get(),
        1
    );
    assert_eq!(world.listed(), [1]);
    // Frame 1 outlives its lifetime before its retry goes: the publication
    // withdraws it, and the window passes it. The recipient holds 2 behind
    // the hole: a BlockAckReq to 2 is owed.
    world.micros += 100_000;
    let (went, told) = world.publish_told();
    assert_eq!(went, Publishing::Dropped);
    assert_eq!(told.lost, [DataLoss::Expired]);
    assert!(world.listed().is_empty());
    assert_eq!(
        world.plane.window(QueueOf::of_tid(BE)).unwrap().head.get(),
        2
    );
    assert_eq!(
        world
            .plane
            .bar_owed(PeerOf::ACCESS_POINT)
            .map(|(tid, head)| (tid, head.get())),
        Some((BE, 2))
    );
    // Sent, it is owed no more; the window stays.
    world.linked().bar_written(BE);
    assert_eq!(world.plane.bar_owed(PeerOf::ACCESS_POINT), None);
    assert_eq!(
        world.plane.window(QueueOf::of_tid(BE)).unwrap().head.get(),
        2
    );
}

fn exhausted_owes(model: Installed<'_>) {
    let mut world = World::new(model, link());
    world.agree(BE, 64);
    world.plan = times(world.single, 3);
    world.taken(0, BE);
    // Alone, the head goes single under the agreement; twice unanswered.
    for _ in 0..2 {
        let (went, _) = world.publish();
        assert_eq!(went, Went::Single);
        world.answer(Air::NoAck);
        assert!(world.settle().lost.is_empty());
    }
    assert_eq!(
        world.plane.window(QueueOf::of_tid(BE)).unwrap().head.get(),
        0
    );
    assert_eq!(world.plane.bar_owed(PeerOf::ACCESS_POINT), None);
    // The plan is one transmission now: the publication withdraws the head
    // at its retry limit, and the window passes it.
    world.plan = once(world.single);
    let (went, told) = world.publish_told();
    assert_eq!(went, Publishing::Dropped);
    assert_eq!(told.lost, [DataLoss::RetryLimit]);
    assert_eq!(
        world.plane.window(QueueOf::of_tid(BE)).unwrap().head.get(),
        1
    );
    assert_eq!(
        world
            .plane
            .bar_owed(PeerOf::ACCESS_POINT)
            .map(|(tid, head)| (tid, head.get())),
        Some((BE, 1))
    );
}

fn ended_unlinked(model: Installed<'_>) {
    let mut world = World::new(model, link());
    world.taken(0, BE);
    world.publish();
    // The link ends while its single is on the air: the chain stays the
    // port's, and nothing else is held.
    let mut told = Told::default();
    world
        .plane
        .stop(ACCESS_POINT_PEER, &mut world.port, &mut told);
    assert!(told.lost.is_empty());
    assert_eq!(world.listed(), [0]);
    // Its miss settles with no link: the frame leaves as an ended link's,
    // not kept, told as lost, and teaches nothing.
    world.answer(Air::NoAck);
    let settled = world.settle();
    assert_eq!(settled.lost, [DataLoss::LeftBehind]);
    assert!(settled.lesson.is_none());
    assert!(world.listed().is_empty());
    assert_eq!(world.returned_sequences(), [0]);
}

/// The backoff the last publication's chain started with: with the tests'
/// draws its window's whole CW.
fn last_backoff(world: &World<'_>) -> u16 {
    world.port.published().last().unwrap().backoff.get()
}

fn window_moves(model: Installed<'_>) {
    // AC_BE of the standard's defaults: ECWmin 4, ECWmax 10, AIFSN 3.
    let mut world = World::new(model, link());
    world.plan = times(world.single, 8);
    world.taken(0, BE);
    world.publish();
    let first = world.port.published().last().unwrap();
    assert_eq!(
        (first.aifsn.get(), first.backoff.get()),
        (3, 15),
        "the first start contends at ECWmin"
    );
    // Each unanswered start keeps the frame and doubles the window, up to
    // ECWmax.
    let mut seen = Vec::new();
    for _ in 0..7 {
        world.answer(Air::NoAck);
        assert!(world.settle().lost.is_empty(), "kept for its retry");
        world.publish();
        seen.push(last_backoff(&world));
    }
    assert_eq!(seen, [31, 63, 127, 255, 511, 1023, 1023]);
    // A delivery takes the window back to ECWmin.
    world.answer(Air::Ack);
    world.settle();
    world.taken(1, BE);
    world.publish();
    assert_eq!(last_backoff(&world), 15, "back to ECWmin");
}

fn counts_from(model: Installed<'_>) {
    let mut world = World::new(model, link());
    world.plan = times(world.single, 2);
    let last = |world: &World<'_>| {
        let went = world.port.published().last().unwrap();
        (went.backoff.get(), went.counts)
    };
    world.taken(0, BE);
    world.publish();
    assert_eq!(last(&world), (15, CountsFrom::Idle));
    world.answer(Air::NoAck);
    assert!(world.settle().lost.is_empty(), "kept for its retry");
    world.publish();
    assert_eq!(last(&world), (31, CountsFrom::Start));
    // The frame is given up: the window is the least again, and the next frame parts by its draw too.
    world.answer(Air::NoAck);
    world.settle();
    world.taken(1, BE);
    world.publish();
    assert_eq!(last(&world), (15, CountsFrom::Start));
    world.answer(Air::Ack);
    world.settle();
    world.taken(2, BE);
    world.publish();
    assert_eq!(last(&world), (15, CountsFrom::Idle));
}

/// A single, its retry, another single and an aggregate each take the next draw, and one alone: two
/// stations that drew once for all their frames would collide at each of them.
fn draws_apart(model: Installed<'_>) {
    let mut world = World::new(model, link());
    world.plan = times(world.single, 8);
    world.draws.0 = [9, 5, 12, 3, 7].into();
    world.taken(0, BE);
    world.publish();
    world.answer(Air::NoAck);
    world.settle();
    world.publish();
    world.answer(Air::Ack);
    world.settle();
    world.taken(1, BE);
    world.publish();
    world.answer(Air::Ack);
    world.settle();
    world.agree(BE, 64);
    world.taken(2, BE);
    world.taken(3, BE);
    let (went, _) = world.publish();
    assert_eq!(went, Went::Aggregate);
    let backoffs = world.port.published().iter().map(|went| went.backoff.get());
    assert_eq!(backoffs.collect::<Vec<_>>(), [9, 5, 12, 3]);
    assert_eq!(world.draws.0, [7], "one draw a start");
}

fn edca_while_on_air(model: Installed<'_>) {
    let mut world = World::new(model, link());
    world.plan = times(world.single, 8);
    world.taken(0, BE);
    world.publish();
    world.answer(Air::NoAck);
    world.settle();
    world.publish();
    assert_eq!(last_backoff(&world), 31, "widened once");
    // The access point announces AC_BE with AIFSN 7, ECWmin 2 and ECWmax 3
    // while the retry is on the air: the chain keeps what it started with,
    // and the window is held inside the new bounds.
    world.contends(best_effort_set(7, 2, 3));
    assert_eq!(
        world.port.published().last().unwrap().aifsn.get(),
        3,
        "the chain on the air keeps its contention"
    );
    // It fails again: the window doubles from the held exponent, 3, and
    // stays at the new ECWmax.
    world.answer(Air::NoAck);
    world.settle();
    world.publish();
    let next = world.port.published().last().unwrap();
    assert_eq!(
        (next.aifsn.get(), next.backoff.get()),
        (7, 7),
        "the next start contends by the new set"
    );
    world.answer(Air::Ack);
    world.settle();
    world.taken(1, BE);
    world.publish();
    assert_eq!(last_backoff(&world), 3, "the new ECWmin");
}

/// The standard's defaults with AC_BE's AIFSN, ECWmin and ECWmax as
/// given.
pub(crate) fn best_effort_set(aifsn: u8, ecw_min: u8, ecw_max: u8) -> SupportedEdca<ModelCaps> {
    use oer_portable_values_bounded::bits::U8;
    use oer_protocols_ieee80211_wire::extensions::wmm::WmmParameterSet;
    let standard = WmmParameterSet::WMM_DEFAULT;
    let mut best_effort = standard.access_category(WmmAccessCategory::BestEffort);
    best_effort.aifsn = U8::new(aifsn).unwrap();
    best_effort.ecw_min = U8::new(ecw_min).unwrap();
    best_effort.ecw_max = U8::new(ecw_max).unwrap();
    // The records in ACI order: BE, BK, VI, VO.
    let wmm = WmmParameterSet::new(
        standard.parameter_set_count,
        standard.uapsd,
        [
            best_effort,
            standard.access_category(WmmAccessCategory::Background),
            standard.access_category(WmmAccessCategory::Video),
            standard.access_category(WmmAccessCategory::Voice),
        ],
    );
    let lifetime = Duration::from_millis(100);
    SupportedEdca::new(EdcaParameterSet::new(
        wmm,
        oer_protocols_ieee80211_contracts_lower_mac::ByCategory {
            best_effort: lifetime,
            background: lifetime,
            video: lifetime,
            voice: lifetime,
        },
    ))
    .unwrap()
}

fn edca_holds_the_window(model: Installed<'_>) {
    // AC_BE of the standard's defaults: ECWmin 4, ECWmax 10, AIFSN 3.
    let mut world = World::new(model, link());
    world.plan = times(world.single, 8);
    world.taken(0, BE);
    world.publish();
    world.answer(Air::NoAck);
    world.settle();
    // The window is 5 now, above the new set's ECWmax 3: the retry's start,
    // with no failure between, contends in the window held at ECWmax.
    world.contends(best_effort_set(7, 2, 3));
    world.publish();
    let next = world.port.published().last().unwrap();
    assert_eq!(
        (next.aifsn.get(), next.backoff.get()),
        (7, 7),
        "held down to the new ECWmax"
    );
    world.answer(Air::Ack);
    world.settle();
    // The window is 2 now, below the next set's ECWmin 6: the next start
    // contends in the window raised to ECWmin.
    world.contends(best_effort_set(3, 6, 8));
    world.taken(1, BE);
    world.publish();
    assert_eq!(last_backoff(&world), 63, "raised to the new ECWmin");
}

/// A plan of `transmissions` at `rate`, one stage.
fn times<R>(rate: R, transmissions: u8) -> RetryPlan<R> {
    RetryPlan::new(RetryStage {
        rate,
        transmissions: NonZeroU8::new(transmissions).unwrap(),
    })
}

fn plan_shrank(model: Installed<'_>) {
    let mut world = World::new(model, link());
    world.plan = times(world.single, 3);
    world.taken(0, BE);
    // Two transmissions of a plan of three: kept each time.
    for _ in 0..2 {
        world.publish();
        world.answer(Air::NoAck);
        assert!(world.settle().lost.is_empty());
    }
    assert_eq!(world.listed(), [0]);
    // The plan is one transmission now: the head has spent it. The
    // publication sends nothing and withdraws it, so it does not stand at
    // the head until its lifetime.
    world.plan = once(world.single);
    let (went, told) = world.publish_told();
    assert_eq!(went, Publishing::Dropped);
    assert_eq!(told.lost, [DataLoss::RetryLimit]);
    assert!(world.listed().is_empty());
    assert_eq!(world.port.published().len(), 2, "it went twice");
    // The category is free: the next MSDU goes.
    world.taken(1, BE);
    let (went, frames) = world.publish();
    assert_eq!(went, Went::Single);
    assert_eq!(sequence(&frames[0]), 1);
}

/// A plan of two transmissions at `first`, then one at `then`.
fn two_then_one<R: Copy>(first: R, then: R) -> RetryPlan<R> {
    RetryPlan::new(RetryStage {
        rate: first,
        transmissions: NonZeroU8::new(2).unwrap(),
    })
    .then(RetryStage {
        rate: then,
        transmissions: NonZeroU8::MIN,
    })
    .ok()
    .unwrap()
}

fn single_stages(model: Installed<'_>) {
    let mut world = World::new(model, link());
    let slow = PhyRate::Legacy(LegacyRate::Ofdm6M);
    world.plan = two_then_one(world.single, slow);
    world.taken(0, BE);
    // Each publication is one transmission at the stage its transmissions
    // so far pick; an unanswered one keeps the frame at the head, its
    // number and its place, and its next send carries the Retry bit.
    let mut seen = Vec::new();
    for _ in 0..3 {
        let (went, frames) = world.publish();
        assert_eq!((went, frames.len()), (Went::Single, 1));
        seen.push((world.went_at(), sequence(&frames[0]), retried(&frames[0])));
        world.answer(Air::NoAck);
        let settled = world.settle();
        if seen.len() < 3 {
            assert!(settled.lost.is_empty(), "kept after {}", seen.len());
            assert_eq!(world.listed(), [0]);
        } else {
            assert_eq!(settled.lost, [DataLoss::RetryLimit]);
        }
    }
    let fast = world.single;
    assert_eq!(seen, [(fast, 0, false), (fast, 0, true), (slow, 0, true)]);
    assert_eq!(world.returned_sequences(), [0]);
    assert!(world.listed().is_empty());
}

fn single_unreached(model: Installed<'_>) {
    let mut world = World::new(model, link());
    world.taken(0, BE);
    // The air was denied: the MPDU never reached it, so no
    // transmission of the plan is spent and no Retry bit is set.
    for _ in 0..3 {
        let (went, frames) = world.publish();
        assert_eq!(went, Went::Single);
        assert!(!retried(&frames[0]));
        assert_eq!(world.went_at(), world.single, "still the first stage");
        world.answer(Air::Deny);
        assert!(world.settle().lost.is_empty());
        assert_eq!(world.listed(), [0]);
    }
    // Its lifetime (100 ms from its admission) runs out: the next end that
    // does not deliver it drops it expired.
    world.publish();
    world.micros += 100_000;
    world.answer(Air::Deny);
    assert_eq!(world.settle().lost, [DataLoss::Expired]);
    assert_eq!(world.returned_sequences(), [0]);
}

fn aggregate_unreached(model: Installed<'_>) {
    let mut world = World::new(model, link());
    world.agree(BE, 64);
    for tag in 0..3 {
        world.taken(tag, BE);
    }
    world.publish();
    world.answer(Air::NoCts);
    assert_eq!(world.settle().counts, Some((0, 0, 3)));
    let (went, frames) = world.publish();
    assert_eq!(went, Went::Aggregate);
    assert!(
        frames.iter().all(|frame| !retried(frame)),
        "no member reached the air"
    );
    world.answer(Air::NoAck);
    world.settle();
    let (_, frames) = world.publish();
    assert!(frames.iter().all(|frame| retried(frame)));
}

fn single_expired(model: Installed<'_>) {
    let mut world = World::new(model, link());
    world.plan = times(world.single, 3);
    world.taken(0, BE);
    world.publish();
    world.answer(Air::NoAck);
    assert!(world.settle().lost.is_empty());
    assert_eq!(world.listed(), [0]);
    // Its lifetime runs out while it waits for its next transmission: the
    // publication finds it at the head and withdraws it expired.
    world.micros += 100_000;
    let (went, told) = world.publish_told();
    assert_eq!(went, Publishing::Dropped);
    assert_eq!(told.lost, [DataLoss::Expired]);
    assert!(world.listed().is_empty());
    assert_eq!(world.port.published().len(), 1, "it went once");
}

fn member_alone(model: Installed<'_>) {
    let mut world = World::new(model, link());
    let slow = PhyRate::Legacy(LegacyRate::Ofdm6M);
    world.plan = two_then_one(world.single, slow);
    world.agree(BE, 64);
    for tag in 0..2 {
        world.taken(tag, BE);
    }
    world.publish();
    world.block_ack(positions(&[0]));
    world.settle();
    // The kept member goes alone: its aggregate's attempt is not its
    // plan's transmission, so it starts at the first stage, its Retry bit
    // set by its A-MPDU.
    let mut seen = Vec::new();
    for _ in 0..3 {
        let (went, frames) = world.publish();
        assert_eq!(went, Went::Single);
        seen.push((world.went_at(), sequence(&frames[0]), retried(&frames[0])));
        world.answer(Air::NoAck);
        world.settle();
    }
    let fast = world.single;
    assert_eq!(seen, [(fast, 1, true), (fast, 1, true), (slow, 1, true)]);
    assert!(world.listed().is_empty(), "its plan ran out");
}

/// The PSDU of an open QoS data MPDU of [`PAYLOAD`] octets: its front, its
/// payload and its FCS.
const PSDU: PsduOctets = PsduOctets::new((OPEN_FRONT + PAYLOAD + FCS_LEN) as u32);

/// What `frames` such MPDUs take in an aggregate: each a delimiter, itself
/// and its padding to four octets, the last without padding.
const fn aggregate_octets(frames: u32) -> PsduOctets {
    let one = PSDU.get();
    PsduOctets::new((frames - 1) * (4 + one.next_multiple_of(4)) + 4 + one)
}

fn cost_split(model: Installed<'_>) {
    let mut world = World::new(model, link());
    world.agree(BE, 64);
    for tag in 0..3 {
        world.taken(tag, BE);
    }
    world.publish();
    // Frames 0 and 2 are acknowledged; 1 goes again.
    world.block_ack(positions(&[0, 2]));
    let settled = world.settle();
    assert_eq!(world.returned_sequences(), [0, 2]);
    // The whole attempt, once, for its TID: its PPDU and BlockAck.
    let whole = transmission_air(ht(), aggregate_octets(3), TxResponse::BlockAck).unwrap();
    assert_eq!(
        (settled.tid, settled.cost),
        (BE, TxEstimate::Estimated(whole))
    );
    // The kept frame alone: no frame after it joins, so it goes single.
    let (went, frames) = world.publish();
    assert_eq!((went, frames.len()), (Went::Single, 1));
    let settled = world.settle();
    assert_eq!(world.returned_sequences(), [1]);
    let alone = transmission_air(world.single, PSDU, TxResponse::Ack).unwrap();
    assert_eq!(
        settled.cost,
        TxEstimate::Estimated(alone),
        "the retry's own attempt"
    );
    assert_eq!(world.costs.len(), 2);
}

fn cost_single(model: Installed<'_>) {
    let mut world = World::new(model, link());
    world.taken(0, BE);
    world.publish();
    world.settle();
    assert_eq!(world.returned_sequences(), [0]);
    let once = transmission_air(world.single, PSDU, TxResponse::Ack).unwrap();
    assert_eq!(world.costs, [TxEstimate::Estimated(once)]);
    // Withdrawn frames that never went leave with no attempt to charge.
    world.taken(1, BE);
    world
        .plane
        .withdraw_unpublished(ACCESS_POINT_PEER, &mut world.port, &mut ());
    assert!(world.listed().is_empty());
    assert_eq!(world.costs.len(), 1);
}

fn cost_unknown(model: Installed<'_>) {
    let mut world = World::new(model, link());
    world.agree(BE, 64);
    for tag in 0..2 {
        world.taken(tag, BE);
    }
    world.publish();
    world.answer(Air::RefusesKey);
    world.settle();
    // An attempt whose end is not known is charged unknown, never nothing;
    // its frames end with it.
    assert_eq!(world.costs, [TxEstimate::Unknown]);
    assert_eq!(world.returned_sequences(), [0, 1]);
    for tag in 2..4 {
        world.taken(tag, BE);
    }
    world.publish();
    world.settle();
    assert_eq!(world.returned_sequences(), [2, 3]);
    let whole = transmission_air(ht(), aggregate_octets(2), TxResponse::BlockAck).unwrap();
    assert_eq!(
        world.costs,
        [TxEstimate::Unknown, TxEstimate::Estimated(whole)]
    );
}

fn laid_beside_the_air(model: Installed<'_>) {
    let mut world = World::new(model, link());
    world.agree(BE, 64);
    for tag in 0..8 {
        world.taken(tag, BE);
    }
    let (went, frames) = world.publish();
    assert_eq!((went, frames.len()), (Went::Aggregate, 8));
    // The chain is on the air: the next publication's frames are laid
    // meanwhile. The chain's own are none of them. The port has 32 subframes, and
    // its length at the rate holds 20 of these frames, as the chain that went said:
    // the next waits for the publication, and no number is drawn for it.
    for tag in 8..28 {
        world.taken(tag, BE);
    }
    assert_eq!(world.take(28, BE), Intake::Wait(Waits::Queue));
    assert_eq!(world.next(BE).get(), 28);
    world.block_ack(FrameSet::prefix(ChainLength::constant::<8>()));
    world.settle();
    // The frames laid beside the air go as the next chain at once.
    let (went, frames) = world.publish();
    assert_eq!((went, frames.len()), (Went::Aggregate, 20));
    assert_eq!(
        frames.iter().map(|f| sequence(f)).collect::<Vec<_>>(),
        (8..28).collect::<Vec<_>>()
    );
    world.block_ack(FrameSet::prefix(ChainLength::constant::<20>()));
    world.settle();
    world.taken(28, BE);
    // Another category's list is its own.
    world.taken(29, VIDEO);
}

fn full_block_ack(model: Installed<'_>) {
    let mut world = World::new(model, link());
    world.agree(BE, 64);
    for tag in 0..4 {
        world.taken(tag, BE);
    }
    let (went, frames) = world.publish();
    assert_eq!((went, frames.len()), (Went::Aggregate, 4));
    assert_eq!(
        frames.iter().map(|f| sequence(f)).collect::<Vec<_>>(),
        [0, 1, 2, 3]
    );
    world.block_ack(FrameSet::prefix(ChainLength::constant::<4>()));
    let settled = world.settle();
    assert_eq!(settled.counts, Some((4, 0, 0)));
    assert_eq!(settled.bar, None);
    let Some(RateLesson::Aggregate { tally, outcome }) = settled.lesson else {
        panic!("an A-MPDU teaches its tally");
    };
    assert_eq!(
        tally,
        BlockAckTally::new(NonZeroU16::new(4).unwrap(), 4).unwrap()
    );
    assert!(matches!(
        outcome,
        TxOutcome::Ended(AggregateEnd::Delivered { .. })
    ));
    assert_eq!(world.returned_sequences(), [0, 1, 2, 3]);
    assert_eq!(
        world.plane.window(QueueOf::of_tid(BE)).unwrap().head.get(),
        4
    );
    assert!(world.listed().is_empty());
}

fn partial_block_ack(model: Installed<'_>) {
    let mut world = World::new(model, link());
    world.agree(BE, 64);
    for tag in 0..4 {
        world.taken(tag, BE);
    }
    world.publish();
    world.block_ack(positions(&[0, 2]));
    let settled = world.settle();
    assert_eq!(settled.counts, Some((2, 0, 2)));
    assert_eq!(settled.bar, None);
    assert_eq!(world.returned_sequences(), [0, 2]);
    assert_eq!(
        world.plane.window(QueueOf::of_tid(BE)).unwrap().head.get(),
        1
    );
    // The kept frames head the list; a new one goes behind them, and all
    // three join the retry.
    assert_eq!(world.listed(), [1, 3]);
    world.taken(4, BE);
    let (went, frames) = world.publish();
    assert_eq!(went, Went::Aggregate);
    assert_eq!(
        frames.iter().map(|f| sequence(f)).collect::<Vec<_>>(),
        [1, 3, 4]
    );
    assert_eq!(
        frames
            .iter()
            .map(|frame| retried(frame))
            .collect::<Vec<_>>(),
        [true, true, false]
    );
    world.block_ack(FrameSet::prefix(ChainLength::constant::<3>()));
    let settled = world.settle();
    assert_eq!(settled.counts, Some((3, 0, 0)));
    assert_eq!(world.returned_sequences(), [1, 3, 4]);
    assert_eq!(
        world.plane.window(QueueOf::of_tid(BE)).unwrap().head.get(),
        5
    );
}

/// A chain of frames 1, 3 and 4, whose BlockAck names 1 and 4 by their
/// numbers: the third of the chain leaves, the second is kept.
fn block_ack_over_a_gap(model: Installed<'_>) {
    let mut world = World::new(model, link());
    world.agree(BE, 64);
    for tag in 0..4 {
        world.taken(tag, BE);
    }
    world.publish();
    world.block_ack(positions(&[0, 2]));
    world.settle();
    world.taken(4, BE);
    let (_, frames) = world.publish();
    assert_eq!(
        frames.iter().map(|f| sequence(f)).collect::<Vec<_>>(),
        [1, 3, 4]
    );
    assert_eq!(world.returned_sequences(), [0, 2]);
    world.block_ack(positions(&[0, 2]));
    assert_eq!(world.settle().counts, Some((2, 0, 1)));
    assert_eq!(world.returned_sequences(), [1, 4]);
    assert_eq!(world.listed(), [3]);
}

fn holes_of_first_transmissions(model: Installed<'_>) {
    let mut world = World::new(model, link());
    world.agree(BE, 64);
    for tag in 0..4 {
        world.taken(tag, BE);
    }
    world.publish();
    world.block_ack(positions(&[0, 2]));
    assert_eq!(world.settle().holes, Some(FrameSet::from_bits(0b1010)));
    // The retransmission's own hole is no position of the first aggregate.
    world.publish();
    world.block_ack(positions(&[0]));
    assert_eq!(world.settle().holes, None);
}

fn attempt_limit(model: Installed<'_>) {
    let mut link = link();
    link.peer.retry = Some(AggregateRetry { attempts: 2 });
    let mut world = World::new(model, link);
    world.agree(BE, 64);
    for tag in 0..3 {
        world.taken(tag, BE);
    }
    world.publish();
    world.answer(Air::NoAck);
    let settled = world.settle();
    assert_eq!(settled.counts, Some((0, 0, 3)));
    let Some(RateLesson::Aggregate { outcome, .. }) = settled.lesson else {
        panic!("an unanswered A-MPDU teaches");
    };
    assert!(matches!(
        outcome,
        TxOutcome::Ended(AggregateEnd::AckTimeout)
    ));
    world.publish();
    world.answer(Air::NoAck);
    let settled = world.settle();
    assert_eq!(settled.counts, Some((0, 3, 0)));
    assert_eq!(
        settled.bar.map(|(tid, head)| (tid, head.get())),
        Some((BE, 3))
    );
    assert_eq!(world.returned_sequences(), [0, 1, 2]);
    assert_eq!(
        world.plane.window(QueueOf::of_tid(BE)).unwrap().head.get(),
        3
    );
}

fn lifetime(model: Installed<'_>) {
    let mut world = World::new(model, link());
    world.agree(BE, 64);
    world.taken(0, BE);
    world.micros += 50_000;
    world.taken(1, BE);
    world.taken(2, BE);
    world.publish();
    world.block_ack(positions(&[1]));
    // The first MSDU is 100 ms old, the others 50 ms.
    world.micros += 50_000;
    let settled = world.settle();
    assert_eq!(settled.counts, Some((1, 1, 1)));
    assert_eq!(settled.lost, [DataLoss::Expired]);
    // Frame 2 is still missing: the window stops at it.
    assert_eq!(
        settled.bar.map(|(tid, head)| (tid, head.get())),
        Some((BE, 2))
    );
    assert_eq!(world.returned_sequences(), [0, 1]);
}

/// The numbers of the next publication.
fn published(world: &mut World<'_>) -> Vec<u16> {
    let (_, frames) = world.publish();
    frames.iter().map(|frame| sequence(frame)).collect()
}

/// A window of two on the air, and two frames laid past it.
fn two_past_the_window(world: &mut World<'_>) {
    world.agree(BE, 2);
    world.taken(0, BE);
    world.taken(1, BE);
    assert_eq!(published(world), [0, 1]);
    world.taken(2, BE);
    world.taken(3, BE);
}

fn past_window_unanswered(model: Installed<'_>) {
    let mut world = World::new(model, link());
    two_past_the_window(&mut world);
    world.answer(Air::NoAck);
    world.settle();
    assert_eq!(published(&mut world), [0, 1]);
    world.settle();
    assert_eq!(published(&mut world), [2, 3]);
}

fn past_window_given_up(model: Installed<'_>) {
    let mut world = World::new(model, link());
    two_past_the_window(&mut world);
    // The second is missed until its attempts are spent.
    world.block_ack(positions(&[0]));
    let mut settled = world.settle();
    while settled.lost.is_empty() {
        assert_eq!(published(&mut world).first(), Some(&1));
        world.answer(Air::NoAck);
        settled = world.settle();
    }
    let (tid, head) = settled
        .bar
        .expect("the window passed a frame that was given up");
    assert_eq!((tid, head.get()), (BE, 2));
    assert_eq!(published(&mut world).first(), Some(&2));
}

fn past_window_unagreed(model: Installed<'_>) {
    let mut world = World::new(model, link());
    two_past_the_window(&mut world);
    let linked = world.plane.linked_mut(ACCESS_POINT_PEER).unwrap();
    linked.agreement_ended(QueueOf::of_tid(BE).id(), &mut world.port, &mut ());
    world.settle();
    for number in [2, 3] {
        assert_eq!(published(&mut world), [number], "alone, in its order");
        world.settle();
    }
    assert_eq!(world.next(BE).get(), 4, "no number is drawn anew");
}

fn past_window_unlinked(model: Installed<'_>) {
    let mut world = World::new(model, link());
    two_past_the_window(&mut world);
    world.settle();
    let withdrawn = world
        .plane
        .withdraw_unpublished(ACCESS_POINT_PEER, &mut world.port, &mut ());
    assert!(world.listed().is_empty());
    let went = BE.select(&withdrawn);
    assert!(!went.transmitted, "neither was on the air");
    assert_eq!(
        went.unsent
            .map(|(oldest, newest, _)| (oldest.get(), newest.get())),
        Some((2, 3))
    );
}

fn past_window(model: Installed<'_>) {
    const WINDOW: u8 = 8;
    let mut world = World::new(model, link());
    world.agree(BE, WINDOW.into());
    let chain = |world: &mut World<'_>, came: &[u8]| {
        let (_, frames) = world.publish();
        world.block_ack(positions(came));
        world.settle();
        let numbers = frames.iter().map(|frame| sequence(frame));
        numbers.collect::<Vec<u16>>()
    };
    for number in 0..WINDOW {
        world.taken(number, BE);
    }
    // The window is on the air whole. What lies behind it is past its end, one publication and no more.
    let (_, first) = world.publish();
    assert_eq!(first.len(), usize::from(WINDOW));
    for number in WINDOW..2 * WINDOW {
        world.taken(number, BE);
    }
    assert_eq!(world.take(99, BE), Intake::Wait(Waits::Queue));
    // Its first frame is missed: the window stays at it, and it goes alone.
    world.block_ack(positions(&[1, 2, 3, 4, 5, 6, 7]));
    world.settle();
    assert_eq!(chain(&mut world, &[0]), [0]);
    // The window moves past the whole of it, and the next one goes whole.
    let whole: Vec<u16> = (WINDOW..2 * WINDOW).map(u16::from).collect();
    assert_eq!(chain(&mut world, &[0, 1, 2, 3, 4, 5, 6, 7]), whole);
}

fn other_tid(model: Installed<'_>) {
    let mut world = World::new(model, link());
    world.agree(BE, 64);
    world.agree(WmmUserPriority::UP3, 64);
    world.taken(0, BE);
    // TID 3 has a list of its own and shares best effort's air: it waits
    // while TID 0 has the category's next chain.
    assert_eq!(
        world.take(1, WmmUserPriority::UP3),
        Intake::Wait(Waits::Queue)
    );
    world.taken(2, BE);
    let (went, frames) = world.publish();
    assert_eq!((went, frames.len()), (Went::Aggregate, 2));
    // Beside that chain it is laid, and TID 0 waits.
    world.taken(1, WmmUserPriority::UP3);
    assert_eq!(world.take(3, BE), Intake::Wait(Waits::Queue));
    world.taken(4, WmmUserPriority::UP3);
    world.settle();
    let (went, frames) = world.publish();
    assert_eq!((went, frames.len()), (Went::Aggregate, 2));
    let tids: Vec<u8> = frames.iter().map(|frame| frame[24] & 0xf).collect();
    assert_eq!(tids, [3, 3]);
}

fn key_and_link(model: Installed<'_>) {
    let mut world = World::new(model, link());
    world.rule = RuleIs::Set(InterfaceProtection::Ccmp128(Spp::NotNegotiated));
    assert_eq!(world.take(0, BE), Intake::LeftBehind);
    assert_eq!(world.port.rooms_out().get(), 0, "its buffer is free");
    // An interface that has no rule has no word of its protection, and no data of it is written.
    let ccmp = core::mem::replace(&mut world.rule, RuleIs::Off);
    assert_eq!(world.take(0, BE), Intake::LeftBehind);
    world.rule = ccmp;
    world.key = Some(KeyNumbers::of_new_key(KeySerial::BEFORE_ANY));
    world.taken(1, BE);
    let (went, frames) = world.publish();
    assert_eq!(went, Went::Single);
    let pn = CcmpHeader::new(CcmpPacketNumber::new(1).unwrap(), CcmpKeyId::PAIRWISE).encode();
    let at = IEEE80211_QOS_DATA_HEADER_LEN;
    assert_eq!(frames[0][at..at + CCMP_HEADER_LEN], pn);
    assert_eq!(
        frames[0].len(),
        DataHeaderTemplate::MAX_PREFIX_LEN + PAYLOAD
    );
    world.settle();
    world.taken(3, BE);
    assert_eq!(world.next(BE).get(), 2, "past every frame taken");
    world
        .plane
        .stop(ACCESS_POINT_PEER, &mut world.port, &mut ());
    // The key's numbers are its place's, not the link's.
    let key = world.key.as_ref().unwrap();
    assert_eq!(key.last(), CcmpPacketNumber::new(2).unwrap());
    assert_eq!(world.take(4, BE), Intake::Wait(Waits::Link));
}

fn round_trip(model: Installed<'_>) {
    let mut world = World::new(model, link());
    world.agree(BE, 64);
    for tag in 0..3 {
        world.taken(tag, BE);
    }
    let Some(&link) = world.plane.link_of(ACCESS_POINT_PEER) else {
        panic!("the plane holds its link");
    };
    let mut told = Told::default();
    world
        .plane
        .stop(ACCESS_POINT_PEER, &mut world.port, &mut told);
    assert!(world.listed().is_empty());
    assert_eq!(told.lost, [DataLoss::LeftBehind; 3]);
    // The next link has numbers of its own.
    world
        .plane
        .link(ACCESS_POINT_PEER, linking(link, 7), (), Instant::EPOCH);
    world.taken(3, BE);
    let (went, frames) = world.publish();
    assert_eq!(went, Went::Single);
    assert_eq!(sequence(&frames[0]), 7);
}

fn single(model: Installed<'_>) {
    let mut world = World::new(model, link());
    world.taken(0, BE);
    assert_eq!(
        world.take(1, BE),
        Intake::Wait(Waits::Queue),
        "a TID without agreement lays one MPDU at a time"
    );
    let (went, frames) = world.publish();
    assert_eq!((went, frames.len()), (Went::Single, 1));
    let settled = world.settle();
    assert_eq!((settled.counts, settled.bar), (None, None));
    assert!(matches!(
        settled.lesson,
        Some(RateLesson::Single {
            left: AloneLeft::Delivered(SingleResponse::Ack(_)),
            ..
        })
    ));
    assert_eq!(world.returned_sequences(), [0]);
    assert_eq!(world.plane.window(QueueOf::of_tid(BE)), None);
    // An unanswered single MPDU spent its plan's one transmission: it is
    // dropped, not published again.
    world.taken(1, BE);
    world.publish();
    world.answer(Air::NoAck);
    let settled = world.settle();
    assert_eq!(settled.lost, [DataLoss::RetryLimit]);
    assert!(matches!(
        settled.lesson,
        Some(RateLesson::Single {
            left: AloneLeft::GivenUp,
            ..
        })
    ));
    assert_eq!(world.returned_sequences(), [1]);
    assert!(world.listed().is_empty());
}

fn lone_frame(model: Installed<'_>) {
    let mut world = World::new(model, link());
    world.agree(BE, 64);
    world.taken(0, BE);
    let (went, _) = world.publish();
    assert_eq!(went, Went::Single);
    world.answer(Air::NoAck);
    let settled = world.settle();
    assert_eq!(settled.lost.len(), 1);
    assert_eq!(
        settled.bar.map(|(tid, head)| (tid, head.get())),
        Some((BE, 1))
    );
}

fn agreement_end(model: Installed<'_>) {
    let mut world = World::new(model, link());
    world.agree(BE, 64);
    for tag in 0..3 {
        world.taken(tag, BE);
    }
    world.publish();
    let mut told = Told::default();
    let linked = world.plane.linked_mut(ACCESS_POINT_PEER).unwrap();
    linked.agreement_ended(QueueOf::of_tid(BE).id(), &mut world.port, &mut told);
    assert!(told.lost.is_empty(), "all of it is on the air");
    world.block_ack(positions(&[0]));
    let settled = world.settle();
    assert_eq!(settled.counts, Some((1, 2, 0)));
    assert_eq!(settled.lost, [DataLoss::LeftBehind; 2]);
    assert_eq!(settled.bar, None);
    assert_eq!(world.returned_sequences(), [0, 1, 2], "none goes again");
    // A frame laid after the agreement carries no Retry bit.
    world.taken(3, BE);
    let (_, frames) = world.publish();
    assert_eq!(sequence(&frames[0]), 3);
    assert!(!retried(&frames[0]));
}

fn shared_spaces(model: Installed<'_>) {
    let mut world = World::new(model, link());
    world.agree(BE, 64);
    world.taken(0, BE);
    // The station sends a frame of its own in TID 0's space between two
    // MSDUs: the next MPDU follows it, and both MSDUs, inside the window,
    // go in one aggregate.
    let (linked, own) = world.plane.numbered(ACCESS_POINT_PEER).unwrap();
    assert_eq!(linked.numbers.counter(BE, own).take().get(), 1);
    world.taken(1, BE);
    let (went, frames) = world.publish();
    assert_eq!(went, Went::Aggregate);
    assert_eq!(
        frames.iter().map(|f| sequence(f)).collect::<Vec<_>>(),
        [0, 2]
    );
}

fn spent_key(model: Installed<'_>) {
    let mut world = World::new(model, link());
    world.rule = RuleIs::Set(InterfaceProtection::Ccmp128(Spp::NotNegotiated));
    let mut spent = KeyNumbers::of_new_key(KeySerial::BEFORE_ANY);
    spent.exhaust();
    world.key = Some(spent);
    assert_eq!(
        world.take(7, BE),
        Intake::Refused(IntakeRefusal::PacketNumberExhausted)
    );
    assert!(world.listed().is_empty(), "nothing was laid");
}

fn withdraw_unpublished(model: Installed<'_>) {
    let mut world = World::new(model, link());
    world.agree(BE, 64);
    world.taken(0, BE);
    world.taken(1, BE);
    world.publish();
    world.block_ack(positions(&[0]));
    world.settle();
    world.taken(2, BE);
    // Frame 1 transmitted and kept, frame 2 never sent.
    let withdrawn = world
        .plane
        .withdraw_unpublished(ACCESS_POINT_PEER, &mut world.port, &mut ());
    assert!(world.listed().is_empty());
    let went = BE.select(&withdrawn);
    assert!(went.transmitted);
    assert_eq!(
        went.unsent
            .map(|(oldest, newest, _)| (oldest.get(), newest.get())),
        Some((2, 2))
    );
    assert!(world.plane.link_of(ACCESS_POINT_PEER).is_some());
    world.taken(3, BE);
    let (_, frames) = world.publish();
    assert_eq!(sequence(&frames[0]), 3);
}

/// An aggregate of more frames than its bound admits sends its longest
/// prefix; the rest stay in the book, spent no attempt, and go next.
fn prefix(model: Installed<'_>) {
    // An aggregate of at most 3 000 octets: two subframes of a 1 000-octet
    // payload.
    let mut data = link();
    data.peer.ht = Some(HtLimits {
        spacing: oer_protocols_ieee80211_wire::ht::MinimumMpduStartSpacing::NoRestriction,
        max_length: PsduOctets::new(3_000),
    });
    let mut world = World::new(model, data);
    world.agree(BE, 64);
    for tag in 0..8 {
        assert_eq!(world.offer(&ethernet(tag, 1_000), BE), Intake::Taken(BE));
    }
    let (_, frames) = world.publish();
    let went = frames.len();
    assert_eq!(went, 2, "a prefix of the eight");
    world.answer(Air::NoAck);
    let settled = world.settle();
    // The ones that went are kept for a retry, the others stay unsent.
    assert_eq!(settled.counts, Some((0, 0, went as u8)));
    assert_eq!(world.listed().len(), 8);
    let (_, frames) = world.publish();
    // The frames that went once carry the Retry bit; the rest none.
    let retries = frames.iter().filter(|frame| retried(frame)).count();
    assert_eq!(retries, went.min(frames.len()));
}

/// HT MCS 0 on 20 MHz: 26 bits a 4 us symbol.
fn ht_mcs0() -> PhyRate {
    PhyRate::Ht(
        HtRate::new(
            HtMcs::new(0).unwrap(),
            PpduBandwidth::Mhz20,
            oer_protocols_ieee80211_wire::phy::HtGuardInterval::Normal,
        )
        .unwrap(),
    )
}

/// The aggregate's rate is asked and not used: the two frames do not fit the
/// recipient's length, so the head goes as a single at the single's rate, and
/// the next publication sends the other.
fn second_does_not_fit(model: Installed<'_>) {
    let mut data = link();
    data.peer.ht = data.peer.ht.map(|ht| HtLimits {
        max_length: PsduOctets::new(1_500),
        ..ht
    });
    let mut world = World::new(model, data);
    world.agree(BE, 64);
    for tag in 0..2 {
        assert_eq!(world.offer(&ethernet(tag, 1_000), BE), Intake::Taken(BE));
    }
    for number in 0..2 {
        let (went, frames) = world.publish();
        assert_eq!(went, Went::Single);
        assert_eq!(world.went_at(), PhyRate::Legacy(LegacyRate::Ofdm24M));
        assert_eq!(
            frames.iter().map(|f| sequence(f)).collect::<Vec<_>>(),
            [number]
        );
        world.answer(Air::Ack);
        world.settle();
    }
}

/// Of eight frames of a 1 000-octet payload, `count` go in one aggregate at
/// HT MCS `mcs`, for a recipient of any length.
fn port_length(model: Installed<'_>, mcs: u8, count: usize) {
    let rate = PhyRate::Ht(
        HtRate::new(
            HtMcs::new(mcs).unwrap(),
            oer_protocols_ieee80211_wire::phy::PpduBandwidth::Mhz20,
            oer_protocols_ieee80211_wire::phy::HtGuardInterval::Normal,
        )
        .unwrap(),
    );
    let mut world = World::at(model, link(), rate);
    world.agree(BE, 64);
    for tag in 0..8 {
        assert_eq!(world.offer(&ethernet(tag, 1_000), BE), Intake::Taken(BE));
    }
    let (went, frames) = world.publish();
    assert_eq!((went, frames.len()), (Went::Aggregate, count));
}

/// The model sends 6 500 octets at MCS 6 and 3 000 at MCS 7, its one shorter
/// rate: six subframes and two.
fn port_length_of_the_rate(model: Installed<'_>) {
    port_length(model, 6, 6);
}

fn port_length_of_the_short_rate(model: Installed<'_>) {
    port_length(
        model,
        oer_protocols_ieee80211_testing_model::MODEL_SHORT_AMPDU_MCS.index(),
        2,
    );
}

/// No rate for an aggregate is "no aggregate now": the frames that would have
/// joined go one at a time.
fn no_aggregate_rate(model: Installed<'_>) {
    let mut world = World::new(model, link());
    world.aggregate = None;
    world.agree(BE, 64);
    for tag in 0..3 {
        world.taken(tag, BE);
    }
    let (went, frames) = world.publish();
    assert_eq!((went, frames.len()), (Went::Single, 1));
    assert_eq!(world.listed().len(), 3);
}

/// The time an A-MPDU of `frames` at MCS 0 takes with
/// its BlockAck.
fn air_of(frames: &[Vec<u8>]) -> u64 {
    // Of 538 octets each: 544 with its delimiter and padding.
    assert!(frames.iter().all(|frame| frame.len() + FCS_LEN == 538));
    let octets = frames.len() as u32 * 544 - 2;
    transmission_air(ht_mcs0(), PsduOctets::new(octets), TxResponse::BlockAck)
        .unwrap()
        .as_micros()
}

/// Eight frames of a category at MCS 0, 670 us each: the standard's voice
/// limit, 1 504 us, holds two with their BlockAck, its video limit, 3 008 us,
/// four; best effort's limit is zero, and the PPDU's own longest time bounds
/// it alone, at 5 484 us.
fn txop_limit(model: Installed<'_>) {
    let mut world = World::at(model, link(), ht_mcs0());
    for (tid, count, limit) in [
        (WmmUserPriority::UP6, 2, Some(47 * 32)),
        (VIDEO, 4, Some(94 * 32)),
        (BE, 8, None),
    ] {
        world.agree(tid, 64);
        world.port.set_air(tid.access_category(), Air::Hold);
        for tag in 0..8 {
            assert_eq!(world.offer(&ethernet(tag, 500), tid), Intake::Taken(tid));
        }
        let (went, frames) = world.publish();
        assert_eq!((went, frames.len()), (Went::Aggregate, count), "{tid:?}");
        let Some(limit) = limit else {
            // The eight last longer than any limit above: no limit is not the
            // smallest one.
            assert!(air_of(&frames) > 94 * 32);
            continue;
        };
        assert!(air_of(&frames) <= limit);
        let one_more: Vec<_> = frames.iter().cloned().chain([frames[0].clone()]).collect();
        assert!(air_of(&one_more) > limit);
    }
}

/// The voice limit holds four such frames at MCS 0 of 40 MHz, where it holds two at 20 MHz: four
/// go.
#[test]
fn an_aggregate_at_40_mhz_fills_its_limit_at_40_mhz() {
    let width = oer_protocols_ieee80211_wire::channel::ChannelWidth::Mhz40Above;
    installed_on(width, txop_limit_of_a_wide_rate);
}

fn txop_limit_of_a_wide_rate(model: Installed<'_>) {
    let wide = PhyRate::Ht(
        HtRate::new(
            HtMcs::new(0).unwrap(),
            PpduBandwidth::Mhz40,
            oer_protocols_ieee80211_wire::phy::HtGuardInterval::Normal,
        )
        .unwrap(),
    );
    let mut world = World::at(model, link(), wide);
    let voice = WmmUserPriority::UP6;
    world.agree(voice, 64);
    world.port.set_air(voice.access_category(), Air::Hold);
    for tag in 0..8 {
        assert_eq!(
            world.offer(&ethernet(tag, 500), voice),
            Intake::Taken(voice)
        );
    }
    let (went, frames) = world.publish();
    assert_eq!((went, frames.len()), (Went::Aggregate, 4));
    assert_eq!(world.went_at(), wide);
    let of = |count: u32| {
        let whole = transmission_air(wide, PsduOctets::new(count * 544 - 2), TxResponse::BlockAck);
        whole.unwrap().as_micros()
    };
    assert!(of(4) <= 47 * 32);
    assert!(of(5) > 47 * 32);
}

/// A chain is charged at the rate that it went at, whatever its peer's rates are as it ends: they
/// are of 20 MHz once the radio is to move to such a channel.
#[test]
fn a_chain_is_charged_at_the_rate_that_it_went_at() {
    let width = oer_protocols_ieee80211_wire::channel::ChannelWidth::Mhz40Above;
    installed_on(width, |model| {
        let at = |bandwidth| {
            let normal = oer_protocols_ieee80211_wire::phy::HtGuardInterval::Normal;
            PhyRate::Ht(HtRate::new(HtMcs::new(0).unwrap(), bandwidth, normal).unwrap())
        };
        let (wide, narrow) = (at(PpduBandwidth::Mhz40), at(PpduBandwidth::Mhz20));
        let mut world = World::at(model, link(), wide);
        world.plan = once(wide);
        world.taken(0, BE);
        world.publish();
        world.plan = once(narrow);
        let air = |rate| transmission_air(rate, PSDU, TxResponse::Ack).unwrap();
        assert_ne!(air(wide), air(narrow));
        assert_eq!(world.settle().cost, TxEstimate::Estimated(air(wide)));
    });
}

/// MCS 7 of 20 MHz at the short guard interval: 260 bits a 3.6 us symbol.
fn ht_mcs7_short() -> PhyRate {
    PhyRate::Ht(
        HtRate::new(
            HtMcs::new(7).unwrap(),
            PpduBandwidth::Mhz20,
            oer_protocols_ieee80211_wire::phy::HtGuardInterval::Short,
        )
        .unwrap(),
    )
}

/// Eight short frames, 76 octets each as a subframe, for a recipient that
/// asks 16 us between MPDU starts and takes 440 octets: `count` of them go at
/// `rate`, in an A-MPDU of `octets`, which the attempt is charged for.
fn short_frames(model: Installed<'_>, rate: PhyRate, count: usize, octets: u32) {
    let mut data = link();
    data.peer.ht = Some(HtLimits {
        spacing: oer_protocols_ieee80211_wire::ht::MinimumMpduStartSpacing::Us16,
        max_length: PsduOctets::new(440),
    });
    let mut world = World::at(model, data, rate);
    world.agree(BE, 64);
    for tag in 0..8 {
        assert_eq!(world.offer(&ethernet(tag, 34), BE), Intake::Taken(BE));
    }
    let (went, frames) = world.publish();
    assert_eq!((went, frames.len()), (Went::Aggregate, count));
    let whole = transmission_air(rate, PsduOctets::new(octets), TxResponse::BlockAck).unwrap();
    assert_eq!(world.settle().cost, TxEstimate::Estimated(whole));
}

/// At 72.2 Mb/s 16 us are 145 octets, 148 with whole delimiters: two such
/// and the last subframe are 372 octets, and a fourth frame would make 520.
fn short_frames_fast(model: Installed<'_>) {
    short_frames(model, ht_mcs7_short(), 3, 2 * 148 + 76);
}

/// At 6.5 Mb/s 16 us are 13 octets, which every subframe is longer than:
/// five go in 380 octets, and a sixth would make 456.
fn short_frames_slow(model: Installed<'_>) {
    short_frames(model, ht_mcs0(), 5, 5 * 76);
}

/// The set of a BSS that limits a best effort TXOP to 1.504 ms.
fn limited_best_effort() -> SupportedEdca<ModelCaps> {
    use oer_protocols_ieee80211_wire::extensions::wmm::{
        TxopLimit, WmmAcParameters, WmmParameterSet,
    };
    let standard = WmmParameterSet::WMM_DEFAULT;
    let limited = |category| {
        let of = standard.access_category(category);
        if category == BEST_EFFORT {
            WmmAcParameters {
                txop_limit: TxopLimit::new(47),
                ..of
            }
        } else {
            of
        }
    };
    SupportedEdca::new(EdcaParameterSet::new(
        WmmParameterSet::new(
            standard.parameter_set_count,
            standard.uapsd,
            WmmAccessCategory::ALL.map(limited),
        ),
        oer_protocols_ieee80211_contracts_lower_mac::ByCategory::from_fn(|_| {
            EdcaParameterSet::DEFAULT_MSDU_LIFETIME
        }),
    ))
    .unwrap()
}

/// The recipient lost the first of three, and its BlockAck begins behind it: the frame goes again,
/// marked, and arrives. Nobody is told that it was delivered before.
fn before_the_start(model: Installed<'_>) {
    let mut world = World::new(model, link());
    world.agree(BE, 64);
    for tag in 0..3 {
        world.taken(tag, BE);
    }
    assert_eq!(world.publish().1.len(), 3);
    let second = SequenceNumber::new(1).unwrap();
    let report = oer_protocols_ieee80211_contracts_lower_mac::BlockAckReport::new(second, 0b11);
    world.port.report(report);
    let settled = world.settle();
    assert_eq!((settled.counts, settled.ahead), (Some((2, 0, 1)), Some(1)));
    assert_eq!(world.returned_sequences(), [1, 2]);
    let (went, frames) = world.publish();
    assert!(went == Went::Single && retried(&frames[0]));
    let settled = world.settle();
    assert!(settled.lost.is_empty() && settled.ahead.is_none());
    assert_eq!(world.returned_sequences(), [0]);
}

/// Eight frames are given to the port, whose chain ends as `air` says, and the next takes two of
/// them. Its BlockAck has the bits of the two behind them as well: the recipient may have them only
/// where the eight were on the air. `next` is how many go in each chain after it.
fn bits_behind(model: Installed<'_>, air: Air, next: [usize; 3]) {
    let mut world = World::at(model, link(), ht_mcs0());
    world.agree(BE, 64);
    for tag in 0..8 {
        assert_eq!(world.offer(&ethernet(tag, 500), BE), Intake::Taken(BE));
    }
    assert_eq!(world.publish().1.len(), 8);
    world.contends(limited_best_effort());
    world.answer(air);
    world.settle();
    assert_eq!(world.publish().1.len(), 2);
    let start = SequenceNumber::ZERO;
    world
        .port
        .report(oer_protocols_ieee80211_contracts_lower_mac::BlockAckReport::new(start, 0b1111));
    assert_eq!(world.settle().counts, Some((2, 0, 0)));
    for count in next {
        assert_eq!(world.publish().1.len(), count);
        world.settle();
    }
}

fn bits_behind_denied(model: Installed<'_>) {
    bits_behind(model, Air::Deny, [1, 1, 2]);
}

fn bits_behind_an_unanswered_rts(model: Installed<'_>) {
    bits_behind(model, Air::NoCts, [1, 1, 2]);
}

fn bits_behind_a_miss(model: Installed<'_>) {
    bits_behind(model, Air::NoAck, [2, 2, 2]);
}

/// The access point announces a limit for best effort between two
/// publications: the second is bound by it.
fn txop_limit_changed(model: Installed<'_>) {
    let mut world = World::at(model, link(), ht_mcs0());
    world.agree(BE, 64);
    for tag in 0..8 {
        assert_eq!(world.offer(&ethernet(tag, 500), BE), Intake::Taken(BE));
    }
    assert_eq!(world.publish().1.len(), 8);
    world.contends(limited_best_effort());
    world.answer(Air::NoAck);
    world.settle();
    assert_eq!(world.publish().1.len(), 2);
}

/// An aggregate whose end says it reached no receiver (the air denied before
/// any transmission) spends no attempt of its frames: they outlive as many
/// such ends as the policy has attempts, then go on the air and are
/// delivered.
fn unreached(model: Installed<'_>) {
    let mut link = link();
    link.peer.retry = Some(AggregateRetry { attempts: 2 });
    let mut world = World::new(model, link);
    world.agree(BE, 64);
    for tag in 0..3 {
        world.taken(tag, BE);
    }
    for _ in 0..2 {
        world.publish();
        world.answer(Air::Deny);
        let settled = world.settle();
        assert_eq!(
            settled.counts,
            Some((0, 0, 3)),
            "a denied air spends no attempt"
        );
        assert_eq!(settled.bar, None);
    }
    let (_, frames) = world.publish();
    assert_eq!(frames.len(), 3);
    world.block_ack(FrameSet::prefix(ChainLength::constant::<3>()));
    let settled = world.settle();
    assert_eq!(settled.counts, Some((3, 0, 0)));
    assert_eq!(world.returned_sequences(), [0, 1, 2]);
}

/// A link ends while its frames wait: the next link's publication finds
/// them at the head, withdraws each, left behind, and sends its own.
fn ended_link_head(model: Installed<'_>) {
    let mut world = World::new(model, link());
    world.taken(0, BE);
    let Some(&data) = world.plane.link_of(ACCESS_POINT_PEER) else {
        panic!("the plane holds its link");
    };
    // The chain on the air settles at its end; what waits behind it is the
    // next publication's to withdraw.
    world.publish();
    world.answer(Air::Hold);
    world
        .plane
        .stop(ACCESS_POINT_PEER, &mut world.port, &mut ());
    world
        .plane
        .link(ACCESS_POINT_PEER, linking(data, 1), (), Instant::EPOCH);
    world.answer(Air::Ack);
    let settled = world.settle();
    assert!(
        settled.lesson.is_none(),
        "an ended link's chain teaches nothing"
    );
    assert!(settled.lost.is_empty(), "its frame leaves quietly");
    world.taken(1, BE);
    let (_, frames) = world.publish();
    assert_eq!(
        frames.iter().map(|f| sequence(f)).collect::<Vec<_>>(),
        [1],
        "the new link's frame goes, the old link's not again"
    );
}

/// At the radio's stop the chain the stop ended is settled, every frame of
/// it lost with its fate unknown, and every frame left is withdrawn, left
/// behind: the book holds nothing after.
fn rest_at_stop(model: Installed<'_>) {
    let mut world = World::new(model, link());
    world.agree(BE, 64);
    for tag in 0..2 {
        world.taken(tag, BE);
    }
    world.publish();
    world.taken(2, VIDEO);
    // The radio's stop ended the chain on the air.
    world.answer(Air::NoAck);
    let mut told = Told::default();
    rest_chains::<_, _, 1, MODEL_TX_BYTES, MODEL_TX_BUFFERS>(&mut world.port, &mut told);
    world
        .plane
        .withdraw_unpublished(ACCESS_POINT_PEER, &mut world.port, &mut told);
    assert_eq!(
        told.lost,
        [
            DataLoss::Indeterminate,
            DataLoss::Indeterminate,
            DataLoss::LeftBehind
        ]
    );
    assert!(world.listed().is_empty());
    assert_eq!(world.port.chains_on(BEST_EFFORT), 0);
}

/// An MPDU is its front (the QoS header and LLC/SNAP, 34 octets; IEEE Std
/// 802.11-2024, 9.3.2.1; IETF RFC 1042) and its payload, and its PSDU adds
/// the FCS.
fn mpdu_lengths(model: Installed<'_>) {
    let mut world = World::new(model, link());
    world.taken(0, BE);
    let record = world.port.queued(BEST_EFFORT)[0];
    assert_eq!(record.psdu, PSDU);
    let (_, frames) = world.publish();
    assert_eq!(frames[0].len(), OPEN_FRONT + PAYLOAD);
    assert_eq!(
        frames[0][OPEN_FRONT - 2..OPEN_FRONT],
        0x0800_u16.to_be_bytes()
    );
    assert_eq!(
        frames[0][OPEN_FRONT..],
        ethernet(0, PAYLOAD)[ETHERNET_HEADER_LEN..]
    );
}

/// HE-MCS 7 on 20 MHz, one stream.
fn he() -> PhyRate {
    use oer_protocols_ieee80211_wire::phy::{FecCoding, HeGiLtf, HeMcs, HeRate, SpatialStreams};
    PhyRate::He(
        HeRate::new(
            HeMcs::new(7).unwrap(),
            SpatialStreams::ONE,
            PpduBandwidth::Mhz20,
            HeGiLtf::Ltf2xGi800Ns,
            FecCoding::Bcc,
            oer_protocols_ieee80211_wire::phy::Dcm::NotUsed,
        )
        .unwrap(),
    )
}

/// The link of an access point whose HE Operation names the HE TXOP
/// Duration RTS Threshold `threshold` (64 is 2 ms), or none.
fn he_link(threshold: Option<u16>) -> DataLink<ModelCaps> {
    use oer_protocols_ieee80211_core_upper_mac::protection::TxopRtsThreshold;
    use oer_protocols_ieee80211_wire::he::TxopRtsSaid;
    let open = link();
    DataLink {
        bss: BssData {
            protection: BssProtection {
                he_txop_rts_threshold: threshold.map_or(TxopRtsThreshold::Off, |field| {
                    TxopRtsThreshold::Off.after(TxopRtsSaid::from_field(
                        oer_portable_values_bounded::bits::U16::new(field).unwrap(),
                    ))
                }),
                basic_rates: BasicRates::from_rate_elements(&[0x8c, 0x12, 0x98, 0x24], &[]),
                ..BssProtection::UNPROTECTED
            },
            ..open.bss
        },
        ..open
    }
}

/// The protection of each publication of `frames` MSDUs of the link
/// `link`, its singles and aggregates at `rate`: an aggregate's, or that of each
/// transmission of a single's plan of two stages, the second after the first
/// drew no ACK.
fn publication(
    link: DataLink<ModelCaps>,
    rate: PhyRate,
    frames: u8,
    rts: RtsThreshold,
) -> Vec<Protection> {
    installed(|model| {
        let mut world = World::under(model, link, rate, rts);
        if frames > 1 {
            world.agree(BE, 64);
        }
        for tag in 0..frames {
            world.taken(tag, BE);
        }
        let single = rate;
        world.plan = once(single)
            .then(RetryStage {
                rate: single,
                transmissions: NonZeroU8::MIN,
            })
            .ok()
            .unwrap();
        let (went, _) = world.publish();
        assert_eq!(
            went,
            if frames > 1 {
                Went::Aggregate
            } else {
                Went::Single
            }
        );
        let last = |world: &World<'_>| world.port.published().last().unwrap().protection;
        let mut protections = std::vec![last(&world)];
        if frames == 1 {
            world.answer(Air::NoAck);
            world.settle();
            let (went, _) = world.publish();
            assert_eq!(went, Went::Single);
            protections.push(last(&world));
        }
        protections
    })
}

/// Every HE PPDU of a link, a single, its retry and an aggregate, names the
/// link's color; a PPDU of another format names none.
#[test]
fn an_he_ppdu_names_its_links_color() {
    let color = BssColor::new(42).unwrap();
    for (rate, named) in [(he(), Some(color)), (ht(), None)] {
        for frames in [1, 3] {
            installed(|model| {
                let he = he_link(None);
                let link = DataLink {
                    bss: BssData { color, ..he.bss },
                    ..he
                };
                let mut world = World::at(model, link, rate);
                if frames > 1 {
                    world.agree(BE, 64);
                }
                let single = rate;
                world.plan = once(single)
                    .then(RetryStage {
                        rate: single,
                        transmissions: NonZeroU8::MIN,
                    })
                    .ok()
                    .unwrap();
                for tag in 0..frames {
                    world.taken(tag, BE);
                }
                world.publish();
                if frames == 1 {
                    world.answer(Air::NoAck);
                    world.settle();
                    world.publish();
                }
                let colors: Vec<_> = world.port.published().iter().map(|one| one.color).collect();
                assert_eq!(colors.len(), if frames == 1 { 2 } else { 1 });
                assert!(colors.iter().all(|color| *color == named));
            });
        }
    }
}

/// At the fastest basic rate of [`he_link`].
const RTS: Protection = Protection::RtsCts {
    rate: LegacyRate::Ofdm12M,
};

/// An RTS goes ahead of an exchange that lasts the network's threshold or longer, and of no shorter
/// one: of a single, of its retry and of an aggregate of as many frames as joined it.
#[test]
fn an_rts_goes_ahead_of_an_exchange_as_long_as_the_threshold() {
    let mut seen = [0; 2];
    for units in 1..=8 {
        for frames in 1..=8_u8 {
            let (psdu, response) = match frames {
                1 => (PSDU, TxResponse::Ack),
                more => (aggregate_octets(more.into()), TxResponse::BlockAck),
            };
            // An answer at 12 Mb/s, the network's fastest basic rate, not at 6 as the cost has it.
            let answer = match response {
                TxResponse::BlockAck => 20 + 4 * 6 + 6,
                _ => 20 + 4 * 3 + 6,
            };
            let ppdu = he().max_ppdu_duration(psdu).unwrap();
            let lasts = ppdu.saturating_add(Duration::from_micros(10 + answer));
            let reaches = lasts >= Duration::from_micros(u64::from(units) * 32);
            seen[usize::from(reaches)] += 1;
            let expected = if reaches { RTS } else { Protection::None };
            let went = publication(he_link(Some(units)), he(), frames, RtsThreshold::Off);
            assert_eq!(went.len(), if frames == 1 { 2 } else { 1 });
            assert!(
                went.iter().all(|one| *one == expected),
                "{frames} frames of {lasts:?} at {units} units: {went:?}"
            );
        }
    }
    assert!(seen.iter().all(|cases| *cases > 8), "both sides: {seen:?}");
}

/// A network that names no threshold, or one of the two codes that are no time, asks no RTS.
#[test]
fn without_a_threshold_of_time_nothing_goes_ahead() {
    for threshold in [None, Some(0), Some(1023)] {
        for (rate, frames) in [(he(), 1), (he(), 8), (ht(), 1), (ht(), 8)] {
            let went = publication(he_link(threshold), rate, frames, RtsThreshold::Off);
            assert!(went.iter().all(|one| *one == Protection::None));
        }
    }
}

/// The interface's dot11RTSThreshold is what its image gives: a PSDU to a peer that is longer goes
/// behind an RTS, an MPDU alone and an aggregate by its whole length, and the network's threshold
/// of time stands in its place.
#[test]
fn a_psdu_longer_than_the_interfaces_threshold_goes_behind_an_rts() {
    let octets = PSDU.get();
    let three = aggregate_octets(3).get();
    let at = |octets| RtsThreshold::At(PsduOctets::new(octets));
    let longest = Some(1022);
    for (threshold, rts, frames, expected) in [
        (None, at(octets), 1, Protection::None),
        (None, at(octets - 1), 1, RTS),
        (None, at(three), 3, Protection::None),
        (None, at(three - 1), 3, RTS),
        (None, at(three - 1), 2, Protection::None),
        (longest, at(octets - 1), 1, Protection::None),
        (longest, at(octets - 1), 3, Protection::None),
    ] {
        let went = publication(he_link(threshold), he(), frames, rts);
        assert!(went.iter().all(|one| *one == expected), "{went:?}");
    }
}

/// Behind a control frame at a CCK rate, an RTS or a CTS-to-self, the PPDU goes at 20 MHz, alone
/// and as an aggregate; behind an OFDM one it stays as wide as the channel is. Where the network
/// asks for protection of 40 MHz alone, a PPDU that had to go at 20 needs none.
#[test]
fn a_ppdu_behind_a_cck_frame_goes_at_20_mhz() {
    let mcs = HtMcs::new(7).unwrap();
    let (wide, narrow) = (ht_of(mcs, PpduBandwidth::Mhz40), ht());
    let cck = LegacyRate::Cck11M(oer_protocols_ieee80211_wire::phy::DsssPreamble::Long);
    let cck_basic = BasicRates::from_rate_elements(&[0x82, 0x84, 0x8b, 0x96], &[]);
    let ofdm_basic = he_link(None).bss.protection.basic_rates;
    let erp = ErpProtection::new(
        oer_protocols_ieee80211_wire::protection::ErpInformation::from_bytes([0x03]),
    );
    let none = ErpProtection::NONE;
    use HtProtectionMode as Mode;
    for (erp, ht, basic_rates, rate, protection) in [
        (none, Mode::None, cck_basic, wide, Protection::None),
        (none, Mode::NonHtMixed, ofdm_basic, wide, RTS),
        (none, Mode::TwentyMhz, ofdm_basic, wide, RTS),
        (
            none,
            Mode::NonHtMixed,
            cck_basic,
            narrow,
            Protection::RtsCts { rate: cck },
        ),
        (none, Mode::TwentyMhz, cck_basic, narrow, Protection::None),
        (
            erp,
            Mode::None,
            ofdm_basic,
            narrow,
            Protection::CtsToSelf { rate: cck },
        ),
    ] {
        for frames in [1, 3] {
            let width = oer_protocols_ieee80211_wire::channel::ChannelWidth::Mhz40Above;
            installed_on(width, |model| {
                let mut link = he_link(None);
                link.bss.protection = BssProtection {
                    erp,
                    ht,
                    basic_rates,
                    ..BssProtection::UNPROTECTED
                };
                let mut world = World::at(model, link, wide);
                world.plan = once(wide);
                if frames > 1 {
                    world.agree(BE, 64);
                }
                for tag in 0..frames {
                    world.taken(tag, BE);
                }
                world.publish();
                let went = world.port.published().last().unwrap();
                assert_eq!(went.frames.len(), usize::from(frames));
                assert_eq!((went.rate, went.protection), (rate, protection));
            });
        }
    }
}

/// The network says that it is 20 MHz wide for now, and that it is wide again: the chains go so on
/// the same channel, alone and as an aggregate, and no protection of 40 MHz is asked at 20.
#[test]
fn a_ppdu_is_as_wide_as_the_network_says() {
    let mcs = HtMcs::new(7).unwrap();
    let (wide, narrow) = (ht_of(mcs, PpduBandwidth::Mhz40), ht());
    let width = oer_protocols_ieee80211_wire::channel::ChannelWidth::Mhz40Above;
    for agreed in [false, true] {
        installed_on(width, |model| {
            let mut link = he_link(None);
            link.bss.protection.ht = HtProtectionMode::TwentyMhz;
            let mut world = World::at(model, link, wide);
            world.plan = once(wide);
            if agreed {
                world.agree(BE, 64);
            }
            for (tag, (widest, went)) in [
                (Widest::Channel, (wide, RTS)),
                (Widest::Mhz20, (narrow, Protection::None)),
                (Widest::Channel, (wide, RTS)),
            ]
            .into_iter()
            .enumerate()
            {
                let bss = BssData {
                    widest,
                    ..*world.plane.bss()
                };
                world.plane.follow(bss, &mut world.port);
                world.taken(tag as u8 * 2, BE);
                if agreed {
                    world.taken(tag as u8 * 2 + 1, BE);
                }
                world.publish();
                let last = world.port.published().last().unwrap();
                assert_eq!((last.rate, last.protection), went);
                assert_eq!(last.frames.len(), if agreed { 2 } else { 1 });
                world.settle();
            }
        });
    }
}

/// The originator sends within its window's head and size, and a number a
/// half space or more ahead lies behind the head (IEEE Std 802.11-2024,
/// 10.25.6.7; the border is the recipient's, 10.25.6.6.2, b) and c)).
#[test]
fn a_window_admits_its_size_and_reads_a_half_space_ahead_as_behind() {
    let number = |value| SequenceNumber::new(value).unwrap();
    let window = TxWindow::new(number(4090), BlockAckWindow::constant::<8>());
    assert!(!window.ahead(number(4090)));
    assert!(!window.ahead(number(1)), "the window wraps: 4090 + 7");
    assert!(window.ahead(number(2)), "the first beyond the window");
    let horizon = 4090_u16.wrapping_add(SequenceNumber::HALF_SPACE) % 4096;
    assert!(window.ahead(number(horizon - 1)));
    assert!(
        !window.ahead(number(horizon)),
        "a half space ahead is behind"
    );
}

/// A TID's counter goes back only over a run of never-transmitted numbers
/// that ends at its last draw.
#[test]
fn withdrawn_numbers_rewind_the_counter_only_when_they_are_its_last_draws() {
    let number = |value| SequenceNumber::new(value).unwrap();
    let run = Withdrawn::widen(Some(Withdrawn::widen(None, number(3))), number(4));
    let withdrawn = Withdrawn {
        unsent: Some(run),
        transmitted: false,
    };
    assert_eq!(withdrawn.rewind_to(number(5)), Some(number(3)));
    assert_eq!(withdrawn.rewind_to(number(6)), None, "5 was drawn after");
    let holed = Withdrawn {
        unsent: Some(Withdrawn::widen(
            Some(Withdrawn::widen(None, number(3))),
            number(5),
        )),
        transmitted: false,
    };
    assert_eq!(holed.rewind_to(number(6)), None, "4 was transmitted");
    let none = Withdrawn {
        unsent: None,
        transmitted: true,
    };
    assert_eq!(none.rewind_to(number(6)), None);
}

/// The numbers of links wrap: one that a linked peer still has names no other link, and the one
/// before any names none.
#[test]
fn a_links_number_is_no_other_linked_peers() {
    let mut peers = PlaneRoom::EMPTY;
    let mut plane = DataPlane::<
        ModelCaps,
        (),
        oer_protocols_ieee80211_contracts_lower_mac::AccessPoint,
        3,
    >::new(&mut peers, BssData::unknown(), RtsThreshold::Off);
    let new = || NewLink {
        data: link().peer,
        first: SequenceNumber::ZERO,
    };
    let [a, b, c] = [0, 1, 2].map(|at| PeerOf::of_index(Index::residue(at)));
    // Two that stay, linked first.
    plane.link(a, new(), (), Instant::EPOCH);
    plane.link(b, new(), (), Instant::EPOCH);
    let mut serials = Vec::new();
    for from in [u16::MAX - 1, 0] {
        plane.generation = LinkSerial::of(from);
        plane.link(c, new(), (), Instant::EPOCH);
        serials.push(plane.linked(c).unwrap().serial());
        plane.link(c, new(), (), Instant::EPOCH);
        serials.push(plane.linked(c).unwrap().serial());
    }
    assert_eq!(serials, [u16::MAX, 3, 4, 5].map(LinkSerial::of));
}
