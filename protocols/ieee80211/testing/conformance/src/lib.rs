#![expect(
    clippy::cast_possible_truncation,
    reason = "the port type and the conformance suite"
)]
#![no_std]
#![forbid(unsafe_code)]
#![deny(missing_docs)]
#![expect(
    clippy::arithmetic_side_effects,
    clippy::disallowed_macros,
    clippy::disallowed_methods,
    clippy::panic,
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "the suite's checks are assertions over a test's port"
)]

//! The conformance suite of the IEEE 802.11 port's contract: the eight
//! properties of `design/port-contract-2026-11-16.md`, section 6, as checks
//! over any port.
//!
//! A port's test implements [`Harness`] (the port, the hardware's levers
//! a test pulls, and what the hardware programmed and holds) and runs each
//! property with its installation's rights. The reference model's tests
//! run them over `oer-protocols-ieee80211-testing-model`; a chip's port runs
//! the same checks over its hardware model.

extern crate std;

use core::task::{Context, Poll, Waker};
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use std::vec::Vec;

use core::num::NonZeroU8;
use oer_portable_time::Instant;
use oer_protocols_ieee80211_contracts_port::{
    AccessPoint, AgreementIs, AgreementNow, AgreementPlace, AmpduRate, ArenaOutcome, ByCategory,
    ControlCommands, DataPlanePort, FrameSet, GateClosed, GateIs, GateNow, GateOpen, GroupIs,
    GroupNow, GroupPlace, HEADROOM, HeaderLen, InterfaceLayout, InterfaceRights, InterfaceRole,
    KeyIs, KeyNow, KeyPlace, Layout, LayoutRights, LinkCommands, MemoryWhole, MpduLength, PhyRate,
    PortBase, PortRate, PortSink, PortWake, Queue, RadioLayout, RadioPort, RadioRights, RetunePoll,
    Round, RuleIs, RuleNow, RulePlace, StartPoll, Station, StationReceive, StopFrom, StopPoll,
    StopRight, Stopped, TbttEvent, TransmitGate, TransmitPort, TxFacts, TxOutcome, ValueCommand,
};
use oer_protocols_ieee80211_contracts_port::{
    AggregatePpdu, EdcaParameterSet, First, HeaderSpec, LongChain, LongIn, LongIs, LongNow,
    LongPlace, LongPpdu, LongSettled, NoAckHeader, OneFrame, OnePpdu, OpenLong, Protection,
    QueueIs, QueueNow, QueuePlace, QueuePlaces, RetryPlan, RetryStage, Second, SizedFrame,
    StationHe, SupportedEdca,
};
use oer_protocols_ieee80211_wire::frame::MacHeader;
use oer_protocols_ieee80211_wire::phy::{
    HtGuardInterval, HtMcs, HtRate, LegacyRate, PpduBandwidth,
};

/// The instant of every call of the suite.
pub const NOW: Instant = Instant::from_micros(0);

/// A port under the suite, with the levers of its hardware.
pub trait Harness<'id, L: Layout> {
    /// The port, of the layout `L`.
    type Port: oer_protocols_ieee80211_contracts_port::Port<'id, Layout = L> + DataPlanePort<'id>;
    /// What the hardware was asked to program in a run.
    type Record: Eq + core::fmt::Debug;
    /// What the hardware holds that a stop takes down.
    type State: Eq + core::fmt::Debug;
    /// One step the hardware was asked to program for an interface.
    type Programmed: Clone + Eq + core::fmt::Debug;
    /// What the hardware holds of one interface: what its take-down clears.
    type InterfaceState: Eq + core::fmt::Debug;

    /// The port.
    fn port(&mut self) -> &mut Self::Port;
    /// The channel a run starts on.
    fn channel(&self) -> <Self::Port as RadioPort<'id>>::Channel;
    /// The network's memory of an MSDU body of `len` octets: a free
    /// buffer of the port's memory; `None` with none free or the binding
    /// ended.
    fn memory(&mut self, len: u16) -> Option<<Self::Port as TransmitPort<'id>>::Memory>;
    /// The network's name of `memory`'s buffer.
    fn name(memory: &<Self::Port as TransmitPort<'id>>::Memory) -> u32;
    /// The names of the buffers that came up on the port's end since the
    /// harness was made, in order.
    fn came_up(&mut self) -> Vec<u32>;
    /// The binding's end, as a release tells it: it sends nothing down
    /// from now on and keeps every buffer that comes up for the reunion.
    /// An ended binding stays ended.
    fn end_binding(&mut self);
    /// After the binding's end, the transmit memory whole: every buffer
    /// back, the network's and the data plane's ends reunited, once.
    /// `None` while a buffer is out or before the binding's end.
    fn transmit_whole(&mut self) -> Option<oer_portable_hand_over::Whole<'id>>;
    /// A link of the interface `I`.
    fn link<I: InterfaceRole>(&self) -> <Self::Port as TransmitPort<'id>>::Link<I>;
    /// Land a received MPDU on the ring.
    fn land(&mut self, bytes: &[u8]);
    /// The anomalies the backend may indicate.
    fn anomalies(&self) -> usize;
    /// The hardware sees the anomaly `index`.
    fn raise(&mut self, index: usize);
    /// Keep the MAC busy: the next stop's last resort runs.
    fn hold_busy(&mut self);
    /// Keep the next frames on the air until [`Self::release_air`].
    fn hold_air(&mut self);
    /// Let the air end what it holds.
    fn release_air(&mut self);
    /// Let no response answer the next frames: no ACK and no BlockAck.
    fn answer_nothing(&mut self);
    /// The chains the hardware queue of `category` carries now.
    fn chains_on(&self, category: oer_protocols_ieee80211_wire::qos::WmmAccessCategory) -> usize;
    /// What the hardware was asked to program since the last start.
    fn record(&self) -> Self::Record;
    /// What the hardware holds.
    fn state(&self) -> Self::State;
    /// What the hardware was asked to program for the interface `I` since
    /// the last start, in order.
    fn interface_record<I: InterfaceRole>(&self) -> Vec<Self::Programmed>;
    /// What the hardware holds of the interface `I`.
    fn interface_state<I: InterfaceRole>(&self) -> Self::InterfaceState;
    /// The port's own octets of its transmit slots (in front of the
    /// headroom, behind a body and its MIC's room), as the port checked
    /// them after each write and at each publication.
    fn port_octets(&self) -> PortOctets;
    /// How the closed gates the port was given were used: a retune begun
    /// with one, or an opening, while the port's own gate was open, is a
    /// closing that gave the gate before what was on the air ended.
    fn closed_gate_use(&self) -> GateUse;
}

/// How the port's closed gates were used.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GateUse {
    /// Each while the port's gate was shut.
    WhileShut,
    /// One at least while the port's gate was still open.
    WhileOpen,
}

/// The port's own octets of its transmit slots, as the port finds them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PortOctets {
    /// As the port wrote them, at every check.
    Whole,
    /// Written by someone else at a check: the engine or the network wrote
    /// outside the headroom and the body.
    Overwritten,
}

/// The layout the suite runs: the radio's two long chains of `SLOTS`, and
/// a station alone, with one pairwise key place, `GROUPS` group key slots
/// and `AGREEMENTS` agreements' slots.
pub type StationLayout<const SLOTS: usize, const GROUPS: usize, const AGREEMENTS: usize> =
    RadioLayout<(First, Second), SLOTS, (InterfaceLayout<Station, 1, GROUPS, AGREEMENTS>,)>;

/// The station's rights of the suite's layout.
pub type StationRights<'id, const GROUPS: usize, const AGREEMENTS: usize> =
    InterfaceRights<'id, Station, 1, GROUPS, AGREEMENTS>;

/// The layout of the suite's access point alone: two long chains of
/// `SLOTS`, `PAIRWISE` pairwise key places, a client each, `GROUPS` group
/// key slots and `AGREEMENTS` agreements' slots.
pub type AccessPointLayout<
    const SLOTS: usize,
    const PAIRWISE: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
> = RadioLayout<
    (First, Second),
    SLOTS,
    (InterfaceLayout<AccessPoint, PAIRWISE, GROUPS, AGREEMENTS>,),
>;

/// The layout of the suite's station and access point together: two long
/// chains of `SLOTS`; the station with one pairwise key place, the access
/// point with `PAIRWISE`, a client each; each with `GROUPS` group key slots
/// and `AGREEMENTS` agreements' slots.
pub type StationAccessPointLayout<
    const SLOTS: usize,
    const PAIRWISE: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
> = RadioLayout<
    (First, Second),
    SLOTS,
    (
        InterfaceLayout<Station, 1, GROUPS, AGREEMENTS>,
        InterfaceLayout<AccessPoint, PAIRWISE, GROUPS, AGREEMENTS>,
    ),
>;

/// The rights the suite runs an installation of the layout `L` with.
pub struct Rights<'id, L: Layout> {
    /// The radio is stopped.
    pub stopped: Option<Stopped<'id>>,
    /// The stop's right.
    pub right: StopRight<'id>,
    /// The radio's and the interfaces' rights, while the data is stopped.
    pub data: Option<LayoutRights<'id, L>>,
    /// The gate, closed.
    pub gate: Option<GateClosed<'id>>,
}

/// A sink of the TBTT, which the suite does not read.
struct Ends;

impl PortSink for Ends {
    fn tbtt(&mut self, _event: TbttEvent) {}
}

fn cx() -> Context<'static> {
    Context::from_waker(Waker::noop())
}

/// A QoS Data MPDU header of 26 octets.
/// A QoS Data header from the access point to the station.
const QOS_DATA: [u8; 26] = [
    0x88, 0x01, 0, 0, 2, 0, 0, 0, 0, 2, 2, 0, 0, 0, 0, 1, 2, 0, 0, 0, 0, 2, 0, 0, 0, 0,
];

fn header(headroom: &mut [u8; HEADROOM]) -> HeaderLen {
    // Flush against the body.
    headroom[HEADROOM - QOS_DATA.len()..].copy_from_slice(&QOS_DATA);
    HeaderLen::new(QOS_DATA.len()).unwrap()
}

/// A received QoS Data MPDU with a body of `len` octets.
pub fn data_mpdu(len: usize) -> Vec<u8> {
    let mut bytes = std::vec![0_u8; QOS_DATA.len() + len];
    bytes[..QOS_DATA.len()].copy_from_slice(&QOS_DATA);
    bytes
}

/// The idle queue rights of port `H::Port`, lent from its opening.
type Idle<'id, H, L> = ByCategory<<<H as Harness<'id, L>>::Port as TransmitPort<'id>>::QueueIdle>;

/// The closing of port `H::Port`: each queue's right as its place held it
/// at the data's stop.
type GivenBack<'id, H, L> = <<H as Harness<'id, L>>::Port as RadioPort<'id>>::Closing;

/// Start the stopped radio and confirm it: the running radio, and its
/// opening's idle queue rights.
fn run<'id, H, L: Layout>(
    harness: &mut H,
    rights: &mut Rights<'id, L>,
) -> (
    oer_protocols_ieee80211_contracts_port::Running<'id>,
    Idle<'id, H, L>,
)
where
    H: Harness<'id, L>,
{
    let channel = harness.channel();
    let stopped = rights.stopped.take().expect("the radio is stopped");
    let starting = harness.port().start(stopped, channel, NOW);
    match harness.port().poll_start(starting, &mut cx(), NOW) {
        Ok(StartPoll::Running(running, opened)) => (running, harness.port().lend(opened)),
        Ok(StartPoll::Pending(_)) | Err(_) => panic!("the start runs the radio"),
    }
}

/// Each queue's right idle, closed by its place, as data that never sent
/// gives them back: the queues go back into the radio's rights.
fn all_idle<'id, H, L, S: oer_protocols_ieee80211_contracts_port::LongChains, X, const N: usize>(
    harness: &mut H,
    rights: &mut Rights<'id, L>,
    idle: Idle<'id, H, L>,
) -> GivenBack<'id, H, L>
where
    L: Layout<Rights<'id> = (RadioRights<'id, S, N>, X)>,
    H: Harness<'id, L>,
{
    let (radio, interface) = rights.data.take().expect("the data's rights are home");
    let (queues, closing) = back(harness.port(), open_queues(radio.queues, idle));
    rights.data = Some((RadioRights { queues, ..radio }, interface));
    closing
}

