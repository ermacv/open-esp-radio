//! The conformance suite over the model port.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::task::{Wake, Waker};

use oer_portable_time_values::Instant;
use oer_portable_values_bounded::{Index, Length};
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_contracts_lower_mac::life::left_as_it_stands;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AggregateEnd, AggregatePpdu, ChainKey, Channel, ChannelWidth, Contention, Delivery, FrameSet,
    FrontLength, GateNow, InterfaceProtection, InterfaceRole, Joins, Laying, LayoutRights,
    OnChannel, PairwiseAt, PhyRate, PortPools, PortRates, Ppdu, Protection, Publish, Published,
    RadioPort, ReceiveOff, ReceiveRule, RegulatedChannel, Round, RuleNow, RulePlace, Running,
    RxMeta, Seal, Sent, Settlement, SingleAt, SingleEnd, SinglePpdu, SingleResponse, StartPoll,
    Station, StationReceive, StopFrom, StopPoll, StopRight, Stopped, SupportedChannel,
    SupportedFilter, TxOutcome, TxPort,
};
use oer_protocols_ieee80211_testing_conformance as suite;
use oer_protocols_ieee80211_testing_model::{
    AccessPointModel, Air, Anomaly, Fault, HardwareState, InterfaceState, MODEL_JOINED,
    MODEL_PLACES, MODEL_SHORT_AMPDU_MCS, MODEL_TX_BUFFERS, MODEL_TX_BYTES, ModelBlock, ModelCaps,
    ModelPort, ModelRoom, Programmed, Served, Stamp, StationAccessPointModel, StationModel,
    Switched,
};
use oer_protocols_ieee80211_wire::he::BssColor;
use oer_protocols_ieee80211_wire::phy::{HtGuardInterval, HtRate, LegacyRate, PpduBandwidth};
use oer_protocols_ieee80211_wire::qos::WmmAccessCategory;
use oer_protocols_radio_contracts_installation::Mint;

const ANOMALIES: [Anomaly; 5] = [
    Anomaly::MacFatal,
    Anomaly::CompletionStatus,
    Anomaly::WalkerLast,
    Anomaly::NoCompletion,
    Anomaly::DetachStuck,
];

/// The model port the cases run: its records are the suite's tags.
type Port<'id, L> = ModelPort<'id, L, MODEL_PLACES, u8>;

/// The station's model port under the suite's transmit cases, its records
/// the suite's.
type TxPortOf<'id> = ModelPort<'id, StationModel, MODEL_PLACES, suite::transmit::Record>;

fn channel(number: u8) -> SupportedChannel<ModelCaps> {
    SupportedChannel::new(
        oer_protocols_radio_regulatory::TEST_DOMAIN
            .permit(RegulatedChannel::from(
                Channel::ghz2_4(number, ChannelWidth::Mhz20).unwrap(),
            ))
            .unwrap(),
    )
    .unwrap()
}

/// The model's short HT rate.
fn short() -> PhyRate {
    PhyRate::Ht(
        HtRate::new(
            MODEL_SHORT_AMPDU_MCS,
            PpduBandwidth::Mhz20,
            HtGuardInterval::Normal,
        )
        .unwrap(),
    )
}

/// A publication of one single at 6 Mb/s, and the key it names when it is sealed.
struct One<'a, 'c>(&'a OnChannel<'c, ModelCaps>, ChainKey);

/// Publish the head of `category` alone, under `key` when it is sealed.
fn publish_one<L: Served, R: Copy>(
    port: &mut ModelPort<'_, L, MODEL_PLACES, R>,
    category: WmmAccessCategory,
    key: ChainKey,
) -> Published {
    port.on_channel(|port, on| port.publish(category, &mut One(on, key)))
}

/// The first pairwise place of an interface.
const FIRST_KEY: ChainKey = ChainKey::Pairwise(PairwiseAt::at(Index::<1>::FIRST));

impl<'c, R> Publish<'c, R, ModelCaps> for One<'_, 'c> {
    fn contention(&mut self) -> Contention<ModelCaps> {
        suite::transmit::a_contention()
    }

    fn lifetime<'r>(
        &mut self,
        _head: &'r R,
        _rest: impl Iterator<Item = &'r R>,
    ) -> oer_protocols_ieee80211_contracts_lower_mac::RemainingLifetime
    where
        R: 'r,
    {
        suite::transmit::a_lifetime()
    }

    fn first(
        &mut self,
        _head: &R,
        _next: Option<&R>,
    ) -> Option<Ppdu<SinglePpdu<'c, ModelCaps>, AggregatePpdu<'c, ModelCaps>>> {
        let single = SingleAt::Acked(self.0.legacy(LegacyRate::Ofdm6M).any());
        Some(Ppdu::Single(single.in_bss(BssColor::ZERO)))
    }

    fn joins(&mut self, _next: &R) -> Joins {
        Joins::No
    }

    fn protection(&mut self) -> Protection {
        Protection::None
    }

    fn key(&mut self, _head: &R) -> ChainKey {
        self.1
    }
}

/// A settlement every frame leaves: its queue and whether it was
/// acknowledged.
struct Leave {
    category: WmmAccessCategory,
    acknowledged: suite::Acknowledged,
}

impl<R> Settlement<R> for Leave {
    fn frame(&mut self, _record: &mut R) -> Delivery {
        Delivery::Leaves
    }

    fn left(&mut self, record: &mut R) {
        let _ = self.frame(record);
    }

    fn retry(&mut self, _record: &R, _mpdu: &mut [u8]) {}
}

/// Whether the chain `sent` tells of was acknowledged.
fn acknowledged<K, B, D>(sent: &Sent<K, B, D>) -> suite::Acknowledged {
    if let Sent::Single {
        outcome: TxOutcome::Indeterminate(_),
        ..
    }
    | Sent::Aggregate {
        outcome: TxOutcome::Indeterminate(_),
        ..
    } = sent
    {
        return suite::Acknowledged::Unknown;
    }
    if let Sent::Single {
        outcome: TxOutcome::Withdrawn,
        ..
    }
    | Sent::Aggregate {
        outcome: TxOutcome::Withdrawn,
        ..
    } = sent
    {
        return suite::Acknowledged::Withdrawn;
    }
    let yes = match sent {
        Sent::Single { outcome, .. } => matches!(
            outcome,
            TxOutcome::Ended(SingleEnd::Delivered(SingleResponse::Ack(_)))
        ),
        Sent::Aggregate { outcome, .. } => matches!(
            outcome,
            TxOutcome::Ended(AggregateEnd::Delivered { report, .. }) if report.bitmap != 0
        ),
    };
    if yes {
        suite::Acknowledged::Yes
    } else {
        suite::Acknowledged::No
    }
}

struct Model<'id, L: Served = StationModel> {
    port: Port<'id, L>,
    /// The transmit buffers a frame's writer holds.
    lent: Vec<ModelRoom>,
    blocks: Vec<ModelBlock>,
    /// The wakes of the task that polls.
    task: Arc<Wakes>,
}

/// The wakes that a task had since it was asked last.
#[derive(Default)]
struct Wakes(AtomicU32);

impl Wake for Wakes {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

impl<'id, L: Served> suite::Harness<'id, L> for Model<'id, L> {
    type Port = Port<'id, L>;
    type Record = Vec<Programmed>;
    type State = HardwareState;
    type Programmed = Programmed;
    type InterfaceState = InterfaceState;

