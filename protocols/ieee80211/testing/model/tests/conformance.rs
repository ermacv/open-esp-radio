//! The conformance suite over the model port.
#![cfg_attr(
    test,
    expect(
        clippy::cast_possible_truncation,
        reason = "test code: a cast or a dropped result in a test loses no product's value"
    )
)]
#![allow(
    clippy::disallowed_methods,
    reason = "a test: its harness polls with a no-op waker and fails by panicking"
)]
#![allow(
    clippy::arithmetic_side_effects,
    clippy::disallowed_macros,
    clippy::indexing_slicing,
    clippy::unwrap_used,
    reason = "test code: a test may panic"
)]

use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_contracts_port::ReceiveRule;
use oer_protocols_ieee80211_contracts_port::{
    ByCategory, Channel, ChannelWidth, EthernetAddresses, GateNow, InterfaceRole, MpduLength,
    PortPools, RadioPort, RegulatedChannel, Round, RxMeta, Station, StationReceive,
    SupportedChannel, SupportedFilter, TransmitGate,
};
use oer_protocols_ieee80211_testing_conformance as suite;
use oer_protocols_ieee80211_testing_model::{
    AccessPointModel, Air, Anomaly, Fault, HardwareState, InterfaceState, MODEL_PLACES,
    MODEL_SHORT_AMPDU_MCS, MODEL_TX_BODY, ModelCaps, ModelDown, ModelEnded, ModelLink,
    ModelMemories, ModelMemory, ModelMsdu, ModelNetwork, ModelPort, ModelQueueIdle, Programmed,
    Served, StationAccessPointModel, StationModel, StationModelOf, model_memory,
};
use oer_protocols_radio_port::{Mint, branded};

const ANOMALIES: [Anomaly; 4] = [
    Anomaly::MacFatal,
    Anomaly::CompletionStatus,
    Anomaly::WalkerLast,
    Anomaly::NoCompletion,
];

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

struct Model<'id, L: Served = StationModel> {
    port: ModelPort<'id, L>,
    /// The network's side of the transmit memory.
    memory: Binding<'id>,
}

/// The network's side of the transmit memory, as the binding holds it.
enum Binding<'id> {
    /// Bound: the network's side and the data plane's end.
    Bound(ModelNetwork<'id>, ModelDown<'id>),
    /// Told to end: it sends nothing down and waits for every buffer.
    Ended(ModelEnded<'id>),
    /// Reunited: the retirement took its proof; what came up, by name.
    Whole(Vec<u32>),
}

