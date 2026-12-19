//! The owner decides each agreement edge and writes it through its port at
//! once; the port here records each write.

extern crate std;

use super::*;
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_port::PhyFormat;
use oer_protocols_ieee80211_contracts_port::ReceiveRule;
use oer_protocols_ieee80211_contracts_port::Width;
use oer_protocols_ieee80211_contracts_port::data::Sealed;
use oer_protocols_ieee80211_contracts_port::data::forge_agreement_slots;
use oer_protocols_ieee80211_contracts_port::{
    Agreement, First, InstalledPairwise, InterfaceLayout, PairwiseSlot, PortBase, RadioLayout,
    Station,
};
use oer_protocols_ieee80211_contracts_port::{
    Channel, ChannelWidth, HardwareService, LowerMacCapabilities, RateSupport, RxMeta,
};
use oer_protocols_ieee80211_wire::channel::Band;
use oer_protocols_ieee80211_wire::management::DialogToken;
use oer_protocols_ieee80211_wire::phy::{HeMcs, HtMcs};
use oer_protocols_ieee80211_wire::security::Spp;
use oer_protocols_ieee80211_wire::{
    block_ack::frame::{encode_addba_request, encode_block_ack_request, parse_block_ack_action},
    frame::{MacHeader, QosControl},
    status::StatusCode,
};
use std::vec::Vec;

const LOCAL: [u8; 6] = [2, 0, 0, 0, 0, 1];
const AP: [u8; 6] = [2, 0, 0, 0, 0, 2];
const TID_0: Tid = Tid::constant::<0>();
const TID_2: Tid = Tid::constant::<2>();
const GAP: Duration = Duration::from_micros(10_000);

struct Caps;

impl Ieee80211Capabilities for Caps {
    type SppScope = oer_protocols_ieee80211_wire::security::spp::Association;
    const CAPS: LowerMacCapabilities = LowerMacCapabilities {
        bands: Band::Ghz2_4.set(),
        formats: oer_protocols_ieee80211_contracts_port::FormatWidths {
            non_ht: Width::Mhz20.set(),
            ht: Width::Mhz20.set(),
            he: Width::Mhz20.set(),
        },
        rates: RateSupport {
            dsss_cck: oer_protocols_ieee80211_contracts_port::Support::Supported,
            ofdm: oer_protocols_ieee80211_contracts_port::Support::Supported,
            ht_max_mcs: HtMcs::new(7),
            he_max_mcs: HeMcs::new(9),

            he_dcm: oer_protocols_ieee80211_contracts_port::Support::Unsupported,
            he_ldpc: oer_protocols_ieee80211_contracts_port::Support::Unsupported,
            spatial_streams: 1,
        },
        services: HardwareService::Fcs.set(),
        tx_queues: 4,
        max_mpdu_length: 2304,
        tx_power_ceiling_min_dbm: None,
        individual_no_ack: PhyFormat::NonHt.set(),
        station_receive_filters: ReceiveRule::BSS_MEMBER,
        access_point_receive_filters: ReceiveRule::BSS_MEMBER,
        rx_block_ack_max_tid: oer_protocols_ieee80211_wire::qos::Tid::constant::<7>(),
        rx_block_ack_max_window: 64,
        rx_amsdu_in_ampdu: true,
        edca_max_aifsn: 15,
        edca_max_cw_exponent: 10,
        edca_max_txop_limit: oer_protocols_ieee80211_wire::extensions::wmm::TxopLimit::new(
            u16::MAX,
        ),
    };
}

struct Frame(Vec<u8>);

/// The agreements' calls with a frame's view beside its owner, as a round
/// gives them: the harness reads the view from a copy of the owner's bytes,
/// since its owner here is the bytes themselves.
trait Given<'v, E> {
    fn given(
        &mut self,
        now: Instant,
        local: Option<[u8; 6]>,
        frame: Frame,
        meta: RxMeta,
        events: &mut impl EventSink<RxBlockAckEvent>,
    ) -> RxDisposition<Types>;
    /// An Action offered with its writes through `port`; for another
    /// association the frames held go back through it first.
    #[allow(clippy::too_many_arguments, reason = "the owner's offer with its port")]
    fn offered(
        &mut self,
        now: Instant,
        association: E,
        bssid: Bssid,
        action: BlockAckAction,
        agreements: RxAgreements,
        port: &mut Recording,
        events: &mut impl EventSink<RxBlockAckEvent>,
    ) -> Result<(), RxBlockAckRefused>;
    /// A tick, its writes through `port`.
    fn ticked(
        &mut self,
        now: Instant,
        port: &mut Recording,
        events: &mut impl EventSink<RxBlockAckEvent>,
    );
    /// A clear: the frames held go back through `port`, then the
    /// agreements end through it.
    fn cleared(&mut self, port: &mut Recording, events: &mut impl EventSink<RxBlockAckEvent>);
}

fn header_of(bytes: &[u8]) -> RxHead {
    RxHead::of(bytes).unwrap()
}