/// Stop the running radio, with the queue rights the data gave back: it
/// always ends in `Stopped`.
fn stop<'id, H, L: Layout>(
    harness: &mut H,
    rights: &mut Rights<'id, L>,
    running: oer_protocols_ieee80211_contracts_port::Running<'id>,
    queues: GivenBack<'id, H, L>,
) where
    H: Harness<'id, L>,
{
    let mut stopping = harness
        .port()
        .stop(&mut rights.right, StopFrom::Running(running, queues));
    let stopped = loop {
        match harness.port().poll_stop(stopping, &mut cx(), NOW) {
            StopPoll::Stopped(stopped) => break stopped,
            StopPoll::Pending(again) => stopping = again,
        }
    };
    rights.stopped = Some(stopped);
}

/// Open the closed gate the suite holds in `gate`'s shut place.
fn open_gate<'id, H, L: Layout>(
    harness: &mut H,
    gate: &mut TransmitGate<'id>,
    closed: GateClosed<'id>,
) where
    H: Harness<'id, L>,
{
    let GateNow::Shut(shut) = gate.now() else {
        panic!("the gate's place is shut");
    };
    let _ = shut.open(harness.port(), closed);
}

/// Close the open gate of `gate`'s place: its closing ends within its
/// bound, the place is shut and the closed gate comes back.
fn close_gate<'id, H, L: Layout>(harness: &mut H, gate: &mut TransmitGate<'id>) -> GateClosed<'id>
where
    H: Harness<'id, L>,
{
    let GateNow::Open(open) = gate.now() else {
        panic!("the gate is open");
    };
    let mut closing = open.begin_close(harness.port(), NOW);
    let mut ends = Ends;
    for _ in 0..16 {
        match closing.poll(harness.port(), NOW, &mut ends) {
            Ok((_, closed)) => return closed,
            Err(again) => closing = again,
        }
        harness.port().serve(
            TxFacts::DUE,
            oer_protocols_ieee80211_contracts_port::Signal::Quiet,
            NOW,
            &mut ends,
        );
    }
    panic!("the gate closes within its bound");
}

/// The suite's key of `byte`.
fn key_of(byte: u8) -> oer_protocols_ieee80211_contracts_security::Ccmp128Key {
    oer_protocols_ieee80211_contracts_security::Ccmp128Key::new(&[byte; 16])
}

/// Install a pairwise key of `byte` for `peer` in the empty `place`.
fn install_key<'id, P: LinkCommands<'id>, I: InterfaceRole>(
    port: &mut P,
    place: &mut KeyPlace<'id, I>,
    peer: IndividualAddress,
    byte: u8,
) {
    let KeyNow::Empty(empty) = place.now() else {
        panic!("the key's place is empty");
    };
    let spp = oer_protocols_ieee80211_wire::security::Spp::NotNegotiated;
    let _ = empty.install(port, peer, &key_of(byte), spp, ());
}

/// Remove the pairwise key `place` holds.
fn remove_key<'id, P: LinkCommands<'id>, I: InterfaceRole>(
    port: &mut P,
    place: &mut KeyPlace<'id, I>,
) {
    let KeyNow::Installed(live) = place.now() else {
        panic!("the key is installed");
    };
    let _ = live.remove(port, |()| {});
}

/// Install a group key of `byte` in the empty `place`.
fn install_group<'id, P: ControlCommands<'id>, I: InterfaceRole>(
    port: &mut P,
    place: &mut GroupPlace<'id, I>,
    byte: u8,
) {
    let GroupNow::Empty(empty) = place.now() else {
        panic!("the group key's place is empty");
    };
    let key_id = oer_protocols_ieee80211_wire::ccmp::GroupKeyId::new(1).unwrap();
    let _ = empty.install(port, key_id, &key_of(byte));
}

/// Remove the group key `place` holds.
fn remove_group<'id, P: ControlCommands<'id>, I: InterfaceRole>(
    port: &mut P,
    place: &mut GroupPlace<'id, I>,
) {
    let GroupNow::Installed(live) = place.now() else {
        panic!("the group key is installed");
    };
    let _ = live.remove(port);
}

/// Set the rule `rule` with the own `address` in the rule's place, off.
fn set_rule<'id, P: ControlCommands<'id>, I: InterfaceRole>(
    port: &mut P,
    place: &mut RulePlace<'id, I>,
    address: IndividualAddress,
    rule: &I::Receive<P::Caps>,
) {
    let RuleNow::Off(off) = place.now() else {
        panic!("the rule is off");
    };
    let _ = off.set(port, address, rule);
}

/// End the rule set in `place`.
fn end_rule<'id, P: ControlCommands<'id>, I: InterfaceRole>(
    port: &mut P,
    place: &mut RulePlace<'id, I>,
) {
    let RuleNow::Set(set) = place.now() else {
        panic!("the rule is set");
    };
    let _ = set.end(port);
}

/// Add a receive agreement with `peer` on TID 0 in `place`'s free slot.
fn agree<'id, P: LinkCommands<'id>, I: InterfaceRole>(
    port: &mut P,
    place: &mut AgreementPlace<'id, I>,
    peer: IndividualAddress,
) {
    let agreement = oer_protocols_ieee80211_contracts_port::SupportedBlockAck::new(
        peer,
        oer_protocols_ieee80211_wire::qos::Tid::constant::<0>(),
        oer_protocols_ieee80211_wire::sequence::SequenceNumber::new(0).expect("a sequence number"),
        oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::new(16).expect("a window"),
    )
    .expect("the port acknowledges TID 0 with a window of 16");
    let AgreementNow::Slot(free) = place.now() else {
        panic!("the agreement's slot is free");
    };
    let _ = free.add(port, &agreement, |()| ());
}

/// End the agreement running in `place`: its slot is free.
fn disagree<'id, P: LinkCommands<'id>, I: InterfaceRole>(
    port: &mut P,
    place: &mut AgreementPlace<'id, I>,
) {
    let AgreementNow::Running(live) = place.now() else {
        panic!("the agreement runs");
    };
    let _ = live.end(port, |()| ());
}

/// The data path's settings over the port, each taken down by its own
/// write before the data's stop: a pairwise key and a group key installed,
/// then removed, a receive agreement added, then ended, values written, the
/// gate opened, then closed.
fn data_run<'id, H, const N: usize, const G: usize, const A: usize>(
    harness: &mut H,
    rights: &mut Rights<'id, StationLayout<N, G, A>>,
) where
    H: Harness<'id, StationLayout<N, G, A>>,
    H::Port: TransmitPort<'id, Ack = (), Denial = ()>,
{
    let mut gate = TransmitGate::shut();
    open_gate(
        harness,
        &mut gate,
        rights.gate.take().expect("the gate is closed"),
    );
    let (
        radio,
        StationRights {
            pairwise: [pairwise],
            groups,
            agreements,
            receive,
        },
    ) = rights.data.take().expect("the data's rights are home");
    let peer = IndividualAddress::new(Eui48::new([2, 0, 0, 0, 0, 2])).unwrap();
    let mut key = KeyPlace::new(pairwise);
    install_key(harness.port(), &mut key, peer, 1);
    assert_eq!(
        key.is(),
        KeyIs::Installed,
        "the place holds the installed key"
    );
    remove_key(harness.port(), &mut key);
    let pairwise = key.into_slot().expect("the key's place is empty");
    // A group key's install and removal give its slot back.
    let mut groups = Vec::from(groups);
    let mut group = GroupPlace::new(groups.remove(0));
    install_group(harness.port(), &mut group, 2);
    assert_eq!(
        group.is(),
        GroupIs::Installed,
        "the place holds the group key"
    );
    remove_group(harness.port(), &mut group);
    groups.insert(
        0,
        group.into_slot().expect("the group key's place is empty"),
    );
    let groups = home(groups, "every group slot is back");
    // A receive agreement's add and end give its slot back.
    let mut agreements = Vec::from(agreements);
    if !agreements.is_empty() {
        let mut agreement = AgreementPlace::new(agreements.remove(0), ());
        agree(harness.port(), &mut agreement, peer);
        assert_eq!(
            agreement.is(),
            AgreementIs::Running,
            "the place holds the agreement"
        );
        disagree(harness.port(), &mut agreement);
        let (slot, ()) = agreement.into_slot(harness.port(), |()| ());
        agreements.insert(0, slot);
    }
    let agreements = home(agreements, "every agreement's slot is back");
    // The values the run writes are its own: the stop takes them back to
    // what they were before the start.
    harness.port().set_values(ValueCommand::SetEdca(
        SupportedEdca::new(EdcaParameterSet::STANDARD_DEFAULT).expect("the standard EDCA fits"),
    ));
    harness.port().set_values(ValueCommand::SetBssColor(
        oer_protocols_ieee80211_wire::he::BssColor::new(5).expect("a BSS color"),
    ));
    harness
        .port()
        .set_values(ValueCommand::SetHe(StationHe::Off));
    rights.gate = Some(close_gate(harness, &mut gate));
    rights.data = Some((
        radio,
        StationRights {
            pairwise: [pairwise],
            groups,
            agreements,
            receive,
        },
    ));
}

/// **1. Every right is in exactly one place**: a run, its data path and its
/// stop hand every right back to the suite's places, and a retirement takes
/// them whole.
pub fn every_right_is_in_exactly_one_place<'id, H, const N: usize, const G: usize, const A: usize>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<N, G, A>>,
) where
    H: Harness<'id, StationLayout<N, G, A>>,
    H::Port: TransmitPort<'id, Ack = (), Denial = ()>,
{
    let (running, lent) = run(harness, &mut rights);
    data_run(harness, &mut rights);
    let closing = all_idle(harness, &mut rights, lent);
    stop(harness, &mut rights, running, closing);
    retire_whole(harness, rights);
}

/// The rights of `rights` back in their array, all of them.
fn home<T, const N: usize>(rights: Vec<T>, what: &str) -> [T; N] {
    match rights.try_into() {
        Ok(home) => home,
        Err(_) => panic!("{what}"),
    }
}

/// Retire and release a stopped installation, its binding told to end
/// first: every right is home, the gate closed.
fn retire_whole<'id, H, L: Layout>(harness: &mut H, rights: Rights<'id, L>)
where
    H: Harness<'id, L>,
{
    harness.end_binding();
    retire_ended(harness, rights);
}

/// Retire and release a stopped installation whose binding was told to
/// end: every right is home, the gate closed, the memory whole.
fn retire_ended<'id, H, L: Layout>(harness: &mut H, rights: Rights<'id, L>)
where
    H: Harness<'id, L>,
{
    let units = match harness.port().poll_units_home(&mut cx()) {
        Poll::Ready(units) => units,
        Poll::Pending => panic!("no unit is out"),
    };
    let transmit = harness
        .transmit_whole()
        .expect("every transmit buffer came up");
    let Rights {
        stopped,
        right,
        data,
        gate,
    } = rights;
    assert!(gate.is_some(), "the gate is closed at the stop's end");
    assert_eq!(
        harness.closed_gate_use(),
        GateUse::WhileShut,
        "no closed gate is used while the port's gate is open"
    );
    assert!(data.is_some(), "every data right is home");
    let retired = harness.port().retire(
        stopped.expect("the radio is stopped"),
        MemoryWhole::new(units, transmit),
    );
    let _released = harness.port().release(retired, right);
}