impl<'id, L: Served> suite::Harness<'id, L> for Model<'id, L> {
    type Port = ModelPort<'id, L>;
    type Record = Vec<Programmed>;
    type State = HardwareState;
    type Programmed = Programmed;
    type InterfaceState = InterfaceState;

    fn port(&mut self) -> &mut Self::Port {
        &mut self.port
    }
    fn channel(&self) -> <Self::Port as RadioPort<'id>>::Channel {
        channel(6)
    }
    fn memory(&mut self, len: u16) -> Option<ModelMemory<'id>> {
        let msdu = ModelMsdu {
            len,
            front: [0; oer_protocols_ieee80211_contracts_port::HEADROOM],
        };
        match &mut self.memory {
            Binding::Bound(network, _) => network.any(msdu),
            Binding::Ended(_) | Binding::Whole(_) => None,
        }
    }
    fn name(memory: &ModelMemory<'id>) -> u32 {
        memory.id()
    }
    fn came_up(&mut self) -> Vec<u32> {
        match &mut self.memory {
            Binding::Bound(network, _) => network.came_up(),
            Binding::Ended(ended) => ended.came_up(),
            Binding::Whole(came_up) => came_up.clone(),
        }
    }
    fn end_binding(&mut self) {
        self.memory = match core::mem::replace(&mut self.memory, Binding::Whole(Vec::new())) {
            Binding::Bound(network, down) => Binding::Ended(network.end(down)),
            ended @ (Binding::Ended(_) | Binding::Whole(_)) => ended,
        };
    }
    fn transmit_whole(&mut self) -> Option<oer_portable_hand_over::Whole<'id>> {
        match core::mem::replace(&mut self.memory, Binding::Whole(Vec::new())) {
            Binding::Ended(mut ended) => {
                let came_up = ended.came_up();
                match ended.whole() {
                    Ok(whole) => {
                        self.memory = Binding::Whole(came_up);
                        Some(whole)
                    }
                    Err(ended) => {
                        self.memory = Binding::Ended(ended);
                        None
                    }
                }
            }
            kept @ (Binding::Bound(..) | Binding::Whole(_)) => {
                self.memory = kept;
                None
            }
        }
    }
    fn link<I: InterfaceRole>(&self) -> ModelLink {
        ModelLink { protected: false }
    }
    fn land(&mut self, bytes: &[u8]) {
        self.port
            .land(bytes, RxMeta::unavailable(channel(6).channel()));
    }
    fn anomalies(&self) -> usize {
        ANOMALIES.len()
    }
    fn raise(&mut self, index: usize) {
        self.port.raise(ANOMALIES[index]);
    }
    fn hold_busy(&mut self) {
        self.port.hold_busy();
    }
    fn chains_on(&self, category: oer_protocols_ieee80211_wire::qos::WmmAccessCategory) -> usize {
        self.port.chains_on(category)
    }
    fn hold_air(&mut self) {
        for category in oer_protocols_ieee80211_wire::qos::WmmAccessCategory::ALL {
            self.port.set_air(category, Air::Hold);
        }
    }
    fn release_air(&mut self) {
        for category in oer_protocols_ieee80211_wire::qos::WmmAccessCategory::ALL {
            self.port.set_air(category, Air::Ack);
        }
    }
    fn answer_nothing(&mut self) {
        for category in oer_protocols_ieee80211_wire::qos::WmmAccessCategory::ALL {
            self.port.set_air(category, Air::NoAck);
        }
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
    fn closed_gate_use(&self) -> suite::GateUse {
        if self.port.counts().gates_used_open == 0 {
            suite::GateUse::WhileShut
        } else {
            suite::GateUse::WhileOpen
        }
    }
    fn port_octets(&self) -> suite::PortOctets {
        if self.port.counts().overwritten == 0 {
            suite::PortOctets::Whole
        } else {
            suite::PortOctets::Overwritten
        }
    }
}

/// Run `body` with a fresh installation of the model's station.
fn installed(body: impl for<'id> FnOnce(Model<'id>, suite::Rights<'id, StationModel>)) {
    installed_as::<StationModel>(body);
}