impl<'v, 'id, I: InterfaceRole, E: Copy + Eq, const WINDOW: usize> Given<'v, E>
    for RxBlockAckView<'v, 'id, I, Types, E, WINDOW>
{
    fn given(
        &mut self,
        now: Instant,
        local: Option<[u8; 6]>,
        frame: Frame,
        meta: RxMeta,
        events: &mut impl EventSink<RxBlockAckEvent>,
    ) -> RxDisposition<Types> {
        let bytes = frame.0.clone();
        let header = header_of(&bytes);
        let view = RxView {
            head: &header,
            bytes: &bytes,
        };
        self.receive(
            now,
            local.map(Eui48::new),
            frame,
            view,
            &meta,
            RetainRoom::Free,
            events,
        )
    }

    fn offered(
        &mut self,
        now: Instant,
        association: E,
        bssid: Bssid,
        action: BlockAckAction,
        agreements: RxAgreements,
        port: &mut Recording,
        events: &mut impl EventSink<RxBlockAckEvent>,
    ) -> Result<(), RxBlockAckRefused> {
        if self.association() != Some(association) {
            for frame in self.held() {
                port.0.push(Call::Recycle(frame.0));
            }
        }
        self.offer(port, now, association, bssid, action, agreements, events)
    }

    fn ticked(
        &mut self,
        now: Instant,
        port: &mut Recording,
        events: &mut impl EventSink<RxBlockAckEvent>,
    ) {
        self.tick(port, now, events);
    }

    fn cleared(&mut self, port: &mut Recording, events: &mut impl EventSink<RxBlockAckEvent>) {
        for frame in self.held() {
            port.0.push(Call::Recycle(frame.0));
        }
        self.clear(port, events);
    }
}

struct Types;

impl RxBlockAckTypes for Types {
    type Frame = Frame;
    type Caps = Caps;
}

#[derive(Debug, Eq, PartialEq)]
enum Call {
    Add { slot: u8, tid: u8, window: u16 },
    Remove(u8),
    Recycle(Vec<u8>),
}

/// The port's calls.
#[derive(Default)]
struct Recording(Vec<Call>);

impl<'id> PortBase<'id> for Recording {
    type Caps = Caps;
    type Layout = RadioLayout<(First,), 16, (InterfaceLayout<Station, 1, 1, 2>,)>;
}

impl<'id> LinkCommands<'id> for Recording {
    fn install_pairwise<I: InterfaceRole>(
        &mut self,
        _: Sealed,
        _: &PairwiseSlot<'id, I>,
        _: IndividualAddress,
        _: &oer_protocols_ieee80211_contracts_security::Ccmp128Key,
        _: Spp,
    ) {
        panic!("the agreements write no key");
    }

    fn remove_pairwise<I: InterfaceRole>(&mut self, _: Sealed, _: &InstalledPairwise<'id, I>) {
        panic!("the agreements write no key");
    }

    fn add_agreement<I: InterfaceRole>(
        &mut self,
        _: Sealed,
        slot: &AgreementSlot<'id, I>,
        agreement: &SupportedBlockAck<Caps>,
    ) {
        self.0.push(Call::Add {
            slot: slot.index(),
            tid: agreement.get().1.get(),
            window: agreement.get().3.get(),
        });
    }

    fn end_agreement<I: InterfaceRole>(&mut self, _: Sealed, agreement: &Agreement<'id, I>) {
        self.0.push(Call::Remove(agreement.index()));
    }
}

/// The banks of `N` slots of the station's interface.
fn storage<const N: usize, const FRAMES: usize, const WINDOW: usize>()
-> RxBlockAckStorage<'static, Station, Types, u32, N, FRAMES, WINDOW> {
    RxBlockAckStorage::new(forge_agreement_slots(), GAP)
}

fn bssid() -> Bssid {
    Bssid::new(IndividualAddress::new(Eui48::new(AP)).unwrap()).unwrap()
}

fn addba(tid: u8, timeout: oer_protocols_ieee80211_wire::tsf::TimeUnits) -> BlockAckAction {
    let body = encode_addba_request(
        DialogToken::new(5),
        Tid::new(tid).unwrap(),
        oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::constant::<8>(),
        timeout,
        oer_protocols_ieee80211_wire::block_ack::frame::AmsduSupport::NotSupported,
        SequenceNumber::new(100).unwrap(),
    );
    parse_block_ack_action(&body).unwrap()
}

fn qos_data(tid: u8, sequence: u16) -> Frame {
    // QoS Data, From DS: Frame Control, Duration/ID, Addresses 1 to 3,
    // Sequence Control, QoS Control.
    let mut bytes = std::vec![0x88, 0x02, 0, 0];
    bytes.extend_from_slice(&LOCAL);
    bytes.extend_from_slice(&AP);
    bytes.extend_from_slice(&AP);
    bytes.extend_from_slice(
        &SequenceNumber::new(sequence)
            .unwrap()
            .sequence_control()
            .to_bytes(),
    );
    bytes.extend_from_slice(&QosControl::from_bytes([tid, 0]).to_bytes());
    assert!(MacHeader::decode(&bytes).is_some_and(|header| header.header_len() == bytes.len()));
    bytes.extend_from_slice(&sequence.to_le_bytes());
    Frame(bytes)
}

fn meta() -> RxMeta {
    RxMeta::unavailable(Channel::ghz2_4(6, ChannelWidth::Mhz20).unwrap())
}

fn now(micros: u64) -> Instant {
    Instant::from_micros(micros)
}

fn delivered(disposition: RxDisposition<Types>) -> Option<Vec<u8>> {
    match disposition {
        RxDisposition::Deliver(frame) => Some(frame.0),
        _ => None,
    }
}

#[test]
fn an_admitted_request_installs_one_agreement_and_owes_its_success_response() {
    let mut storage = storage::<2, 8, 8>();
    let mut view = storage.view();
    let mut port = Recording::default();
    view.offered(
        now(1),
        7,
        bssid(),
        addba(3, oer_protocols_ieee80211_wire::tsf::TimeUnits::new(0)),
        RxAgreements::Admitted,
        &mut port,
        &mut (),
    )
    .unwrap();
    assert_eq!(
        port.0,
        [Call::Add {
            slot: 0,
            tid: 3,
            window: 8
        }]
    );
    let reply = view.next_reply().unwrap();
    assert_eq!((reply.place, reply.association), (ReplyPlace::Bank(0), 7));
    match parse_block_ack_action(&reply.body).unwrap() {
        BlockAckAction::AddbaResponse {
            status, parameters, ..
        } => {
            assert_eq!(
                (status, parameters.tid()),
                (StatusCode::SUCCESS, Tid::constant::<3>())
            );
        }
        other => panic!("expected an ADDBA Response, got {other:?}"),
    }
    view.sent(reply.place);
    assert!(view.next_reply().is_none());
}