/// **The receive rule is a right**: the station's rule is set with its
/// own address, changed and ended, its place holding the right set or off;
/// the ended rule leaves the hardware as before its setting. `rule` and
/// `other` are two rules the port admits.
pub fn the_receive_rule_is_a_right<'id, H, const N: usize, const G: usize, const A: usize>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<N, G, A>>,
    address: IndividualAddress,
    rule: StationReceive<<H::Port as PortBase<'id>>::Caps>,
    other: StationReceive<<H::Port as PortBase<'id>>::Caps>,
) where
    H: Harness<'id, StationLayout<N, G, A>>,
    H::Port: TransmitPort<'id, Ack = (), Denial = ()>,
{
    let (running, lent) = run(harness, &mut rights);
    let (radio, station) = rights.data.take().expect("the rights are home");
    let off_state = harness.state();
    let mut place = RulePlace::new(station.receive);
    set_rule(harness.port(), &mut place, address, &rule);
    assert_eq!(place.is(), RuleIs::Set, "the place holds the rule set");
    assert_ne!(
        harness.state(),
        off_state,
        "the hardware holds the address and the rule"
    );
    let RuleNow::Set(mut set) = place.now() else {
        panic!("the rule is set");
    };
    set.change(harness.port(), &other);
    assert_eq!(place.is(), RuleIs::Set, "a change keeps the rule set");
    end_rule(harness.port(), &mut place);
    assert_eq!(place.is(), RuleIs::Off, "the place holds the right off");
    assert_eq!(
        harness.state(),
        off_state,
        "an ended rule leaves the hardware as before its setting"
    );
    rights.data = Some((
        radio,
        InterfaceRights {
            receive: place.into_off().expect("the rule is off"),
            ..station
        },
    ));
    let closing = all_idle(harness, &mut rights, lent);
    stop(harness, &mut rights, running, closing);
    retire_whole(harness, rights);
}

/// **A client's key goes alone**: an access point's pairwise key places,
/// a client each, are installed and removed each on its own. Two clients'
/// keys are installed, each for its own client, and the first client's is
/// removed: the hardware then holds what it holds with the second client's
/// key installed alone in its place, which a harness's state names by its
/// peer; the second's is removed in its turn, and every place comes home.
/// `PAIRWISE` is two at least.
pub fn a_clients_key_goes_alone<
    'id,
    H,
    const N: usize,
    const P: usize,
    const G: usize,
    const A: usize,
>(
    harness: &mut H,
    mut rights: Rights<'id, AccessPointLayout<N, P, G, A>>,
) where
    H: Harness<'id, AccessPointLayout<N, P, G, A>>,
    H::Port: TransmitPort<'id, Ack = (), Denial = ()>,
{
    const {
        if P < 2 {
            panic!("two clients' keys need two pairwise places");
        }
    }
    let client = |last: u8| IndividualAddress::new(Eui48::new([2, 0, 0, 0, 0, last])).unwrap();
    let (running, lent) = run(harness, &mut rights);
    let (radio, access_point) = rights.data.take().expect("the rights are home");
    let mut slots: Vec<_> = access_point.pairwise.into_iter().collect();
    let mut second = KeyPlace::new(slots.remove(1));
    let mut first = KeyPlace::new(slots.remove(0));
    let empty = harness.state();
    install_key(harness.port(), &mut first, client(1), 1);
    let first_alone = harness.state();
    install_key(harness.port(), &mut second, client(2), 2);
    assert_eq!(
        (first.index(), second.index()),
        (0, 1),
        "each key in its own place"
    );
    assert_ne!(
        harness.state(),
        first_alone,
        "the second key is the hardware's too"
    );
    remove_key(harness.port(), &mut first);
    let second_left = harness.state();
    remove_key(harness.port(), &mut second);
    assert_eq!(
        harness.state(),
        empty,
        "both keys removed, the hardware holds none"
    );
    install_key(harness.port(), &mut second, client(2), 2);
    assert_eq!(
        harness.state(),
        second_left,
        "the removal of the first client's key left the second client's as it was"
    );
    remove_key(harness.port(), &mut second);
    assert_eq!(harness.state(), empty);
    slots.insert(0, first.into_slot().expect("the first place is empty"));
    slots.insert(1, second.into_slot().expect("the second place is empty"));
    rights.data = Some((
        radio,
        InterfaceRights {
            pairwise: home(slots, "every pairwise place is back"),
            ..access_point
        },
    ));
    let closing = all_idle(harness, &mut rights, lent);
    stop(harness, &mut rights, running, closing);
    retire_whole(harness, rights);
}

/// The station's and the access point's settings of the case below: their
/// addresses, receive rules and keys' peers.
pub struct TwoInterfaces<K> {
    /// The station's own address.
    pub station: oer_protocols_ieee802_wire::IndividualAddress,
    /// The station's receive rule.
    pub station_rule: StationReceive<K>,
    /// The access point's own address: the station's key's peer.
    pub access_point: oer_protocols_ieee802_wire::IndividualAddress,
    /// The access point's receive rule.
    pub access_point_rule: oer_protocols_ieee80211_contracts_port::AccessPointReceive<K>,
    /// The access point's client: its key's peer.
    pub client: oer_protocols_ieee802_wire::IndividualAddress,
}

/// The station's places the case sets up: its pairwise key's, a group
/// key's, an agreement's and its rule's.
struct StationPlaces<'id> {
    pairwise: KeyPlace<'id, Station>,
    group: GroupPlace<'id, Station>,
    agreement: AgreementPlace<'id, Station>,
    receive: RulePlace<'id, Station>,
}

/// Set the station up: its pairwise key, its group key, an agreement with
/// its access point and its receive rule.
fn station_up<'id, H, const N: usize, const P: usize, const G: usize, const A: usize>(
    harness: &mut H,
    places: &mut StationPlaces<'id>,
    settings: &TwoInterfaces<<H::Port as PortBase<'id>>::Caps>,
) where
    H: Harness<'id, StationAccessPointLayout<N, P, G, A>>,
    H::Port: TransmitPort<'id, Ack = (), Denial = ()>,
{
    // Each step changes what the hardware holds of the station: a setting
    // up that does nothing fails here.
    let changed = |harness: &H, before: &H::InterfaceState, what: &str| {
        assert_ne!(
            &harness.interface_state::<Station>(),
            before,
            "the station's {what} is the hardware's"
        );
    };
    let before = harness.interface_state::<Station>();
    install_key(
        harness.port(),
        &mut places.pairwise,
        settings.access_point,
        1,
    );
    changed(harness, &before, "pairwise key");
    let before = harness.interface_state::<Station>();
    install_group(harness.port(), &mut places.group, 3);
    changed(harness, &before, "group key");
    let before = harness.interface_state::<Station>();
    agree(harness.port(), &mut places.agreement, settings.access_point);
    changed(harness, &before, "agreement");
    let before = harness.interface_state::<Station>();
    set_rule(
        harness.port(),
        &mut places.receive,
        settings.station,
        &settings.station_rule,
    );
    changed(harness, &before, "receive rule");
}

/// Take down what [`station_up`] set up but its pairwise key, which the
/// caller removed: its group key, its agreement and its rule.
fn station_rest_down<'id, H, const N: usize, const P: usize, const G: usize, const A: usize>(
    harness: &mut H,
    places: &mut StationPlaces<'id>,
) where
    H: Harness<'id, StationAccessPointLayout<N, P, G, A>>,
    H::Port: TransmitPort<'id, Ack = (), Denial = ()>,
{
    remove_group(harness.port(), &mut places.group);
    disagree(harness.port(), &mut places.agreement);
    end_rule(harness.port(), &mut places.receive);
}

/// Take the station down: its pairwise key, then the rest.
fn station_down<'id, H, const N: usize, const P: usize, const G: usize, const A: usize>(
    harness: &mut H,
    places: &mut StationPlaces<'id>,
) where
    H: Harness<'id, StationAccessPointLayout<N, P, G, A>>,
    H::Port: TransmitPort<'id, Ack = (), Denial = ()>,
{
    remove_key(harness.port(), &mut places.pairwise);
    station_rest_down::<H, N, P, G, A>(harness, places);
}

/// **One stops while the other runs**: a station and an access point on
/// one radio. The access point is set up with a client's key, an agreement
/// with it and its rule; the station with its pairwise key, a group key, an
/// agreement and its rule. The station is taken down to its whole bundle
/// while the access point runs: between its key's removal and the rest,
/// the access point's waiting frame goes on the air in a chain of one for
/// the access point's link and ends as asked, its memory home. The station
/// then holds nothing in the hardware, and the access point holds what it
/// held, its agreement included. The station set up again asks the
/// hardware for what its first setting up asked. Both are taken down and
/// every bundle is retired whole.
pub fn one_stops_while_the_other_runs<
    'id,
    H,
    const N: usize,
    const P: usize,
    const G: usize,
    const A: usize,
>(
    harness: &mut H,
    mut rights: Rights<'id, StationAccessPointLayout<N, P, G, A>>,
    settings: TwoInterfaces<<H::Port as PortBase<'id>>::Caps>,
) where
    H: Harness<'id, StationAccessPointLayout<N, P, G, A>>,
    H::Port: TransmitPort<'id, Ack = (), Denial = ()>,
{
    use oer_protocols_ieee80211_wire::qos::WmmAccessCategory as Ac;
    const {
        if P < 1 || G < 1 || A < 1 {
            panic!("each interface needs a pairwise place, a group slot and an agreement's slot");
        }
    }
    let (running, lent) = run(harness, &mut rights);
    let mut gate = TransmitGate::shut();
    open_gate(
        harness,
        &mut gate,
        rights.gate.take().expect("the gate is closed"),
    );
    let (radio, (station, access_point)) = rights.data.take().expect("the rights are home");
    let InterfaceRights {
        pairwise: [pairwise],
        groups,
        agreements,
        receive,
    } = station;
    let mut groups: Vec<_> = groups.into_iter().collect();
    let mut agreements: Vec<_> = agreements.into_iter().collect();
    let mut places = StationPlaces {
        pairwise: KeyPlace::new(pairwise),
        group: GroupPlace::new(groups.remove(0)),
        agreement: AgreementPlace::new(agreements.remove(0), ()),
        receive: RulePlace::new(receive),
    };
    let mut queues = open_queues(radio.queues, lent);
    let station_empty = harness.interface_state::<Station>();
    // The access point is set up first: its client's key, an agreement
    // with the client, its rule.
    let mut ap_slots: Vec<_> = access_point.pairwise.into_iter().collect();
    let mut ap_agreements: Vec<_> = access_point.agreements.into_iter().collect();
    let mut ap_key = KeyPlace::new(ap_slots.remove(0));
    let mut ap_agreement = AgreementPlace::new(ap_agreements.remove(0), ());
    let mut ap_rule = RulePlace::new(access_point.receive);
    install_key(harness.port(), &mut ap_key, settings.client, 2);
    agree(harness.port(), &mut ap_agreement, settings.client);
    set_rule(
        harness.port(),
        &mut ap_rule,
        settings.access_point,
        &settings.access_point_rule,
    );
    let before = harness.interface_record::<Station>().len();
    station_up::<H, N, P, G, A>(harness, &mut places, &settings);
    let first: Vec<_> = harness.interface_record::<Station>()[before..].to_vec();
    assert!(
        !first.is_empty(),
        "the station's setting up asked the hardware"
    );
    let ap_up = harness.interface_state::<AccessPoint>();
    // The station goes down while the access point's frame goes and ends.
    remove_key(harness.port(), &mut places.pairwise);
    let how = OnePpdu::Acked(alone(harness.port()));
    let open = gate.open_gate().expect("the gate is open");
    let _ = send_as::<AccessPoint, H, _>(harness, &mut queues, Ac::Voice, &QOS_DATA, how, open);
    let went_before = harness.came_up().len();
    {
        let QueueNow::One(one) = queues.at_mut(Ac::Voice).state() else {
            panic!("the access point's frame is on the air");
        };
        let (ended, end) = one
            .ended(harness.port(), TxFacts::DUE, NOW)
            .expect("the access point's frame ends");
        assert_eq!(
            answer(&end.outcome),
            Some(Answer::Ack),
            "it ends as it asked: acknowledged"
        );
        let _settled = ended
            .settle(harness.port(), |()| ())
            .expect("the queue lets its frame go");
    }
    assert_eq!(
        harness.came_up().len() - went_before,
        1,
        "its memory came home"
    );
    station_rest_down::<H, N, P, G, A>(harness, &mut places);
    assert_eq!(
        harness.interface_state::<Station>(),
        station_empty,
        "the station taken down holds nothing in the hardware"
    );
    assert_eq!(
        harness.interface_state::<AccessPoint>(),
        ap_up,
        "the access point holds what it held: its key, its agreement and its rule"
    );
    // The station's places are free: set up again, it asks what it asked.
    let again = harness.interface_record::<Station>().len();
    station_up::<H, N, P, G, A>(harness, &mut places, &settings);
    assert_eq!(
        harness.interface_record::<Station>()[again..],
        first[..],
        "a second setting up asks the hardware what the first asked"
    );
    station_down::<H, N, P, G, A>(harness, &mut places);
    // The access point goes down in its turn.
    remove_key(harness.port(), &mut ap_key);
    disagree(harness.port(), &mut ap_agreement);
    end_rule(harness.port(), &mut ap_rule);
    ap_slots.insert(0, ap_key.into_slot().expect("the client's place is empty"));
    let (ap_agreement, ()) = ap_agreement.into_slot(harness.port(), |()| ());
    ap_agreements.insert(0, ap_agreement);
    groups.insert(
        0,
        places
            .group
            .into_slot()
            .expect("the group key's place is empty"),
    );
    let (agreement, ()) = places.agreement.into_slot(harness.port(), |()| ());
    agreements.insert(0, agreement);
    rights.gate = Some(close_gate(harness, &mut gate));
    let (queues, given) = back(harness.port(), queues);
    rights.data = Some((
        RadioRights { queues, ..radio },
        (
            InterfaceRights {
                pairwise: [places
                    .pairwise
                    .into_slot()
                    .expect("the key's place is empty")],
                groups: home(groups, "every group slot of the station's is back"),
                agreements: home(
                    agreements,
                    "every agreement's slot of the station's is back",
                ),
                receive: places
                    .receive
                    .into_off()
                    .expect("the station's rule is off"),
            },
            InterfaceRights {
                pairwise: home(ap_slots, "every client's place is back"),
                agreements: home(
                    ap_agreements,
                    "every agreement's slot of the access point's is back",
                ),
                receive: ap_rule.into_off().expect("the access point's rule is off"),
                ..access_point
            },
        ),
    ));
    stop(harness, &mut rights, running, given);
    retire_whole(harness, rights);
}