    fn port(&mut self) -> &mut Self::Port {
        &mut self.port
    }
    fn task(&mut self) -> Waker {
        self.task = Arc::default();
        Waker::from(Arc::clone(&self.task))
    }
    fn asked(&mut self) -> suite::Asked {
        match self.task.0.swap(0, Ordering::SeqCst) {
            0 => suite::Asked::Nothing,
            _ => suite::Asked::ToRun,
        }
    }
    fn channel(&self) -> <Self::Port as RadioPort<'id>>::Channel {
        channel(6)
    }
    fn land(&mut self, bytes: &[u8]) {
        self.port
            .land(bytes, RxMeta::unavailable(channel(6).channel()));
    }
    fn land_long(&mut self, bytes: &[u8]) {
        self.port
            .land_joined(bytes, RxMeta::unavailable(channel(6).channel()));
    }
    fn land_sealed(&mut self, bytes: &[u8]) {
        let meta = RxMeta::unavailable(channel(6).channel());
        let under: Option<Stamp> = self.port.begin_protected(bytes, meta);
        assert!(under.is_none(), "no key of its is there");
        self.port.end_protected();
    }
    fn begin_frame(&mut self, bytes: &[u8]) {
        let meta = RxMeta::unavailable(channel(6).channel());
        let _: Option<Stamp> = self.port.begin_protected(bytes, meta);
    }
    fn end_frame(&mut self) {
        self.port.end_protected();
    }
    type Anomaly = Anomaly;
    fn anomalies(&self) -> Vec<Anomaly> {
        ANOMALIES.to_vec()
    }
    fn raise(&mut self, anomaly: Anomaly) {
        self.port.raise(anomaly);
    }
    fn hold_busy(&mut self) {
        self.port.hold_busy();
    }
    fn fail_start(&mut self) {
        self.port
            .fail_start(oer_protocols_ieee80211_contracts_lower_mac::StartFailure::Mac);
    }
    fn fail_retune(&mut self) {
        self.port.fail_retune();
    }
    fn fail_rf(&mut self) {
        self.port.fail_retune();
    }
    fn hold_life(&mut self) {
        self.port.hold_life();
    }
    fn release_life(&mut self) {
        self.port.release_life();
    }
    fn wait_until(&mut self, at: oer_portable_time_values::Instant) {
        self.port.raise_at(at, Anomaly::NoCompletion);
    }
    fn hold_air(&mut self) {
        for category in WmmAccessCategory::ALL {
            self.port.set_air(category, Air::Hold);
        }
    }
    fn hold_medium(&mut self) {
        for category in WmmAccessCategory::ALL {
            self.port.set_air(category, Air::Waits);
        }
    }
    fn release_air(&mut self) {
        for category in WmmAccessCategory::ALL {
            self.port.set_air(category, Air::Ack);
        }
    }
    fn send<I: InterfaceRole>(&mut self, category: WmmAccessCategory) {
        lay_one::<I, _, _>(&mut self.port, category, Seal::Open, 0);
        assert_eq!(
            publish_one(&mut self.port, category, FIRST_KEY),
            Published::Sent,
            "the frame goes"
        );
    }
    fn settle(&mut self) -> Option<(WmmAccessCategory, suite::Acknowledged)> {
        self.port
            .settle(
                |_| None,
                |category, sent| Leave {
                    category,
                    acknowledged: acknowledged(&sent),
                },
            )
            .map(|leave| (leave.category, leave.acknowledged))
    }
    fn lend(&mut self, what: suite::Lent) {
        match what {
            suite::Lent::Room => {
                let lent = self
                    .port
                    .lend(WmmAccessCategory::Voice, FrontLength::ETHERNET);
                self.lent.push(lent.expect("a buffer is free"));
            }
            suite::Lent::Block => {
                let lent = self.port.lend_block();
                self.blocks.push(lent.expect("a buffer is free"));
            }
        }
    }
    fn written(&mut self) {
        for block in self.blocks.drain(..) {
            self.port.block_unused(block);
        }
        for room in self.lent.drain(..) {
            self.port.unused(room);
        }
    }
    fn chains_on(&self, category: WmmAccessCategory) -> usize {
        self.port.chains_on(category)
    }
    fn record(&self) -> Vec<Programmed> {
        self.port.record().to_vec()
    }
    fn state(&self) -> HardwareState {
        self.port.state()
    }
    fn interface_record<I: InterfaceRole>(&self) -> Vec<Programmed> {
        self.port.interface_record::<I>()
    }
    fn interface_state<I: InterfaceRole>(&self) -> InterfaceState {
        self.port.interface_state::<I>()
    }
    fn shut_gate_use(&self) -> suite::GateUse {
        if self.port.counts().gates_used_open == 0 {
            suite::GateUse::WhileShut
        } else {
            suite::GateUse::WhileOpen
        }
    }
}

/// Run `body` with a fresh installation of the model's station.
fn installed(body: impl for<'id> FnOnce(Model<'id>, suite::Rights<'id, StationModel>)) {
    installed_as::<StationModel>(body);
}

/// Run `body` with a fresh installation of the model of the layout `L`.
fn installed_as<L: Served>(body: impl for<'id> FnOnce(Model<'id, L>, suite::Rights<'id, L>)) {
    installed_past_the_rules::<L>(|mut model, rights| {
        model.port.narrow();
        body(model, rights);
    });
}

/// The same, a round handed whatever lands.
fn installed_past_the_rules<L: Served>(
    body: impl for<'id> FnOnce(Model<'id, L>, suite::Rights<'id, L>),
) {
    let future = core::pin::pin!(left_as_it_stands(async |mint: Mint<'_, PortPools<L>>| {
        let install = mint.into_pools();
        let port = ModelPort::new(install.key, channel(1));
        let model = Model {
            port,
            lent: Vec::new(),
            blocks: Vec::new(),
            task: Arc::default(),
        };
        body(
            model,
            suite::Rights {
                stopped: Some(install.stopped),
                right: install.right,
                data: Some(install.data),
                gate: install.gate,
            },
        );
    }));
    let mut cx = core::task::Context::from_waker(core::task::Waker::noop());
    assert!(core::future::Future::poll(future, &mut cx).is_ready());
}

#[test]
fn every_right_is_in_exactly_one_place() {
    installed(|mut model, rights| suite::every_right_is_in_exactly_one_place(&mut model, rights));
}

#[test]
fn a_second_run_is_as_the_first() {
    installed(|mut model, rights| suite::a_second_run_is_as_the_first(&mut model, rights));
}

/// The case fails on a model whose stop leaves the values the run wrote.
#[test]
#[should_panic(expected = "a stop leaves the state before its start")]
fn a_second_run_is_as_the_first_fails_when_a_stop_leaves_the_values() {
    installed(|mut model, rights| {
        model.port.fault(Fault::StopLeavesValues);
        suite::a_second_run_is_as_the_first(&mut model, rights);
    });
}

#[test]
fn the_indication_holds_until_the_stop() {
    installed(|mut model, rights| suite::the_indication_holds_until_the_stop(&mut model, rights));
}

#[test]
#[should_panic(expected = "the stop that was asked is its answer")]
fn the_indication_fails_when_it_stands_to_the_stops_end() {
    installed(|mut model, rights| {
        model.port.fault(Fault::IndicationToTheEnd);
        suite::the_indication_holds_until_the_stop(&mut model, rights);
    });
}

#[test]
#[should_panic(expected = "a stop ends within its bound")]
fn a_run_fails_when_its_stop_never_ends() {
    installed(|mut model, rights| {
        model.port.fault(Fault::StopNeverEnds);
        suite::every_right_is_in_exactly_one_place(&mut model, rights);
    });
}

#[test]
fn what_rises_asks_whoever_polled_last_to_run() {
    installed(|mut model, rights| {
        suite::what_rises_asks_whoever_polled_last_to_run(&mut model, rights);
    });
}

#[test]
#[should_panic(expected = "a unit that lands asks whoever polled last to run")]
fn what_rises_asks_fails_when_the_port_wakes_nobody() {
    installed(|mut model, rights| {
        model.port.fault(Fault::WakesNobody);
        suite::what_rises_asks_whoever_polled_last_to_run(&mut model, rights);
    });
}

#[test]
fn a_start_a_move_and_a_stop_ask_before_they_go_on() {
    installed(|mut model, rights| {
        suite::a_start_a_move_and_a_stop_ask_before_they_go_on(&mut model, rights);
    });
}

#[test]
#[should_panic(expected = "a start asks as it may go on")]
fn a_start_fails_when_the_port_wakes_nobody() {
    installed(|mut model, rights| {
        model.port.fault(Fault::WakesNobody);
        suite::a_start_a_move_and_a_stop_ask_before_they_go_on(&mut model, rights);
    });
}

#[test]
fn a_deadline_ends_as_it_comes() {
    installed(|mut model, rights| suite::a_deadline_ends_as_it_comes(&mut model, rights));
}

#[test]
#[should_panic(expected = "at its deadline the port says a fact")]
fn a_deadline_fails_when_it_stays() {
    installed(|mut model, rights| {
        model.port.fault(Fault::DeadlineStays);
        suite::a_deadline_ends_as_it_comes(&mut model, rights);
    });
}

#[test]
fn what_an_anomaly_leaves_is_given_or_quiet() {
    installed(|mut model, rights| {
        suite::what_an_anomaly_leaves_is_given_or_quiet(&mut model, rights);
    });
}

#[test]
#[should_panic(expected = "a receive fact that stands has a unit for its round")]
fn what_an_anomaly_leaves_fails_when_the_place_that_saw_it_speaks() {
    installed(|mut model, rights| {
        model.port.fault(Fault::SeerSpeaks);
        suite::what_an_anomaly_leaves_is_given_or_quiet(&mut model, rights);
    });
}