#[test]
fn a_64_mpdu_request_gets_the_16_mpdu_window_its_frames_hold_and_reorders_across_it() {
    let mut storage = storage::<2, 16, 16>();
    let mut view = storage.view();
    let mut port = Recording::default();
    let body = encode_addba_request(
        DialogToken::new(5),
        Tid::constant::<0>(),
        oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::constant::<64>(),
        oer_protocols_ieee80211_wire::tsf::TimeUnits::new(0),
        oer_protocols_ieee80211_wire::block_ack::frame::AmsduSupport::NotSupported,
        SequenceNumber::new(100).unwrap(),
    );
    let request = parse_block_ack_action(&body).unwrap();
    view.offered(
        now(1),
        7,
        bssid(),
        request,
        RxAgreements::Admitted,
        &mut port,
        &mut (),
    )
    .unwrap();
    assert_eq!(
        port.0,
        [Call::Add {
            slot: 0,
            tid: 0,
            window: 16
        }]
    );
    let reply = view.next_reply().unwrap();
    match parse_block_ack_action(&reply.body).unwrap() {
        BlockAckAction::AddbaResponse {
            status, parameters, ..
        } => {
            assert_eq!(
                (status, parameters.buffer_size()),
                (
                    StatusCode::SUCCESS,
                    oer_protocols_ieee80211_wire::block_ack::frame::BufferSize::Window(
                        oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::constant::<
                            16,
                        >()
                    )
                )
            );
        }
        other => panic!("expected an ADDBA Response, got {other:?}"),
    }
    view.sent(reply.place);
    // The first MPDU of a 16-MPDU aggregate is missing: the other 15 wait,
    // then all 16 leave in sequence order when it arrives.
    for sequence in 101..116 {
        assert!(matches!(
            view.given(now(2), Some(LOCAL), qos_data(0, sequence), meta(), &mut ()),
            RxDisposition::Retained
        ));
    }
    assert!(view.pop_ready().is_none());
    assert!(matches!(
        view.given(now(3), Some(LOCAL), qos_data(0, 100), meta(), &mut ()),
        RxDisposition::Retained
    ));
    let order: Vec<_> = core::iter::from_fn(|| view.pop_ready())
        .map(|frame| frame.0)
        .collect();
    let expected: Vec<_> = (100..116).map(|sequence| qos_data(0, sequence).0).collect();
    assert_eq!(order, expected);
}

#[test]
fn a_station_without_agreements_declines_through_the_reply_queue() {
    let mut storage = storage::<1, 8, 8>();
    let mut view = storage.view();
    let mut port = Recording::default();
    view.offered(
        now(1),
        7,
        bssid(),
        addba(3, oer_protocols_ieee80211_wire::tsf::TimeUnits::new(0)),
        RxAgreements::Declined,
        &mut port,
        &mut (),
    )
    .unwrap();
    assert!(port.0.is_empty());
    let reply = view.next_reply().unwrap();
    assert_eq!(reply.place, ReplyPlace::Queued);
    match parse_block_ack_action(&reply.body).unwrap() {
        BlockAckAction::AddbaResponse { status, .. } => {
            assert_eq!(status, StatusCode::REQUEST_DECLINED);
        }
        other => panic!("expected an ADDBA Response, got {other:?}"),
    }
}

#[test]
fn reordered_data_is_retained_then_released_in_sequence_order() {
    let mut storage = storage::<1, 8, 8>();
    let mut view = storage.view();
    let mut port = Recording::default();
    view.offered(
        now(1),
        7,
        bssid(),
        addba(0, oer_protocols_ieee80211_wire::tsf::TimeUnits::new(0)),
        RxAgreements::Admitted,
        &mut port,
        &mut (),
    )
    .unwrap();
    assert!(matches!(
        view.given(now(2), Some(LOCAL), qos_data(0, 101), meta(), &mut ()),
        RxDisposition::Retained
    ));
    assert!(view.pop_ready().is_none());
    let deadline = storage.deadline();
    assert!(deadline.is_some());
    let mut view = storage.view();
    assert!(matches!(
        view.given(now(3), Some(LOCAL), qos_data(0, 100), meta(), &mut ()),
        RxDisposition::Retained
    ));
    let order: Vec<_> = core::iter::from_fn(|| view.pop_ready())
        .map(|frame| frame.0)
        .collect();
    assert_eq!(order, [qos_data(0, 100).0, qos_data(0, 101).0]);
    // Before a link exists nothing is reordered.
    assert_eq!(
        delivered(view.given(now(4), None, qos_data(0, 103), meta(), &mut ())),
        Some(qos_data(0, 103).0)
    );
}