/// **3. A second run is as the first**: what the hardware programs in a run
/// after a stop equals what it programmed in the first, and its state after
/// each stop equals its state before the first start; also after a run in
/// which each anomaly was raised, and after a stop whose last resort ran.
pub fn a_second_run_is_as_the_first<'id, H, const N: usize, const G: usize, const A: usize>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<N, G, A>>,
) where
    H: Harness<'id, StationLayout<N, G, A>>,
    H::Port: TransmitPort<'id, Ack = (), Denial = ()>,
{
    // The gate is closed at each start and opened only on a running radio;
    // the data path takes down the keys and closes the gate with their own
    // writes, so each run's data path is part of what is compared.
    let before = harness.state();
    let (running, lent) = run(harness, &mut rights);
    data_run(harness, &mut rights);
    let first = harness.record();
    let closing = all_idle(harness, &mut rights, lent);
    stop(harness, &mut rights, running, closing);
    assert_eq!(
        harness.state(),
        before,
        "a stop leaves the state before its start"
    );
    for anomaly in 0..harness.anomalies() {
        let (running, lent) = run(harness, &mut rights);
        data_run(harness, &mut rights);
        assert_eq!(harness.record(), first, "each run programs as the first");
        harness.raise(anomaly);
        let closing = all_idle(harness, &mut rights, lent);
        stop(harness, &mut rights, running, closing);
        assert_eq!(
            harness.state(),
            before,
            "the indication is clear after the stop of anomaly {anomaly}"
        );
    }
    let (running, lent) = run(harness, &mut rights);
    data_run(harness, &mut rights);
    harness.hold_busy();
    let closing = all_idle(harness, &mut rights, lent);
    stop(harness, &mut rights, running, closing);
    assert_eq!(
        harness.state(),
        before,
        "the last resort leaves the state before the start"
    );
    for _ in 0..8 {
        let (running, lent) = run(harness, &mut rights);
        data_run(harness, &mut rights);
        assert_eq!(
            harness.record(),
            first,
            "many runs in a row are as the first"
        );
        let closing = all_idle(harness, &mut rights, lent);
        stop(harness, &mut rights, running, closing);
        assert_eq!(harness.state(), before);
    }
}

/// **4. A stop ends** in `Stopped` with everything that was on the air
/// ended: the data's stop gives a queue's right back busy while its frame
/// is on the air, the radio's stop takes it, and the frame's body, which
/// the stop's reset found in its chain, goes up inside the stop.
pub fn a_stop_ends_everything_on_the_air<'id, H, const N: usize, const G: usize, const A: usize>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<N, G, A>>,
) where
    H: Harness<'id, StationLayout<N, G, A>>,
    H::Port: TransmitPort<'id, Ack = (), Denial = ()>,
{
    use oer_protocols_ieee80211_wire::qos::WmmAccessCategory as Ac;
    let (running, lent) = run(harness, &mut rights);
    let mut gate = TransmitGate::shut();
    open_gate(
        harness,
        &mut gate,
        rights.gate.take().expect("the gate is closed"),
    );
    let open = gate.open_gate().expect("the gate is open");
    let (radio, station) = rights.data.take().expect("the data's rights are home");
    let mut queues = open_queues(radio.queues, lent);
    harness.hold_air();
    let how = OnePpdu::Acked(alone(harness.port()));
    let (one, name) = send(harness, &mut queues, Ac::Voice, &PROBE_REQUEST, how, open);
    assert_eq!(one, Ac::Voice, "the frame went on voice");
    let came_up = harness.came_up();
    assert!(
        queues.each().all(|place| match place.now() {
            QueueIs::One => place.category() == Ac::Voice,
            QueueIs::Free => place.category() != Ac::Voice,
            QueueIs::Closed | QueueIs::OneEnded | QueueIs::Carried => false,
        }),
        "the data's stop finds voice's place on the air, every other free"
    );
    let (queues, given) = back(harness.port(), queues);
    stop(harness, &mut rights, running, given);
    assert_eq!(
        harness.chains_on(Ac::Voice),
        0,
        "the stop ended what was on the air"
    );
    assert_eq!(
        harness.came_up()[came_up.len()..],
        [name],
        "the stop sent the frame's body up, by its name, and no other"
    );
    harness.release_air();
    // The stop took the open gate: its place gives it back closed.
    let stopped = rights.stopped.as_ref().expect("the radio is stopped");
    rights.gate = gate.rest(stopped);
    assert!(
        rights.gate.is_some(),
        "the open gate comes back closed at rest"
    );
    rights.data = Some((RadioRights { queues, ..radio }, station));
    retire_whole(harness, rights);
}

/// **A release with the network staying ends**: the release tells the
/// binding to end while a frame is on the air; it sends nothing down from
/// then on. The stop sends the frame's body up, the units are home, and
/// the transmit memory is whole: the retirement and the release take it.
pub fn a_release_with_the_network_staying_ends<
    'id,
    H,
    const N: usize,
    const G: usize,
    const A: usize,
>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<N, G, A>>,
) where
    H: Harness<'id, StationLayout<N, G, A>>,
    H::Port: TransmitPort<'id, Ack = (), Denial = ()>,
{
    use oer_protocols_ieee80211_wire::qos::WmmAccessCategory as Ac;
    let (running, lent) = run(harness, &mut rights);
    let mut gate = TransmitGate::shut();
    open_gate(
        harness,
        &mut gate,
        rights.gate.take().expect("the gate is closed"),
    );
    let open = gate.open_gate().expect("the gate is open");
    let (radio, station) = rights.data.take().expect("the data's rights are home");
    let mut queues = open_queues(radio.queues, lent);
    harness.hold_air();
    let how = OnePpdu::Acked(alone(harness.port()));
    let (_, name) = send(harness, &mut queues, Ac::Voice, &PROBE_REQUEST, how, open);
    let came_up = harness.came_up();
    // The release's request: the binding ends before the radio's stop.
    harness.end_binding();
    assert!(
        harness.transmit_whole().is_none(),
        "the memory is not whole while a frame is on the air"
    );
    let (queues, given) = back(harness.port(), queues);
    stop(harness, &mut rights, running, given);
    assert_eq!(
        harness.came_up()[came_up.len()..],
        [name],
        "the stop sent the frame's body up to the ended binding"
    );
    harness.release_air();
    let stopped = rights.stopped.as_ref().expect("the radio is stopped");
    rights.gate = gate.rest(stopped);
    rights.data = Some((RadioRights { queues, ..radio }, station));
    retire_ended(harness, rights);
}

/// A long chain of one frame published on best effort and kept on the
/// air: the gate's closing has something to wait for.
fn long_on_the_air<'id, H, const N: usize, const G: usize, const A: usize>(
    harness: &mut H,
    place: &mut LongPlace<'id, First, N>,
    queues: &mut QueuePlaces<'id, H::Port>,
    open: &GateOpen<'id>,
) where
    H: Harness<'id, StationLayout<N, G, A>>,
    H::Port: TransmitPort<'id, Ack = (), Denial = ()>,
{
    use oer_protocols_ieee80211_wire::qos::WmmAccessCategory as Ac;
    let length = MpduLength::new(100 + QOS_DATA.len()).expect("an MPDU's length");
    let mut chain = opened(harness, place);
    let memory = harness.memory(100).expect("a buffer is free");
    chain
        .place(harness.port(), length)
        .expect("the chain has descriptors")
        .write(memory, header);
    harness.hold_air();
    let how = LongPpdu::Single(alone(harness.port()));
    let QueueNow::Free(free) = queues.at_mut(Ac::BestEffort).state() else {
        panic!("best effort is free");
    };
    let _on_air = chain.publish(free, harness.port(), how, open, NOW);
}

/// The long chain on the air ends: the air lets it go, its end is read
/// and it settles, its frame home and its place idle.
fn long_ends<'id, H, const N: usize, const G: usize, const A: usize>(
    harness: &mut H,
    place: &mut LongPlace<'id, First, N>,
    queues: &mut QueuePlaces<'id, H::Port>,
) where
    H: Harness<'id, StationLayout<N, G, A>>,
    H::Port: TransmitPort<'id, Ack = (), Denial = ()>,
{
    harness.release_air();
    let LongNow::OnAir(long) = place.state() else {
        panic!("the long chain is on the air");
    };
    let Ok((ended, _)) = long.ended(harness.port(), queues, TxFacts::DUE, NOW) else {
        panic!("the long chain ended");
    };
    let went_before = harness.came_up().len();
    let settled = ended.settle(harness.port(), FrameSet::EMPTY, queues);
    assert!(
        matches!(settled, LongSettled::Idle(_)),
        "a chain of one sent frame settles idle"
    );
    assert_eq!(
        harness.came_up().len() - went_before,
        1,
        "its frame went home"
    );
}