/// The record of a run names the gate's opening and its closing, in their order.
#[test]
fn the_gates_opening_and_closing_are_in_the_record() {
    installed(|mut model, mut rights| {
        use suite::Harness as _;
        let starting = model.port.start(
            rights.stopped.take().expect("the radio is stopped"),
            channel(6),
            suite::NOW,
        );
        let mut cx = core::task::Context::from_waker(core::task::Waker::noop());
        let Ok(StartPoll::Running(running)) = model.port.poll_start(starting, &mut cx, suite::NOW)
        else {
            panic!("the start runs the radio");
        };
        let gate = |model: &Model<'_>| -> Vec<Programmed> {
            let gate = |step: &Programmed| matches!(step, Programmed::Gate(_));
            model.record().into_iter().filter(gate).collect()
        };
        let GateNow::Shut(shut) = rights.gate.now() else {
            panic!("the gate is shut");
        };
        let open = shut.open(&mut model.port, &running);
        assert_eq!(gate(&model), [Programmed::Gate(Switched::On)]);
        let closing = open.begin_close(&mut model.port, suite::NOW);
        assert!(closing.poll(&mut model.port, suite::NOW).is_ok());
        assert_eq!(
            gate(&model),
            [
                Programmed::Gate(Switched::On),
                Programmed::Gate(Switched::Off)
            ]
        );
    });
}

#[test]
fn a_failed_start_answers_its_indication() {
    installed(|mut model, rights| {
        suite::a_failed_start_answers_its_indication(&mut model, rights);
    });
}

#[test]
fn the_receive_fact_stands_while_a_round_has_work() {
    installed(|mut model, rights| {
        suite::the_receive_fact_stands_while_a_round_has_work(&mut model, rights);
    });
    // A service of the ring that stages one unit: a place is free after each round but the last.
    installed(|mut model, rights| {
        model.port.set_frontier(1);
        suite::the_receive_fact_stands_while_a_round_has_work(&mut model, rights);
    });
}

#[test]
fn a_loan_that_frees_the_only_place_is_told() {
    installed(|mut model, rights| {
        suite::a_loan_that_frees_the_only_place_is_told(&mut model, rights)
    });
}

#[test]
fn a_ring_that_stands_goes_on_as_a_loan_comes_home() {
    installed(|mut model, rights| {
        suite::a_ring_that_stands_goes_on_as_a_loan_comes_home(&mut model, rights, 6);
    });
}

#[test]
fn a_loan_that_nobody_waits_for_asks_nobody() {
    installed(|mut model, rights| {
        suite::a_loan_that_nobody_waits_for_asks_nobody(&mut model, rights);
    });
}

#[test]
#[should_panic(expected = "who asked for the memory is asked to run")]
fn a_loan_that_a_stop_waits_for_fails_when_loans_wake_nobody() {
    installed(|mut model, rights| {
        model.port.fault(Fault::LoansWakeNobody);
        suite::a_loan_that_a_stop_waits_for_is_told(&mut model, rights);
    });
}

#[test]
fn a_loan_that_a_stop_waits_for_is_told() {
    installed(|mut model, rights| suite::a_loan_that_a_stop_waits_for_is_told(&mut model, rights));
}

#[test]
fn a_unit_that_found_no_free_place_is_told_behind_the_round() {
    installed(|mut model, rights| {
        suite::a_unit_that_found_no_free_place_is_told_behind_the_round(&mut model, rights);
    });
    // A service of the ring that stages one unit: a place is free after each round but the last.
    installed(|mut model, rights| {
        model.port.set_frontier(1);
        suite::a_unit_that_found_no_free_place_is_told_behind_the_round(&mut model, rights);
    });
}

#[test]
fn the_transmit_fact_stands_until_the_settlement() {
    installed(|mut model, rights| {
        suite::the_transmit_fact_stands_until_the_settlement(&mut model, rights);
    });
}

#[test]
fn a_unit_is_in_one_place() {
    installed(|mut model, rights| suite::a_unit_is_in_one_place(&mut model, rights));
}

#[test]
fn a_frame_of_several_buffers_is_handed_joined() {
    installed(|mut model, rights| {
        suite::a_frame_of_several_buffers_is_handed_joined(&mut model, rights, 200, MODEL_JOINED);
    });
}

#[test]
fn a_ring_that_stands_for_a_joined_unit_goes_on_as_a_loan_comes_home() {
    installed(|mut model, rights| {
        suite::a_ring_that_stands_for_a_joined_unit_goes_on_as_a_loan_comes_home(
            &mut model,
            rights,
            200,
            MODEL_JOINED,
        );
    });
}

#[test]
fn the_last_joined_unit_is_not_for_the_network() {
    installed(|mut model, rights| {
        suite::the_last_joined_unit_is_not_for_the_network(&mut model, rights, 200, MODEL_JOINED);
    });
}

#[test]
fn a_buffer_being_written_keeps_the_memory_out() {
    installed(|mut model, rights| {
        suite::a_buffer_being_written_keeps_the_memory_out(&mut model, rights);
    });
}

#[test]
fn a_sealed_frame_is_not_said_to_be_verified() {
    installed(|mut model, rights| {
        suite::a_sealed_frame_is_not_said_to_be_verified(&mut model, rights);
    });
}

#[test]
fn a_unit_says_whether_its_key_is_still_there() {
    installed(|mut model, rights| {
        suite::a_unit_says_whether_its_key_is_still_there(&mut model, rights);
    });
}

/// The case fails on a port that says of every unit that its key is there.
#[test]
#[should_panic(expected = "it began before the write")]
fn a_unit_says_whether_its_key_is_still_there_fails_when_every_key_is_present() {
    installed(|mut model, rights| {
        model.port.fault(Fault::EveryKeyPresent);
        suite::a_unit_says_whether_its_key_is_still_there(&mut model, rights);
    });
}

#[test]
fn a_dropped_unit_keeps_its_place_until_the_stop() {
    installed(|mut model, rights| {
        suite::a_dropped_unit_keeps_its_place_until_the_stop(&mut model, rights);
    });
}

#[test]
fn a_round_services_the_ring_once() {
    installed(|mut model, rights| {
        suite::a_round_services_the_ring_once(&mut model, rights, MODEL_PLACES, |model| {
            model.port.counts().services
        });
    });
}

#[test]
fn an_unclassifiable_frame_goes_back_at_its_staging() {
    installed(|mut model, rights| {
        suite::an_unclassifiable_frame_goes_back_at_its_staging(&mut model, rights, |model| {
            model.port.counts().dropped
        });
    });
}

#[test]
fn the_gates_closing_waits_for_the_air() {
    installed(|mut model, rights| suite::the_gates_closing_waits_for_the_air(&mut model, rights));
}

#[test]
fn a_closing_gate_takes_back_what_waits_for_the_air() {
    installed(|mut model, rights| {
        suite::a_closing_gate_takes_back_what_waits_for_the_air(&mut model, rights)
    });
}

#[test]
fn a_radio_sleeps_and_wakes_as_it_was() {
    installed(|mut model, rights| suite::a_radio_sleeps_and_wakes_as_it_was(&mut model, rights));
}

#[test]
fn a_retune_begins_under_a_gate_the_port_shut() {
    installed(|mut model, rights| {
        suite::a_retune_begins_under_a_gate_the_port_shut(&mut model, rights)
    });
}

#[test]
fn a_stop_ends_everything_on_the_air() {
    installed(|mut model, rights| suite::a_stop_ends_everything_on_the_air(&mut model, rights));
}

/// The case fails on a model whose stop leaves the chains on the air.
#[test]
#[should_panic(expected = "the stop ended what was on the air")]
fn a_stop_ends_everything_on_the_air_fails_when_the_stop_leaves_them() {
    installed(|mut model, rights| {
        model.port.fault(Fault::StopLeavesChains);
        suite::a_stop_ends_everything_on_the_air(&mut model, rights);
    });
}

/// The model's run, which starts at once.
fn started<'id, L: Served>(model: &mut Model<'id, L>, stopped: Stopped<'id>) -> Running<'id> {
    let mut cx = core::task::Context::from_waker(core::task::Waker::noop());
    let starting = model.port.start(stopped, channel(1), Instant::EPOCH);
    let Ok(StartPoll::Running(running)) = model.port.poll_start(starting, &mut cx, Instant::EPOCH)
    else {
        panic!("the model starts at once");
    };
    running
}

/// Our interface's rule set on the model's port, whatever its radio does.
fn sets_a_rule<'id>(port: &mut Port<'id, StationModel>, off: ReceiveOff<'id, Station>) {
    let mut place = RulePlace::new(off);
    let RuleNow::Off(off) = place.now() else {
        panic!("a new place holds no rule");
    };
    let own = oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new([2, 0, 0, 0, 0, 1]));
    let _ = off.set(
        port,
        own.unwrap(),
        &StationReceive::OtherBssManagement,
        InterfaceProtection::Open,
    );
}