#[test]
fn a_frame_of_another_receiver_or_transmitter_moves_no_window() {
    let mut storage = storage::<1, 8, 8>();
    let mut view = storage.view();
    let mut port = Recording::default();
    view.offered(
        now(1),
        7,
        bssid(),
        addba(0, oer_protocols_ieee80211_wire::tsf::TimeUnits::new(0)),
        RxAgreements::Admitted,
        &mut port,
        &mut (),
    )
    .unwrap();
    const OTHER: [u8; 6] = [2, 0, 0, 0, 0, 0x77];
    let bar = |receiver, transmitter| {
        encode_block_ack_request(
            Eui48::new(receiver),
            Eui48::new(transmitter),
            Tid::constant::<0>(),
            SequenceNumber::new(102).unwrap(),
        )
    };
    for at in [4, 10] {
        let mut frame = qos_data(0, 101);
        frame.0[at..at + 6].copy_from_slice(&OTHER);
        let bytes = frame.0.clone();
        assert_eq!(
            delivered(view.given(now(2), Some(LOCAL), frame, meta(), &mut ())),
            Some(bytes),
            "address at {at}"
        );
    }
    // A fragment, the last one, is not reordered either.
    let mut frame = qos_data(0, 101);
    frame.0[22] |= 1;
    let bytes = frame.0.clone();
    assert_eq!(
        delivered(view.given(now(2), Some(LOCAL), frame, meta(), &mut ())),
        Some(bytes)
    );
    for request in [bar(OTHER, AP), bar(LOCAL, OTHER)] {
        view.given(
            now(3),
            Some(LOCAL),
            Frame(request.to_vec()),
            meta(),
            &mut (),
        );
    }
    // The window is where it was: the sequence it starts at is in order.
    assert!(matches!(
        view.given(now(4), Some(LOCAL), qos_data(0, 101), meta(), &mut ()),
        RxDisposition::Retained
    ));
    assert!(view.pop_ready().is_none());
}

#[test]
fn a_forward_block_ack_request_releases_the_hole_and_is_recycled() {
    let mut storage = storage::<1, 8, 8>();
    let mut view = storage.view();
    let mut port = Recording::default();
    view.offered(
        now(1),
        7,
        bssid(),
        addba(0, oer_protocols_ieee80211_wire::tsf::TimeUnits::new(0)),
        RxAgreements::Admitted,
        &mut port,
        &mut (),
    )
    .unwrap();
    assert!(matches!(
        view.given(now(2), Some(LOCAL), qos_data(0, 101), meta(), &mut ()),
        RxDisposition::Retained
    ));
    let bar = encode_block_ack_request(
        Eui48::new(LOCAL),
        Eui48::new(AP),
        Tid::constant::<0>(),
        SequenceNumber::new(102).unwrap(),
    );
    assert!(matches!(
        view.given(now(3), Some(LOCAL), Frame(bar.to_vec()), meta(), &mut ()),
        RxDisposition::Recycle(_)
    ));
    assert_eq!(view.pop_ready().unwrap().0, qos_data(0, 101).0);
}

#[test]
fn inactivity_ends_the_agreement_with_a_delba_and_returns_its_slot() {
    let mut storage = storage::<1, 8, 8>();
    let mut view = storage.view();
    let mut port = Recording::default();
    view.offered(
        now(1),
        7,
        bssid(),
        addba(2, oer_protocols_ieee80211_wire::tsf::TimeUnits::new(1)),
        RxAgreements::Admitted,
        &mut port,
        &mut (),
    )
    .unwrap();
    let response = view.next_reply().unwrap();
    view.sent(response.place);
    view.ticked(now(1 + 1024), &mut port, &mut ());
    assert_eq!(port.0.last(), Some(&Call::Remove(0)));
    let reply = view.next_reply().unwrap();
    assert_eq!(reply.place, ReplyPlace::Queued);
    assert!(matches!(
        parse_block_ack_action(&reply.body),
        Some(BlockAckAction::Delba {
            tid: TID_2,
            initiator: oer_protocols_ieee80211_wire::block_ack::frame::DelbaInitiator::Recipient,
            ..
        })
    ));
}

#[test]
fn a_new_association_returns_every_bank_and_retained_frame_first() {
    let mut storage = storage::<1, 8, 8>();
    let mut view = storage.view();
    let mut port = Recording::default();
    view.offered(
        now(1),
        7,
        bssid(),
        addba(0, oer_protocols_ieee80211_wire::tsf::TimeUnits::new(0)),
        RxAgreements::Admitted,
        &mut port,
        &mut (),
    )
    .unwrap();
    assert!(matches!(
        view.given(now(2), Some(LOCAL), qos_data(0, 101), meta(), &mut ()),
        RxDisposition::Retained
    ));
    // The old association's frames go back and its agreement ends first;
    // the new association's request is added in the same step.
    view.offered(
        now(3),
        8,
        bssid(),
        addba(0, oer_protocols_ieee80211_wire::tsf::TimeUnits::new(0)),
        RxAgreements::Admitted,
        &mut port,
        &mut (),
    )
    .unwrap();
    assert_eq!(
        port.0,
        [
            Call::Add {
                slot: 0,
                tid: 0,
                window: 8
            },
            Call::Recycle(qos_data(0, 101).0),
            Call::Remove(0),
            Call::Add {
                slot: 0,
                tid: 0,
                window: 8
            },
        ]
    );
    assert_eq!(view.association(), Some(8));
}

#[test]
fn an_external_reply_place_never_panics_or_changes_another_bank() {
    let mut storage = storage::<1, 8, 8>();
    let mut view = storage.view();
    let mut port = Recording::default();
    view.offered(
        now(1),
        7,
        bssid(),
        addba(0, oer_protocols_ieee80211_wire::tsf::TimeUnits::new(0)),
        RxAgreements::Admitted,
        &mut port,
        &mut (),
    )
    .unwrap();
    view.sent(ReplyPlace::Bank(usize::MAX));
    assert_eq!(view.next_reply().unwrap().place, ReplyPlace::Bank(0));
}

#[derive(Default)]
struct Kept(Vec<RxBlockAckEvent>);

impl EventSink<RxBlockAckEvent> for Kept {
    fn event(&mut self, event: RxBlockAckEvent) {
        self.0.push(event);
    }
}