/// **The gate's closing waits for the air**: while a long chain is on the
/// air, a poll of the closing gate leaves its place closing and gives no
/// closed gate, however often it is asked; once the chain ended, the poll
/// shuts the place and gives the closed gate to its controller.
pub fn the_gates_closing_waits_for_the_air<'id, H, const N: usize, const G: usize, const A: usize>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<N, G, A>>,
) where
    H: Harness<'id, StationLayout<N, G, A>>,
    H::Port: TransmitPort<'id, Ack = (), Denial = ()>,
{
    let (running, lent) = run(harness, &mut rights);
    let mut gate = TransmitGate::shut();
    open_gate(
        harness,
        &mut gate,
        rights.gate.take().expect("the gate is closed"),
    );
    let (radio, station) = rights.data.take().expect("the data's rights are home");
    let (first, second) = radio.chains;
    let mut queues = open_queues(radio.queues, lent);
    let mut place = LongPlace::new(first);
    let open = gate.open_gate().expect("the gate is open");
    long_on_the_air(harness, &mut place, &mut queues, open);
    let GateNow::Open(open) = gate.now() else {
        panic!("the gate is open");
    };
    let mut closing = open.begin_close(harness.port(), NOW);
    let mut ends = Ends;
    for _ in 0..4 {
        closing = match closing.poll(harness.port(), NOW, &mut ends) {
            Ok(_) => panic!("a poll while the chain is on the air gives no closed gate"),
            Err(again) => again,
        };
    }
    assert_eq!(
        gate.is(),
        GateIs::Closing,
        "a pending poll leaves the place closing"
    );
    assert!(
        gate.open_gate().is_none(),
        "a closing gate lends no publication"
    );
    long_ends(harness, &mut place, &mut queues);
    let GateNow::Closing(closing) = gate.now() else {
        panic!("the gate is closing");
    };
    let Ok((_, closed)) = closing.poll(harness.port(), NOW, &mut ends) else {
        panic!("the gate closes once the air is quiet");
    };
    assert_eq!(
        gate.is(),
        GateIs::Shut,
        "the closed gate leaves the place shut"
    );
    let (queues, given) = back(harness.port(), queues);
    stop(harness, &mut rights, running, given);
    rights.gate = Some(closed);
    let first = idle(place, rights.stopped.as_ref());
    rights.data = Some((
        RadioRights {
            chains: (first, second),
            queues,
        },
        station,
    ));
    retire_whole(harness, rights);
}

/// **A retune begins with a closed gate the port shut**: the gate's
/// closing is polled with a long chain on the air until it gives the
/// closed gate, and the retune begun with that gate finds the port's own
/// gate shut ([`Harness::closed_gate_use`], read at the retirement).
pub fn a_retune_takes_a_gate_the_port_shut<'id, H, const N: usize, const G: usize, const A: usize>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<N, G, A>>,
) where
    H: Harness<'id, StationLayout<N, G, A>>,
    H::Port: TransmitPort<'id, Ack = (), Denial = ()>,
{
    let (running, lent) = run(harness, &mut rights);
    let mut gate = TransmitGate::shut();
    open_gate(
        harness,
        &mut gate,
        rights.gate.take().expect("the gate is closed"),
    );
    let (radio, station) = rights.data.take().expect("the data's rights are home");
    let (first, second) = radio.chains;
    let mut queues = open_queues(radio.queues, lent);
    let mut place = LongPlace::new(first);
    let open = gate.open_gate().expect("the gate is open");
    long_on_the_air(harness, &mut place, &mut queues, open);
    let GateNow::Open(open) = gate.now() else {
        panic!("the gate is open");
    };
    let mut closing = open.begin_close(harness.port(), NOW);
    let mut ends = Ends;
    // The closing is polled until it answers; the chain ends between two
    // polls. Which poll answers is the place's to say, not this case's.
    let closed = loop {
        match closing.poll(harness.port(), NOW, &mut ends) {
            Ok((_, closed)) => break closed,
            Err(again) => closing = again,
        }
        if let LongIs::OnAir(..) = place.now() {
            long_ends(harness, &mut place, &mut queues);
        } else {
            panic!("the gate closes once the air is quiet");
        }
    };
    let channel = harness.channel();
    let retuning = harness.port().retune(running, channel, &closed, NOW);
    let running = match harness.port().poll_retune(retuning, &mut cx(), NOW) {
        Ok(RetunePoll::Running(running)) => running,
        Ok(RetunePoll::Pending(_)) | Err(_) => panic!("the retune runs the radio"),
    };
    if let LongIs::OnAir(..) = place.now() {
        long_ends(harness, &mut place, &mut queues);
    }
    let (queues, given) = back(harness.port(), queues);
    stop(harness, &mut rights, running, given);
    rights.gate = Some(closed);
    let first = idle(place, rights.stopped.as_ref());
    rights.data = Some((
        RadioRights {
            chains: (first, second),
            queues,
        },
        station,
    ));
    retire_whole(harness, rights);
}

/// **A stop takes every place in any state**: a pairwise key, a group key,
/// an agreement and the receive rule written, the gate open, an anomaly
/// indicated after the writes (or none), and the data and the radio
/// stopped without a write of their own: each place comes to rest from the
/// stopped radio, the gate's closed, and the hardware holds what it held
/// before the start. `address` and `rule` are the station's own.
pub fn a_stop_takes_every_place_in_any_state<
    'id,
    H,
    const N: usize,
    const G: usize,
    const A: usize,
>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<N, G, A>>,
    address: IndividualAddress,
    rule: StationReceive<<H::Port as PortBase<'id>>::Caps>,
) where
    H: Harness<'id, StationLayout<N, G, A>>,
    H::Port: TransmitPort<'id, Ack = (), Denial = ()>,
{
    const {
        if G < 1 || A < 1 {
            panic!("the case needs a group slot and an agreement's slot");
        }
    }
    let peer = IndividualAddress::new(Eui48::new([2, 0, 0, 0, 0, 2])).unwrap();
    let before = harness.state();
    // Each anomaly in its turn, then none.
    for anomaly in (0..harness.anomalies()).map(Some).chain([None]) {
        let (running, lent) = run(harness, &mut rights);
        let mut gate = TransmitGate::shut();
        open_gate(
            harness,
            &mut gate,
            rights.gate.take().expect("the gate is closed"),
        );
        let (
            radio,
            StationRights {
                pairwise: [pairwise],
                groups,
                agreements,
                receive,
            },
        ) = rights.data.take().expect("the data's rights are home");
        let mut groups = Vec::from(groups);
        let mut agreements = Vec::from(agreements);
        let mut key = KeyPlace::new(pairwise);
        let mut group = GroupPlace::new(groups.remove(0));
        let mut agreement = AgreementPlace::new(agreements.remove(0), ());
        let mut receiving = RulePlace::new(receive);
        install_key(harness.port(), &mut key, peer, 1);
        install_group(harness.port(), &mut group, 2);
        agree(harness.port(), &mut agreement, peer);
        set_rule(harness.port(), &mut receiving, address, &rule);
        if let Some(anomaly) = anomaly {
            harness.raise(anomaly);
            assert!(
                harness.port().poll_facts(&mut cx()).needs_stop.is_raised(),
                "the anomaly is indicated after the writes"
            );
        }
        let (queues, closing) = back(harness.port(), open_queues(radio.queues, lent));
        stop(harness, &mut rights, running, closing);
        let stopped = rights.stopped.as_ref().expect("the radio is stopped");
        key.rest(stopped, |()| {});
        group.rest(stopped);
        agreement.rest(stopped, |()| ());
        receiving.rest(stopped);
        rights.gate = gate.rest(stopped);
        assert!(
            rights.gate.is_some(),
            "the open gate comes back closed at rest"
        );
        assert_eq!(
            (key.is(), group.is(), agreement.is(), receiving.is()),
            (KeyIs::Empty, GroupIs::Empty, AgreementIs::Slot, RuleIs::Off),
            "every place is at rest"
        );
        assert_eq!(
            harness.state(),
            before,
            "the stop took down what the places wrote"
        );
        groups.insert(
            0,
            group.into_slot().expect("the group key's place is at rest"),
        );
        let (agreement, ()) = agreement.into_slot(harness.port(), |()| ());
        agreements.insert(0, agreement);
        rights.data = Some((
            RadioRights { queues, ..radio },
            StationRights {
                pairwise: [key.into_slot().expect("the key's place is at rest")],
                groups: home(groups, "every group slot is back"),
                agreements: home(agreements, "every agreement's slot is back"),
                receive: receiving.into_off().expect("the rule's place is at rest"),
            },
        ));
    }
    retire_whole(harness, rights);
}

/// A Probe Request's header: management, subtype 4, to an individual
/// receiver, 24 octets.
const PROBE_REQUEST: [u8; 24] = [
    0x40, 0, 0, 0, 2, 0, 0, 0, 0, 2, 2, 0, 0, 0, 0, 1, 2, 0, 0, 0, 0, 2, 0, 0,
];

/// A Probe Request's header to every station: a group receiver.
const BROADCAST_PROBE: [u8; 24] = [
    0x40, 0, 0, 0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 2, 0, 0, 0, 0, 1, 0xff, 0xff, 0xff, 0xff,
    0xff, 0xff, 0, 0,
];

/// A BlockAckReq's first 16 octets: control, subtype 8, to an individual
/// receiver; its control and its starting sequence follow in the body.
const BLOCK_ACK_REQUEST: [u8; 16] = [0x84, 0, 0, 0, 2, 0, 0, 0, 0, 2, 2, 0, 0, 0, 0, 1];

/// The front `bytes` writes flush against the body.
fn front(bytes: &'static [u8]) -> impl FnOnce(&mut [u8; HEADROOM]) -> HeaderLen {
    move |headroom| {
        headroom[HEADROOM - bytes.len()..].copy_from_slice(bytes);
        HeaderLen::new(bytes.len()).unwrap()
    }
}

/// Send a role-written frame of the header `bytes` and a body of 4 octets,
/// by its memory's handle, in the free queue of `category`'s chain of one,
/// for the station's link, as `how`: the category it went on and the
/// name of its buffer.
fn send<'id, H, L: Layout>(
    harness: &mut H,
    queues: &mut QueuePlaces<'id, H::Port>,
    category: oer_protocols_ieee80211_wire::qos::WmmAccessCategory,
    bytes: &'static [u8],
    how: OnePpdu<'id, <H::Port as PortBase<'id>>::Caps>,
    open: &GateOpen<'id>,
) -> (oer_protocols_ieee80211_wire::qos::WmmAccessCategory, u32)
where
    H: Harness<'id, L>,
    H::Port: TransmitPort<'id>,
{
    send_as::<Station, H, L>(harness, queues, category, bytes, how, open)
}

/// [`send`] for a link of the interface `I`.
fn send_as<'id, I: InterfaceRole, H, L: Layout>(
    harness: &mut H,
    queues: &mut QueuePlaces<'id, H::Port>,
    category: oer_protocols_ieee80211_wire::qos::WmmAccessCategory,
    bytes: &'static [u8],
    how: OnePpdu<'id, <H::Port as PortBase<'id>>::Caps>,
    open: &GateOpen<'id>,
) -> (oer_protocols_ieee80211_wire::qos::WmmAccessCategory, u32)
where
    H: Harness<'id, L>,
    H::Port: TransmitPort<'id>,
{
    let link = harness.link::<I>();
    let tid = oer_protocols_ieee80211_wire::qos::Tid::constant::<0>();
    let memory = harness.memory(4).expect("a buffer is free");
    let name = H::name(&memory);
    let QueueNow::Free(free) = queues.at_mut(category).state() else {
        panic!("the queue is free");
    };
    let went = free
        .send::<I, _>(
            harness.port(),
            OneFrame {
                link: &link,
                tid,
                body: memory,
                header: front(bytes),
            },
            how,
            open,
            NOW,
            (),
        )
        .category();
    (went, name)
}

/// The queues back from their places, each queue's right as it is closed
/// by the port.
fn back<'id, P: DataPlanePort<'id>>(
    port: &mut P,
    mut queues: QueuePlaces<'id, P>,
) -> (ByCategory<Queue<'id>>, P::Closing) {
    let (closing, closed) = queues.close(port, |()| {});
    (queues.into_queues(closed), closing)
}

/// The places of the four queues, open with the idle rights `idle`.
fn open_queues<'id, P: TransmitPort<'id>, T>(
    queues: ByCategory<Queue<'id>>,
    idle: ByCategory<P::QueueIdle>,
) -> QueuePlaces<'id, P, T> {
    let (mut places, closed) = QueuePlaces::closed(queues);
    places.open(closed, idle);
    places
}