/// A write of a radio that was never started is lost in a port of a chip: here it ends the test.
#[test]
#[should_panic(expected = "does not run: Stopped")]
fn a_write_before_a_start_ends_the_test() {
    installed(|mut model, rights| {
        sets_a_rule(
            &mut model.port,
            rights.data.expect("the rights are home").receive,
        );
    });
}

/// So does one of a radio whose start is not confirmed.
#[test]
#[should_panic(expected = "does not run: Starting")]
fn a_write_while_a_start_goes_on_ends_the_test() {
    installed(|mut model, rights| {
        let stopped = rights.stopped.expect("the radio is stopped");
        let _starting = model.port.start(stopped, channel(1), Instant::EPOCH);
        sets_a_rule(
            &mut model.port,
            rights.data.expect("the rights are home").receive,
        );
    });
}

/// A round that got nothing of the ring does not service it again.
#[test]
fn an_empty_ring_is_serviced_once_a_round_too() {
    installed_past_the_rules::<StationModel>(|mut model, rights| {
        let _run = started(&mut model, rights.stopped.expect("the radio is stopped"));
        for landed in 0..3 {
            for _ in 0..landed {
                let mut frame = [0; 40];
                frame[..2].copy_from_slice(&[0x08, 0x02]);
                model
                    .port
                    .land(&frame, RxMeta::unavailable(channel(1).channel()));
            }
            let before = model.port.counts().services;
            let mut round = Round::open(&mut model.port, Instant::EPOCH);
            let given = (0..landed + 2)
                .filter_map(|_| round.staged().map(|unit| round.release(unit)))
                .count();
            assert_eq!(given, landed);
            let _ = round.close();
            assert_eq!(model.port.counts().services, before + 1);
        }
    });
}

/// An access point of two clients: each client's key goes alone.
#[test]
fn a_clients_key_goes_alone() {
    installed_as::<AccessPointModel<2>>(|mut model, rights| {
        suite::a_clients_key_goes_alone(&mut model, rights);
    });
}

/// The station's receive rule, set, changed and ended.
#[test]
fn the_receive_rule_is_a_right() {
    installed(|mut model, rights| {
        let bss =
            oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new([2, 0, 0, 0, 0, 9]))
                .unwrap();
        let filter = SupportedFilter::<ModelCaps, Station>::new(ReceiveRule::BSS_MEMBER).unwrap();
        suite::the_receive_rule_is_a_right(
            &mut model,
            rights,
            oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new([2, 0, 0, 0, 0, 1]))
                .unwrap(),
            StationReceive::OtherBssManagement,
            StationReceive::Bss {
                network: oer_protocols_ieee80211_wire::multiple_bssid::NamedBss::alone(bss)
                    .unwrap(),
                filter,
            },
        );
    });
}

/// Each place written, an anomaly indicated or none, and a stop: every
/// place comes to rest from the stopped radio, the hardware as before.
#[test]
fn a_stop_takes_every_place_in_any_state() {
    installed(|mut model, rights| {
        suite::a_stop_takes_every_place_in_any_state(
            &mut model,
            rights,
            oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new([2, 0, 0, 0, 0, 1]))
                .unwrap(),
            StationReceive::OtherBssManagement,
        );
    });
}

/// The settings of the case of a station and an access point together.
fn two_interfaces() -> suite::TwoInterfaces<ModelCaps> {
    let address = |last: u8| {
        oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new([2, 0, 0, 0, 0, last]))
            .unwrap()
    };
    suite::TwoInterfaces {
        station: address(1),
        station_rule: StationReceive::Bss {
            network: oer_protocols_ieee80211_wire::multiple_bssid::NamedBss::alone(address(9))
                .unwrap(),
            filter: SupportedFilter::<ModelCaps, Station>::new(ReceiveRule::BSS_MEMBER).unwrap(),
        },
        access_point: address(9),
        access_point_rule: oer_protocols_ieee80211_contracts_lower_mac::AccessPointReceive {
            filter: SupportedFilter::<
                ModelCaps,
                oer_protocols_ieee80211_contracts_lower_mac::AccessPoint,
            >::new(ReceiveRule::BSS_MEMBER)
            .unwrap(),
        },
        client: address(3),
    }
}

/// A station and an access point on one radio: the station is taken down
/// and set up again while the access point runs.
#[test]
fn one_stops_while_the_other_runs() {
    installed_as::<StationAccessPointModel<2>>(|mut model, rights| {
        suite::one_stops_while_the_other_runs(&mut model, rights, two_interfaces());
    });
}

/// A sealed frame that the port has no key for is its header alone, and by the rule that asks for it.
#[test]
fn a_frame_without_a_key_is_its_header_alone() {
    let asks = oer_protocols_ieee80211_contracts_lower_mac::AccessPointReceive {
        filter: SupportedFilter::new(ReceiveRule::BSS_MEMBER.union(ReceiveRule::Keyless.set()))
            .unwrap(),
    };
    installed_as::<StationAccessPointModel<2>>(|mut model, rights| {
        suite::a_frame_without_a_key_is_its_header_alone(
            &mut model,
            rights,
            two_interfaces(),
            asks,
        );
    });
}

/// The case fails on a model whose key removal takes the other
/// interface's keys.
#[test]
#[should_panic(expected = "the access point holds what it held")]
fn one_stops_while_the_other_runs_fails_when_a_removal_takes_the_others_keys() {
    installed_as::<StationAccessPointModel<2>>(|mut model, rights| {
        model.port.fault(Fault::RemovalClearsOtherKeys);
        suite::one_stops_while_the_other_runs(&mut model, rights, two_interfaces());
    });
}

/// The case fails on a model whose agreement's end clears the other
/// interface's agreements.
#[test]
#[should_panic(expected = "the access point holds what it held")]
fn one_stops_while_the_other_runs_fails_when_an_end_takes_the_others_agreements() {
    installed_as::<StationAccessPointModel<2>>(|mut model, rights| {
        model.port.fault(Fault::EndClearsOtherAgreements);
        suite::one_stops_while_the_other_runs(&mut model, rights, two_interfaces());
    });
}

/// The case fails on a model whose rule's end leaves the rule set.
#[test]
#[should_panic(expected = "the station taken down holds nothing in the hardware")]
fn one_stops_while_the_other_runs_fails_when_an_ended_rule_stays() {
    installed_as::<StationAccessPointModel<2>>(|mut model, rights| {
        model.port.fault(Fault::EndLeavesReceive);
        suite::one_stops_while_the_other_runs(&mut model, rights, two_interfaces());
    });
}

/// The case fails on a model whose access point's TSF runs on behind its stop.
#[test]
#[should_panic(expected = "the access point taken down holds nothing in the hardware")]
fn one_stops_while_the_other_runs_fails_when_a_stopped_tsf_runs_on() {
    installed_as::<StationAccessPointModel<2>>(|mut model, rights| {
        model.port.fault(Fault::TsfRunsOn);
        suite::one_stops_while_the_other_runs(&mut model, rights, two_interfaces());
    });
}

/// The case of a client's key fails on a model whose removal of one
/// client's key takes the other's.
#[test]
#[should_panic(
    expected = "the removal of the first client's key left the second client's as it was"
)]
fn a_clients_key_goes_alone_fails_when_a_removal_takes_the_others_keys() {
    installed_as::<AccessPointModel<2>>(|mut model, rights| {
        model.port.fault(Fault::RemovalClearsOtherKeys);
        suite::a_clients_key_goes_alone(&mut model, rights);
    });
}

/// The case of the receive rule fails on a model whose rule's end leaves
/// it set.
#[test]
#[should_panic(expected = "an ended rule leaves the hardware as before its setting")]
fn the_receive_rule_is_a_right_fails_when_an_ended_rule_stays() {
    installed(|mut model, rights| {
        model.port.fault(Fault::EndLeavesReceive);
        let bss =
            oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new([2, 0, 0, 0, 0, 9]))
                .unwrap();
        let filter = SupportedFilter::<ModelCaps, Station>::new(ReceiveRule::BSS_MEMBER).unwrap();
        suite::the_receive_rule_is_a_right(
            &mut model,
            rights,
            oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new([2, 0, 0, 0, 0, 1]))
                .unwrap(),
            StationReceive::OtherBssManagement,
            StationReceive::Bss {
                network: oer_protocols_ieee80211_wire::multiple_bssid::NamedBss::alone(bss)
                    .unwrap(),
                filter,
            },
        );
    });
}