#[test]
fn events_follow_real_ba_reorder_timeout_duplicate_and_clear_decisions() {
    let mut events = Kept::default();
    let mut storage =
        RxBlockAckStorage::<Station, Types, u8, 1, 8, 8>::new(forge_agreement_slots(), GAP);
    let mut view = storage.view();
    let mut port = Recording::default();
    view.offered(
        now(1),
        7,
        bssid(),
        addba(0, oer_protocols_ieee80211_wire::tsf::TimeUnits::new(0)),
        RxAgreements::Admitted,
        &mut port,
        &mut events,
    )
    .unwrap();
    assert!(matches!(
        view.given(now(2), Some(LOCAL), qos_data(0, 101), meta(), &mut events),
        RxDisposition::Retained
    ));
    assert!(matches!(
        view.given(now(3), Some(LOCAL), qos_data(0, 101), meta(), &mut events),
        RxDisposition::Recycle(_)
    ));
    view.ticked(now(20_000), &mut port, &mut events);
    assert!(view.pop_ready().is_some());
    view.cleared(&mut port, &mut events);
    let events = events.0;
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(
                event,
                RxBlockAckEvent::Started {
                    tid: TID_0,
                    window
                } if window.get() == 8
            ))
            .count(),
        1
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(
                event,
                RxBlockAckEvent::Stopped {
                    tid: TID_0,
                    reason: AgreementStop::Clear
                }
            ))
            .count(),
        1
    );
    assert!(events.iter().any(|event| matches!(
        event,
        RxBlockAckEvent::Reordered {
            cause: ReorderCause::Receive,
            held: 1,
            ..
        }
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        RxBlockAckEvent::Reordered {
            cause: ReorderCause::Duplicate,
            ..
        }
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        RxBlockAckEvent::Reordered {
            cause: ReorderCause::Timeout,
            released: 1,
            missing: 1,
            ..
        }
    )));
}

#[test]
fn containment_is_built_only_for_an_enabled_sink_and_the_view_holds_no_sink() {
    use core::cell::Cell;
    #[derive(Clone, Copy)]
    struct Counted<'a> {
        meta: RxMeta,
        reads: &'a Cell<u32>,
    }
    impl RxMetadata for Counted<'_> {
        fn common(&self) -> &RxMeta {
            self.reads.set(self.reads.get().wrapping_add(1));
            &self.meta
        }
    }
    struct CountedTypes<'a> {
        _lifetime: core::marker::PhantomData<&'a ()>,
    }
    impl<'a> RxBlockAckTypes for CountedTypes<'a> {
        type Frame = Frame;
        type Caps = Caps;
    }
    let reads = Cell::new(0);
    let mut common = meta();
    common.aggregation = RxEvidence::HardwareObserved(Aggregation::Ampdu);
    let mut storage = RxBlockAckStorage::<Station, CountedTypes<'_>, u8, 1, 8, 8>::new(
        forge_agreement_slots(),
        GAP,
    );
    let mut view = storage.view();
    let counted = Counted {
        meta: common,
        reads: &reads,
    };
    let bytes = qos_data(0, 100).0;
    let header = header_of(&bytes);
    let seen = RxView {
        head: &header,
        bytes: &bytes,
    };
    let _received = view.receive(
        now(1),
        None,
        qos_data(0, 100),
        seen,
        &counted,
        RetainRoom::Free,
        &mut (),
    );
    assert_eq!(reads.get(), 0);
    let mut events = Kept::default();
    let _received = view.receive(
        now(2),
        None,
        qos_data(0, 100),
        seen,
        &counted,
        RetainRoom::Free,
        &mut events,
    );
    assert_eq!(reads.get(), 1);
    assert!(matches!(
        events.0.as_slice(),
        [RxBlockAckEvent::Contained {
            aggregation: RxEvidence::HardwareObserved(Aggregation::Ampdu),
            bytes: Some(_),
            ..
        }]
    ));
    assert_eq!(
        core::mem::size_of::<RxBlockAckView<'_, '_, Station, Types, u8, 8>>(),
        core::mem::size_of::<(
            &mut Header<u8, 8>,
            &mut [Bank<'_, Station, 8>],
            &mut [Option<Frame>]
        )>()
    );
}

#[test]
fn the_agreements_hold_frames_from_a_retained_mpdu_until_its_release_is_taken() {
    let mut storage = storage::<2, 4, 4>();
    let mut view = storage.view();
    let mut port = Recording::default();
    assert!(!view.retained() != 0);
    view.offered(
        now(1),
        7,
        bssid(),
        addba(0, oer_protocols_ieee80211_wire::tsf::TimeUnits::new(0)),
        RxAgreements::Admitted,
        &mut port,
        &mut (),
    )
    .unwrap();
    let reply = view.next_reply().unwrap();
    view.sent(reply.place);
    // 101 waits in the window for the hole at 100.
    assert!(matches!(
        view.given(now(2), Some(LOCAL), qos_data(0, 101), meta(), &mut ()),
        RxDisposition::Retained
    ));
    assert!(view.retained() != 0 && !view.has_ready());
    // 100 releases both; they are held until taken.
    assert!(matches!(
        view.given(now(2), Some(LOCAL), qos_data(0, 100), meta(), &mut ()),
        RxDisposition::Retained
    ));
    assert!(view.retained() != 0);
    while view.pop_ready().is_some() {}
    assert!(!view.retained() != 0);
}