/// The four kinds of a chain of one, a category each: an acknowledged
/// frame on voice, a frame without acknowledgement on video, a group frame
/// on best effort, a BlockAckReq on background.
fn four_kinds<'id, P: RadioPort<'id>>(port: &P) -> ByCategory<OnePpdu<'id, P::Caps>> {
    let rate = port
        .rate(PhyRate::Legacy(LegacyRate::Ofdm6M))
        .expect("the port sends 6 Mb/s");
    let individual = MacHeader::decode(&QOS_DATA)
        .and_then(|header| HeaderSpec::from_mac_header(header, IndividualAddress::new))
        .and_then(NoAckHeader::new)
        .expect("a QoS Data header");
    let group = MacHeader::decode(&BROADCAST_PROBE)
        .and_then(|header| {
            HeaderSpec::from_mac_header(header, oer_protocols_ieee802_wire::GroupAddress::new)
        })
        .expect("a group header");
    let length = |octets: usize| MpduLength::new(octets).expect("an MPDU's length");
    let legacy = rate.legacy().expect("6 Mb/s is non-HT");
    ByCategory {
        voice: OnePpdu::Acked(alone(port)),
        video: OnePpdu::NoAck {
            frame: SizedFrame::new(individual, length(QOS_DATA.len() + 4)).expect("a sized frame"),
            rate: rate
                .no_ack()
                .expect("6 Mb/s carries a frame without an ACK"),
        },
        best_effort: OnePpdu::Group {
            frame: SizedFrame::new(group, length(BROADCAST_PROBE.len() + 4))
                .expect("a sized frame"),
            rate,
        },
        background: OnePpdu::BlockAckRequest {
            receiver: IndividualAddress::new(Eui48::new([2, 0, 0, 0, 0, 2])).unwrap(),
            transmitter: Eui48::new([2, 0, 0, 0, 0, 1]),
            tid: oer_protocols_ieee80211_wire::qos::Tid::constant::<0>(),
            starting_sequence: oer_protocols_ieee80211_wire::sequence::SequenceNumber::ZERO,
            plan: RetryPlan::new(RetryStage {
                rate: legacy,
                transmissions: NonZeroU8::MIN,
                protection: Protection::None,
            }),
        },
    }
}

/// The headers of the four kinds' frames, each of its kind's category.
const FOUR_FRONTS: ByCategory<&[u8]> = ByCategory {
    voice: &PROBE_REQUEST,
    video: &QOS_DATA,
    best_effort: &BROADCAST_PROBE,
    background: &BLOCK_ACK_REQUEST,
};

/// The response a kind's end names.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Answer {
    /// An ACK.
    Ack,
    /// None was solicited.
    Unsolicited,
    /// A BlockAck.
    BlockAck,
    /// The solicited response did not come.
    Timeout,
}

/// What a single's outcome says of its response.
fn answer<A, D>(
    outcome: &oer_protocols_ieee80211_contracts_port::SingleOutcome<A, D>,
) -> Option<Answer> {
    use oer_protocols_ieee80211_contracts_port::{SingleEnd, SingleResponse};
    match outcome {
        TxOutcome::Ended(SingleEnd::Delivered { response, .. }) => Some(match response {
            SingleResponse::Ack(_) => Answer::Ack,
            SingleResponse::Unsolicited => Answer::Unsolicited,
            SingleResponse::BlockAck { .. } => Answer::BlockAck,
        }),
        TxOutcome::Ended(SingleEnd::AckTimeout(_)) => Some(Answer::Timeout),
        _ => None,
    }
}

/// The four kinds on the air together, one a queue's chain of one, each
/// ended and settled: each end's response and how many frames' memory came
/// home; every queue's place is free again.
fn four_ends<'id, H, L: Layout>(
    harness: &mut H,
    queues: &mut QueuePlaces<'id, H::Port>,
    open: &GateOpen<'id>,
) -> (ByCategory<Option<Answer>>, usize)
where
    H: Harness<'id, L>,
    H::Port: TransmitPort<'id, Ack = (), Denial = ()>,
{
    let kinds = four_kinds(harness.port());
    for (category, how) in kinds.each() {
        let bytes = *FOUR_FRONTS.at(category);
        let _ = send(harness, queues, category, bytes, *how, open);
    }
    let mut answers = ByCategory::default();
    let went_before = harness.came_up().len();
    for category in ByCategory::<Answer>::ORDER {
        let QueueNow::One(one) = queues.at_mut(category).state() else {
            panic!("each kind is on the air");
        };
        let (ended, end) = one
            .ended(harness.port(), TxFacts::DUE, NOW)
            .expect("the chain of one ended");
        *answers.at_mut(category) = answer(&end.outcome);
        let _settled = ended
            .settle(harness.port(), |()| ())
            .expect("the queue lets its frame go");
        assert_eq!(
            queues.at(category).now(),
            QueueIs::Free,
            "a settled chain of one's queue is free"
        );
    }
    (answers, harness.came_up().len() - went_before)
}

/// **Each kind ends with its own response**: the four kinds of a chain of
/// one on the queues, together; an acknowledged frame ends with its ACK, a
/// frame without acknowledgement and a group frame with none solicited, a
/// BlockAckReq with its BlockAck; when nothing answers, the two that
/// solicited a response time out and the two that solicited none are
/// delivered. Each frame's memory comes home at its settlement.
pub fn each_kind_ends_with_its_own_response<
    'id,
    H,
    const N: usize,
    const G: usize,
    const A: usize,
>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<N, G, A>>,
) where
    H: Harness<'id, StationLayout<N, G, A>>,
    H::Port: TransmitPort<'id, Ack = (), Denial = ()>,
{
    let (running, lent) = run(harness, &mut rights);
    let mut gate = TransmitGate::shut();
    open_gate(
        harness,
        &mut gate,
        rights.gate.take().expect("the gate is closed"),
    );
    let open = gate.open_gate().expect("the gate is open");
    let (radio, station) = rights.data.take().expect("the rights are home");
    let mut queues = open_queues(radio.queues, lent);
    let (answers, went_home) = four_ends(harness, &mut queues, open);
    assert_eq!(
        answers,
        ByCategory {
            voice: Some(Answer::Ack),
            video: Some(Answer::Unsolicited),
            best_effort: Some(Answer::Unsolicited),
            background: Some(Answer::BlockAck)
        },
        "each kind ends with the response it solicits"
    );
    assert_eq!(went_home, 4, "every frame's memory came up");
    harness.answer_nothing();
    let (answers, went_home) = four_ends(harness, &mut queues, open);
    assert_eq!(
        answers,
        ByCategory {
            voice: Some(Answer::Timeout),
            video: Some(Answer::Unsolicited),
            best_effort: Some(Answer::Unsolicited),
            background: Some(Answer::Timeout)
        },
        "with nothing answering, a frame that solicited nothing is still delivered"
    );
    assert_eq!(went_home, 4, "every frame's memory came up");
    rights.gate = Some(close_gate(harness, &mut gate));
    let (queues, given) = back(harness.port(), queues);
    rights.data = Some((RadioRights { queues, ..radio }, station));
    stop(harness, &mut rights, running, given);
    retire_whole(harness, rights);
}

/// **A role-written frame comes home**: a frame of the role's, by its
/// memory's handle in a queue's chain of one, comes home at its end's
/// settlement; another, on the air at a stop, ends withdrawn and comes home
/// at its settlement, and its queue is free for the retirement.
pub fn a_role_frame_comes_home_at_its_end_and_at_a_stop<
    'id,
    H,
    const N: usize,
    const G: usize,
    const A: usize,
>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<N, G, A>>,
) where
    H: Harness<'id, StationLayout<N, G, A>>,
    H::Port: TransmitPort<'id, Ack = (), Denial = ()>,
{
    use oer_protocols_ieee80211_wire::qos::WmmAccessCategory as Ac;
    let (running, lent) = run(harness, &mut rights);
    let mut gate = TransmitGate::shut();
    open_gate(
        harness,
        &mut gate,
        rights.gate.take().expect("the gate is closed"),
    );
    let open = gate.open_gate().expect("the gate is open");
    let (radio, station) = rights.data.take().expect("the rights are home");
    let mut queues = open_queues(radio.queues, lent);
    let no_ack = four_kinds(harness.port()).video;
    let went_before = harness.came_up().len();
    // At its end.
    let (_, first) = send(harness, &mut queues, Ac::Video, &QOS_DATA, no_ack, open);
    {
        let QueueNow::One(one) = queues.at_mut(Ac::Video).state() else {
            panic!("the frame is on the air");
        };
        let Ok((ended, _)) = one.ended(harness.port(), TxFacts::DUE, NOW) else {
            panic!("the frame ended");
        };
        let _settled = ended
            .settle(harness.port(), |()| ())
            .expect("the queue lets its frame go");
    }
    assert_eq!(
        harness.came_up()[went_before..],
        [first],
        "the role's frame came up at its end, by its name"
    );
    // At a stop.
    harness.hold_air();
    let (_, second) = send(harness, &mut queues, Ac::Video, &QOS_DATA, no_ack, open);
    let (queues, given) = back(harness.port(), queues);
    stop(harness, &mut rights, running, given);
    assert_eq!(
        harness.came_up()[went_before..],
        [first, second],
        "the role's frame on the air came up inside the stop, by its name"
    );
    harness.release_air();
    // The stop took the open gate: its place gives it back closed.
    let stopped = rights.stopped.as_ref().expect("the radio is stopped");
    rights.gate = gate.rest(stopped);
    assert!(
        rights.gate.is_some(),
        "the open gate comes back closed at rest"
    );
    rights.data = Some((RadioRights { queues, ..radio }, station));
    retire_whole(harness, rights);
}

/// **5. The indication**: an anomaly raises "the port needs a stop" in the
/// port's facts, with no payload, until the stop that follows.
pub fn the_indication_holds_until_the_stop<'id, H, const N: usize, const G: usize, const A: usize>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<N, G, A>>,
) where
    H: Harness<'id, StationLayout<N, G, A>>,
    H::Port: TransmitPort<'id, Ack = (), Denial = ()>,
{
    for anomaly in 0..harness.anomalies() {
        let (running, lent) = run(harness, &mut rights);
        assert!(!harness.port().poll_facts(&mut cx()).needs_stop.is_raised());
        harness.raise(anomaly);
        assert!(harness.port().poll_facts(&mut cx()).needs_stop.is_raised());
        assert!(
            harness.port().poll_facts(&mut cx()).needs_stop.is_raised(),
            "the indication is latched"
        );
        let closing = all_idle(harness, &mut rights, lent);
        stop(harness, &mut rights, running, closing);
        assert!(!harness.port().poll_facts(&mut cx()).needs_stop.is_raised());
    }
}

/// **6. A unit is in one of** the ring, a staging place (staged, taken or
/// lent), gone: a round hands what the ring held, a unit not taken goes
/// back, a lent one comes home when the network drops it.
pub fn a_unit_is_in_one_place<'id, H, const N: usize, const G: usize, const A: usize>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<N, G, A>>,
) where
    H: Harness<'id, StationLayout<N, G, A>>,
    H::Port: TransmitPort<'id, Ack = (), Denial = ()>,
{
    let (running, lent) = run(harness, &mut rights);
    harness.land(&data_mpdu(40));
    harness.land(&data_mpdu(40));
    let mut round = Round::open(harness.port(), NOW);
    let first = round.staged().expect("the ring held two units");
    let handle = first.take();
    let Some(_second) = round.staged() else {
        panic!("the ring held two units");
    };
    assert!(round.staged().is_none());
    let lendable = round
        .unit(&handle)
        .unwrap()
        .lendable()
        .expect("a unit can be lent");
    let unit = round.lend(handle, lendable);
    let _ = round.close();
    assert!(
        harness.port().poll_units_home(&mut cx()).is_pending(),
        "a lent unit keeps the network's units out"
    );
    drop(unit);
    let round = Round::open(harness.port(), NOW);
    assert_eq!(round.reclaimed(), 1, "the lent unit came home");
    let _ = round.close();
    assert!(harness.port().poll_units_home(&mut cx()).is_ready());
    let closing = all_idle(harness, &mut rights, lent);
    stop(harness, &mut rights, running, closing);
}

/// **7. An aggregate's prefix**: a publication at a rate that admits less
/// than the arena holds sends the longest prefix, one frame at least, and
/// What one publication of a long chain of `frames` frames did: the frames
/// that went and whether the outcome says one MPDU went.
struct Publication {
    sent: FrameSet,
    single: bool,
}