/// The facts' cases fail on a model whose poll takes what it says.
#[test]
#[should_panic(expected = "units wait")]
fn the_receive_fact_fails_when_a_poll_takes_it() {
    installed(|mut model, rights| {
        model.port.fault(Fault::FactsOnce);
        suite::the_receive_fact_stands_while_a_round_has_work(&mut model, rights);
    });
}

/// See [`the_receive_fact_fails_when_a_poll_takes_it`].
#[test]
#[should_panic(expected = "it ended and is not settled")]
fn the_transmit_fact_fails_when_a_poll_takes_it() {
    installed(|mut model, rights| {
        model.port.fault(Fault::FactsOnce);
        suite::the_transmit_fact_stands_until_the_settlement(&mut model, rights);
    });
}

/// A queue that does not let its chain go raises the indication at the settlement, and its
/// chain raises nothing from there: no section can take it. The stop's reset frees it.
#[test]
fn a_chain_that_is_stuck_raises_no_fact() {
    transmitting(|model, _| {
        let facts = |model: &mut TxModel<'_>| {
            use oer_protocols_ieee80211_contracts_lower_mac::PortWake;
            let mut cx = core::task::Context::from_waker(core::task::Waker::noop());
            let facts = model.port.poll_facts(&mut cx, suite::NOW);
            (facts.tx.is_raised(), facts.needs_stop.is_raised())
        };
        model.port.fault(Fault::DetachStuck);
        model.port.set_air(WmmAccessCategory::Voice, Air::Ack);
        send_one(model, WmmAccessCategory::Voice, None);
        assert_eq!(facts(model), (true, false));
        assert_eq!(settle_one(model), None);
        assert_eq!(facts(model), (false, true));
    });
}

/// The model's state key changes with what the hardware holds: a search
/// that merges equal states merges no two different ones.
#[test]
fn the_state_key_changes_with_the_hardware() {
    port_of::<MODEL_PLACES>(|mut port| {
        let before = port.state_key();
        port.set_air(
            oer_protocols_ieee80211_wire::qos::WmmAccessCategory::Voice,
            Air::Hold,
        );
        let held = port.state_key();
        assert_ne!(before, held, "an air the hardware holds is state");
        port.land(
            &suite::data_mpdu(20),
            RxMeta::unavailable(channel(6).channel()),
        );
        assert_ne!(held, port.state_key(), "a frame on the ring is state");
    });
}

/// A port of `PLACES` staging places of a fresh installation of the
/// model's station, running, to `body`.
fn port_of<const PLACES: usize>(body: impl for<'id> FnOnce(ModelPort<'id, StationModel, PLACES>)) {
    let future = core::pin::pin!(left_as_it_stands(
        async |mint: Mint<'_, PortPools<StationModel>>| {
            let install = mint.into_pools();
            let mut port = ModelPort::new(install.key, channel(1));
            let mut cx = core::task::Context::from_waker(core::task::Waker::noop());
            let starting = port.start(install.stopped, channel(1), suite::NOW);
            match port.poll_start(starting, &mut cx, suite::NOW) {
                Ok(StartPoll::Running(_running)) => {
                    body(port);
                    true
                }
                Ok(StartPoll::Pending(_)) | Err(_) => false,
            }
        }
    ));
    let mut cx = core::task::Context::from_waker(core::task::Waker::noop());
    assert_eq!(
        core::future::Future::poll(future, &mut cx),
        core::task::Poll::Ready(true),
        "the model's start runs the radio"
    );
}

/// The model's transmit side under the suite's transmit cases: a running
/// installation of the station, its stop's right kept for the stop lever.
struct TxModel<'id> {
    port: TxPortOf<'id>,
    right: StopRight<'id>,
    /// The running radio: the stop lever takes it and the start that
    /// follows gives it back.
    running: Option<Running<'id>>,
    /// The publications [`suite::transmit::TxHarness::went`] has read.
    read: usize,
    /// The publications [`suite::transmit::TxHarness::contended`] has
    /// read.
    contended: usize,
}

impl<'id> suite::transmit::TxHarness<MODEL_TX_BYTES, MODEL_TX_BUFFERS> for TxModel<'id> {
    type Port = TxPortOf<'id>;
    type Caps = ModelCaps;

    fn port(&mut self) -> &mut Self::Port {
        &mut self.port
    }
    fn on_channel<R>(
        &mut self,
        call: impl for<'c> FnOnce(&mut Self::Port, &OnChannel<'c, ModelCaps>) -> R,
    ) -> R {
        self.port.on_channel(call)
    }
    fn aggregate_rate(&self) -> PhyRate {
        short()
    }
    fn contention(&self) -> Contention<ModelCaps> {
        suite::transmit::a_contention()
    }
    fn contended(&mut self) -> Vec<suite::transmit::Contended> {
        let published = self.port.published();
        let contended = published[self.contended..]
            .iter()
            .map(|publication| suite::transmit::Contended {
                aifsn: publication.aifsn,
                backoff: publication.backoff,
                lifetime: publication.lifetime,
            })
            .collect();
        self.contended = published.len();
        contended
    }
    type Hardware = WmmAccessCategory;
    fn hardware(&self, category: WmmAccessCategory) -> WmmAccessCategory {
        category
    }
    fn hold(&mut self, category: WmmAccessCategory) {
        self.port.set_air(category, Air::Hold);
    }
    fn answer(&mut self, category: WmmAccessCategory, answer: suite::transmit::Answer) {
        let air = match answer {
            suite::transmit::Answer::Ack => Air::Ack,
            suite::transmit::Answer::Nothing => Air::NoAck,
        };
        self.port.set_air(category, air);
    }
    fn acknowledge(&mut self, frames: FrameSet) {
        self.port.acknowledge(frames);
    }
    fn went(&mut self) -> Vec<Vec<Vec<u8>>> {
        let published = self.port.published();
        let went = published[self.read..]
            .iter()
            .map(|publication| publication.frames.clone())
            .collect();
        self.read = published.len();
        went
    }
    type Key = ChainKey;
    fn key(&self, key: ChainKey) -> ChainKey {
        key
    }
    fn went_under(&mut self) -> Vec<ChainKey> {
        let went = &self.port.published()[self.read..];
        went.iter()
            .filter_map(|went| went.sealed)
            .map(|sealed| sealed.key)
            .collect()
    }
    fn chains_on(&self, hardware: WmmAccessCategory) -> usize {
        self.port.chains_on(hardware)
    }
    fn stop(&mut self) {
        let mut cx = core::task::Context::from_waker(core::task::Waker::noop());
        let running = self.running.take().expect("the radio runs");
        let mut stopping = self.port.stop(&mut self.right, StopFrom::Running(running));
        let stopped = loop {
            match self.port.poll_stop(stopping, &mut cx, suite::NOW) {
                StopPoll::Stopped(stopped) => break stopped,
                StopPoll::Pending(again) => stopping = again,
            }
        };
        let starting = self.port.start(stopped, channel(1), suite::NOW);
        match self.port.poll_start(starting, &mut cx, suite::NOW) {
            Ok(StartPoll::Running(running)) => self.running = Some(running),
            Ok(StartPoll::Pending(_)) | Err(_) => panic!("the model's start runs the radio"),
        }
    }
}

/// Run `body` with the model's transmit side, its radio running, and the
/// station's rights.
fn transmitting(body: impl for<'id> FnOnce(&mut TxModel<'id>, LayoutRights<'id, StationModel>)) {
    let future = core::pin::pin!(left_as_it_stands(
        async |mint: Mint<'_, PortPools<StationModel>>| {
            let install = mint.into_pools();
            let mut port = ModelPort::new(install.key, channel(1));
            let mut cx = core::task::Context::from_waker(core::task::Waker::noop());
            let starting = port.start(install.stopped, channel(1), suite::NOW);
            let Ok(StartPoll::Running(running)) = port.poll_start(starting, &mut cx, suite::NOW)
            else {
                return false;
            };
            let mut model = TxModel {
                port,
                right: install.right,
                running: Some(running),
                read: 0,
                contended: 0,
            };
            body(&mut model, install.data);
            true
        }
    ));
    let mut cx = core::task::Context::from_waker(core::task::Waker::noop());
    assert_eq!(
        core::future::Future::poll(future, &mut cx),
        core::task::Poll::Ready(true),
        "the model's start runs the radio"
    );
}

/// Lay the suite's QoS Data frame on `category` with `seal` and `record`: a front and
/// no payload.
fn lay_one<I: InterfaceRole, L: Served, R: Copy>(
    port: &mut ModelPort<'_, L, MODEL_PLACES, R>,
    category: WmmAccessCategory,
    seal: Seal,
    record: R,
) {
    let front = FrontLength::constant::<{ suite::QOS_DATA.len() }>();
    let room = port.lend(category, front).expect("a buffer is free");
    let laid = port.lay::<I, ()>(room, |_, mut front| {
        let octets = front.octets();
        octets.copy_from_slice(&suite::QOS_DATA);
        if seal != Seal::Open {
            octets[1] |= 0x40;
        }
        Ok(Laying {
            seal,
            record,
            length: Length::new(octets.len()).unwrap(),
        })
    });
    assert_eq!(laid, Ok(()));
}