#[test]
fn an_in_order_mpdu_goes_out_at_once_unless_released_frames_wait() {
    let mut storage = storage::<2, 4, 4>();
    let mut view = storage.view();
    let mut port = Recording::default();
    view.offered(
        now(1),
        7,
        bssid(),
        addba(0, oer_protocols_ieee80211_wire::tsf::TimeUnits::new(0)),
        RxAgreements::Admitted,
        &mut port,
        &mut (),
    )
    .unwrap();
    let reply = view.next_reply().unwrap();
    view.sent(reply.place);
    // The window's start, with nothing buffered behind it, is delivered
    // without taking a slot or a place in delivery order.
    for sequence in 100..103 {
        assert!(matches!(
            view.given(now(2), Some(LOCAL), qos_data(0, sequence), meta(), &mut ()),
            RxDisposition::Deliver(frame) if frame.0 == qos_data(0, sequence).0
        ));
    }
    assert!(!view.has_ready());
    // 104 waits for 103; 103 then releases both in order.
    assert!(matches!(
        view.given(now(2), Some(LOCAL), qos_data(0, 104), meta(), &mut ()),
        RxDisposition::Retained
    ));
    assert!(matches!(
        view.given(now(2), Some(LOCAL), qos_data(0, 103), meta(), &mut ()),
        RxDisposition::Retained
    ));
    // The next in-order MPDU waits behind the released ones.
    assert!(matches!(
        view.given(now(2), Some(LOCAL), qos_data(0, 105), meta(), &mut ()),
        RxDisposition::Retained
    ));
    let order: Vec<_> = core::iter::from_fn(|| view.pop_ready())
        .map(|frame| frame.0)
        .collect();
    assert_eq!(
        order,
        [qos_data(0, 103).0, qos_data(0, 104).0, qos_data(0, 105).0]
    );
    // A duplicate of a delivered MPDU is behind the window and recycled.
    assert!(matches!(
        view.given(now(2), Some(LOCAL), qos_data(0, 101), meta(), &mut ()),
        RxDisposition::Recycle(_)
    ));
}

/// An ADDBA Request for `tid` asking for `window`, zero included, which the
/// encoder refuses to write.
fn request_for(dialog_token: u8, tid: u8, window: u16) -> BlockAckAction {
    BlockAckAction::AddbaRequest {
        dialog_token: DialogToken::new(dialog_token),
        timeout: oer_protocols_ieee80211_wire::tsf::TimeUnits::new(0),
        starting_sequence: SequenceNumber::new(100).unwrap(),
        parameters: oer_protocols_ieee80211_wire::block_ack::frame::AddbaParameters::new(
            oer_protocols_ieee80211_wire::block_ack::frame::BlockAckPolicy::Immediate,
            oer_protocols_ieee80211_wire::block_ack::frame::AmsduSupport::NotSupported,
            Tid::new(tid).unwrap(),
            oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::new(window).map_or(
                oer_protocols_ieee80211_wire::block_ack::frame::BufferSize::Unnamed,
                oer_protocols_ieee80211_wire::block_ack::frame::BufferSize::Window,
            ),
        ),
    }
}

/// The ADDBA records of `events`, in order.
fn requested(events: &[RxBlockAckEvent]) -> Vec<(Tid, u16, AddbaOutcome)> {
    events
        .iter()
        .filter_map(|event| match *event {
            RxBlockAckEvent::Requested {
                tid,
                requested,
                outcome,
            } => Some((tid, requested.field().get(), outcome)),
            _ => None,
        })
        .collect()
}

/// Under the receive window `WINDOW`, with as many frames: each request
/// records what it asked and gets at most the window.
fn requests_get_their_window<const WINDOW: usize>() {
    let whole = u16::try_from(WINDOW).unwrap();
    for (asked, window) in [(0, whole), (8, 8), (64, whole)] {
        let mut events = Kept::default();
        let mut storage = storage::<2, WINDOW, WINDOW>();
        let mut view = storage.view();
        let mut port = Recording::default();
        view.offered(
            now(1),
            7,
            bssid(),
            request_for(5, 0, asked),
            RxAgreements::Admitted,
            &mut port,
            &mut events,
        )
        .unwrap();
        assert_eq!(
            requested(&events.0),
            [(
                Tid::constant::<0>(),
                asked,
                AddbaOutcome::Accepted {
                    window: oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::new(
                        window
                    )
                    .unwrap()
                }
            )],
            "a request for {asked}"
        );
        assert!(
            matches!(
                events.0.as_slice(),
                [
                    RxBlockAckEvent::Requested { .. },
                    RxBlockAckEvent::Started { tid: TID_0, window: started },
                ] if started.get() == window
            ),
            "the agreement starts at its addition's end, after the request: {:?}",
            events.0
        );
    }
}

#[test]
fn each_request_records_the_asked_buffer_size_and_the_window_it_got() {
    requests_get_their_window::<16>();
    requests_get_their_window::<32>();
}

#[test]
fn the_window_binds_below_the_frames() {
    // Thirty-two frames under a window of 16: a request for 64 gets 16, a
    // second TID the frames the first leaves.
    let mut events = Kept::default();
    let mut storage = storage::<2, 32, 16>();
    let mut view = storage.view();
    let mut port = Recording::default();
    for (dialog, tid) in [(5, 0), (6, 1)] {
        view.offered(
            now(1),
            7,
            bssid(),
            request_for(dialog, tid, 64),
            RxAgreements::Admitted,
            &mut port,
            &mut events,
        )
        .unwrap();
    }
    assert_eq!(
        requested(&events.0),
        [
            (
                Tid::constant::<0>(),
                64,
                AddbaOutcome::Accepted {
                    window:
                        oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::constant::<16>(
                        )
                }
            ),
            (
                Tid::constant::<1>(),
                64,
                AddbaOutcome::Accepted {
                    window:
                        oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::constant::<16>(
                        )
                }
            ),
        ]
    );
}