/// Fill the first long chain with `frames` frames of `body` octets, publish
/// it on best effort as `how` makes it, end it and settle it keeping
/// nothing; the frames that did not go stay in place with no attempt spent.
fn publication<'id, H, const N: usize, const G: usize, const A: usize>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<N, G, A>>,
    length: MpduLength<<H::Port as PortBase<'id>>::Caps>,
    body: u16,
    frames: u8,
    how: impl FnOnce(&H::Port) -> LongPpdu<'id, <H::Port as PortBase<'id>>::Caps>,
) -> Publication
where
    H: Harness<'id, StationLayout<N, G, A>>,
    H::Port: TransmitPort<'id, Ack = (), Denial = ()>,
{
    use oer_protocols_ieee80211_wire::qos::WmmAccessCategory as Ac;
    let (running, lent) = run(harness, &mut rights);
    let mut gate = TransmitGate::shut();
    open_gate(
        harness,
        &mut gate,
        rights.gate.take().expect("the gate is closed"),
    );
    let open = gate.open_gate().expect("the gate is open");
    let (data, station) = rights.data.take().expect("the data's rights are home");
    let (first, second) = data.chains;
    let mut queues = open_queues(data.queues, lent);
    let mut place = LongPlace::new(first);
    let mut chain = opened(harness, &mut place);
    for _ in 0..frames {
        let memory = harness.memory(body).expect("a buffer is free");
        let port = harness.port();
        chain
            .place(port, length)
            .expect("the chain has descriptors")
            .write(memory, header);
    }
    assert_eq!(chain.frames(), frames);
    assert_eq!(
        harness.port_octets(),
        PortOctets::Whole,
        "the writes leave the port's octets in front of the headroom and behind the body whole"
    );
    let how = how(harness.port());
    let QueueNow::Free(free) = queues.at_mut(Ac::BestEffort).state() else {
        panic!("best effort is free");
    };
    let on_air = chain.publish(free, harness.port(), how, open, NOW);
    assert_eq!(queues.at(Ac::BestEffort).now(), QueueIs::Carried);
    assert_eq!(
        harness.port_octets(),
        PortOctets::Whole,
        "the port's octets are whole at the publication"
    );
    let sent = on_air.sent();
    assert!(!sent.is_empty(), "one frame goes at least");
    assert_eq!(
        u32::from(on_air.went()),
        sent.len(),
        "how many went is the prefix's length"
    );
    assert_eq!(
        sent,
        FrameSet::prefix(sent.len() as u8),
        "the sent frames are a prefix"
    );
    let Ok((ended, end)) = on_air.ended(harness.port(), &mut queues, TxFacts::DUE, NOW) else {
        panic!("the chain ended");
    };
    assert_eq!(end.sent, sent);
    let single = matches!(end.outcome, ArenaOutcome::Single(_));
    let went_before = harness.came_up().len();
    let settled = ended.settle(harness.port(), FrameSet::EMPTY, &mut queues);
    assert_eq!(
        u32::try_from(harness.came_up().len() - went_before).ok(),
        Some(sent.len()),
        "the sent frames go up"
    );
    match settled {
        LongSettled::Kept(kept) => {
            assert_eq!(
                u32::from(kept.frames()),
                u32::from(frames) - sent.len(),
                "no attempt of the rest was spent"
            );
            let _ = kept.withdraw(harness.port());
        }
        LongSettled::Idle(_) => {
            assert_eq!(sent.len(), u32::from(frames), "every frame went");
        }
        LongSettled::OnAir(_) => panic!("the chain's queue lets it go"),
    }
    assert_eq!(
        queues.at(Ac::BestEffort).now(),
        QueueIs::Free,
        "the settlement frees the chain's queue"
    );
    rights.gate = Some(close_gate(harness, &mut gate));
    let (queues, given) = back(harness.port(), queues);
    stop(harness, &mut rights, running, given);
    let first = idle(place, rights.stopped.as_ref());
    rights.data = Some((
        RadioRights {
            chains: (first, second),
            queues,
        },
        station,
    ));
    retire_whole(harness, rights);
    Publication { sent, single }
}

/// The long chain of `place`, idle, opened for the station's link.
fn opened<'p, 'id, H, L: Layout, M, const S: usize>(
    harness: &mut H,
    place: &'p mut LongPlace<'id, M, S>,
) -> OpenLong<'p, 'id, M, S>
where
    H: Harness<'id, L>,
    H::Port: TransmitPort<'id>,
    M: LongIn<<<H::Port as PortBase<'id>>::Layout as Layout>::Longs>,
{
    let link = harness.link::<Station>();
    let tid = oer_protocols_ieee80211_wire::qos::Tid::constant::<0>();
    let LongNow::Idle(idle) = place.state() else {
        panic!("the long chain is idle");
    };
    idle.open(harness.port(), &link, tid)
}

/// The long chain back from its place, idle, once the radio is stopped.
fn idle<'id, M, const S: usize>(
    place: LongPlace<'id, M, S>,
    stopped: Option<&Stopped<'id>>,
) -> LongChain<'id, M, S> {
    assert_eq!(place.now(), LongIs::Idle, "the long chain's place is idle");
    place.into_chain(stopped.expect("the radio is stopped"))
}

/// How [`two_queues`] ends what it put on the air.
enum TwoEnd<'r, 'id> {
    /// The air releases both chains; each is settled.
    Air,
    /// The data's stop gives the queues back as they are, and the radio's
    /// stop takes them.
    Stop(
        &'r mut StopRight<'id>,
        oer_protocols_ieee80211_contracts_port::Running<'id>,
    ),
}

/// The radio's rights [`two_queues`] leaves: the first long chain's place,
/// which gives its chain back once the radio is stopped, the second chain
/// and the four queues.
struct TwoLeft<'id, const N: usize> {
    place: LongPlace<'id, First, N>,
    second: LongChain<'id, Second, N>,
    queues: ByCategory<Queue<'id>>,
}

impl<'id, const N: usize> TwoLeft<'id, N> {
    /// The radio's rights back, the radio stopped.
    fn back(self, stopped: Option<&Stopped<'id>>) -> RadioRights<'id, (First, Second), N> {
        let Self {
            place,
            second,
            queues,
        } = self;
        RadioRights {
            chains: (idle(place, stopped), second),
            queues,
        }
    }
}

/// What [`two_queues`] leaves.
enum TwoEnded<'id, P: DataPlanePort<'id>> {
    /// Each chain settled: the radio runs, every queue's right idle.
    Settled(<P as RadioPort<'id>>::Closing),
    /// The radio stopped.
    Stopped(Stopped<'id>),
}

/// The first long chain on best effort and voice's chain of one, published
/// together, then ended as `end` says, every right in its place.
fn two_queues<'id, H, const N: usize, const G: usize, const A: usize>(
    harness: &mut H,
    radio: RadioRights<'id, (First, Second), N>,
    lent: Idle<'id, H, StationLayout<N, G, A>>,
    open: &GateOpen<'id>,
    end: TwoEnd<'_, 'id>,
) -> (TwoLeft<'id, N>, TwoEnded<'id, H::Port>)
where
    H: Harness<'id, StationLayout<N, G, A>>,
    H::Port: TransmitPort<'id, Ack = (), Denial = ()>,
{
    use oer_protocols_ieee80211_wire::qos::WmmAccessCategory as Ac;
    let (first, second) = radio.chains;
    let mut queues = open_queues(radio.queues, lent);
    let mut place = LongPlace::new(first);
    // Two frames, one of which stays, where the long chains hold two.
    let long_frames = u8::try_from(N.min(2)).expect("two frames are a byte");
    let length = MpduLength::new(100 + QOS_DATA.len()).expect("an MPDU's length");
    let mut chain = opened(harness, &mut place);
    let mut names = Vec::new();
    for _ in 0..long_frames {
        let memory = harness.memory(100).expect("a buffer is free");
        names.push(H::name(&memory));
        chain
            .place(harness.port(), length)
            .expect("the chain has descriptors")
            .write(memory, header);
    }
    harness.hold_air();
    let how = LongPpdu::Single(alone(harness.port()));
    let QueueNow::Free(free) = queues.at_mut(Ac::BestEffort).state() else {
        panic!("best effort is free");
    };
    let long = chain.publish(free, harness.port(), how, open, NOW);
    let acked = OnePpdu::Acked(alone(harness.port()));
    let (_, one) = send(harness, &mut queues, Ac::Voice, &QOS_DATA, acked, open);
    names.push(one);
    names.sort_unstable();
    let went_before = harness.came_up().len();
    assert_eq!(
        [Ac::Voice, Ac::Video, Ac::BestEffort, Ac::Background].map(|ac| harness.chains_on(ac)),
        [1, 0, 1, 0],
        "each chain is on the queue it was published on"
    );
    let (right, running) = match end {
        TwoEnd::Air => (None, None),
        TwoEnd::Stop(right, running) => (Some(right), Some(running)),
    };
    let (Some(right), Some(running)) = (right, running) else {
        harness.release_air();
        let Ok((ended, _)) = long.ended(harness.port(), &mut queues, TxFacts::DUE, NOW) else {
            panic!("the long chain ended");
        };
        {
            let QueueNow::One(one) = queues.at_mut(Ac::Voice).state() else {
                panic!("voice's chain of one is on the air");
            };
            let Ok((ended, _)) = one.ended(harness.port(), TxFacts::DUE, NOW) else {
                panic!("the chain of one ended");
            };
            let _settled = ended
                .settle(harness.port(), |()| ())
                .expect("the queue lets its frame go");
        }
        let settled = ended.settle(harness.port(), FrameSet::EMPTY, &mut queues);
        assert_eq!(
            harness.came_up().len() - went_before,
            2,
            "each settlement sent its sent frame home"
        );
        // A long chain's second frame did not go: it stays, with no attempt
        // spent, until a withdrawal sends it home.
        match settled {
            LongSettled::Kept(kept) => {
                assert_eq!(
                    kept.frames(),
                    long_frames - 1,
                    "the frame that did not go stays"
                );
                let _ = kept.withdraw(harness.port());
            }
            LongSettled::Idle(_) => {
                assert_eq!(long_frames, 1, "a chain whose frames all went is idle");
            }
            LongSettled::OnAir(_) => panic!("the long chain's queue lets it go"),
        }
        let mut came_up = harness.came_up()[went_before..].to_vec();
        came_up.sort_unstable();
        assert_eq!(came_up, names, "every frame's memory came up, by its name");
        assert_eq!(
            ByCategory::from_fn(|ac| harness.chains_on(ac)),
            ByCategory::default(),
            "no queue carries a chain after the settlements"
        );
        let (queues, given) = back(harness.port(), queues);
        let left = TwoLeft {
            place,
            second,
            queues,
        };
        return (left, TwoEnded::Settled(given));
    };
    // The data's stop: it does not wait for the air.
    let _ = long;
    let (queues, given) = back(harness.port(), queues);
    assert!(
        matches!(place.now(), LongIs::OnAir(..)),
        "the long chain is on the air"
    );
    let mut stopping = harness
        .port()
        .stop(right, StopFrom::Running(running, given));
    let stopped = loop {
        match harness.port().poll_stop(stopping, &mut cx(), NOW) {
            StopPoll::Stopped(stopped) => break stopped,
            StopPoll::Pending(again) => stopping = again,
        }
    };
    assert_eq!(
        ByCategory::from_fn(|ac| harness.chains_on(ac)),
        ByCategory::default(),
        "the stop ended what was on the air"
    );
    let mut came_up = harness.came_up()[went_before..].to_vec();
    came_up.sort_unstable();
    assert_eq!(
        came_up, names,
        "every body the chains held came up inside the stop, by its name"
    );
    place.rest(&stopped);
    let left = TwoLeft {
        place,
        second,
        queues,
    };
    (left, TwoEnded::Stopped(stopped))
}

/// **A chain takes its queue**: a long chain on best effort and voice's
/// chain of one are on the air together, each on the queue it was
/// published on; each ends, and its settlement frees its own queue and
/// sends its frames' memory home.
pub fn chains_on_two_queues_end_each_with_its_queue<
    'id,
    H,
    const N: usize,
    const G: usize,
    const A: usize,
>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<N, G, A>>,
) where
    H: Harness<'id, StationLayout<N, G, A>>,
    H::Port: TransmitPort<'id, Ack = (), Denial = ()>,
{
    let (running, lent) = run(harness, &mut rights);
    let mut gate = TransmitGate::shut();
    open_gate(
        harness,
        &mut gate,
        rights.gate.take().expect("the gate is closed"),
    );
    let open = gate.open_gate().expect("the gate is open");
    let (radio, station) = rights.data.take().expect("the rights are home");
    let (left, TwoEnded::Settled(given)) = two_queues(harness, radio, lent, open, TwoEnd::Air)
    else {
        panic!("the air ends both chains");
    };
    rights.gate = Some(close_gate(harness, &mut gate));
    stop(harness, &mut rights, running, given);
    rights.data = Some((left.back(rights.stopped.as_ref()), station));
    retire_whole(harness, rights);
}

/// **A stop returns every right and every handle**: with a long chain on
/// best effort and voice's chain of one on the air, the data's stop gives
/// each chain and each queue's right back as it is, the radio's stop takes
/// the rights and ends both chains, every body staying the port's, and a
/// retirement takes every right.
pub fn a_stop_returns_every_chain_and_queue<
    'id,
    H,
    const N: usize,
    const G: usize,
    const A: usize,
>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<N, G, A>>,
) where
    H: Harness<'id, StationLayout<N, G, A>>,
    H::Port: TransmitPort<'id, Ack = (), Denial = ()>,
{
    let (running, lent) = run(harness, &mut rights);
    let mut gate = TransmitGate::shut();
    open_gate(
        harness,
        &mut gate,
        rights.gate.take().expect("the gate is closed"),
    );
    let open = gate.open_gate().expect("the gate is open");
    let (radio, station) = rights.data.take().expect("the rights are home");
    let end = TwoEnd::Stop(&mut rights.right, running);
    let (left, TwoEnded::Stopped(stopped)) = two_queues(harness, radio, lent, open, end) else {
        panic!("the stop ends both chains");
    };
    rights.stopped = Some(stopped);
    harness.release_air();
    // The stop took the open gate: its place gives it back closed.
    let stopped = rights.stopped.as_ref().expect("the radio is stopped");
    rights.gate = gate.rest(stopped);
    assert!(
        rights.gate.is_some(),
        "the open gate comes back closed at rest"
    );
    rights.data = Some((left.back(rights.stopped.as_ref()), station));
    retire_whole(harness, rights);
}