/// Lay one frame of the station's on `category`, sealed when there is a key of it, and publish
/// it as a single that names the key.
fn send_one(model: &mut TxModel<'_>, category: WmmAccessCategory, key: Option<ChainKey>) {
    let record = suite::transmit::Record::laid(7);
    let seal = key.map_or(Seal::Open, |_| Seal::Ccmp128);
    lay_one::<Station, _, _>(&mut model.port, category, seal, record);
    assert_eq!(
        publish_one(&mut model.port, category, key.unwrap_or(FIRST_KEY)),
        Published::Sent,
        "the frame goes"
    );
}

/// Settle one ended chain, its frames leaving: the queue it names.
fn settle_one(model: &mut TxModel<'_>) -> Option<WmmAccessCategory> {
    model
        .port
        .settle(
            |_| None,
            |category, _sent| Leave {
                category,
                acknowledged: suite::Acknowledged::No,
            },
        )
        .map(|leave| leave.category)
}

/// Every transmit case of the suite, one after the other on one port.
#[test]
fn every_transmit_case() {
    transmitting(|model, _| suite::transmit::every_case(model));
}

/// The busy case fails on a model that puts every chain on best effort:
/// voice's chain goes on a queue the air answers, and ends while held.
#[test]
#[should_panic(expected = "a chain on the air does not settle")]
fn a_busy_queue_fails_when_the_model_puts_every_chain_on_one() {
    transmitting(|model, _| {
        model.port.fault(Fault::ChainsOnBestEffort);
        suite::transmit::a_busy_queue_gives_nothing(model);
    });
}

/// The stop case fails on a model whose stop leaves the chains on the air.
#[test]
#[should_panic(expected = "the ended chain settles once")]
fn a_stop_ends_the_air_fails_when_the_stop_leaves_the_chains() {
    transmitting(|model, _| {
        model.port.fault(Fault::StopLeavesChains);
        suite::transmit::a_stop_ends_the_air_and_drops_nothing(model);
    });
}

/// The kept frame's case fails on a model that puts it last.
#[test]
#[should_panic(expected = "the kept frame is the head")]
fn a_kept_frame_fails_when_the_model_puts_it_last() {
    transmitting(|model, _| {
        model.port.fault(Fault::KeptGoesLast);
        suite::transmit::a_kept_frame_stays_at_the_front_as_rewritten(model);
    });
}

/// The kept frame's case fails on a model that loses its rewrite.
#[test]
#[should_panic(expected = "the kept frame goes with its rewrite")]
fn a_kept_frame_fails_when_the_model_loses_its_rewrite() {
    transmitting(|model, _| {
        model.port.fault(Fault::RewriteLost);
        suite::transmit::a_kept_frame_stays_at_the_front_as_rewritten(model);
    });
}

/// The kept frame's case fails on a model that loses its settlement's
/// write into the record.
#[test]
#[should_panic(expected = "the kept frame's record holds what its settlement wrote")]
fn a_kept_frame_fails_when_the_model_loses_its_record() {
    transmitting(|model, _| {
        model.port.fault(Fault::RecordUnwritten);
        suite::transmit::a_kept_frame_stays_at_the_front_as_rewritten(model);
    });
}

/// The disowned buffer's case fails on a model whose queue keeps its buffers.
#[test]
#[should_panic(expected = "it begins anew")]
fn a_disowned_buffer_fails_when_its_queue_keeps_it() {
    transmitting(|model, _| {
        model.port.fault(Fault::DisownForgotten);
        suite::transmit::a_disowned_buffer_is_nobodys(model);
    });
}

/// The first case fails on a model that does not let an ended chain go.
#[test]
#[should_panic(expected = "one chain ended")]
fn a_frame_goes_as_it_was_laid_fails_when_the_chain_is_stuck() {
    transmitting(|model, _| {
        model.port.fault(Fault::DetachStuck);
        suite::transmit::a_frame_goes_as_it_was_laid(model);
    });
}

/// A frame laid with a seal that its header's Protected bit does not say is counted, either way
/// round; one whose header says it is not.
#[test]
fn a_frame_whose_header_says_another_seal_is_counted() {
    transmitting(|model, _| {
        for (seal, bit, unlike) in [
            (Seal::Open, 0, 0),
            (Seal::Ccmp128, 0x40, 0),
            (Seal::Ccmp128, 0, 1),
            (Seal::Open, 0x40, 2),
        ] {
            let front = FrontLength::constant::<{ suite::QOS_DATA.len() }>();
            let room = model.port.lend(WmmAccessCategory::Voice, front);
            let laid =
                model
                    .port
                    .lay::<Station, ()>(room.expect("a buffer is free"), |_, mut front| {
                        let octets = front.octets();
                        octets.copy_from_slice(&suite::QOS_DATA);
                        octets[1] |= bit;
                        Ok(Laying {
                            seal,
                            record: suite::transmit::Record::laid(1),
                            length: Length::new(octets.len()).unwrap(),
                        })
                    });
            assert_eq!(laid, Ok(()));
            assert_eq!(model.port.counts().unlike_seals, unlike);
        }
    });
}

/// A pairwise key written while a chain under it is on the air is counted,
/// its installation and its removal each; another place's key, and a key
/// written once the chain ended, are not. A sealed chain that names a place without a key is
/// counted too.
#[test]
fn a_key_written_under_a_protected_chain_on_the_air_is_counted() {
    use WmmAccessCategory as Ac;
    use oer_protocols_ieee80211_contracts_lower_mac::{KeyPlace, KeyWritten, NewPairwise};
    transmitting(|model, station| {
        let [pairwise] = station.pairwise;
        let secret = || {
            Some(oer_protocols_ieee80211_contracts_security::Ccmp128Key::new(
                &[1; 16],
            ))
        };
        let mut key = KeyPlace::new(pairwise, secret());
        let peer = Eui48::new([2, 0, 0, 0, 0, 2]);
        let peer = oer_protocols_ieee802_wire::IndividualAddress::new(peer).unwrap();
        fn new(
            peer: oer_protocols_ieee802_wire::IndividualAddress,
            key: &Option<oer_protocols_ieee80211_contracts_security::Ccmp128Key>,
        ) -> Option<NewPairwise<'_, fn()>> {
            Some(NewPairwise {
                peer,
                key: key.as_ref()?,
                live: || (),
            })
        }
        // Each of its two writes in turn: what it did, and what was counted.
        macro_rules! write {
            () => {{
                let written = key.write(
                    &mut model.port,
                    |key| new(peer, key),
                    |_| {},
                    |()| Some(secret()),
                );
                let counts = model.port.counts();
                (written, counts.keys_under_air, counts.sealed_by_nothing)
            }};
        }
        model.port.set_air(Ac::Voice, Air::Hold);
        send_one(
            model,
            Ac::Voice,
            Some(ChainKey::Pairwise(PairwiseAt::at(
                Index::<2>::constant::<1>(),
            ))),
        );
        assert_eq!(write!(), (Some(KeyWritten::Installed), 0, 1));
        assert_eq!(write!(), (Some(KeyWritten::Removed), 0, 1));
        model.port.set_air(Ac::Voice, Air::Ack);
        assert_eq!(settle_one(model), Some(Ac::Voice));
        model.port.set_air(Ac::Voice, Air::Hold);
        send_one(model, Ac::Voice, Some(FIRST_KEY));
        assert_eq!(write!(), (Some(KeyWritten::Installed), 1, 2));
        assert_eq!(write!(), (Some(KeyWritten::Removed), 2, 2));
        model.port.set_air(Ac::Voice, Air::Ack);
        assert_eq!(settle_one(model), Some(Ac::Voice));
        assert_eq!(write!(), (Some(KeyWritten::Installed), 2, 2));
    });
}