/// Run `body` with a fresh installation of the model of the layout `L`.
fn installed_as<L: Served>(body: impl for<'id> FnOnce(Model<'id, L>, suite::Rights<'id, L>)) {
    let future = core::pin::pin!(branded(async |mint: Mint<'_, PortPools<L>>, grant| {
        let install = mint.into_pools();
        let ModelMemories { network, down, up } = model_memory(grant);
        let model = Model {
            port: ModelPort::new(install.key, channel(1), up),
            memory: Binding::Bound(network, down),
        };
        body(
            model,
            suite::Rights {
                stopped: Some(install.stopped),
                right: install.right,
                data: Some(install.data),
                gate: Some(install.gate),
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
fn a_unit_is_in_one_place() {
    installed(|mut model, rights| suite::a_unit_is_in_one_place(&mut model, rights));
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
fn a_publication_sends_the_prefix_its_rate_admits() {
    // Six frames of 1 500 octets at a rate whose aggregate holds 6 500.
    installed(|mut model, rights| {
        suite::a_publication_sends_the_prefix_its_rate_admits(
            &mut model,
            rights,
            MpduLength::new(1_526).unwrap(),
            1_500,
            6,
        );
    });
}

#[test]
fn a_single_publication_sends_the_first_frame() {
    installed(|mut model, rights| {
        suite::a_single_publication_sends_the_first_frame(
            &mut model,
            rights,
            MpduLength::new(1_526).unwrap(),
            1_500,
        );
    });
}

#[test]
fn the_ports_octets_stay_the_ports() {
    // Three frames of the longest body the model's slots hold.
    installed(|mut model, rights| {
        suite::the_ports_octets_stay_the_ports(
            &mut model,
            rights,
            MpduLength::new(MODEL_TX_BODY + 26).unwrap(),
            MODEL_TX_BODY as u16,
        );
    });
}

#[test]
fn an_aggregate_of_one_frame_ends_single() {
    // Two frames of 2 000 octets where the aggregate holds 3 000.
    installed(|mut model, rights| {
        suite::an_aggregate_of_one_frame_ends_single(
            &mut model,
            rights,
            MpduLength::new(2_026).unwrap(),
            2_000,
            MODEL_SHORT_AMPDU_MCS,
        );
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
fn a_retune_takes_a_gate_the_port_shut() {
    installed(|mut model, rights| suite::a_retune_takes_a_gate_the_port_shut(&mut model, rights));
}

#[test]
fn a_release_with_the_network_staying_ends() {
    installed(|mut model, rights| {
        suite::a_release_with_the_network_staying_ends(&mut model, rights);
    });
}

#[test]
fn a_stop_ends_everything_on_the_air() {
    installed(|mut model, rights| suite::a_stop_ends_everything_on_the_air(&mut model, rights));
}

#[test]
fn no_call_returns_an_error() {
    suite::no_call_returns_an_error::<ModelPort<'static, StationModel>>();
}

/// The addresses lie in the unit's twelve octets before the EtherType, and
/// nowhere else; without those octets nothing is written.
#[test]
fn a_units_addresses_are_written_before_its_ether_type() {
    installed(|mut model, _rights| {
        let mut frame = [0; 40];
        // Data, From DS.
        frame[..2].copy_from_slice(&[0x08, 0x02]);
        model
            .port
            .land(&frame, RxMeta::unavailable(channel(1).channel()));
        let mut round = Round::open(&mut model.port, oer_portable_time::Instant::EPOCH);
        let handle = round.staged().expect("the ring held a unit").take();
        let addresses = |ether_type_at| EthernetAddresses {
            destination: Eui48::new([1, 2, 3, 4, 5, 6]),
            source: Eui48::new([7, 8, 9, 10, 11, 12]),
            ether_type_at,
        };
        for outside in [11, 41] {
            assert!(round.write_addresses(&handle, addresses(outside)).is_err());
        }
        assert!(round.write_addresses(&handle, addresses(30)).is_ok());
        let mut expected = frame;
        expected[18..30].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
        assert_eq!(round.unit(&handle).unwrap().bytes, expected);
        round.release(handle);
        let _ = round.close();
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
            StationReceive::Bss { bssid: bss, filter },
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

/// A chain on best effort and a chain of one on voice, each on its own
/// queue, each returning its own queue's right.
#[test]
fn chains_on_two_queues_end_each_with_its_queue() {
    installed(|mut model, rights| {
        suite::chains_on_two_queues_end_each_with_its_queue(&mut model, rights);
    });
}

/// The case fails on a model that puts every chain on best effort: a
/// second chain on a busy queue.
#[test]
#[should_panic(expected = "each chain is on the queue it was published on")]
fn chains_on_two_queues_fails_when_the_model_puts_both_on_one() {
    installed(|mut model, rights| {
        model.port.fault(Fault::ChainsOnBestEffort);
        suite::chains_on_two_queues_end_each_with_its_queue(&mut model, rights);
    });
}

/// A stop with chains on two queues returns every chain, every queue's
/// right and every frame's memory.
#[test]
fn a_stop_returns_every_chain_and_queue() {
    installed(|mut model, rights| {
        suite::a_stop_returns_every_chain_and_queue(&mut model, rights);
    });
}

/// The case fails on a model whose stop leaves the chains on the air.
#[test]
#[should_panic(expected = "the stop ended what was on the air")]
fn a_stop_returns_every_chain_and_queue_fails_when_the_stop_leaves_them() {
    installed(|mut model, rights| {
        model.port.fault(Fault::StopLeavesChains);
        suite::a_stop_returns_every_chain_and_queue(&mut model, rights);
    });
}

/// The case fails on a model whose stop drops the bodies it ends.
#[test]
#[should_panic(expected = "the stop sent the frame's body up")]
fn a_stop_ends_everything_on_the_air_fails_when_the_stop_drops_bodies() {
    installed(|mut model, rights| {
        model.port.fault(Fault::StopDropsBodies);
        suite::a_stop_ends_everything_on_the_air(&mut model, rights);
    });
}

/// A layout whose long chains have one descriptor builds, and its chains of
/// both kinds are on the air together, each in its own buffer and on its
/// own queue: the radio numbers its chains once.
#[test]
fn chains_of_one_descriptor_of_both_kinds_are_apart() {
    installed_as::<StationModelOf<1>>(|mut model, rights| {
        suite::chains_on_two_queues_end_each_with_its_queue(&mut model, rights);
    });
}

/// The four kinds of a publication, each on a queue's chain of one, each
/// with its own response.
#[test]
fn each_kind_ends_with_its_own_response() {
    installed(|mut model, rights| {
        suite::each_kind_ends_with_its_own_response(&mut model, rights);
    });
}

/// The case fails on a model that answers every kind as acknowledged data.
#[test]
#[should_panic(expected = "each kind ends with the response it solicits")]
fn each_kind_ends_with_its_own_response_fails_when_the_model_answers_one_response() {
    installed(|mut model, rights| {
        model.port.fault(Fault::OneResponse);
        suite::each_kind_ends_with_its_own_response(&mut model, rights);
    });
}

/// A role's frame comes home by its handle at its end and at a stop.
#[test]
fn a_role_frame_comes_home_at_its_end_and_at_a_stop() {
    installed(|mut model, rights| {
        suite::a_role_frame_comes_home_at_its_end_and_at_a_stop(&mut model, rights);
    });
}

/// The case fails on a model whose settlement keeps a role's frame.
#[test]
#[should_panic(expected = "the role's frame came up at its end")]
fn a_role_frame_comes_home_fails_when_the_model_keeps_it() {
    installed(|mut model, rights| {
        model.port.fault(Fault::RoleFramesStay);
        suite::a_role_frame_comes_home_at_its_end_and_at_a_stop(&mut model, rights);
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
            bssid: address(9),
            filter: SupportedFilter::<ModelCaps, Station>::new(ReceiveRule::BSS_MEMBER).unwrap(),
        },
        access_point: address(9),
        access_point_rule:
            oer_protocols_ieee80211_contracts_port::AccessPointReceive {
                filter: SupportedFilter::<
                    ModelCaps,
                    oer_protocols_ieee80211_contracts_port::AccessPoint,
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
            StationReceive::Bss { bssid: bss, filter },
        );
    });
}

/// A port of `PLACES` staging places of a fresh installation of the
/// model's station, with its rights, to `body`.
fn port_of<const PLACES: usize>(
    body: impl for<'id> FnOnce(
        ModelPort<'id, StationModel, PLACES>,
        ModelNetwork<'id>,
        oer_protocols_ieee80211_contracts_port::LayoutRights<'id, StationModel>,
        oer_protocols_ieee80211_contracts_port::GateClosed<'id>,
        ByCategory<ModelQueueIdle>,
    ),
) {
    use oer_protocols_ieee80211_contracts_port::{DataPlanePort, RadioPort, StartPoll};
    let future = core::pin::pin!(branded(
        async |mint: Mint<'_, PortPools<StationModel>>, grant| {
            let install = mint.into_pools();
            let ModelMemories { network, up, .. } = model_memory(grant);
            let mut port = ModelPort::new(install.key, channel(1), up);
            let mut cx = core::task::Context::from_waker(core::task::Waker::noop());
            let starting = port.start(install.stopped, channel(1), suite::NOW);
            match port.poll_start(starting, &mut cx, suite::NOW) {
                Ok(StartPoll::Running(_running, opened)) => {
                    let idle = port.lend(opened);
                    body(port, network, install.data, install.gate, idle);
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

/// The model's four queues' places, open with the idle rights `idle`.
fn open_queues<'id, P, T>(
    queues: ByCategory<oer_protocols_ieee80211_contracts_port::Queue<'id>>,
    idle: ByCategory<P::QueueIdle>,
) -> oer_protocols_ieee80211_contracts_port::QueuePlaces<'id, P, T>
where
    P: oer_protocols_ieee80211_contracts_port::TransmitPort<'id>,
{
    let (mut places, closed) = oer_protocols_ieee80211_contracts_port::QueuePlaces::closed(queues);
    places.open(closed, idle);
    places
}

/// The receive fact follows the ring and the staging places: raised while
/// a frame waits and a place is free, quiet without a free place; a round's
/// close asks for another round while frames wait and a place is free.
#[test]
fn the_receive_fact_follows_the_ring_and_its_places() {
    use oer_protocols_ieee80211_contracts_port::{PortWake, Rest, Signal};
    let mut cx = core::task::Context::from_waker(core::task::Waker::noop());
    port_of::<MODEL_PLACES>(|mut port, _, _, _, _| {
        assert_eq!(port.poll_facts(&mut cx).rx, Signal::Quiet, "nothing waits");
        for _ in 0..MODEL_PLACES + 2 {
            port.land(
                &suite::data_mpdu(20),
                RxMeta::unavailable(channel(6).channel()),
            );
        }
        assert_eq!(port.poll_facts(&mut cx).rx, Signal::Raised, "frames wait");
        let mut round = Round::open(&mut port, suite::NOW);
        while let Some(_unit) = round.staged() {}
        assert_eq!(
            round.close(),
            Rest::Round,
            "frames wait and places are free"
        );
    });
    port_of::<0>(|mut port, _, _, _, _| {
        port.land(
            &suite::data_mpdu(20),
            RxMeta::unavailable(channel(6).channel()),
        );
        assert_eq!(
            port.poll_facts(&mut cx).rx,
            Signal::Quiet,
            "no place is free to stage it"
        );
        let round = Round::open(&mut port, suite::NOW);
        assert_eq!(round.close(), Rest::Signal, "no place is free");
    });
}

/// The queues' places are built closed, each of its category; the data's
/// start opens them free; their close writes them closed again and gives
/// each right idle to the port's closing; a second close finds no right;
/// the closed places give the four queues back.
#[test]
fn queue_places_are_built_closed_open_free_and_close_idle() {
    use oer_protocols_ieee80211_contracts_port::{QueueIs, QueueNow, QueuePlaces, QueueRight};
    use oer_protocols_ieee80211_wire::qos::WmmAccessCategory;
    port_of::<MODEL_PLACES>(|mut port, _, (radio, _station), _gate, idle| {
        let (mut places, closed) = QueuePlaces::<'_, _, u8>::closed(radio.queues);
        for category in WmmAccessCategory::ALL {
            assert_eq!(places.at(category).category(), category);
            assert_eq!(places.at(category).now(), QueueIs::Closed);
            assert!(matches!(places.at_mut(category).state(), QueueNow::Closed));
        }
        places.open(closed, idle);
        for category in WmmAccessCategory::ALL {
            assert_eq!(places.at(category).now(), QueueIs::Free);
            assert_eq!(places.at(category).one(), None);
            assert!(matches!(
                places.at_mut(category).state(),
                QueueNow::Free(free) if free.category() == category
            ));
        }
        assert_eq!(places.each().count(), 4);
        assert!(std::format!("{places:?}").contains("Voice"));
        let mut kept = 0;
        let (closing, _closed) = places.close(&mut port, |_| kept += 1);
        assert!(
            closing.each().all(|(category, right)| matches!(
                right,
                Some(QueueRight::Idle(idle)) if idle.category() == category
            )),
            "each right reaches the port's close idle, of its queue"
        );
        assert_eq!(kept, 0, "a free place keeps nothing of its holder's");
        assert!(
            places.each().all(|place| place.now() == QueueIs::Closed),
            "the close leaves every place closed"
        );
        let (again, closed) = places.close(&mut port, |_| kept += 1);
        assert!(
            again.each().all(|(_, right)| right.is_none()),
            "a closed place has no right to give"
        );
        assert_eq!(
            places.into_queues(closed).map(|_, queue| queue.category()),
            ByCategory::from_fn(|category| category),
            "the four queues come back, each of its category"
        );
    });
}

/// A transmit core bound on the transmit part alone runs over the model.
#[test]
fn a_transmit_core_needs_the_transmit_part_alone() {
    use oer_protocols_ieee80211_contracts_port::{
        HEADROOM, HeaderLen, OneFrame, OnePpdu, PhyRate, Protection, RadioPort, RetryPlan,
        RetryStage,
    };
    use oer_protocols_ieee80211_wire::qos::{Tid, WmmAccessCategory as Ac};
    fn header(_headroom: &mut [u8; HEADROOM]) -> HeaderLen {
        HeaderLen::new(24).unwrap()
    }
    port_of::<MODEL_PLACES>(|mut port, mut network, (radio, _), gate, idle| {
        let mut place = TransmitGate::shut();
        let GateNow::Shut(shut) = place.now() else {
            panic!("the gate's place is shut");
        };
        let _ = shut.open(&mut port, gate);
        let open = place.open_gate().expect("the gate is open");
        let mut queues = open_queues(radio.queues, idle);
        let rate = port
            .rate(PhyRate::Legacy(
                oer_protocols_ieee80211_wire::phy::LegacyRate::Ofdm6M,
            ))
            .unwrap();
        suite::a_transmit_core_needs_the_transmit_part_alone::<_, Station, _>(
            &mut port,
            &mut queues,
            Ac::Voice,
            OneFrame {
                link: &ModelLink { protected: false },
                tid: Tid::constant::<0>(),
                body: network
                    .memory(
                        1,
                        ModelMsdu {
                            len: 4,
                            front: [0; HEADROOM],
                        },
                    )
                    .expect("the buffer is free"),
                header,
            },
            OnePpdu::Acked(RetryPlan::new(RetryStage {
                rate,
                transmissions: core::num::NonZeroU8::MIN,
                protection: Protection::None,
            })),
            open,
        );
    });
}

/// The transmit fact follows the air: quiet while a chain is held, raised
/// once its air answers, and still raised while its end waits to be
/// settled; a queue's place keeps what its holder noted of its frame until
/// its settlement.
#[test]
fn the_transmit_fact_follows_the_air_and_a_place_keeps_its_note() {
    use oer_protocols_ieee80211_contracts_port::{
        HEADROOM, HeaderLen, OneFrame, OnePpdu, PhyRate, PortWake, Protection, QueueNow, RadioPort,
        RetryPlan, RetryStage,
    };
    use oer_protocols_ieee80211_wire::qos::{Tid, WmmAccessCategory as Ac};
    let mut cx = core::task::Context::from_waker(core::task::Waker::noop());
    port_of::<MODEL_PLACES>(|mut port, mut network, (radio, _), gate, idle| {
        let mut place = TransmitGate::shut();
        let GateNow::Shut(shut) = place.now() else {
            panic!("the gate's place is shut");
        };
        let _ = shut.open(&mut port, gate);
        let open = place.open_gate().expect("the gate is open");
        let mut queues = open_queues::<_, u8>(radio.queues, idle);
        assert_eq!(port.poll_facts(&mut cx).tx, None, "nothing is on the air");
        port.set_air(Ac::Voice, Air::Hold);
        let rate = port
            .rate(PhyRate::Legacy(
                oer_protocols_ieee80211_wire::phy::LegacyRate::Ofdm6M,
            ))
            .unwrap();
        let plan = RetryPlan::new(RetryStage {
            rate,
            transmissions: core::num::NonZeroU8::MIN,
            protection: Protection::None,
        });
        let QueueNow::Free(free) = queues.at_mut(Ac::Voice).state() else {
            panic!("voice is free");
        };
        let _ = free.send::<Station, _>(
            &mut port,
            OneFrame {
                link: &ModelLink { protected: false },
                tid: Tid::constant::<0>(),
                body: network
                    .memory(
                        1,
                        ModelMsdu {
                            len: 4,
                            front: [0; HEADROOM],
                        },
                    )
                    .expect("the buffer is free"),
                header: |_headroom: &mut [u8; HEADROOM]| HeaderLen::new(24).unwrap(),
            },
            OnePpdu::Acked(plan),
            open,
            suite::NOW,
            7,
        );
        assert_eq!(queues.at(Ac::Voice).one(), Some(&7), "the note is kept");
        assert_eq!(
            port.poll_facts(&mut cx).tx,
            None,
            "a held chain raises nothing"
        );
        port.set_air(Ac::Voice, Air::Ack);
        assert!(
            port.poll_facts(&mut cx).tx.is_some(),
            "an answered air raises"
        );
        let QueueNow::One(one) = queues.at_mut(Ac::Voice).state() else {
            panic!("the frame is on the air");
        };
        let Ok((ended, _)) = one.ended(
            &mut port,
            oer_protocols_ieee80211_contracts_port::TxFacts::DUE,
            suite::NOW,
        ) else {
            panic!("the frame ended");
        };
        port.set_air(Ac::Voice, Air::Hold);
        assert!(
            port.poll_facts(&mut cx).tx.is_some(),
            "an end not yet settled stays raised"
        );
        let Ok((_free, note)) = ended.settle(&mut port, |note| *note) else {
            panic!("the queue lets the frame go");
        };
        assert_eq!(note, 7);
        assert_eq!(
            queues.at(Ac::Voice).one(),
            None,
            "the note left with the frame"
        );
        assert_eq!(
            port.poll_facts(&mut cx).tx,
            None,
            "nothing is on the air again"
        );
    });
}

/// The model's state key changes with what the hardware holds: a search
/// that merges equal states merges no two different ones.
#[test]
fn the_state_key_changes_with_the_hardware() {
    port_of::<MODEL_PLACES>(|mut port, _, _, _, _| {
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

/// A long chain of one descriptor takes one frame and refuses a second
/// place: its descriptors are full.
#[test]
fn a_full_long_chain_takes_no_more_frames() {
    use oer_protocols_ieee80211_contracts_port::{
        HEADROOM, HeaderLen, LayoutRights, LongNow, LongPlace,
    };
    let future = core::pin::pin!(branded(
        async |mint: Mint<'_, PortPools<StationModelOf<1>>>, grant| {
            let install = mint.into_pools();
            let ModelMemories {
                mut network, up, ..
            } = model_memory(grant);
            let mut port: ModelPort<'_, StationModelOf<1>> =
                ModelPort::new(install.key, channel(1), up);
            let (radio, _): LayoutRights<'_, StationModelOf<1>> = install.data;
            let (first, _) = radio.chains;
            let mut place = LongPlace::new(first);
            let LongNow::Idle(idle) = place.state() else {
                panic!("the chain is idle");
            };
            let mut open = idle.open::<Station, _>(
                &mut port,
                &ModelLink { protected: false },
                oer_protocols_ieee80211_wire::qos::Tid::constant::<0>(),
            );
            let length = MpduLength::new(30).unwrap();
            let mut memory = |id| {
                network
                    .memory(
                        id,
                        ModelMsdu {
                            len: 4,
                            front: [0; HEADROOM],
                        },
                    )
                    .expect("the buffer is free")
            };
            open.place(&mut port, length)
                .expect("one descriptor is free")
                .write(memory(1), |_headroom| HeaderLen::new(26).unwrap());
            assert!(
                open.place(&mut port, length).is_err(),
                "a full chain takes no more"
            );
            assert_eq!(open.frames(), 1);
        }
    ));
    let mut cx = core::task::Context::from_waker(core::task::Waker::noop());
    assert!(core::future::Future::poll(future, &mut cx).is_ready());
}

/// A pairwise key of the station written while a chain under the
/// station's protected link is on the air is counted, its installation and
/// its removal each; a key written once the chain ended is not.
#[test]
fn a_key_written_under_a_protected_chain_on_the_air_is_counted() {
    use oer_protocols_ieee80211_contracts_port::{
        HEADROOM, HeaderLen, KeyNow, KeyPlace, OneFrame, OnePpdu, PhyRate, Protection, QueueNow,
        RetryPlan, RetryStage,
    };
    use oer_protocols_ieee80211_wire::qos::{Tid, WmmAccessCategory as Ac};
    port_of::<MODEL_PLACES>(|mut port, mut network, (radio, station), gate, idle| {
        let mut place = TransmitGate::shut();
        let GateNow::Shut(shut) = place.now() else {
            panic!("the gate's place is shut");
        };
        let _ = shut.open(&mut port, gate);
        let open = place.open_gate().expect("the gate is open");
        let mut queues = open_queues(radio.queues, idle);
        let rate = port
            .rate(PhyRate::Legacy(
                oer_protocols_ieee80211_wire::phy::LegacyRate::Ofdm6M,
            ))
            .unwrap();
        port.set_air(Ac::Voice, Air::Hold);
        let QueueNow::Free(free) = queues.at_mut(Ac::Voice).state() else {
            panic!("voice is free");
        };
        let _ = free.send::<Station, _>(
            &mut port,
            OneFrame {
                link: &ModelLink { protected: true },
                tid: Tid::constant::<0>(),
                body: network
                    .memory(
                        1,
                        ModelMsdu {
                            len: 4,
                            front: [0; HEADROOM],
                        },
                    )
                    .expect("the buffer is free"),
                header: |_headroom: &mut [u8; HEADROOM]| HeaderLen::new(24).unwrap(),
            },
            OnePpdu::Acked(RetryPlan::new(RetryStage {
                rate,
                transmissions: core::num::NonZeroU8::MIN,
                protection: Protection::None,
            })),
            open,
            suite::NOW,
            (),
        );
        let [pairwise] = station.pairwise;
        let mut key = KeyPlace::new(pairwise);
        let peer =
            oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new([2, 0, 0, 0, 0, 2]))
                .unwrap();
        let spp = oer_protocols_ieee80211_wire::security::Spp::NotNegotiated;
        let secret = oer_protocols_ieee80211_contracts_security::Ccmp128Key::new(&[1; 16]);
        let KeyNow::Empty(empty) = key.now() else {
            panic!("the key's place is empty");
        };
        let live = empty.install(&mut port, peer, &secret, spp, ());
        assert_eq!(
            port.counts().keys_under_air,
            1,
            "the installation is counted"
        );
        let _ = live.remove(&mut port, |()| {});
        assert_eq!(port.counts().keys_under_air, 2, "the removal is counted");
        port.set_air(Ac::Voice, Air::Ack);
        let QueueNow::One(one) = queues.at_mut(Ac::Voice).state() else {
            panic!("the frame is on the air");
        };
        let Ok((ended, _)) = one.ended(
            &mut port,
            oer_protocols_ieee80211_contracts_port::TxFacts::DUE,
            suite::NOW,
        ) else {
            panic!("the frame ended");
        };
        let Ok(_) = ended.settle(&mut port, |()| ()) else {
            panic!("the queue lets the frame go");
        };
        let KeyNow::Empty(empty) = key.now() else {
            panic!("the key's place is empty");
        };
        let _ = empty.install(&mut port, peer, &secret, spp, ());
        assert_eq!(
            port.counts().keys_under_air,
            2,
            "a key written with nothing on the air is not counted"
        );
    });
}