#[test]
fn a_second_concurrent_tid_records_the_one_frame_left_for_it() {
    let mut events = Kept::default();
    let mut storage = storage::<2, 16, 16>();
    let mut view = storage.view();
    let mut port = Recording::default();
    for (dialog, tid) in [(5, 0), (6, 1)] {
        view.offered(
            now(1),
            7,
            bssid(),
            request_for(dialog, tid, 64),
            RxAgreements::Admitted,
            &mut port,
            &mut events,
        )
        .unwrap();
    }
    assert_eq!(
        requested(&events.0),
        [
            (
                Tid::constant::<0>(),
                64,
                AddbaOutcome::Accepted {
                    window:
                        oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::constant::<16>(
                        )
                }
            ),
            (
                Tid::constant::<1>(),
                64,
                AddbaOutcome::Accepted {
                    window:
                        oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::constant::<1>(
                        )
                }
            ),
        ]
    );
    // The first agreement keeps its window: nothing ends it.
    assert!(
        !events
            .0
            .iter()
            .any(|event| matches!(event, RxBlockAckEvent::Stopped { .. }))
    );
}

#[test]
fn a_repeat_a_refusal_and_a_request_without_a_reply_place_each_record_their_outcome() {
    let mut events = Kept::default();
    let mut storage = storage::<1, 8, 8>();
    let mut view = storage.view();
    let mut port = Recording::default();
    let mut offer =
        |view: &mut RxBlockAckView<'_, 'static, Station, Types, u32, 8>, action, supported| {
            view.offered(
                now(1),
                7,
                bssid(),
                action,
                supported,
                &mut port,
                &mut events,
            )
        };
    offer(&mut view, request_for(5, 0, 8), RxAgreements::Admitted).unwrap();
    offer(&mut view, request_for(5, 0, 8), RxAgreements::Admitted).unwrap();
    // The same dialog with changed parameters, a TID no bank serves.
    offer(&mut view, request_for(5, 0, 4), RxAgreements::Admitted).unwrap();
    offer(&mut view, request_for(9, 9, 8), RxAgreements::Admitted).unwrap();
    for dialog in 0..PENDING - 2 {
        offer(
            &mut view,
            request_for(u8::try_from(dialog).unwrap(), 3, 8),
            RxAgreements::Declined,
        )
        .unwrap();
    }
    assert!(!view.can_receive_management());
    assert_eq!(
        offer(&mut view, request_for(20, 3, 0), RxAgreements::Declined),
        Err(RxBlockAckRefused::Capacity(RxBlockAckCapacity))
    );
    let records = requested(&events.0);
    assert_eq!(
        records[..4],
        [
            (
                Tid::constant::<0>(),
                8,
                AddbaOutcome::Accepted {
                    window:
                        oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::constant::<8>(
                        )
                }
            ),
            (
                Tid::constant::<0>(),
                8,
                AddbaOutcome::Repeated {
                    window:
                        oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::constant::<8>(
                        )
                }
            ),
            (
                Tid::constant::<0>(),
                4,
                AddbaOutcome::Refused(AddbaStatus::RequestDeclined)
            ),
            (
                Tid::constant::<9>(),
                8,
                AddbaOutcome::Refused(AddbaStatus::RequestDeclined)
            ),
        ]
    );
    assert_eq!(
        records.last(),
        Some(&(Tid::constant::<3>(), 0, AddbaOutcome::Unanswered))
    );
    assert_eq!(records.len(), 4 + PENDING - 2 + 1);
}

/// With only the hole's place free, a frame that would be retained goes
/// back, and the frame that closes the hole is still taken.
#[test]
fn a_full_room_gives_back_what_would_be_retained_and_takes_the_holes_frame() {
    let mut storage = storage::<1, 8, 8>();
    let mut view = storage.view();
    let mut port = Recording::default();
    view.offered(
        now(1),
        7,
        bssid(),
        addba(0, oer_protocols_ieee80211_wire::tsf::TimeUnits::new(0)),
        RxAgreements::Admitted,
        &mut port,
        &mut (),
    )
    .unwrap();
    let full = |view: &mut RxBlockAckView<'_, 'static, Station, Types, u32, 8>, sequence: u16| {
        let frame = qos_data(0, sequence);
        let bytes = frame.0.clone();
        let header = header_of(&bytes);
        let seen = RxView {
            head: &header,
            bytes: &bytes,
        };
        view.receive(
            now(2),
            Some(Eui48::new(LOCAL)),
            frame,
            seen,
            &meta(),
            RetainRoom::Full,
            &mut (),
        )
    };
    assert!(matches!(full(&mut view, 101), RxDisposition::Recycle(_)));
    assert_eq!(view.retained(), 0);
    assert_eq!(delivered(full(&mut view, 100)), Some(qos_data(0, 100).0));
}

/// The storage's reunion takes every slot back: a running agreement is
/// ended through the port first, and the frames it retained come with them.
#[test]
fn the_reunion_ends_each_running_agreement_and_takes_every_slot() {
    let mut storage = storage::<2, 8, 8>();
    let mut port = Recording::default();
    let mut view = storage.view();
    view.offered(
        now(1),
        7,
        bssid(),
        addba(0, oer_protocols_ieee80211_wire::tsf::TimeUnits::new(0)),
        RxAgreements::Admitted,
        &mut port,
        &mut (),
    )
    .unwrap();
    assert!(matches!(
        view.given(now(2), Some(LOCAL), qos_data(0, 101), meta(), &mut ()),
        RxDisposition::Retained
    ));
    assert!(!storage.is_free(), "an agreement runs");
    let (slots, frames) = storage.into_slots(&mut port);
    assert_eq!(slots.map(|slot| slot.index()), [0, 1]);
    assert_eq!(
        frames
            .into_iter()
            .flatten()
            .map(|frame| frame.0)
            .collect::<Vec<_>>(),
        [qos_data(0, 101).0]
    );
    assert_eq!(
        port.0,
        [
            Call::Add {
                slot: 0,
                tid: 0,
                window: 8
            },
            Call::Remove(0),
        ]
    );
}