/// The station's key of `peer` in the first pairwise place.
fn install_first_key<'id>(
    model: &mut TxModel<'id>,
    pairwise: oer_protocols_ieee80211_contracts_lower_mac::PairwiseSlot<'id, Station>,
) {
    use oer_protocols_ieee80211_contracts_lower_mac::{KeyPlace, KeyWritten, NewPairwise};
    let key = oer_protocols_ieee80211_contracts_security::Ccmp128Key::new(&[1; 16]);
    let peer = Eui48::new([2, 0, 0, 0, 0, 2]);
    let peer = oer_protocols_ieee802_wire::IndividualAddress::new(peer).unwrap();
    let mut place = KeyPlace::new(pairwise, key);
    fn new(
        peer: oer_protocols_ieee802_wire::IndividualAddress,
        key: &oer_protocols_ieee80211_contracts_security::Ccmp128Key,
    ) -> Option<NewPairwise<'_, fn()>> {
        Some(NewPairwise {
            peer,
            key,
            live: || (),
        })
    }
    let written = place.write(&mut model.port, |key| new(peer, key), |_| {}, |()| None);
    assert_eq!(written, Some(KeyWritten::Installed));
}

/// A packet number that goes with a second frame under one key is counted; with a retry of its
/// frame, and with another frame under another key, it is not.
#[test]
fn a_packet_number_of_two_frames_is_counted() {
    transmitting(|model, station| {
        let [pairwise] = station.pairwise;
        install_first_key(model, pairwise);
        // The Sequence Number and the packet number of each, and the count behind it.
        for (sequence, number, twice) in [(1, 1, 0), (1, 1, 0), (2, 2, 0), (3, 2, 1), (3, 3, 1)] {
            let front = FrontLength::constant::<{ suite::QOS_DATA.len() + 8 }>();
            let room = model.port.lend(WmmAccessCategory::Voice, front);
            let laid =
                model
                    .port
                    .lay::<Station, ()>(room.expect("a buffer is free"), |_, mut front| {
                        let octets = front.octets();
                        let (header, ccmp) = octets.split_at_mut(suite::QOS_DATA.len());
                        header.copy_from_slice(&suite::QOS_DATA);
                        header[1] |= 0x40;
                        header[22] = sequence << 4;
                        ccmp.copy_from_slice(&[number, 0, 0, 0x20, 0, 0, 0, 0]);
                        Ok(Laying {
                            seal: Seal::Ccmp128,
                            record: suite::transmit::Record::laid(1),
                            length: Length::new(octets.len()).unwrap(),
                        })
                    });
            assert_eq!(laid, Ok(()));
            assert_eq!(
                publish_one(&mut model.port, WmmAccessCategory::Voice, FIRST_KEY),
                Published::Sent
            );
            assert_eq!(settle_one(model), Some(WmmAccessCategory::Voice));
            assert_eq!(
                model.port.counts().numbers_twice,
                twice,
                "{sequence} {number}"
            );
        }
    });
}

/// An interface's protection that changes under a key, or beside a sealed frame that waits, is
/// counted; the same one again, and a change with neither there, is not.
#[test]
fn a_protection_changed_under_a_key_is_counted() {
    use oer_protocols_ieee80211_contracts_lower_mac::{InterfaceProtection, RuleNow, RulePlace};
    use oer_protocols_ieee80211_wire::security::Spp;
    const SEALED: InterfaceProtection = InterfaceProtection::Ccmp128(Spp::NotNegotiated);
    let rule = StationReceive::OtherBssManagement;
    for keyed in [true, false] {
        transmitting(|model, station| {
            let own = oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new([2; 6]));
            let mut place = RulePlace::new(station.receive);
            let RuleNow::Off(off) = place.now() else {
                panic!("the rule is off");
            };
            let _ = off.set(
                &mut model.port,
                own.unwrap(),
                &rule,
                InterfaceProtection::Open,
            );
            // The rule's protection changes to this one: the changes counted.
            macro_rules! change {
                ($protection:expr) => {{
                    let RuleNow::Set(mut set) = place.now() else {
                        panic!("the rule is set");
                    };
                    set.change(&mut model.port, &rule, $protection);
                    model.port.counts().protections_changed_under_a_key
                }};
            }
            assert_eq!(change!(SEALED), 0);
            let [pairwise] = station.pairwise;
            if keyed {
                install_first_key(model, pairwise);
            } else {
                let record = suite::transmit::Record::laid(7);
                let voice = WmmAccessCategory::Voice;
                lay_one::<Station, _, _>(&mut model.port, voice, Seal::Ccmp128, record);
            }
            assert_eq!(change!(SEALED), 0, "the same again");
            assert_eq!(change!(InterfaceProtection::Open), 1);
        });
    }
}

#[test]
fn what_lands_is_handed_as_it_landed() {
    installed(|mut model, rights| suite::what_lands_is_handed_as_it_landed(&mut model, rights));
}

/// Tests that a case of the suite fails on a fault of the model, one a line: the test's name,
/// the fault, what the failure says, and the case.
macro_rules! fails {
    (life: $($name:ident: $fault:ident, $says:literal, |$model:ident, $rights:ident| $case:expr;)*) => {$(
        #[test]
        #[should_panic(expected = $says)]
        fn $name() {
            installed(|mut model, rights| {
                model.port.fault(Fault::$fault);
                let ($model, $rights) = (&mut model, rights);
                $case;
            });
        }
    )*};
    (transmit: $($name:ident: $fault:ident, $says:literal, $case:ident;)*) => {$(
        #[test]
        #[should_panic(expected = $says)]
        fn $name() {
            transmitting(|model, _| {
                model.port.fault(Fault::$fault);
                suite::transmit::$case(model);
            });
        }
    )*};
}

#[test]
fn a_stop_begins_from_each_of_its_places() {
    installed(|mut model, rights| {
        suite::a_stop_begins_from_each_of_its_places(&mut model, rights);
    });
}

#[test]
fn the_hardware_holds_what_it_is_given() {
    installed(|mut model, rights| suite::the_hardware_holds_what_it_is_given(&mut model, rights));
}

#[test]
fn a_round_is_handed_what_a_rule_admits() {
    installed(|mut model, rights| {
        let scan = Some(StationReceive::OtherBssManagement);
        suite::a_round_is_handed_what_a_rule_admits(&mut model, rights, scan);
    });
}

#[test]
fn the_ring_holds_no_more_than_the_port_says() {
    installed(|mut model, rights| {
        suite::the_ring_holds_no_more_than_the_port_says(&mut model, rights);
    });
}

#[test]
fn a_run_hands_nothing_of_the_last_ones() {
    installed(|mut model, rights| {
        suite::a_run_hands_nothing_of_the_last_ones(&mut model, rights);
    });
}