/// The plan of one frame alone: one transmission at 6 Mb/s.
fn alone<'id, P: RadioPort<'id>>(port: &P) -> RetryPlan<PortRate<'id, P::Caps>> {
    let rate = port
        .rate(PhyRate::Legacy(LegacyRate::Ofdm6M))
        .expect("the port sends 6 Mb/s");
    RetryPlan::new(RetryStage {
        rate,
        transmissions: NonZeroU8::MIN,
        protection: Protection::None,
    })
}

/// An aggregate at HT `mcs`, a frame alone at 6 Mb/s.
fn aggregate<'id, P: RadioPort<'id>>(port: &P, mcs: u8) -> LongPpdu<'id, P::Caps> {
    LongPpdu::Aggregate(AggregatePpdu {
        rate: ht_rate(port, mcs),
        spacing: oer_protocols_ieee80211_wire::ht::MinimumMpduStartSpacing::NoRestriction,
        protection: Protection::None,
        alone: alone(port),
    })
}

/// **7. A publication sends what its rate admits**: an aggregate at a
/// rate that admits less than the arena holds sends the longest prefix, as
/// an A-MPDU, and what did not go is in place with its attempts unchanged.
/// `frames` frames of `body` octets must hold more than the rate admits
/// and more than one frame of it.
pub fn a_publication_sends_the_prefix_its_rate_admits<
    'id,
    H,
    const N: usize,
    const G: usize,
    const A: usize,
>(
    harness: &mut H,
    rights: Rights<'id, StationLayout<N, G, A>>,
    length: MpduLength<<H::Port as PortBase<'id>>::Caps>,
    body: u16,
    frames: u8,
) where
    H: Harness<'id, StationLayout<N, G, A>>,
    H::Port: TransmitPort<'id, Ack = (), Denial = ()>,
{
    let went = publication(harness, rights, length, body, frames, |port| {
        aggregate(port, 0)
    });
    assert!(
        u32::from(frames) > went.sent.len(),
        "the rate admits less than the arena holds"
    );
    assert!(went.sent.len() > 1, "the prefix is an aggregate");
    assert!(!went.single, "an aggregate's outcome is an aggregate's");
}

/// **The port's octets are the port's**: the engine and the network
/// write nothing in front of the headroom or behind a body and its MIC's
/// room. Three frames of `body` octets, the longest the port's slots hold,
/// are written and published; the port finds its own octets whole after
/// the writes and at the publication.
pub fn the_ports_octets_stay_the_ports<'id, H, const N: usize, const G: usize, const A: usize>(
    harness: &mut H,
    rights: Rights<'id, StationLayout<N, G, A>>,
    length: MpduLength<<H::Port as PortBase<'id>>::Caps>,
    body: u16,
) where
    H: Harness<'id, StationLayout<N, G, A>>,
    H::Port: TransmitPort<'id, Ack = (), Denial = ()>,
{
    let went = publication(harness, rights, length, body, 3, |port| {
        LongPpdu::Single(alone(port))
    });
    assert_eq!(went.sent, FrameSet::prefix(1), "the first frame goes");
    assert_eq!(harness.port_octets(), PortOctets::Whole);
}

/// **7. A single publication** sends the arena's first frame as one MPDU
/// and leaves the rest in place with no attempt spent.
pub fn a_single_publication_sends_the_first_frame<
    'id,
    H,
    const N: usize,
    const G: usize,
    const A: usize,
>(
    harness: &mut H,
    rights: Rights<'id, StationLayout<N, G, A>>,
    length: MpduLength<<H::Port as PortBase<'id>>::Caps>,
    body: u16,
) where
    H: Harness<'id, StationLayout<N, G, A>>,
    H::Port: TransmitPort<'id, Ack = (), Denial = ()>,
{
    let went = publication(harness, rights, length, body, 3, |port| {
        LongPpdu::Single(alone(port))
    });
    assert_eq!(went.sent, FrameSet::prefix(1), "the first frame goes");
    assert!(went.single, "its outcome is a single's");
}

/// **7. An aggregate of one frame ends as a single**: at HT `mcs`, a rate
/// that admits one frame of the arena's two, that frame goes alone by its
/// plan and the outcome says one MPDU went. `body` octets must exceed half
/// of what the rate admits.
pub fn an_aggregate_of_one_frame_ends_single<
    'id,
    H,
    const N: usize,
    const G: usize,
    const A: usize,
>(
    harness: &mut H,
    rights: Rights<'id, StationLayout<N, G, A>>,
    length: MpduLength<<H::Port as PortBase<'id>>::Caps>,
    body: u16,
    mcs: u8,
) where
    H: Harness<'id, StationLayout<N, G, A>>,
    H::Port: TransmitPort<'id, Ack = (), Denial = ()>,
{
    let went = publication(harness, rights, length, body, 2, |port| {
        aggregate(port, mcs)
    });
    assert_eq!(went.sent, FrameSet::prefix(1), "one frame is admitted");
    assert!(went.single, "what went is one MPDU");
}

/// HT `mcs` at 20 MHz with the long guard interval.
fn ht_rate<'id, P: RadioPort<'id>>(port: &P, mcs: u8) -> AmpduRate<'id, P::Caps> {
    let rate = PhyRate::Ht(
        HtRate::new(
            HtMcs::new(mcs).unwrap(),
            PpduBandwidth::Mhz20,
            HtGuardInterval::Normal,
        )
        .unwrap(),
    );
    let rate = port.rate(rate).expect("the port sends the HT rate");
    port.ampdu_rate(rate)
        .expect("the port aggregates at the HT rate")
}

/// **8. A round's port calls are bounded**: with a full ring, a round
/// hands as many units as one service staged, and services the ring once.
pub fn a_round_services_the_ring_once<'id, H, const N: usize, const G: usize, const A: usize>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<N, G, A>>,
    places: usize,
    services: impl Fn(&H) -> u32,
) where
    H: Harness<'id, StationLayout<N, G, A>>,
    H::Port: TransmitPort<'id, Ack = (), Denial = ()>,
{
    let (running, lent) = run(harness, &mut rights);
    for _ in 0..places + 2 {
        harness.land(&data_mpdu(20));
    }
    let before = services(harness);
    let mut round = Round::open(harness.port(), NOW);
    let mut handed = 0;
    while let Some(_unit) = round.staged() {
        handed += 1;
    }
    let _ = round.close();
    assert_eq!(handed, places, "a round hands what one service staged");
    assert_eq!(
        services(harness) - before,
        1,
        "a round services the ring once"
    );
    let closing = all_idle(harness, &mut rights, lent);
    stop(harness, &mut rights, running, closing);
}

/// **6. A frame that is no frame goes back at its staging**: a unit that
/// is neither a data, a management nor a control frame is counted and
/// returned to the ring; the round hands the others.
pub fn an_unclassifiable_frame_goes_back_at_its_staging<
    'id,
    H,
    const N: usize,
    const G: usize,
    const A: usize,
>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<N, G, A>>,
    dropped: impl Fn(&H) -> u32,
) where
    H: Harness<'id, StationLayout<N, G, A>>,
    H::Port: TransmitPort<'id, Ack = (), Denial = ()>,
{
    let (running, lent) = run(harness, &mut rights);
    // Protocol version 3: no frame of this standard.
    harness.land(&[0xff; 24]);
    harness.land(&data_mpdu(20));
    let before = dropped(harness);
    let mut round = Round::open(harness.port(), NOW);
    let mut handed = 0;
    while let Some(_unit) = round.staged() {
        handed += 1;
    }
    let _ = round.close();
    assert_eq!(handed, 1, "the data frame is handed");
    assert_eq!(dropped(harness) - before, 1, "the other is counted");
    let closing = all_idle(harness, &mut rights, lent);
    stop(harness, &mut rights, running, closing);
}

/// **2. No call returns an error of the port**: the data path's calls, as
/// the trait declares them, answer outcomes; this function compiles only
/// while they do.
pub fn no_call_returns_an_error<'id, P: TransmitPort<'id>>() {
    let _: fn(&mut QueuePlace<'id, P>) -> QueueIs = |place| place.now();
}

/// **A transmit core needs the transmit part alone**: bound on
/// [`TransmitPort`] and nothing else, a chain of one is sent by its
/// memory's handle in `category`'s free queue, ends, and at its
/// settlement its queue is free; the caller made `how` and `link`, which
/// need the radio's part, and sees the memory come up once on its end.
pub fn a_transmit_core_needs_the_transmit_part_alone<
    'id,
    P: TransmitPort<'id>,
    I: InterfaceRole,
    W: FnOnce(&mut [u8; HEADROOM]) -> HeaderLen,
>(
    port: &mut P,
    queues: &mut QueuePlaces<'id, P>,
    category: oer_protocols_ieee80211_wire::qos::WmmAccessCategory,
    frame: OneFrame<'_, P::Link<I>, P::Memory, W>,
    how: OnePpdu<'id, P::Caps>,
    open: &GateOpen<'id>,
) {
    let QueueNow::Free(free) = queues.at_mut(category).state() else {
        panic!("the queue is free");
    };
    let _ = free.send::<I, _>(port, frame, how, open, NOW, ());
    let QueueNow::One(one) = queues.at_mut(category).state() else {
        panic!("the frame is on the air");
    };
    let Ok((ended, _)) = one.ended(port, TxFacts::DUE, NOW) else {
        panic!("the chain of one ended");
    };
    let _settled = ended
        .settle(port, |()| ())
        .expect("the queue lets its frame go");
    assert_eq!(
        queues.at(category).now(),
        QueueIs::Free,
        "a settled chain of one's queue is free"
    );
}