/// At the radio's stop every bank rests free in place: a running
/// agreement ends with the radio, nothing is written through the port, the
/// association is forgotten, and the storage takes a new agreement after.
#[test]
fn the_rest_frees_every_bank_in_place_without_a_write() {
    let mut storage = storage::<2, 8, 8>();
    let mut port = Recording::default();
    let mut view = storage.view();
    view.offered(
        now(1),
        7,
        bssid(),
        addba(0, oer_protocols_ieee80211_wire::tsf::TimeUnits::new(0)),
        RxAgreements::Admitted,
        &mut port,
        &mut (),
    )
    .unwrap();
    assert!(!storage.is_free(), "an agreement runs");
    let writes = port.0.len();
    let (_, stopped, _) = oer_protocols_ieee80211_contracts_port::life::forge::<'static>();
    storage.rest(&stopped);
    assert!(storage.is_free(), "every bank rests free");
    assert_eq!(port.0.len(), writes, "nothing is written at rest");
    let mut view = storage.view();
    assert!(view.association().is_none(), "the association is forgotten");
    view.offered(
        now(2),
        8,
        bssid(),
        addba(0, oer_protocols_ieee80211_wire::tsf::TimeUnits::new(0)),
        RxAgreements::Admitted,
        &mut port,
        &mut (),
    )
    .unwrap();
    assert!(
        !storage.is_free(),
        "a second run takes an agreement as the first"
    );
}

/// Offer `action` to `view`, admitted, its writes through `port`.
fn asked<const WINDOW: usize>(
    view: &mut RxBlockAckView<'_, 'static, Station, Types, u32, WINDOW>,
    port: &mut Recording,
    action: BlockAckAction,
) {
    tried(view, port, action).unwrap();
}

/// Offer `action` to `view`, admitted, its writes through `port`.
fn tried<const WINDOW: usize>(
    view: &mut RxBlockAckView<'_, 'static, Station, Types, u32, WINDOW>,
    port: &mut Recording,
    action: BlockAckAction,
) -> Result<(), RxBlockAckRefused> {
    view.offered(
        now(1),
        7,
        bssid(),
        action,
        RxAgreements::Admitted,
        port,
        &mut (),
    )
}

/// The responses `view` owes, each taken as sent.
fn replies<const WINDOW: usize>(
    view: &mut RxBlockAckView<'_, 'static, Station, Types, u32, WINDOW>,
) -> usize {
    let mut count = 0;
    while let Some(reply) = view.next_reply() {
        view.sent(reply.place);
        count += 1;
    }
    count
}

/// A request repeated while its TID's agreement runs is that agreement's
/// own: one bank, one addition, its response owed again.
#[test]
fn a_repeated_request_takes_no_second_bank() {
    let mut storage = storage::<2, 16, 16>();
    let mut view = storage.view();
    let mut port = Recording::default();
    asked(&mut view, &mut port, request_for(5, 0, 8));
    assert_eq!(replies(&mut view), 1, "the response follows the addition");
    asked(&mut view, &mut port, request_for(5, 0, 8));
    assert_eq!(replies(&mut view), 1, "the repeat is answered again");
    assert_eq!(
        port.0,
        [Call::Add {
            slot: 0,
            tid: 0,
            window: 8
        }],
        "no second bank for TID 0"
    );
}

/// A request for a running TID with other parameters ends its agreement
/// and adds the new one in the same step, in the slot it freed.
#[test]
fn a_request_with_other_parameters_replaces_its_tids_agreement() {
    let mut events = Kept::default();
    let mut storage = storage::<2, 16, 16>();
    let mut view = storage.view();
    let mut port = Recording::default();
    asked(&mut view, &mut port, request_for(5, 0, 8));
    assert_eq!(replies(&mut view), 1);
    view.offered(
        now(1),
        7,
        bssid(),
        request_for(6, 0, 4),
        RxAgreements::Admitted,
        &mut port,
        &mut events,
    )
    .unwrap();
    assert_eq!(replies(&mut view), 1, "the new agreement's response");
    assert_eq!(
        port.0,
        [
            Call::Add {
                slot: 0,
                tid: 0,
                window: 8
            },
            Call::Remove(0),
            Call::Add {
                slot: 0,
                tid: 0,
                window: 4
            },
        ]
    );
    assert!(events.0.iter().any(|event| matches!(
        event,
        RxBlockAckEvent::Stopped {
            reason: AgreementStop::Replaced,
            ..
        }
    )));
}

/// With every bank busy, a request the station declines is still
/// answered.
#[test]
fn a_declined_request_is_answered_with_every_bank_busy() {
    let mut storage = storage::<1, 8, 8>();
    let mut view = storage.view();
    let mut port = Recording::default();
    asked(&mut view, &mut port, request_for(5, 0, 8));
    assert_eq!(replies(&mut view), 1);
    view.offered(
        now(1),
        7,
        bssid(),
        request_for(6, 1, 8),
        RxAgreements::Declined,
        &mut port,
        &mut (),
    )
    .unwrap();
    assert_eq!(replies(&mut view), 1, "the decline is queued");
}

#[test]
fn a_window_is_refused_exactly_at_its_bounds() {
    let capability = "the receive window is 1 to the capabilities' rx_block_ack_max_window";
    let frames = "the retained frames hold a whole window: WINDOW <= FRAMES";
    assert_eq!(window_refusal(16, 16, 64), None);
    assert_eq!(window_refusal(64, 64, 64), None);
    assert_eq!(window_refusal(1, 1, 1), None);
    assert_eq!(window_refusal(16, 32, 64), None);
    assert_eq!(window_refusal(0, 16, 64), Some(capability));
    assert_eq!(window_refusal(65, 65, 64), Some(capability));
    assert_eq!(window_refusal(16, 15, 64), Some(frames));
    assert_eq!(
        window_refusal(256, 256, u16::MAX),
        Some("the in-order releases are counted in a byte")
    );
    assert_eq!(window_refusal(255, 255, u16::MAX), None);
}