fails! { life:
    what_an_anomaly_leaves_fails_when_a_second_one_frees_the_first: SecondForgetsTheFirst,
        "the indication stands alone behind anomaly WalkerLast and",
        |model, rights| suite::what_an_anomaly_leaves_is_given_or_quiet(model, rights);
    what_an_anomaly_leaves_fails_when_a_round_asks_for_nothing: RoundAsksForNothing,
        "a round that is given nothing asks for no other",
        |model, rights| suite::what_an_anomaly_leaves_is_given_or_quiet(model, rights);
    a_failed_start_fails_when_it_leaves_what_it_programmed: FailedStartKeepsParts,
        "a failed start leaves the state before it",
        |model, rights| suite::a_failed_start_answers_its_indication(model, rights);
    a_stop_fails_when_it_takes_a_run_alone: StopTakesARunAlone,
        "a stop from Starting leaves the state before the start",
        |model, rights| suite::a_stop_begins_from_each_of_its_places(model, rights);
    what_is_given_fails_when_a_key_is_not_written: KeyUnwritten,
        "the hardware holds the pairwise key of",
        |model, rights| suite::the_hardware_holds_what_it_is_given(model, rights);
    what_is_given_fails_when_a_tid_is_not_written: TidUnwritten,
        "the hardware holds the agreement of",
        |model, rights| suite::the_hardware_holds_what_it_is_given(model, rights);
    the_receive_rule_fails_when_its_setting_drops_the_protection: SettingDropsProtection,
        "the hardware holds the protection given at the setting",
        |model, rights| suite::the_receive_rule_is_a_right(
            model, rights, station_address(), StationReceive::OtherBssManagement, StationReceive::Bss {
                network: oer_protocols_ieee80211_wire::multiple_bssid::NamedBss::alone(oer_protocols_ieee802_wire::IndividualAddress::new(
                    Eui48::new([2, 0, 0, 0, 0, 9])).unwrap()).unwrap(),
                filter: SupportedFilter::<ModelCaps, Station>::new(ReceiveRule::BSS_MEMBER).unwrap(),
            });
    the_receive_rule_fails_when_a_change_is_not_written: ChangeUnwritten,
        "the hardware holds the other rule",
        |model, rights| suite::the_receive_rule_is_a_right(
            model, rights, station_address(), StationReceive::OtherBssManagement, StationReceive::Bss {
                network: oer_protocols_ieee80211_wire::multiple_bssid::NamedBss::alone(oer_protocols_ieee802_wire::IndividualAddress::new(
                    Eui48::new([2, 0, 0, 0, 0, 9])).unwrap()).unwrap(),
                filter: SupportedFilter::<ModelCaps, Station>::new(ReceiveRule::BSS_MEMBER).unwrap(),
            });
    a_round_fails_when_it_is_handed_the_unasked: HandsTheUnasked,
        "no rule is set, and no frame is handed",
        |model, rights| suite::a_round_is_handed_what_a_rule_admits(
            model, rights, Some(StationReceive::OtherBssManagement));
    the_ring_fails_when_it_holds_more: RingHoldsMore,
        "units lay in a ring of",
        |model, rights| suite::the_ring_holds_no_more_than_the_port_says(model, rights);
    a_run_fails_when_a_stop_keeps_the_ring: StopKeepsTheRing,
        "nothing of the last run lies there",
        |model, rights| suite::a_run_hands_nothing_of_the_last_ones(model, rights);
    a_failed_start_fails_when_it_leaves_its_indication: FailedStartKeepsIndication,
        "the failure is the answer",
        |model, rights| suite::a_failed_start_answers_its_indication(model, rights);
    every_right_fails_when_a_closing_never_ends: ClosingNeverEnds,
        "the gate closes within its bound",
        |model, rights| suite::every_right_is_in_exactly_one_place(model, rights);
    the_gates_closing_fails_when_it_shuts_over_the_air: GateShutsOverAir,
        "a poll while the chain is on the air shuts no gate",
        |model, rights| suite::the_gates_closing_waits_for_the_air(model, rights);
    the_gates_closing_fails_when_it_leaves_what_waits: ClosingLeavesTheWaiting,
        "the closing takes the waiting chain back",
        |model, rights| suite::a_closing_gate_takes_back_what_waits_for_the_air(model, rights);
    a_retune_fails_when_the_closing_leaves_the_gate_open: GateStaysOpen,
        "no retune and no opening while the port's gate is open",
        |model, rights| suite::a_retune_begins_under_a_gate_the_port_shut(model, rights);
    a_stop_fails_when_it_leaves_what_the_places_wrote: StopLeavesInterfaces,
        "the stop took down what the places wrote",
        |model, rights| suite::a_stop_takes_every_place_in_any_state(
            model, rights, station_address(), StationReceive::OtherBssManagement);
    a_unit_fails_when_a_loan_frees_its_place: LendFreesPlace,
        "a lent unit keeps the network's units out",
        |model, rights| suite::a_unit_is_in_one_place(model, rights);
    a_dropped_unit_fails_when_the_stop_leaves_its_place: DroppedKeepsPlace,
        "the stop freed the place",
        |model, rights| suite::a_dropped_unit_keeps_its_place_until_the_stop(model, rights);
    a_dropped_unit_fails_when_a_round_frees_its_place: DroppedFreesPlace,
        "nobody learned whose place that was",
        |model, rights| suite::a_dropped_unit_keeps_its_place_until_the_stop(model, rights);
    a_frame_of_several_buffers_fails_when_it_is_staged_past_its_places: JoinedPastItsPlaces,
        "no place is left for another",
        |model, rights| suite::a_frame_of_several_buffers_is_handed_joined(
            model, rights, 200, MODEL_JOINED);
    a_frame_of_several_buffers_fails_when_it_is_passed: JoinedIsPassed,
        "no place is left for another",
        |model, rights| suite::a_frame_of_several_buffers_is_handed_joined(
            model, rights, 200, MODEL_JOINED);
    the_last_joined_unit_fails_when_it_can_be_lent: LastIsLent,
        "the last is not lent",
        |model, rights| suite::the_last_joined_unit_is_not_for_the_network(
            model, rights, 200, MODEL_JOINED);
    a_ring_that_stands_fails_when_no_round_says_so: StandsUnsaid,
        "a round says so",
        |model, rights| suite::a_ring_that_stands_for_a_joined_unit_goes_on_as_a_loan_comes_home(
            model, rights, 200, MODEL_JOINED);
    a_buffer_being_written_fails_when_it_is_forgotten: LentForgotten,
        "a buffer lent keeps the memory out",
        |model, rights| suite::a_buffer_being_written_keeps_the_memory_out(model, rights);
    a_block_that_is_held_fails_when_it_is_waited_for: BlockWaitedFor,
        "a block is its holder's",
        |model, rights| suite::a_buffer_being_written_keeps_the_memory_out(model, rights);
    a_sealed_frame_fails_when_it_is_called_verified: SealedIsVerified,
        "nobody opened it",
        |model, rights| suite::a_sealed_frame_is_not_said_to_be_verified(model, rights);
    a_round_fails_when_a_service_stops_one_place_early: ServiceOneShort,
        "a round hands what one service staged",
        |model, rights| suite::a_round_services_the_ring_once(
            model, rights, MODEL_PLACES, |model| model.port.counts().services);
    an_unclassifiable_frame_fails_when_it_keeps_a_place: DropKeepsPlace,
        "it keeps no place",
        |model, rights| suite::an_unclassifiable_frame_goes_back_at_its_staging(
            model, rights, |model| model.port.counts().dropped);
    what_lands_fails_when_the_neighbours_octets_are_handed: NeighboursOctets,
        "each unit's octets and head, in the ring's order",
        |model, rights| suite::what_lands_is_handed_as_it_landed(model, rights);
    what_lands_fails_when_the_ring_runs_backwards: RingBackwards,
        "each unit's octets and head, in the ring's order",
        |model, rights| suite::what_lands_is_handed_as_it_landed(model, rights);
    what_lands_fails_when_a_taken_unit_is_written_over: TakenPlaceWritten,
        "a unit that is taken keeps its octets",
        |model, rights| suite::what_lands_is_handed_as_it_landed(model, rights);
}

fails! { transmit:
    a_lending_fails_when_a_settled_frame_keeps_its_buffer: SettledKeepsBuffer,
        "the settled frame's buffer is free again", a_lending_refuses_without_a_buffer;
    a_buffer_lent_fails_when_an_unused_one_stays_lent: UnusedKeepsBuffer,
        "the buffer that came back is free", a_buffer_lent_comes_back_once;
    a_publication_fails_when_it_asks_past_the_first_no: AsksPastTheFirstNo,
        "the head, then each next while it joins", a_publication_asks_the_head_then_each_next;
    an_ended_chain_fails_when_it_settles_twice: SettlesTwice,
        "each chain settles once, under its queue and of its frame", each_ended_chain_settles_once;
    an_ended_chain_fails_when_nobody_is_told: SettlementLost,
        "each chain settles once, under its queue and of its frame", each_ended_chain_settles_once;
    two_chains_fail_when_both_have_the_last_plan: LastPlanForAll,
        "the single tells what went of its own", two_chains_out_each_settle_with_their_own_plan;
    a_withdrawal_fails_when_it_takes_the_newest: NewestWithdrawn,
        "the oldest of those that wait", a_withdrawal_takes_the_oldest_that_waits;
    a_rewrite_fails_when_it_lends_the_chains_own: RewriteLendsTheChain,
        "those behind the chain", a_rewrite_lends_each_frame_that_waits_whatever_is_on_the_air;
    a_read_fails_when_another_queues_chain_counts: AnyChainCounts,
        "another category's chain counts for none", a_read_counts_the_frames_and_names_the_air;
    an_unanswered_chain_fails_when_a_block_ack_is_told: ReportsTheUnanswered,
        "nothing was acknowledged", an_unanswered_chain_acknowledges_nothing;
    a_block_fails_when_it_counts_as_a_room: BlockIsARoom,
        "it is no room", a_block_is_lent_for_no_queue_and_laid_in_one;
    a_chain_of_one_seal_fails_when_another_seal_is_asked: JoinsAnySeal,
        "those of the head's seal alone", a_chain_is_of_one_seal;
    a_chain_of_one_seal_fails_when_it_goes_under_another_key: ChainUnderTheFirstKey,
        "the key that it was told", a_chain_is_of_one_seal;
    a_rewrite_fails_when_it_lends_a_records_copy: RewriteLendsARecordsCopy,
        "each record is the one that its rewrites wrote",
        a_rewrite_lends_each_frame_that_waits_whatever_is_on_the_air;
    a_block_ack_fails_when_it_is_told_as_an_ack: BlockAckAsAck,
        "the window and the bits of the answer", a_single_that_asks_for_a_block_ack_is_told_it;
    what_solicits_nothing_fails_when_it_times_out: UnsolicitedTimesOut,
        "answered by Nothing", a_frame_that_solicits_nothing_ends_as_delivered;
}

/// The station's own address.
fn station_address() -> oer_protocols_ieee802_wire::IndividualAddress {
    oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new([2, 0, 0, 0, 0, 1])).unwrap()
}
