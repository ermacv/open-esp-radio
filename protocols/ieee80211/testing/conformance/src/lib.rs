#![expect(
    clippy::panic,
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "the suite's checks are assertions over a test's port"
)]
#![no_std]
#![forbid(unsafe_code)]
#![deny(missing_docs)]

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

use oer_portable_time_values::{Duration, Instant};
use oer_protocols_ieee80211_contracts_lower_mac::{
    AccessPoint, AgreementIs, AgreementNext, AgreementPlace, AgreementSlot, AgreementWritten,
    Asleep, ClosePoll, Closing, ControlCommands, Facts, GateIs, GateNow, GroupIs, GroupPlace,
    GroupSlot, Ieee80211Capabilities, InterfaceLayout, InterfaceProtection, InterfaceRights,
    InterfaceRole, KeyIs, KeyNow, KeyPlace, KeyStays, KeyWritten, Layout, LayoutRights, Lendable,
    LinkCommands, NewGroup, NewPairwise, PairwiseSlot, PortBase, PortWake, RadioLayout, RadioPort,
    ReceivePort, ReceiveRule, Released, Rest, RetuneCause, RetuneFailure, RetunePoll, Retuning,
    Round, RuleIs, RuleNow, RulePlace, Running, RxCryptoStatus, RxEvidence, RxHead, RxMetadata,
    Signal, SoundingReport, StartFailed, StartPoll, Starting, Station, StationHe, StationReceive,
    StopFrom, StopPoll, StopRight, Stopped, Stopping, SupportedFilter, TransmitGate, TsfIs, TsfNow,
    TsfPlace, UnitHandle, ValueCommand, WakePoll, Waking,
};
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_wire::ccmp::{CcmpKeyId, GroupKeyId};
use oer_protocols_ieee80211_wire::multiple_bssid::NamedBss;
use oer_protocols_ieee80211_wire::qos::{Tid, WmmAccessCategory};
use oer_protocols_ieee80211_wire::security::Spp;
use oer_protocols_ieee80211_wire::sequence::SequenceNumber;

pub mod transmit;

/// The instant of every call of the suite but the polls to an end, whose time goes on.
pub const NOW: Instant = Instant::from_micros(0);

/// A port under the suite, with the levers of its hardware.
pub trait Harness<'id, L: Layout> {
    /// The port, of the layout `L`.
    type Port: oer_protocols_ieee80211_contracts_lower_mac::Port<'id, Layout = L>;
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
    /// The waker of the task that polls the port from now on. Of two tasks the last alone counts.
    fn task(&mut self) -> Waker;
    /// Whether that task was asked to run again since this was asked last: by its waker, or by what
    /// the port asks a level's task by. The request is the port's own code's: a harness that makes
    /// one itself checks nothing.
    fn asked(&mut self) -> Asked;
    /// The channel a run starts on.
    fn channel(&self) -> <Self::Port as RadioPort<'id>>::Channel;
    /// The hardware passes a received MPDU: it lands on the ring. What of it a round is handed
    /// is the port's to say, by its interfaces' rules.
    fn land(&mut self, bytes: &[u8]);
    /// The same of an MPDU that lies over several of the ring's buffers.
    fn land_long(&mut self, bytes: &[u8]);
    /// Land the MPDU of `bytes`, which says that it is protected, sealed as it was sent: the
    /// hardware has no key for it.
    fn land_sealed(&mut self, bytes: &[u8]);
    /// The protected MPDU of `bytes` begins on the air: it runs until
    /// [`Self::end_frame`], when it lands.
    fn begin_frame(&mut self, bytes: &[u8]);
    /// The frame that runs ends: it lands on the ring.
    fn end_frame(&mut self);
    /// What the hardware may do that it must not.
    type Anomaly: Copy + core::fmt::Debug;
    /// Every anomaly the backend may indicate.
    fn anomalies(&self) -> Vec<Self::Anomaly>;
    /// The hardware sees `anomaly`.
    fn raise(&mut self, anomaly: Self::Anomaly);
    /// The MAC does not go idle until the next stop's end.
    fn hold_busy(&mut self);
    /// The next start fails.
    fn fail_start(&mut self);
    /// The channel of the next move is not tuned.
    fn fail_retune(&mut self);
    /// The next turn of RF fails, its close or its waking.
    fn fail_rf(&mut self);
    /// What a start, a move or a stop asked of the hardware does not end before
    /// [`Self::release_life`]: until then the port answers "not yet".
    fn hold_life(&mut self);
    /// The hardware ends what [`Self::hold_life`] held.
    fn release_life(&mut self);
    /// Have the port wait for something by the clock, at `at` or before it; a port that
    /// waits for nothing so does nothing.
    fn wait_until(&mut self, at: Instant);
    /// Keep the next frames on the air until [`Self::release_air`].
    fn hold_air(&mut self);
    /// Keep the next frames off the air, waiting for the medium, until [`Self::release_air`].
    fn hold_medium(&mut self);
    /// Let the air end what it holds, and the medium be free.
    fn release_air(&mut self);
    /// Lay one frame for the link of the interface `I` on `category` and
    /// publish it as a single: it goes on the air.
    fn send<I: InterfaceRole>(&mut self, category: WmmAccessCategory);
    /// Settle one ended chain, every frame of it leaving: its queue and
    /// whether its frame was acknowledged; `None` with no chain ended.
    fn settle(&mut self) -> Option<(WmmAccessCategory, Acknowledged)>;
    /// Lend a transmit buffer to a frame's writer, which holds it until
    /// [`Self::written`].
    fn lend(&mut self, what: Lent);
    /// The buffer lent comes back unused.
    fn written(&mut self);
    /// The chains the hardware queue of `category` carries now.
    fn chains_on(&self, category: WmmAccessCategory) -> usize;
    /// What the hardware was asked to program since the last start.
    fn record(&self) -> Self::Record;
    /// What the hardware holds.
    fn state(&self) -> Self::State;
    /// What the hardware was asked to program for the interface `I` since
    /// the last start, in order.
    fn interface_record<I: InterfaceRole>(&self) -> Vec<Self::Programmed>;
    /// What the hardware holds of the interface `I`.
    fn interface_state<I: InterfaceRole>(&self) -> Self::InterfaceState;
    /// What the port's own gate was at each retune and opening: one while it
    /// was open is a closing that shut the place before what was on the air
    /// ended.
    fn shut_gate_use(&self) -> GateUse;
}

/// Whether the task that polls the port was asked to run since this was asked last.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Asked {
    /// It was, once or more.
    ToRun,
    /// Nobody asked it.
    Nothing,
}

/// Whether a single's frame was acknowledged.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Acknowledged {
    /// Its ACK came.
    Yes,
    /// No ACK came.
    No,
    /// Its end is not known.
    Unknown,
    /// It never went: its port took it back.
    Withdrawn,
}

/// What the port's gate was where a shut gate was used: at a retune and at
/// an opening.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GateUse {
    /// Each while the port's gate was shut.
    WhileShut,
    /// One at least while the port's gate was still open.
    WhileOpen,
}

/// The layout the suite runs: a station alone, with one pairwise key
/// place, `GROUPS` group key slots and `AGREEMENTS` agreements' slots.
pub type StationLayout<const GROUPS: usize, const AGREEMENTS: usize> =
    RadioLayout<(InterfaceLayout<Station, 1, GROUPS, AGREEMENTS>,)>;

/// The station's rights of the suite's layout.
pub type StationRights<'id, const GROUPS: usize, const AGREEMENTS: usize> =
    InterfaceRights<'id, Station, 1, GROUPS, AGREEMENTS>;

/// The layout of the suite's access point alone: `PAIRWISE` pairwise key
/// places, a client each, `GROUPS` group key slots and `AGREEMENTS`
/// agreements' slots.
pub type AccessPointLayout<const PAIRWISE: usize, const GROUPS: usize, const AGREEMENTS: usize> =
    RadioLayout<(InterfaceLayout<AccessPoint, PAIRWISE, GROUPS, AGREEMENTS>,)>;

/// The layout of the suite's station and access point together: the
/// station with one pairwise key place, the access point with `PAIRWISE`,
/// a client each; each with `GROUPS` group key slots and `AGREEMENTS`
/// agreements' slots.
pub type StationAccessPointLayout<
    const PAIRWISE: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
> = RadioLayout<(
    InterfaceLayout<Station, 1, GROUPS, AGREEMENTS>,
    InterfaceLayout<AccessPoint, PAIRWISE, GROUPS, AGREEMENTS>,
)>;

/// The rights the suite runs an installation of the layout `L` with.
pub struct Rights<'id, L: Layout> {
    /// The radio is stopped.
    pub stopped: Option<Stopped<'id>>,
    /// The stop's right.
    pub right: StopRight<'id>,
    /// The interfaces' rights, while the data is stopped.
    pub data: Option<LayoutRights<'id, L>>,
    /// The gate's place.
    pub gate: TransmitGate<'id>,
}

/// The context of a poll whose answer is wanted now: nobody waits for the port behind it.
/// Who does is a [`Caller`].
fn cx() -> Context<'static> {
    Context::from_waker(Waker::noop())
}

/// The task that polls the port and then waits, a new one: what was asked of the last is not its.
struct Caller(Waker);

impl Caller {
    fn new<'id, H, L: Layout>(harness: &mut H) -> Self
    where
        H: Harness<'id, L>,
    {
        let task = harness.task();
        let _earlier = harness.asked();
        Self(task)
    }

    fn cx(&self) -> Context<'_> {
        Context::from_waker(&self.0)
    }

    /// The port's facts, whose poll alone does not ask the task to run again.
    fn facts<'id, H, L: Layout>(&self, harness: &mut H) -> Facts
    where
        H: Harness<'id, L>,
    {
        let facts = harness.port().poll_facts(&mut self.cx(), NOW);
        assert!(
            harness.asked() == Asked::Nothing,
            "a poll of the facts asks for no other by itself"
        );
        facts
    }
}

/// The polls within which a start, a move, a stop and a closing end.
const POLLS: usize = 16;

/// What the clock goes on by from a poll to the next: what ends by time ends too.
const STEP: Duration = Duration::from_micros(1_000);

/// The end of `what`, which began as `begun`: polled until it answers, [`POLLS`] times at most.
/// Behind each "not yet" the task is asked to run before it polls again.
fn ends<'id, H, L: Layout, T, E>(
    harness: &mut H,
    what: &str,
    mut begun: T,
    mut poll: impl FnMut(&mut H::Port, T, &mut Context<'_>, Instant) -> Result<E, T>,
) -> E
where
    H: Harness<'id, L>,
{
    let caller = Caller::new(harness);
    let mut now = NOW;
    for _ in 0..POLLS {
        match poll(harness.port(), begun, &mut caller.cx(), now) {
            Ok(end) => return end,
            Err(again) => begun = again,
        }
        now = now
            .checked_add(STEP)
            .expect("a few steps from the first instant");
        assert!(
            harness.asked() == Asked::ToRun,
            "{what} that answered \"not yet\" asks its task to run before it goes on"
        );
    }
    panic!("{what} ends within its bound");
}

/// The end of `stopping`.
fn stop_ends<'id, H, L: Layout>(harness: &mut H, stopping: Stopping<'id>) -> Stopped<'id>
where
    H: Harness<'id, L>,
{
    ends(
        harness,
        "a stop",
        stopping,
        |port, stopping, cx, now| match port.poll_stop(stopping, cx, now) {
            StopPoll::Stopped(stopped) => Ok(stopped),
            StopPoll::Pending(again) => Err(again),
        },
    )
}

/// The end of `starting`.
fn start_ends<'id, H, L: Layout>(
    harness: &mut H,
    starting: Starting<'id>,
) -> Result<Running<'id>, StartFailed<'id>>
where
    H: Harness<'id, L>,
{
    ends(
        harness,
        "a start",
        starting,
        |port, starting, cx, now| match port.poll_start(starting, cx, now) {
            Ok(StartPoll::Running(running)) => Ok(Ok(running)),
            Ok(StartPoll::Pending(again)) => Err(again),
            Err(failed) => Ok(Err(failed)),
        },
    )
}

/// The end of `retuning`.
fn retune_ends<'id, H, L: Layout>(
    harness: &mut H,
    retuning: Retuning<'id>,
) -> Result<Running<'id>, RetuneFailure<'id>>
where
    H: Harness<'id, L>,
{
    ends(
        harness,
        "a move",
        retuning,
        |port, retuning, cx, now| match port.poll_retune(retuning, cx, now) {
            Ok(RetunePoll::Running(running)) => Ok(Ok(running)),
            Ok(RetunePoll::Pending(again)) => Err(again),
            Err(failed) => Ok(Err(failed)),
        },
    )
}

/// The end of `closing`.
fn close_ends<'id, H, L: Layout>(
    harness: &mut H,
    closing: Closing<'id>,
) -> Result<Asleep<'id>, RetuneFailure<'id>>
where
    H: Harness<'id, L>,
{
    ends(
        harness,
        "a close",
        closing,
        |port, closing, cx, now| match port.poll_sleep(closing, cx, now) {
            Ok(ClosePoll::Asleep(asleep)) => Ok(Ok(asleep)),
            Ok(ClosePoll::Pending(again)) => Err(again),
            Err(failed) => Ok(Err(failed)),
        },
    )
}

/// The end of `waking`.
fn wake_ends<'id, H, L: Layout>(
    harness: &mut H,
    waking: Waking<'id>,
) -> Result<Running<'id>, RetuneFailure<'id>>
where
    H: Harness<'id, L>,
{
    ends(
        harness,
        "a waking",
        waking,
        |port, waking, cx, now| match port.poll_wake(waking, cx, now) {
            Ok(WakePoll::Running(running)) => Ok(Ok(running)),
            Ok(WakePoll::Pending(again)) => Err(again),
            Err(failed) => Ok(Err(failed)),
        },
    )
}

/// A QoS Data header of 26 octets, from the DS: from the access point to the station.
pub const QOS_DATA: [u8; 26] = [
    0x88, 0x02, 0, 0, 2, 0, 0, 0, 0, 1, 2, 0, 0, 0, 0, 2, 2, 0, 0, 0, 0, 2, 0, 0, 0, 0,
];

/// A received QoS Data MPDU with a body of `len` octets.
pub fn data_mpdu(len: usize) -> Vec<u8> {
    let mut bytes = std::vec![0_u8; QOS_DATA.len().saturating_add(len)];
    bytes[..QOS_DATA.len()].copy_from_slice(&QOS_DATA);
    bytes
}

/// Start the stopped radio and confirm it.
fn run<'id, H, L: Layout>(harness: &mut H, rights: &mut Rights<'id, L>) -> Running<'id>
where
    H: Harness<'id, L>,
{
    let channel = harness.channel();
    let stopped = rights.stopped.take().expect("the radio is stopped");
    let starting = harness.port().start(stopped, channel, NOW);
    match start_ends(harness, starting) {
        Ok(running) => running,
        Err(_) => panic!("the start runs the radio"),
    }
}

/// Stop the running radio: it always ends in `Stopped`.
fn stop<'id, H, L: Layout>(harness: &mut H, rights: &mut Rights<'id, L>, running: Running<'id>)
where
    H: Harness<'id, L>,
{
    let stopping = harness
        .port()
        .stop(&mut rights.right, StopFrom::Running(running));
    rights.stopped = Some(stop_ends(harness, stopping));
}

/// Open the shut `gate` of the radio that runs.
fn open_gate<'id, H, L: Layout>(
    harness: &mut H,
    gate: &mut TransmitGate<'id>,
    running: &Running<'id>,
) where
    H: Harness<'id, L>,
{
    let GateNow::Shut(shut) = gate.now() else {
        panic!("the gate's place is shut");
    };
    let _ = shut.open(harness.port(), running);
}

/// Close the open `gate`: its closing ends within its bound, the place shut.
fn close_gate<'id, H, L: Layout>(harness: &mut H, gate: &mut TransmitGate<'id>)
where
    H: Harness<'id, L>,
{
    let GateNow::Open(open) = gate.now() else {
        panic!("the gate is open");
    };
    let mut closing = open.begin_close(harness.port(), NOW);
    for _ in 0..POLLS {
        match closing.poll(harness.port(), NOW) {
            Ok(_shut) => return,
            Err(again) => closing = again,
        }
    }
    panic!("the gate closes within its bound");
}

/// The station's own address, and its access point's.
const OWN: Eui48 = Eui48::new([2, 0, 0, 0, 0, 1]);
const PEER: Eui48 = Eui48::new([2, 0, 0, 0, 0, 2]);

/// A protected data MPDU of [`PEER`]'s for `receiver`, from the DS, its CCMP header of
/// packet number one under the key `key_id`.
fn protected_mpdu(receiver: Eui48, key_id: CcmpKeyId) -> Vec<u8> {
    let mut mpdu = std::vec![0; 24];
    // Data, from the DS, protected.
    mpdu[..2].copy_from_slice(&[0x08, 0x42]);
    mpdu[4..10].copy_from_slice(&receiver.octets());
    mpdu[10..16].copy_from_slice(&PEER.octets());
    mpdu[16..22].copy_from_slice(&PEER.octets());
    // CCMP: PN0, PN1, a reserved octet, the key ID with Ext IV, PN2 to PN5.
    mpdu.extend([1, 0, 0, 0x20 | key_id.header_bits(), 0, 0, 0, 0]);
    mpdu.extend([0xaa, 0xaa, 0x03, 0, 0, 0, 0x08, 0x00]);
    mpdu
}

/// The suite's key of `byte`.
fn key_of(byte: u8) -> Ccmp128Key {
    Ccmp128Key::new(&[byte; 16])
}

/// A pairwise key's place, which keeps the key that waits to be installed and its peer.
type Key<'id, I> = KeyPlace<'id, I, (), Option<(IndividualAddress, Ccmp128Key)>>;

/// Install a pairwise key of `byte` for `peer` in the empty `place`.
fn install_key<'id, P: LinkCommands<'id>, I: InterfaceRole>(
    port: &mut P,
    place: &mut Key<'id, I>,
    peer: IndividualAddress,
    byte: u8,
) {
    if let KeyNow::Empty(waits) = place.now() {
        *waits = Some((peer, key_of(byte)));
    }
    let written = place.write(
        port,
        |waits| {
            let (peer, key) = waits.as_ref()?;
            Some(NewPairwise {
                peer: *peer,
                key,
                live: || (),
            })
        },
        |_| {},
        |()| None,
    );
    assert_eq!(written, Some(KeyWritten::Installed), "the place was empty");
}

/// Remove the pairwise key `place` holds.
fn remove_key<'id, P: LinkCommands<'id>, I: InterfaceRole>(port: &mut P, place: &mut Key<'id, I>) {
    let written = place.write(
        port,
        |_| None::<NewPairwise<'_, fn()>>,
        |_| {},
        |()| Some(None),
    );
    assert_eq!(written, Some(KeyWritten::Removed), "the key was installed");
}

/// The slot of the empty `place`.
fn home_slot<I: InterfaceRole>(place: Key<'_, I>) -> PairwiseSlot<'_, I> {
    match place.into_slot() {
        Ok((slot, _waits)) => slot,
        Err(_) => panic!("the key's place is empty"),
    }
}

/// Two Key IDs of group keys.
const FIRST_KEY_ID: GroupKeyId = GroupKeyId::new(1).expect("a group key's Key ID");
const SECOND_KEY_ID: GroupKeyId = GroupKeyId::new(2).expect("a group key's Key ID");

/// Install a group key of `byte` under the first Key ID in the empty `place`.
fn install_group<'id, P: LinkCommands<'id>, I: InterfaceRole>(
    port: &mut P,
    place: &mut GroupPlace<'id, I>,
    byte: u8,
) {
    install_group_under(port, place, FIRST_KEY_ID, byte);
}

/// Install a group key of `byte` under `key_id` in the empty `place`.
fn install_group_under<'id, P: LinkCommands<'id>, I: InterfaceRole>(
    port: &mut P,
    place: &mut GroupPlace<'id, I>,
    key_id: GroupKeyId,
    byte: u8,
) {
    let key = &key_of(byte);
    let new = NewGroup {
        key_id,
        key,
        live: || (),
    };
    let written = place.write(port, || Some(new), |()| KeyStays::Stays);
    assert_eq!(written, Some(KeyWritten::Installed), "the place was empty");
}

/// Remove the group key `place` holds.
fn remove_group<'id, P: LinkCommands<'id>, I: InterfaceRole>(
    port: &mut P,
    place: &mut GroupPlace<'id, I>,
) {
    let written = place.remove(port, |()| KeyStays::Leaves);
    assert_eq!(written, Some(KeyWritten::Removed), "the key was installed");
}

/// What the suite's rules do with protected frames.
const SEALED: InterfaceProtection = InterfaceProtection::Ccmp128(Spp::NotNegotiated);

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
    let _ = off.set(port, address, rule, SEALED);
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

/// The station's address and its rule: a member of [`PEER`]'s BSS.
fn member<K: Ieee80211Capabilities>() -> (IndividualAddress, StationReceive<K>) {
    let one = |address| IndividualAddress::new(address).expect("one station's address");
    let filter = SupportedFilter::new(ReceiveRule::BSS_MEMBER)
        .expect("every port receives by the rules of a BSS's member");
    let network = NamedBss::alone(one(PEER)).expect("an access point's address");
    (one(OWN), StationReceive::Bss { network, filter })
}

/// The station's rights while its rule is set: the rule's place, and the others.
struct Listening<'id, const G: usize, const A: usize> {
    rule: RulePlace<'id, Station>,
    pairwise: [PairwiseSlot<'id, Station>; 1],
    groups: [GroupSlot<'id, Station>; G],
    agreements: [AgreementSlot<'id, Station>; A],
}

/// Set the station's rule, [`member`]: what lands for it is handed from then on.
fn listen<'id, H, const G: usize, const A: usize>(
    harness: &mut H,
    rights: &mut Rights<'id, StationLayout<G, A>>,
) -> Listening<'id, G, A>
where
    H: Harness<'id, StationLayout<G, A>>,
{
    let StationRights {
        tsf: (),
        pairwise,
        groups,
        agreements,
        receive,
    } = rights.data.take().expect("the data's rights are home");
    let mut rule = RulePlace::new(receive);
    let (address, member) = member();
    set_rule(harness.port(), &mut rule, address, &member);
    Listening {
        rule,
        pairwise,
        groups,
        agreements,
    }
}

impl<'id, const G: usize, const A: usize> Listening<'id, G, A> {
    /// The rights back, the rule's place at rest from the stopped radio.
    fn rest(mut self, rights: &mut Rights<'id, StationLayout<G, A>>) {
        self.rule
            .rest(rights.stopped.as_ref().expect("the radio is stopped"));
        rights.data = Some(StationRights {
            tsf: (),
            pairwise: self.pairwise,
            groups: self.groups,
            agreements: self.agreements,
            receive: self.rule.into_off().expect("the rule is at rest"),
        });
    }
}

/// Add a receive agreement with `peer` on TID 0 in `place`'s free slot.
fn agree<'id, P: LinkCommands<'id>, I: InterfaceRole>(
    port: &mut P,
    place: &mut AgreementPlace<'id, I>,
    peer: IndividualAddress,
) {
    agree_on(
        port,
        place,
        peer,
        Tid::constant::<0>(),
        SequenceNumber::ZERO,
    );
}

/// Add a receive agreement with `peer` on `tid`, its window from `start`, in `place`'s free slot.
fn agree_on<'id, P: LinkCommands<'id>, I: InterfaceRole>(
    port: &mut P,
    place: &mut AgreementPlace<'id, I>,
    peer: IndividualAddress,
    tid: Tid,
    start: SequenceNumber,
) {
    let agreement = oer_protocols_ieee80211_contracts_lower_mac::SupportedBlockAck::new(
        peer,
        oer_protocols_ieee80211_contracts_lower_mac::SupportedTid::new(tid)
            .expect("the port acknowledges the TID"),
        start,
        oer_protocols_ieee80211_wire::block_ack::frame::WindowWithin::<16>::WHOLE,
    );
    let written = place.write(port, |()| Some((agreement, ())), |()| AgreementNext::Stays);
    assert_eq!(written, Some(AgreementWritten::Added), "the slot was free");
}

/// End the agreement running in `place`: its slot is free.
fn disagree<'id, P: LinkCommands<'id>, I: InterfaceRole>(
    port: &mut P,
    place: &mut AgreementPlace<'id, I>,
) {
    let written = place.write(port, |()| None, |()| AgreementNext::Ends(()));
    assert_eq!(written, Some(AgreementWritten::Ended), "the agreement ran");
}

/// The data path's settings over the port, each taken down by its own
/// write before the data's stop: a pairwise key and a group key installed,
/// then removed, a receive agreement added, then ended, values written, the
/// gate opened, then closed.
fn data_run<'id, H, const G: usize, const A: usize>(
    harness: &mut H,
    rights: &mut Rights<'id, StationLayout<G, A>>,
    running: &Running<'id>,
) where
    H: Harness<'id, StationLayout<G, A>>,
{
    open_gate(harness, &mut rights.gate, running);
    let StationRights {
        tsf: (),
        pairwise: [pairwise],
        groups,
        agreements,
        receive,
    } = rights.data.take().expect("the data's rights are home");
    let peer = IndividualAddress::new(Eui48::new([2, 0, 0, 0, 0, 2])).unwrap();
    let mut key = KeyPlace::new(pairwise, None);
    install_key(harness.port(), &mut key, peer, 1);
    assert_eq!(
        key.is(),
        KeyIs::Installed,
        "the place holds the installed key"
    );
    remove_key(harness.port(), &mut key);
    let pairwise = home_slot(key);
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
    harness
        .port()
        .set_values(ValueCommand::SetHe(StationHe::Off));
    harness
        .port()
        .set_values(ValueCommand::SetSoundingReport(SoundingReport::Ofdm6M));
    harness.port().set_values(ValueCommand::SetPower(
        oer_protocols_ieee80211_wire::network_power::NetworkPower::Unlimited,
    ));
    close_gate(harness, &mut rights.gate);
    rights.data = Some(StationRights {
        tsf: (),
        pairwise: [pairwise],
        groups,
        agreements,
        receive,
    });
}

/// **1. Every right is in exactly one place**: a run, its data path and its
/// stop hand every right back to the suite's places, and a retirement takes
/// them whole.
pub fn every_right_is_in_exactly_one_place<'id, H, const G: usize, const A: usize>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<G, A>>,
) where
    H: Harness<'id, StationLayout<G, A>>,
{
    let running = run(harness, &mut rights);
    data_run(harness, &mut rights, &running);
    stop(harness, &mut rights, running);
    let _released = retire_whole(harness, rights);
}

/// An installation from its first start to its release, and what the hardware was asked to program in
/// its run. It begins as one over a port that nobody used: no frame is handed before its rule asks for
/// one, and every staging place is free. It ends with everything standing at its stop: its rule, its
/// key, a unit that nobody read and one whose place nobody gave back. Two of them, one behind the
/// other over one hardware, answer alike: the port hands the second nothing of the first.
pub fn an_installation_whole<'id, H, const G: usize, const A: usize>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<G, A>>,
) -> (H::Record, Released<'id>)
where
    H: Harness<'id, StationLayout<G, A>>,
{
    let running = run(harness, &mut rights);
    data_run(harness, &mut rights, &running);
    harness.land(&data_mpdu(20));
    let mut round = Round::open(harness.port(), NOW);
    assert!(round.staged().is_none(), "no rule asks for a frame yet");
    let _ = round.close();
    let mut listening = listen(harness, &mut rights);
    let [pairwise] = listening.pairwise;
    let peer = IndividualAddress::new(Eui48::new([2, 0, 0, 0, 0, 2])).unwrap();
    let mut key = KeyPlace::new(pairwise, None);
    install_key(harness.port(), &mut key, peer, 1);
    assert_eq!(
        places_free(harness),
        <H::Port as ReceivePort<'id>>::STAGING,
        "an installation begins with every staging place"
    );
    harness.land(&data_mpdu(30));
    let mut round = Round::open(harness.port(), NOW);
    drop(lendable(round.staged().expect("the ring held a unit")));
    let _ = round.close();
    harness.land(&data_mpdu(40));
    let record = harness.record();
    stop(harness, &mut rights, running);
    key.rest(rights.stopped.as_ref().expect("the radio is stopped"), None);
    listening.pairwise = [home_slot(key)];
    listening.rest(&mut rights);
    (record, retire_whole(harness, rights))
}

/// The rights of `rights` back in their array, all of them.
fn home<T, const N: usize>(rights: Vec<T>, what: &str) -> [T; N] {
    match rights.try_into() {
        Ok(home) => home,
        Err(_) => panic!("{what}"),
    }
}

/// Retire and release a stopped installation: every right is home, the
/// gate shut, the units home.
pub fn retire_whole<'id, H, L: Layout>(harness: &mut H, rights: Rights<'id, L>) -> Released<'id>
where
    H: Harness<'id, L>,
{
    let units = match harness.port().poll_units_home(&mut cx()) {
        Poll::Ready(units) => units,
        Poll::Pending => panic!("no unit is out"),
    };
    let Rights {
        stopped,
        right,
        data,
        mut gate,
    } = rights;
    assert_eq!(
        gate.is(),
        GateIs::Shut,
        "the gate is shut at the stop's end"
    );
    assert_eq!(
        harness.shut_gate_use(),
        GateUse::WhileShut,
        "no retune and no opening while the port's gate is open"
    );
    assert!(data.is_some(), "every data right is home");
    let retired = harness
        .port()
        .retire(stopped.expect("the radio is stopped"), units);
    let rooms = gate.rooms_home(retired);
    harness.port().release(rooms, right)
}

/// **The receive rule is a right**: the station's rule is set with its
/// own address, changed and ended, its place holding the right set or off;
/// the ended rule leaves the hardware as before its setting. `rule` and
/// `other` are two rules the port admits. What is done with protected frames is the hardware's
/// from the rule's setting to its end, and changes with the rule or alone.
pub fn the_receive_rule_is_a_right<'id, H, const G: usize, const A: usize>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<G, A>>,
    address: IndividualAddress,
    rule: StationReceive<<H::Port as PortBase<'id>>::Caps>,
    other: StationReceive<<H::Port as PortBase<'id>>::Caps>,
) where
    H: Harness<'id, StationLayout<G, A>>,
{
    let running = run(harness, &mut rights);
    let station = rights.data.take().expect("the rights are home");
    let off_state = harness.state();
    let mut place = RulePlace::new(station.receive);
    set_rule(harness.port(), &mut place, address, &rule);
    assert_eq!(
        place.is(),
        RuleIs::Set(SEALED),
        "the place holds the rule set"
    );
    assert_ne!(
        harness.state(),
        off_state,
        "the hardware holds the address and the rule"
    );
    let RuleNow::Set(mut set) = place.now() else {
        panic!("the rule is set");
    };
    // The protection alone, and then the rule: each is a change of what the hardware holds.
    let mut held = harness.state();
    set.change(harness.port(), &rule, SEALED);
    assert_eq!(
        harness.state(),
        held,
        "the hardware holds the protection given at the setting"
    );
    for protection in [
        InterfaceProtection::Ccmp128(Spp::Negotiated),
        InterfaceProtection::Open,
    ] {
        set.change(harness.port(), &rule, protection);
        let now = harness.state();
        assert_ne!(now, held, "the hardware holds {protection:?}");
        held = now;
    }
    set.change(harness.port(), &other, InterfaceProtection::Open);
    assert_ne!(harness.state(), held, "the hardware holds the other rule");
    set.change(harness.port(), &other, SEALED);
    set.change(harness.port(), &other, InterfaceProtection::Open);
    let changed = RuleIs::Set(InterfaceProtection::Open);
    assert_eq!(place.is(), changed, "a change keeps the rule set");
    end_rule(harness.port(), &mut place);
    assert_eq!(place.is(), RuleIs::Off, "the place holds the right off");
    assert_eq!(
        harness.state(),
        off_state,
        "an ended rule leaves the hardware as before its setting"
    );
    rights.data = Some(InterfaceRights {
        receive: place.into_off().expect("the rule is off"),
        ..station
    });
    stop(harness, &mut rights, running);
    let _released = retire_whole(harness, rights);
}

/// **A client's key goes alone**: an access point's pairwise key places,
/// a client each, are installed and removed each on its own. Two clients'
/// keys are installed, each for its own client, and the first client's is
/// removed: the hardware then holds what it holds with the second client's
/// key installed alone in its place, which a harness's state names by its
/// peer; the second's is removed in its turn, and every place comes home.
/// `PAIRWISE` is two at least.
pub fn a_clients_key_goes_alone<'id, H, const P: usize, const G: usize, const A: usize>(
    harness: &mut H,
    mut rights: Rights<'id, AccessPointLayout<P, G, A>>,
) where
    H: Harness<'id, AccessPointLayout<P, G, A>>,
{
    const {
        if P < 2 {
            panic!("two clients' keys need two pairwise places");
        }
    }
    let client = |last: u8| IndividualAddress::new(Eui48::new([2, 0, 0, 0, 0, last])).unwrap();
    let running = run(harness, &mut rights);
    let access_point = rights.data.take().expect("the rights are home");
    let mut slots: Vec<_> = access_point.pairwise.into_iter().collect();
    let mut second = KeyPlace::new(slots.remove(1), None);
    let mut first = KeyPlace::new(slots.remove(0), None);
    let empty = harness.state();
    install_key(harness.port(), &mut first, client(1), 1);
    let first_alone = harness.state();
    install_key(harness.port(), &mut second, client(2), 2);
    assert_eq!(
        (first.at().number(), second.at().number()),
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
    slots.insert(0, home_slot(first));
    slots.insert(1, home_slot(second));
    rights.data = Some(InterfaceRights {
        pairwise: home(slots, "every pairwise place is back"),
        ..access_point
    });
    stop(harness, &mut rights, running);
    let _released = retire_whole(harness, rights);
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
    pub access_point_rule: oer_protocols_ieee80211_contracts_lower_mac::AccessPointReceive<K>,
    /// The access point's client: its key's peer.
    pub client: oer_protocols_ieee802_wire::IndividualAddress,
}

/// The station's places the case sets up: its pairwise key's, a group
/// key's, an agreement's and its rule's.
struct StationPlaces<'id> {
    pairwise: Key<'id, Station>,
    group: GroupPlace<'id, Station>,
    agreement: AgreementPlace<'id, Station>,
    receive: RulePlace<'id, Station>,
}

/// Set the station up: its pairwise key, its group key, an agreement with
/// its access point and its receive rule.
fn station_up<'id, H, const P: usize, const G: usize, const A: usize>(
    harness: &mut H,
    places: &mut StationPlaces<'id>,
    settings: &TwoInterfaces<<H::Port as PortBase<'id>>::Caps>,
) where
    H: Harness<'id, StationAccessPointLayout<P, G, A>>,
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

/// Take down what [`station_up`] set up but its rule, which the caller ended: its pairwise
/// key, its group key and its agreement.
fn station_rest_down<'id, H, const P: usize, const G: usize, const A: usize>(
    harness: &mut H,
    places: &mut StationPlaces<'id>,
) where
    H: Harness<'id, StationAccessPointLayout<P, G, A>>,
{
    remove_key(harness.port(), &mut places.pairwise);
    remove_group(harness.port(), &mut places.group);
    disagree(harness.port(), &mut places.agreement);
}

/// Take the station down: its rule first, so that nothing of it is received under a key that
/// goes, then the rest.
fn station_down<'id, H, const P: usize, const G: usize, const A: usize>(
    harness: &mut H,
    places: &mut StationPlaces<'id>,
) where
    H: Harness<'id, StationAccessPointLayout<P, G, A>>,
{
    end_rule(harness.port(), &mut places.receive);
    station_rest_down::<H, P, G, A>(harness, places);
}

/// Start the stopped TSF of `place`: its zero.
fn start_tsf<'id, P: ControlCommands<'id>>(port: &mut P, place: &mut TsfPlace<'id>) -> Instant {
    let TsfNow::Stopped(stands) = place.now() else {
        panic!("the TSF is stopped");
    };
    let _runs = stands.start(port);
    match place.is() {
        TsfIs::Running(zero) => zero,
        TsfIs::Stopped => panic!("the TSF was started"),
    }
}

/// **One stops while the other runs**: a station and an access point on
/// one radio. The access point is set up with a client's key, an agreement
/// with it and its rule; the station with its pairwise key, a group key, an
/// agreement and its rule. The station is taken down to its whole bundle
/// while the access point runs, its rule first: between the rule's end and the rest,
/// the access point's waiting frame goes on the air in a chain of one for
/// the access point's link and ends acknowledged, settled. The station
/// then holds nothing in the hardware, and the access point holds what it
/// held, its agreement included. The station set up again asks the
/// hardware for what its first setting up asked. Both are taken down and
/// every bundle is retired whole.
pub fn one_stops_while_the_other_runs<'id, H, const P: usize, const G: usize, const A: usize>(
    harness: &mut H,
    mut rights: Rights<'id, StationAccessPointLayout<P, G, A>>,
    settings: TwoInterfaces<<H::Port as PortBase<'id>>::Caps>,
) where
    H: Harness<'id, StationAccessPointLayout<P, G, A>>,
{
    const {
        if P < 1 || G < 1 || A < 1 {
            panic!("each interface needs a pairwise place, a group slot and an agreement's slot");
        }
    }
    let running = run(harness, &mut rights);
    open_gate(harness, &mut rights.gate, &running);
    let (station, access_point) = rights.data.take().expect("the rights are home");
    let InterfaceRights {
        tsf: (),
        pairwise: [pairwise],
        groups,
        agreements,
        receive,
    } = station;
    let mut groups: Vec<_> = groups.into_iter().collect();
    let mut agreements: Vec<_> = agreements.into_iter().collect();
    let mut places = StationPlaces {
        pairwise: KeyPlace::new(pairwise, None),
        group: GroupPlace::new(groups.remove(0)),
        agreement: AgreementPlace::new(agreements.remove(0), ()),
        receive: RulePlace::new(receive),
    };
    let station_empty = harness.interface_state::<Station>();
    // The access point is set up first: its client's key, an agreement
    // with the client, its rule.
    let mut ap_slots: Vec<_> = access_point.pairwise.into_iter().collect();
    let mut ap_agreements: Vec<_> = access_point.agreements.into_iter().collect();
    let mut ap_key = KeyPlace::new(ap_slots.remove(0), None);
    let mut ap_agreement = AgreementPlace::new(ap_agreements.remove(0), ());
    let mut ap_rule = RulePlace::new(access_point.receive);
    let mut ap_tsf = TsfPlace::new(access_point.tsf);
    let ap_empty = harness.interface_state::<AccessPoint>();
    install_key(harness.port(), &mut ap_key, settings.client, 2);
    agree(harness.port(), &mut ap_agreement, settings.client);
    set_rule(
        harness.port(),
        &mut ap_rule,
        settings.access_point,
        &settings.access_point_rule,
    );
    let zero = start_tsf(harness.port(), &mut ap_tsf);
    let before = harness.interface_record::<Station>().len();
    station_up::<H, P, G, A>(harness, &mut places, &settings);
    let first: Vec<_> = harness.interface_record::<Station>()[before..].to_vec();
    assert!(
        !first.is_empty(),
        "the station's setting up asked the hardware"
    );
    let ap_up = harness.interface_state::<AccessPoint>();
    // The station goes down while the access point's frame goes and ends.
    end_rule(harness.port(), &mut places.receive);
    harness.release_air();
    harness.send::<AccessPoint>(WmmAccessCategory::Voice);
    assert_eq!(
        harness.settle(),
        Some((WmmAccessCategory::Voice, Acknowledged::Yes)),
        "the access point's frame ends as it asked: acknowledged"
    );
    station_rest_down::<H, P, G, A>(harness, &mut places);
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
    station_up::<H, P, G, A>(harness, &mut places, &settings);
    assert_eq!(
        harness.interface_record::<Station>()[again..],
        first[..],
        "a second setting up asks the hardware what the first asked"
    );
    station_down::<H, P, G, A>(harness, &mut places);
    // The access point goes down in its turn. Its TSF begins anew as often as it is started, and
    // no start's zero lies before the last one's.
    for _ in 0..2 {
        let TsfNow::Running(runs) = ap_tsf.now() else {
            panic!("the TSF runs, whatever became of the station");
        };
        let _stopped = runs.stop(harness.port());
        assert!(start_tsf(harness.port(), &mut ap_tsf) >= zero);
    }
    if let TsfNow::Running(runs) = ap_tsf.now() {
        let _stopped = runs.stop(harness.port());
    }
    end_rule(harness.port(), &mut ap_rule);
    remove_key(harness.port(), &mut ap_key);
    disagree(harness.port(), &mut ap_agreement);
    assert_eq!(
        harness.interface_state::<AccessPoint>(),
        ap_empty,
        "the access point taken down holds nothing in the hardware"
    );
    ap_slots.insert(0, home_slot(ap_key));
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
    close_gate(harness, &mut rights.gate);
    rights.data = Some((
        InterfaceRights {
            tsf: (),
            pairwise: [home_slot(places.pairwise)],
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
            tsf: ap_tsf.into_stopped().expect("its TSF is stopped"),
            ..access_point
        },
    ));
    stop(harness, &mut rights, running);
    let _released = retire_whole(harness, rights);
}

/// **3. A second run is as the first**: what the hardware programs in a run
/// after a stop equals what it programmed in the first, and its state after
/// each stop equals its state before the first start; also after a run in
/// which each anomaly was raised, and after a stop of a MAC that did not go idle.
pub fn a_second_run_is_as_the_first<'id, H, const G: usize, const A: usize>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<G, A>>,
) where
    H: Harness<'id, StationLayout<G, A>>,
{
    // The gate is shut at each start and opened only on a running radio;
    // the data path takes down the keys and closes the gate with their own
    // writes, so each run's data path is part of what is compared.
    let before = harness.state();
    let running = run(harness, &mut rights);
    data_run(harness, &mut rights, &running);
    let first = harness.record();
    stop(harness, &mut rights, running);
    assert_eq!(
        harness.state(),
        before,
        "a stop leaves the state before its start"
    );
    for anomaly in harness.anomalies() {
        let running = run(harness, &mut rights);
        data_run(harness, &mut rights, &running);
        assert_eq!(harness.record(), first, "each run programs as the first");
        harness.raise(anomaly);
        stop(harness, &mut rights, running);
        assert_eq!(
            harness.state(),
            before,
            "the indication is clear after the stop of anomaly {anomaly:?}"
        );
    }
    let running = run(harness, &mut rights);
    data_run(harness, &mut rights, &running);
    harness.hold_busy();
    stop(harness, &mut rights, running);
    assert_eq!(
        harness.state(),
        before,
        "the stop of a busy MAC leaves the state before the start"
    );
    for _ in 0..8 {
        let running = run(harness, &mut rights);
        data_run(harness, &mut rights, &running);
        assert_eq!(
            harness.record(),
            first,
            "many runs in a row are as the first"
        );
        stop(harness, &mut rights, running);
        assert_eq!(harness.state(), before);
    }
}

/// **4. A stop ends** in `Stopped` with everything that was on the air
/// ended: a frame held on the air when the radio stops leaves no chain on
/// its hardware queue and none to settle.
pub fn a_stop_ends_everything_on_the_air<'id, H, const G: usize, const A: usize>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<G, A>>,
) where
    H: Harness<'id, StationLayout<G, A>>,
{
    use WmmAccessCategory as Ac;
    let running = run(harness, &mut rights);
    open_gate(harness, &mut rights.gate, &running);
    harness.hold_air();
    harness.send::<Station>(Ac::Voice);
    assert_eq!(harness.chains_on(Ac::Voice), 1, "the frame is on the air");
    stop(harness, &mut rights, running);
    harness.release_air();
    assert_eq!(
        harness.settle(),
        Some((Ac::Voice, Acknowledged::Unknown)),
        "the stop ended what was on the air, its end not known"
    );
    assert_eq!(harness.settle(), None, "nothing else is left to settle");
    // The stop took the open gate: its place rests shut.
    let stopped = rights.stopped.as_ref().expect("the radio is stopped");
    rights.gate.rest(stopped);
    assert_eq!(rights.gate.is(), GateIs::Shut, "the open gate rests shut");
    let _released = retire_whole(harness, rights);
}

/// **The gate's closing waits for the air**: while a chain is on the air,
/// a poll of the closing gate leaves its place closing, however often it is
/// asked; once the chain ended, the poll shuts the place.
pub fn the_gates_closing_waits_for_the_air<'id, H, const G: usize, const A: usize>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<G, A>>,
) where
    H: Harness<'id, StationLayout<G, A>>,
{
    use WmmAccessCategory as Ac;
    let running = run(harness, &mut rights);
    open_gate(harness, &mut rights.gate, &running);
    harness.hold_air();
    harness.send::<Station>(Ac::BestEffort);
    let GateNow::Open(open) = rights.gate.now() else {
        panic!("the gate is open");
    };
    let mut closing = open.begin_close(harness.port(), NOW);
    for _ in 0..4 {
        closing = match closing.poll(harness.port(), NOW) {
            Ok(_) => panic!("a poll while the chain is on the air shuts no gate"),
            Err(again) => again,
        };
    }
    assert_eq!(
        rights.gate.is(),
        GateIs::Closing,
        "a pending poll leaves the place closing"
    );
    harness.release_air();
    // A chain's air is over as it is settled.
    assert_eq!(
        harness.settle(),
        Some((Ac::BestEffort, Acknowledged::Yes)),
        "the chain that ended settles"
    );
    let GateNow::Closing(closing) = rights.gate.now() else {
        panic!("the gate is closing");
    };
    let Ok(_shut) = closing.poll(harness.port(), NOW) else {
        panic!("the gate closes once the air is quiet");
    };
    assert_eq!(rights.gate.is(), GateIs::Shut);
    stop(harness, &mut rights, running);
    let _released = retire_whole(harness, rights);
}

/// **A closing gate takes back what waits for the air**: a chain that waits for the medium ends
/// unsent as the closing begins, though the medium stays taken, and the gate shuts.
pub fn a_closing_gate_takes_back_what_waits_for_the_air<'id, H, const G: usize, const A: usize>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<G, A>>,
) where
    H: Harness<'id, StationLayout<G, A>>,
{
    use WmmAccessCategory as Ac;
    let running = run(harness, &mut rights);
    open_gate(harness, &mut rights.gate, &running);
    harness.hold_medium();
    harness.send::<Station>(Ac::BestEffort);
    assert_eq!(harness.settle(), None, "it waits");
    let GateNow::Open(open) = rights.gate.now() else {
        panic!("the gate is open");
    };
    let closing = open.begin_close(harness.port(), NOW);
    assert_eq!(
        harness.settle(),
        Some((Ac::BestEffort, Acknowledged::Withdrawn)),
        "the closing takes the waiting chain back"
    );
    let Ok(_shut) = closing.poll(harness.port(), NOW) else {
        panic!("nothing is on the air");
    };
    harness.release_air();
    stop(harness, &mut rights, running);
    let _released = retire_whole(harness, rights);
}

/// **A retune begins under a gate the port shut**: the gate's closing is
/// polled with a chain on the air until the place is shut, and the retune
/// begun then finds the port's own gate shut ([`Harness::shut_gate_use`],
/// read at the retirement). The retune ends the run, and the one
/// that it confirms opens the gate again.
pub fn a_retune_begins_under_a_gate_the_port_shut<'id, H, const G: usize, const A: usize>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<G, A>>,
) where
    H: Harness<'id, StationLayout<G, A>>,
{
    use WmmAccessCategory as Ac;
    let running = run(harness, &mut rights);
    open_gate(harness, &mut rights.gate, &running);
    harness.hold_air();
    harness.send::<Station>(Ac::BestEffort);
    let GateNow::Open(open) = rights.gate.now() else {
        panic!("the gate is open");
    };
    let mut closing = open.begin_close(harness.port(), NOW);
    // The closing is polled until it answers; the chain ends and is settled between two
    // polls. Which poll answers is the place's to say, not this case's.
    let mut released = false;
    loop {
        match closing.poll(harness.port(), NOW) {
            Ok(_shut) => break,
            Err(again) => closing = again,
        }
        assert!(!released, "the gate closes once the air is quiet");
        harness.release_air();
        let _ = harness.settle();
        released = true;
    }
    let channel = harness.channel();
    let retuning = harness.port().retune(running, channel, NOW);
    let Ok(running) = retune_ends(harness, retuning) else {
        panic!("the retune runs the radio");
    };
    harness.release_air();
    let _ = harness.settle();
    open_gate(harness, &mut rights.gate, &running);
    close_gate(harness, &mut rights.gate);
    stop(harness, &mut rights, running);
    let _released = retire_whole(harness, rights);
}

/// **A radio sleeps and wakes as it was**: behind a shut gate RF is closed, and woken where it was. A frame goes again
/// over the gate that the waking opens, and behind each later sleep the hardware holds what it held before it. The
/// first one's is not compared: a MAC that never went quiet may say of itself that it works.
pub fn a_radio_sleeps_and_wakes_as_it_was<'id, H, const G: usize, const A: usize>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<G, A>>,
) where
    H: Harness<'id, StationLayout<G, A>>,
{
    use WmmAccessCategory as Ac;
    let mut running = run(harness, &mut rights);
    open_gate(harness, &mut rights.gate, &running);
    harness.send::<Station>(Ac::BestEffort);
    assert!(harness.settle().is_some(), "a frame goes before");
    for sleep in 0..3 {
        close_gate(harness, &mut rights.gate);
        let before = harness.state();
        let closing = harness.port().sleep(running, NOW);
        let Ok(asleep) = close_ends(harness, closing) else {
            panic!("RF is closed");
        };
        let waking = harness.port().wake(asleep, NOW);
        let Ok(woken) = wake_ends(harness, waking) else {
            panic!("RF is woken");
        };
        running = woken;
        if sleep > 0 {
            assert_eq!(harness.state(), before, "it wakes as it fell asleep");
        }
        open_gate(harness, &mut rights.gate, &running);
        harness.send::<Station>(Ac::BestEffort);
        assert!(harness.settle().is_some(), "a frame goes behind the waking");
    }
    close_gate(harness, &mut rights.gate);
    stop(harness, &mut rights, running);
    let _released = retire_whole(harness, rights);
}

/// **A stop takes every place in any state**: a pairwise key, a group key,
/// an agreement and the receive rule written, the gate open, an anomaly
/// indicated after the writes (or none), and the data and the radio
/// stopped without a write of their own: each place comes to rest from the
/// stopped radio, the gate's shut, and the hardware holds what it held
/// before the start. `address` and `rule` are the station's own.
pub fn a_stop_takes_every_place_in_any_state<'id, H, const G: usize, const A: usize>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<G, A>>,
    address: IndividualAddress,
    rule: StationReceive<<H::Port as PortBase<'id>>::Caps>,
) where
    H: Harness<'id, StationLayout<G, A>>,
{
    const {
        if G < 1 || A < 1 {
            panic!("the case needs a group slot and an agreement's slot");
        }
    }
    let peer = IndividualAddress::new(Eui48::new([2, 0, 0, 0, 0, 2])).unwrap();
    let before = harness.state();
    // Each anomaly in its turn, then none.
    for anomaly in harness.anomalies().into_iter().map(Some).chain([None]) {
        let running = run(harness, &mut rights);
        open_gate(harness, &mut rights.gate, &running);
        let StationRights {
            tsf: (),
            pairwise: [pairwise],
            groups,
            agreements,
            receive,
        } = rights.data.take().expect("the data's rights are home");
        let mut groups = Vec::from(groups);
        let mut agreements = Vec::from(agreements);
        let mut key = KeyPlace::new(pairwise, None);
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
                harness
                    .port()
                    .poll_facts(&mut cx(), NOW)
                    .needs_stop
                    .is_raised(),
                "the anomaly is indicated after the writes"
            );
        }
        stop(harness, &mut rights, running);
        let stopped = rights.stopped.as_ref().expect("the radio is stopped");
        key.rest(stopped, None);
        group.rest(stopped);
        agreement.rest(stopped, |()| ());
        receiving.rest(stopped);
        rights.gate.rest(stopped);
        assert_eq!(rights.gate.is(), GateIs::Shut, "the open gate rests shut");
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
        rights.data = Some(StationRights {
            tsf: (),
            pairwise: [home_slot(key)],
            groups: home(groups, "every group slot is back"),
            agreements: home(agreements, "every agreement's slot is back"),
            receive: receiving.into_off().expect("the rule's place is at rest"),
        });
    }
    let _released = retire_whole(harness, rights);
}

/// **5. The indication**: an anomaly raises "the port needs a stop" in the
/// port's facts, with no payload, until the stop that follows is asked. From there to the next
/// start none stands, whatever is seen meanwhile: a pump that was told waits for the stop's end.
pub fn the_indication_holds_until_the_stop<'id, H, const G: usize, const A: usize>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<G, A>>,
) where
    H: Harness<'id, StationLayout<G, A>>,
{
    fn stands<'id, H, L: Layout>(harness: &mut H) -> bool
    where
        H: Harness<'id, L>,
    {
        harness
            .port()
            .poll_facts(&mut cx(), NOW)
            .needs_stop
            .is_raised()
    }
    for anomaly in harness.anomalies() {
        let running = run(harness, &mut rights);
        assert!(!stands(harness));
        harness.raise(anomaly);
        assert!(stands(harness));
        assert!(stands(harness), "the indication is a level");
        harness.hold_life();
        let stopping = harness
            .port()
            .stop(&mut rights.right, StopFrom::Running(running));
        assert!(!stands(harness), "the stop that was asked is its answer");
        harness.raise(anomaly);
        assert!(!stands(harness), "the stop under way answers that too");
        let StopPoll::Pending(stopping) = harness.port().poll_stop(stopping, &mut cx(), NOW) else {
            panic!("the stop waits for the hardware");
        };
        assert!(!stands(harness), "the stop is under way");
        harness.release_life();
        rights.stopped = Some(stop_ends(harness, stopping));
        assert!(!stands(harness));
    }
}

/// **A failed start is an answer too**: the indication that rose between a start and its failure
/// stands no longer, since no stop is asked of a stopped radio, and the next run is as the first.
pub fn a_failed_start_answers_its_indication<'id, H, const G: usize, const A: usize>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<G, A>>,
) where
    H: Harness<'id, StationLayout<G, A>>,
{
    let before = harness.state();
    let running = run(harness, &mut rights);
    let first = harness.record();
    stop(harness, &mut rights, running);
    for anomaly in harness.anomalies() {
        harness.fail_start();
        let channel = harness.channel();
        let stopped = rights.stopped.take().expect("the radio is stopped");
        let starting = harness.port().start(stopped, channel, NOW);
        harness.raise(anomaly);
        assert!(
            harness
                .port()
                .poll_facts(&mut cx(), NOW)
                .needs_stop
                .is_raised()
        );
        let Err(StartFailed { stopped, .. }) = start_ends(harness, starting) else {
            panic!("the start fails");
        };
        rights.stopped = Some(stopped);
        assert!(
            harness.port().poll_facts(&mut cx(), NOW).is_empty(),
            "the failure is the answer"
        );
        assert_eq!(harness.port().deadline(), None);
        assert_eq!(
            harness.state(),
            before,
            "a failed start leaves the state before it"
        );
        let running = run(harness, &mut rights);
        assert_eq!(harness.record(), first, "the next run is as the first");
        assert!(harness.port().poll_facts(&mut cx(), NOW).is_empty());
        stop(harness, &mut rights, running);
    }
}

/// **What rises asks whoever polled last to run**: the caller that polled the quiet facts and waits is
/// asked as a unit lands, as a chain ends, as a lent unit comes home whose place is waited for and as
/// each anomaly is seen, and the fact stands when it asks. A caller that polled before it is owed nothing.
pub fn what_rises_asks_whoever_polled_last_to_run<'id, H, const G: usize, const A: usize>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<G, A>>,
) where
    H: Harness<'id, StationLayout<G, A>>,
{
    /// The facts are quiet, `event` comes, and the last of two callers is asked to run: the facts.
    fn told<'id, H, L: Layout>(harness: &mut H, what: &str, event: impl FnOnce(&mut H)) -> Facts
    where
        H: Harness<'id, L>,
    {
        let earlier = Caller::new(harness);
        assert!(earlier.facts(harness).is_empty(), "nothing before {what}");
        let last = Caller::new(harness);
        assert!(last.facts(harness).is_empty(), "nothing before {what}");
        event(harness);
        assert!(
            harness.asked() == Asked::ToRun,
            "{what} asks whoever polled last to run"
        );
        last.facts(harness)
    }
    for anomaly in harness.anomalies() {
        let running = run(harness, &mut rights);
        let listening = listen(harness, &mut rights);
        open_gate(harness, &mut rights.gate, &running);
        let facts = told(harness, "a unit that lands", |harness| {
            harness.land(&data_mpdu(20));
        });
        assert!(facts.rx.is_raised(), "the unit waits");
        let mut round = Round::open(harness.port(), NOW);
        let unit = round.staged().expect("the ring held a unit");
        let mut lent = std::vec![round.lend(lendable(unit))];
        let _ = round.close();
        while lent.len() < <H::Port as ReceivePort<'id>>::STAGING {
            harness.land(&data_mpdu(20));
            let mut round = Round::open(harness.port(), NOW);
            let unit = round.staged().expect("a place is free");
            lent.push(round.lend(lendable(unit)));
            let _ = round.close();
        }
        // What the landings asked is taken.
        let _ = harness.asked();
        let facts = told(harness, "a lent unit that comes home", |_| drop(lent));
        assert!(facts.rx.is_raised(), "a round takes it");
        let _ = Round::open(harness.port(), NOW).close();
        harness.hold_air();
        harness.send::<Station>(WmmAccessCategory::Voice);
        let facts = told(harness, "a chain that ends", H::release_air);
        assert!(facts.tx.is_raised(), "the chain is not settled");
        assert!(harness.settle().is_some());
        let facts = told(harness, "an anomaly", |harness| harness.raise(anomaly));
        assert!(facts.needs_stop.is_raised());
        stop(harness, &mut rights, running);
        listening.rest(&mut rights);
        rights
            .gate
            .rest(rights.stopped.as_ref().expect("the radio is stopped"));
    }
    let _released = retire_whole(harness, rights);
}

/// **A start, a move and a stop ask before they go on**: each answers "not yet" while the
/// hardware holds it, however often it is asked, and asks nobody meanwhile; as the hardware
/// ends, whoever polled is asked to run, and the next poll goes on.
pub fn a_start_a_move_and_a_stop_ask_before_they_go_on<'id, H, const G: usize, const A: usize>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<G, A>>,
) where
    H: Harness<'id, StationLayout<G, A>>,
{
    /// `begun` is held through two polls and released: it is as after them.
    fn held<'id, H, L: Layout, T>(
        harness: &mut H,
        what: &str,
        mut begun: T,
        mut poll: impl FnMut(&mut H, T, &mut Context<'_>) -> Option<T>,
    ) -> T
    where
        H: Harness<'id, L>,
    {
        let caller = Caller::new(harness);
        for _ in 0..2 {
            begun = poll(harness, begun, &mut caller.cx())
                .unwrap_or_else(|| panic!("{what} waits for the hardware"));
            assert!(
                harness.asked() == Asked::Nothing,
                "{what} asks nobody while it is held"
            );
        }
        harness.release_life();
        assert!(
            harness.asked() == Asked::ToRun,
            "{what} asks as it may go on"
        );
        begun
    }
    let channel = harness.channel();
    let stopped = rights.stopped.take().expect("the radio is stopped");
    harness.hold_life();
    let starting = harness.port().start(stopped, channel, NOW);
    let starting = held(
        harness,
        "a start",
        starting,
        |harness, starting, cx| match harness.port().poll_start(starting, cx, NOW) {
            Ok(StartPoll::Pending(again)) => Some(again),
            Ok(StartPoll::Running(..)) | Err(_) => None,
        },
    );
    let Ok(running) = start_ends(harness, starting) else {
        panic!("the start runs the radio");
    };
    let channel = harness.channel();
    harness.hold_life();
    let retuning = harness.port().retune(running, channel, NOW);
    let retuning = held(
        harness,
        "a move",
        retuning,
        |harness, retuning, cx| match harness.port().poll_retune(retuning, cx, NOW) {
            Ok(RetunePoll::Pending(again)) => Some(again),
            Ok(RetunePoll::Running(..)) | Err(_) => None,
        },
    );
    let Ok(running) = retune_ends(harness, retuning) else {
        panic!("the retune runs the radio");
    };
    harness.hold_life();
    let stopping = harness
        .port()
        .stop(&mut rights.right, StopFrom::Running(running));
    let stopping = held(
        harness,
        "a stop",
        stopping,
        |harness, stopping, cx| match harness.port().poll_stop(stopping, cx, NOW) {
            StopPoll::Pending(again) => Some(again),
            StopPoll::Stopped(_) => None,
        },
    );
    rights.stopped = Some(stop_ends(harness, stopping));
    let _released = retire_whole(harness, rights);
}

/// **A deadline that is past does not stand**: polled at the instant that it names, the port
/// says a fact, or names a later instant, or none; a poll before it moves it no nearer.
pub fn a_deadline_ends_as_it_comes<'id, H, const G: usize, const A: usize>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<G, A>>,
) where
    H: Harness<'id, StationLayout<G, A>>,
{
    let running = run(harness, &mut rights);
    harness.wait_until(NOW.saturating_add(Duration::from_millis(1)));
    let mut now = NOW;
    for _ in 0..POLLS {
        let Some(at) = harness.port().deadline() else {
            break;
        };
        assert!(at > now, "the port waits for what is not past");
        let facts = harness.port().poll_facts(&mut cx(), now);
        if !facts.is_empty() {
            break;
        }
        assert!(
            harness.port().deadline().is_none_or(|then| then >= at),
            "a poll moves the deadline no nearer"
        );
        now = at;
        let facts = harness.port().poll_facts(&mut cx(), now);
        assert!(
            !facts.is_empty() || harness.port().deadline().is_none_or(|then| then > at),
            "at its deadline the port says a fact, or names a later one, or none"
        );
        if !facts.is_empty() {
            break;
        }
    }
    stop(harness, &mut rights, running);
    let _released = retire_whole(harness, rights);
}

/// The most units and chains that [`what_an_anomaly_leaves_is_given_or_quiet`] has out.
const LEFT: usize = 2;

/// Rounds while the receive fact stands, each of which takes a unit: `most` at most.
fn rounds_until_quiet<'id, H, L: Layout>(harness: &mut H, most: usize)
where
    H: Harness<'id, L>,
{
    for _ in 0..=most {
        if receive_fact(harness) == Signal::Quiet {
            return;
        }
        let mut round = Round::open(harness.port(), NOW);
        let mut given = round.reclaimed();
        while let Some(unit) = round.staged() {
            round.release(unit);
            given = given.saturating_add(1);
        }
        let _ = round.close();
        assert!(
            given > 0,
            "a receive fact that stands has a unit for its round"
        );
    }
    panic!("the receive fact falls once its units are taken");
}

/// **What an anomaly leaves is given, or nothing is said of it**: units in the ring and ended
/// chains stand as an anomaly is seen. While a fact stands its call gives something, as often as
/// there are units and chains; then both are quiet, and the indication stands alone, whatever
/// else is seen: a round is given nothing and asks for no other.
pub fn what_an_anomaly_leaves_is_given_or_quiet<'id, H, const G: usize, const A: usize>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<G, A>>,
) where
    H: Harness<'id, StationLayout<G, A>>,
{
    use WmmAccessCategory as Ac;
    for anomaly in harness.anomalies() {
        let running = run(harness, &mut rights);
        let listening = listen(harness, &mut rights);
        open_gate(harness, &mut rights.gate, &running);
        for _ in 0..LEFT {
            harness.land(&data_mpdu(20));
        }
        harness.hold_air();
        for category in [Ac::Voice, Ac::BestEffort] {
            harness.send::<Station>(category);
        }
        harness.release_air();
        let facts = harness.port().poll_facts(&mut cx(), NOW);
        assert!(facts.rx.is_raised() && facts.tx.is_raised());
        harness.raise(anomaly);
        rounds_until_quiet(harness, LEFT);
        for _ in 0..=LEFT {
            if !harness.port().poll_facts(&mut cx(), NOW).tx.is_raised() {
                break;
            }
            assert!(
                harness.settle().is_some(),
                "a transmit fact that stands has a chain to settle"
            );
        }
        // The place that saw it stays silent, also behind every other anomaly.
        for next in core::iter::once(anomaly).chain(harness.anomalies()) {
            harness.raise(next);
            let facts = harness.port().poll_facts(&mut cx(), NOW);
            assert_eq!(
                (facts.rx, facts.tx, facts.needs_stop),
                (Signal::Quiet, Signal::Quiet, Signal::Raised),
                "the indication stands alone behind anomaly {anomaly:?} and {next:?}"
            );
            let mut round = Round::open(harness.port(), NOW);
            assert!(round.staged().is_none());
            assert_eq!(
                round.close(),
                Rest::Signal,
                "a round that is given nothing asks for no other"
            );
        }
        stop(harness, &mut rights, running);
        listening.rest(&mut rights);
        for _ in 0..LEFT {
            let _ = harness.settle();
        }
        assert!(harness.settle().is_none(), "every chain settled once");
        rights
            .gate
            .rest(rights.stopped.as_ref().expect("the radio is stopped"));
    }
    let _released = retire_whole(harness, rights);
}

/// Where a stop begins, for the case below.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Begins {
    Starting,
    Running,
    Retuning,
    /// From a retune that failed at this level, or a close.
    RetuneFailed(RetuneCause),
    /// From a waking that failed.
    WakeFailed,
    Closing,
    /// From a close that the hardware works on.
    ClosingHeld,
    Asleep,
    Waking,
    WakingHeld,
}

/// The place `begins` of a stop behind the radio's falling asleep.
fn from_asleep<'id, H, L: Layout>(
    harness: &mut H,
    begins: Begins,
    asleep: Asleep<'id>,
) -> StopFrom<'id>
where
    H: Harness<'id, L>,
{
    match begins {
        Begins::WakeFailed => {
            harness.fail_rf();
            let waking = harness.port().wake(asleep, NOW);
            let Err(RetuneFailure { failed, cause }) = wake_ends(harness, waking) else {
                panic!("the waking fails");
            };
            assert_eq!(cause, RetuneCause::Rf);
            StopFrom::RetuneFailed(failed)
        }
        Begins::Waking => StopFrom::Waking(harness.port().wake(asleep, NOW)),
        Begins::WakingHeld => {
            harness.hold_life();
            let waking = harness.port().wake(asleep, NOW);
            let mut cx = Context::from_waker(Waker::noop());
            let Ok(WakePoll::Pending(waking)) = harness.port().poll_wake(waking, &mut cx, NOW)
            else {
                panic!("the waking is held");
            };
            StopFrom::Waking(waking)
        }
        _ => StopFrom::Asleep(asleep),
    }
}

/// **A stop begins from each of its places**: from a start under way, from a running radio, from
/// a move under way and from one that failed, by the hardware's own refusal and by a MAC that
/// does not go idle, and from each place of a sleep. Each ends with the hardware as before the start, and the run behind it is
/// as the first.
pub fn a_stop_begins_from_each_of_its_places<'id, H, const G: usize, const A: usize>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<G, A>>,
) where
    H: Harness<'id, StationLayout<G, A>>,
{
    let before = harness.state();
    let running = run(harness, &mut rights);
    let first = harness.record();
    stop(harness, &mut rights, running);
    for begins in [
        Begins::Starting,
        Begins::Running,
        Begins::Retuning,
        Begins::RetuneFailed(RetuneCause::Channel),
        Begins::RetuneFailed(RetuneCause::Mac),
        Begins::RetuneFailed(RetuneCause::Rf),
        Begins::WakeFailed,
        Begins::Closing,
        Begins::ClosingHeld,
        Begins::Asleep,
        Begins::Waking,
        Begins::WakingHeld,
    ] {
        let channel = harness.channel();
        let stopped = rights.stopped.take().expect("the radio is stopped");
        let starting = harness.port().start(stopped, channel, NOW);
        let from = match begins {
            Begins::Starting => StopFrom::Starting(starting),
            _ => {
                let Ok(running) = start_ends(harness, starting) else {
                    panic!("the start runs the radio");
                };
                match begins {
                    Begins::Starting | Begins::Running => StopFrom::Running(running),
                    Begins::Retuning => {
                        let channel = harness.channel();
                        StopFrom::Retuning(harness.port().retune(running, channel, NOW))
                    }
                    Begins::RetuneFailed(RetuneCause::Rf) => {
                        harness.fail_rf();
                        let closing = harness.port().sleep(running, NOW);
                        let Err(RetuneFailure { failed, cause }) = close_ends(harness, closing)
                        else {
                            panic!("the close fails");
                        };
                        assert_eq!(cause, RetuneCause::Rf);
                        StopFrom::RetuneFailed(failed)
                    }
                    Begins::Closing => StopFrom::Closing(harness.port().sleep(running, NOW)),
                    Begins::ClosingHeld => {
                        harness.hold_life();
                        let closing = harness.port().sleep(running, NOW);
                        let mut cx = Context::from_waker(Waker::noop());
                        let Ok(ClosePoll::Pending(closing)) =
                            harness.port().poll_sleep(closing, &mut cx, NOW)
                        else {
                            panic!("the close is held");
                        };
                        StopFrom::Closing(closing)
                    }
                    Begins::Asleep | Begins::Waking | Begins::WakingHeld | Begins::WakeFailed => {
                        let closing = harness.port().sleep(running, NOW);
                        let Ok(asleep) = close_ends(harness, closing) else {
                            panic!("RF is closed");
                        };
                        from_asleep(harness, begins, asleep)
                    }
                    Begins::RetuneFailed(at) => {
                        match at {
                            RetuneCause::Channel | RetuneCause::Rf => harness.fail_retune(),
                            RetuneCause::Mac => harness.hold_busy(),
                        }
                        let channel = harness.channel();
                        let retuning = harness.port().retune(running, channel, NOW);
                        let Err(RetuneFailure { failed, cause }) = retune_ends(harness, retuning)
                        else {
                            panic!("the move fails");
                        };
                        assert_eq!(cause, at, "the level that failed is named");
                        StopFrom::RetuneFailed(failed)
                    }
                }
            }
        };
        let stopping = harness.port().stop(&mut rights.right, from);
        // What the stop interrupted ends by itself.
        harness.release_life();
        rights.stopped = Some(stop_ends(harness, stopping));
        assert_eq!(
            harness.state(),
            before,
            "a stop from {begins:?} leaves the state before the start"
        );
        let running = run(harness, &mut rights);
        assert_eq!(harness.record(), first, "the run behind it is as the first");
        stop(harness, &mut rights, running);
    }
    let _released = retire_whole(harness, rights);
}

/// **The hardware holds what a port is given**: two peers, two keys, two Key IDs, two TIDs, two
/// starting numbers are each another state, and the same values the same one. The window of an
/// agreement is not asked: a port may acknowledge by the longest whatever it was given.
pub fn the_hardware_holds_what_it_is_given<'id, H, const G: usize, const A: usize>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<G, A>>,
) where
    H: Harness<'id, StationLayout<G, A>>,
{
    const {
        if G < 1 || A < 1 {
            panic!("the case needs a group slot and an agreement's slot");
        }
    }
    /// The states that `write` leaves for each of `given`: all differ, and the first comes again.
    fn differ<'id, H, L: Layout, T: core::fmt::Debug>(
        harness: &mut H,
        what: &str,
        given: &[T],
        mut write: impl FnMut(&mut H, &T, Written),
    ) where
        H: Harness<'id, L>,
    {
        let mut states: Vec<H::State> = Vec::new();
        for value in given {
            write(harness, value, Written::In);
            let state = harness.state();
            assert!(
                !states.contains(&state),
                "the hardware holds {what} {value:?}"
            );
            states.push(state);
            write(harness, value, Written::Out);
        }
        if let Some(value) = given.first() {
            write(harness, value, Written::In);
            assert_eq!(
                Some(&harness.state()),
                states.first(),
                "{what} written again"
            );
            write(harness, value, Written::Out);
        }
    }
    /// Whether a value is written or taken back.
    #[derive(Clone, Copy)]
    enum Written {
        In,
        Out,
    }
    let one = |last: u8| IndividualAddress::new(Eui48::new([2, 0, 0, 0, 0, last])).unwrap();
    let running = run(harness, &mut rights);
    let StationRights {
        tsf: (),
        pairwise: [pairwise],
        groups,
        agreements,
        receive,
    } = rights.data.take().expect("the data's rights are home");
    let mut key = KeyPlace::new(pairwise, None);
    differ(
        harness,
        "the pairwise key of",
        &[(one(2), 1), (one(3), 1), (one(2), 2)],
        |harness, &(peer, byte), written| match written {
            Written::In => install_key(harness.port(), &mut key, peer, byte),
            Written::Out => remove_key(harness.port(), &mut key),
        },
    );
    let mut groups = Vec::from(groups);
    let mut group = GroupPlace::new(groups.remove(0));
    differ(
        harness,
        "the group key under",
        &[(FIRST_KEY_ID, 1), (SECOND_KEY_ID, 1), (FIRST_KEY_ID, 2)],
        |harness, &(key_id, byte), written| match written {
            Written::In => install_group_under(harness.port(), &mut group, key_id, byte),
            Written::Out => remove_group(harness.port(), &mut group),
        },
    );
    let mut agreements = Vec::from(agreements);
    let mut agreement = AgreementPlace::new(agreements.remove(0), ());
    let tid = Tid::constant::<0>();
    differ(
        harness,
        "the agreement of",
        &[
            (one(2), tid, SequenceNumber::ZERO),
            (one(3), tid, SequenceNumber::ZERO),
            (one(2), Tid::constant::<5>(), SequenceNumber::ZERO),
            (one(2), tid, SequenceNumber::ZERO.wrapping_add(7)),
        ],
        |harness, &(peer, tid, start), written| match written {
            Written::In => agree_on(harness.port(), &mut agreement, peer, tid, start),
            Written::Out => disagree(harness.port(), &mut agreement),
        },
    );
    groups.insert(
        0,
        group.into_slot().expect("the group key's place is empty"),
    );
    let (slot, ()) = agreement.into_slot(harness.port(), |()| ());
    agreements.insert(0, slot);
    rights.data = Some(StationRights {
        tsf: (),
        pairwise: [home_slot(key)],
        groups: home(groups, "every group slot is back"),
        agreements: home(agreements, "every agreement's slot is back"),
        receive,
    });
    stop(harness, &mut rights, running);
    let _released = retire_whole(harness, rights);
}

/// A management or data frame of `control` with the three addresses `to`.
fn frame_to(control: [u8; 2], to: [Eui48; 3]) -> Vec<u8> {
    let mut frame = std::vec![0; 40];
    frame[..2].copy_from_slice(&control);
    for (address, at) in to.iter().zip([4, 10, 16]) {
        frame[at..][..6].copy_from_slice(&address.octets());
    }
    frame
}

/// **A round is handed what a rule admits**: the hardware may pass more. With the rule off no
/// frame is handed. A member of a BSS is handed its own frames, its BSS's group's and beacons
/// and its control frames, and nothing of a stranger's; outside a BSS a station is handed every
/// beacon and Probe Response, and no more. `scan` is the rule outside a BSS, where the port has
/// one.
pub fn a_round_is_handed_what_a_rule_admits<'id, H, const G: usize, const A: usize>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<G, A>>,
    scan: Option<StationReceive<<H::Port as PortBase<'id>>::Caps>>,
) where
    H: Harness<'id, StationLayout<G, A>>,
{
    const BEACON: [u8; 2] = [0x80, 0];
    const PROBE_RESPONSE: [u8; 2] = [0x50, 0];
    const FROM_DS: [u8; 2] = [0x08, 0x02];
    let (other, all) = (Eui48::new([2, 0, 0, 0, 0, 9]), Eui48::BROADCAST);
    let data = frame_to(FROM_DS, [OWN, PEER, other]);
    let group = frame_to(FROM_DS, [all, PEER, other]);
    let beacon = frame_to(BEACON, [all, PEER, PEER]);
    let block_ack_request = frame_to([0x84, 0], [OWN, PEER, PEER]);
    let answer = frame_to(PROBE_RESPONSE, [OWN, other, other]);
    let strange_beacon = frame_to(BEACON, [all, other, other]);
    let strange_data = frame_to(FROM_DS, [other, PEER, PEER]);
    let strange_group = frame_to(FROM_DS, [all, other, other]);
    let landed = [
        &data,
        &strange_data,
        &group,
        &strange_group,
        &beacon,
        &strange_beacon,
        &block_ack_request,
        &answer,
    ];
    // What of all that lands is handed.
    let handed = |harness: &mut H| {
        let mut handed = Vec::new();
        for frame in landed {
            harness.land(frame);
            let mut round = Round::open(harness.port(), NOW);
            while let Some(unit) = round.staged() {
                handed.push(round.unit(&unit).bytes.to_vec());
                round.release(unit);
            }
            let _ = round.close();
        }
        handed
    };
    let running = run(harness, &mut rights);
    assert!(
        handed(harness).is_empty(),
        "no rule is set, and no frame is handed"
    );
    let mut listening = listen(harness, &mut rights);
    assert_eq!(
        handed(harness),
        [&data, &group, &beacon, &block_ack_request, &answer].map(Vec::clone),
        "a member is handed what is of its BSS or its own"
    );
    if let Some(scan) = scan {
        let RuleNow::Set(mut set) = listening.rule.now() else {
            panic!("the rule is set");
        };
        set.change(harness.port(), &scan, SEALED);
        assert_eq!(
            handed(harness),
            [&beacon, &strange_beacon, &answer].map(Vec::clone),
            "a scan is handed every beacon and every Probe Response"
        );
    }
    stop(harness, &mut rights, running);
    listening.rest(&mut rights);
    let _released = retire_whole(harness, rights);
}

/// **The ring holds no more than the port says**: with every staging place taken and units
/// landing on, at most [`ReceivePort::RING`] of them are handed afterwards.
pub fn the_ring_holds_no_more_than_the_port_says<'id, H, const G: usize, const A: usize>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<G, A>>,
) where
    H: Harness<'id, StationLayout<G, A>>,
{
    let ring = usize::from(<H::Port as ReceivePort<'id>>::RING.get().get());
    let running = run(harness, &mut rights);
    let listening = listen(harness, &mut rights);
    for _ in 0..ring.saturating_mul(2).saturating_add(1) {
        harness.land(&data_mpdu(20));
    }
    let mut handed = 0_usize;
    for _ in 0..=ring.saturating_mul(2) {
        let mut round = Round::open(harness.port(), NOW);
        while let Some(unit) = round.staged() {
            round.release(unit);
            handed = handed.saturating_add(1);
        }
        let _ = round.close();
    }
    assert!(
        (1..=ring).contains(&handed),
        "{handed} units lay in a ring of {ring} at most"
    );
    stop(harness, &mut rights, running);
    listening.rest(&mut rights);
    let _released = retire_whole(harness, rights);
}

/// **A run hands nothing of the last one's**: units in the ring and a frame that runs as the
/// radio stops are gone; what lands in the next run is handed alone, into as many places.
pub fn a_run_hands_nothing_of_the_last_ones<'id, H, const G: usize, const A: usize>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<G, A>>,
) where
    H: Harness<'id, StationLayout<G, A>>,
{
    let running = run(harness, &mut rights);
    let listening = listen(harness, &mut rights);
    harness.land(&data_mpdu(20));
    harness.land(&data_mpdu(30));
    harness.begin_frame(&protected_mpdu(OWN, CcmpKeyId::PAIRWISE));
    stop(harness, &mut rights, running);
    listening.rest(&mut rights);
    harness.end_frame();
    let running = run(harness, &mut rights);
    let listening = listen(harness, &mut rights);
    assert_eq!(
        receive_fact(harness),
        Signal::Quiet,
        "nothing of the last run lies there"
    );
    harness.land(&data_mpdu(40));
    let mut round = Round::open(harness.port(), NOW);
    let unit = round.staged().expect("the ring held a unit");
    assert_eq!(
        round.unit(&unit).bytes,
        data_mpdu(40),
        "the first unit is this run's"
    );
    round.release(unit);
    assert!(round.staged().is_none());
    let _ = round.close();
    assert_eq!(places_free(harness), <H::Port as ReceivePort<'id>>::STAGING);
    stop(harness, &mut rights, running);
    listening.rest(&mut rights);
    let _released = retire_whole(harness, rights);
}

/// What the port says of its receive side to its task, which was asked nothing before.
fn waits_for_receives<'id, H, L: Layout>(harness: &mut H) -> Signal
where
    H: Harness<'id, L>,
{
    let task = Caller::new(harness);
    task.facts(harness).rx
}

/// What the port says of its receive side.
fn receive_fact<'id, H, L: Layout>(harness: &mut H) -> Signal
where
    H: Harness<'id, L>,
{
    harness.port().poll_facts(&mut cx(), NOW).rx
}

/// **The receive fact is a level**: it stands while a unit lies before the rounds and a place is
/// free for it, after a round that asked for another one too, and is quiet without a free place.
/// A lent unit that comes home and that nobody waits for raises nothing: the next round takes it.
pub fn the_receive_fact_stands_while_a_round_has_work<'id, H, const G: usize, const A: usize>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<G, A>>,
) where
    H: Harness<'id, StationLayout<G, A>>,
{
    let staging = <H::Port as ReceivePort<'id>>::STAGING;
    let running = run(harness, &mut rights);
    let listening = listen(harness, &mut rights);
    assert_eq!(receive_fact(harness), Signal::Quiet, "nothing waits");
    for _ in 0..=staging {
        harness.land(&data_mpdu(20));
    }
    for _ in 0..2 {
        assert_eq!(receive_fact(harness), Signal::Raised, "units wait");
    }
    // Every place is taken, by as many rounds as that needs.
    let mut taken = Vec::new();
    while taken.len() < staging {
        let mut round = Round::open(harness.port(), NOW);
        let before = taken.len();
        while let Some(unit) = round.staged() {
            taken.push(unit);
        }
        assert!(
            taken.len() > before,
            "a round takes one while a place is free"
        );
        let rest = round.close();
        let (asks, stands) = match taken.len() < staging {
            true => (Rest::Round, Signal::Raised),
            false => (Rest::Signal, Signal::Quiet),
        };
        assert_eq!(rest, asks);
        assert_eq!(
            receive_fact(harness),
            stands,
            "it stands while a place is free"
        );
    }
    let mut round = Round::open(harness.port(), NOW);
    assert!(round.staged().is_none(), "no place is free");
    for unit in taken {
        round.release(unit);
    }
    assert_eq!(round.close(), Rest::Round, "the places are free again");
    for _ in 0..2 {
        assert_eq!(
            receive_fact(harness),
            Signal::Raised,
            "what the round left stands behind it"
        );
    }
    let mut round = Round::open(harness.port(), NOW);
    let unit = round.staged().expect("the last unit");
    let lent = round.lend(lendable(unit));
    assert_eq!(round.close(), Rest::Signal, "nothing waits");
    assert_eq!(receive_fact(harness), Signal::Quiet, "it is the network's");
    drop(lent);
    assert_eq!(receive_fact(harness), Signal::Quiet, "nobody waits for it");
    let round = Round::open(harness.port(), NOW);
    assert_eq!(round.reclaimed(), 1, "the next round takes it");
    let _ = round.close();
    assert_eq!(receive_fact(harness), Signal::Quiet, "nothing waits");
    stop(harness, &mut rights, running);
    listening.rest(&mut rights);
}

/// **The transmit fact is a level**: quiet while a chain is on the air, it stands from the
/// chain's end until the settlement.
pub fn the_transmit_fact_stands_until_the_settlement<'id, H, const G: usize, const A: usize>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<G, A>>,
) where
    H: Harness<'id, StationLayout<G, A>>,
{
    use WmmAccessCategory as Ac;
    fn fact<'id, H, L: Layout>(harness: &mut H) -> Signal
    where
        H: Harness<'id, L>,
    {
        harness.port().poll_facts(&mut cx(), NOW).tx
    }
    let running = run(harness, &mut rights);
    open_gate(harness, &mut rights.gate, &running);
    assert_eq!(fact(harness), Signal::Quiet, "nothing is on the air");
    harness.hold_air();
    harness.send::<Station>(Ac::Voice);
    assert_eq!(fact(harness), Signal::Quiet, "the chain is on the air");
    harness.release_air();
    for _ in 0..2 {
        assert_eq!(fact(harness), Signal::Raised, "it ended and is not settled");
        // The air of the next chain says nothing of the one that ended.
        harness.hold_air();
    }
    assert_eq!(harness.settle(), Some((Ac::Voice, Acknowledged::Yes)));
    assert_eq!(fact(harness), Signal::Quiet, "nothing is left to settle");
    stop(harness, &mut rights, running);
    rights
        .gate
        .rest(rights.stopped.as_ref().expect("the radio is stopped"));
    let _released = retire_whole(harness, rights);
}

/// A unit of the ring's, which can be lent.
fn lendable<H>(unit: UnitHandle<'_, H>) -> Lendable<'_, H> {
    match unit {
        UnitHandle::Lendable(unit) => unit,
        UnitHandle::Last(_) => panic!("a unit can be lent"),
    }
}

/// How many places take a unit now: the ring is filled past them, one round after another
/// takes what it is handed, and every unit goes back.
fn places_free<'id, H, L: Layout>(harness: &mut H) -> usize
where
    H: Harness<'id, L>,
{
    let staging = <H::Port as ReceivePort<'id>>::STAGING;
    let mut taken = Vec::new();
    // A round takes one at least while a place is free.
    for _ in 0..=staging {
        harness.land(&data_mpdu(20));
        let mut round = Round::open(harness.port(), NOW);
        while let Some(unit) = round.staged() {
            taken.push(unit);
        }
        let _ = round.close();
    }
    let free = taken.len();
    let mut round = Round::open(harness.port(), NOW);
    for unit in taken {
        round.release(unit);
    }
    let _ = round.close();
    rounds_until_quiet(harness, staging.saturating_add(1));
    free
}

/// A frame of each kind that a round hands, of its own length and octets: a data frame, a
/// management frame and a BlockAckReq.
fn three_frames() -> [Vec<u8>; 3] {
    let filled = |control: [u8; 2], len: usize| {
        let mut bytes: Vec<u8> = (0..len)
            .map(|at| at.to_le_bytes()[0] ^ control[0])
            .collect();
        bytes[..2].copy_from_slice(&control);
        bytes[4..16].copy_from_slice(&QOS_DATA[4..16]);
        bytes
    };
    [
        // QoS Data from the DS, an Action frame and a BlockAckReq, to the station.
        filled([0x88, 0x02], 61),
        filled([0xd0, 0x00], 40),
        filled([0x84, 0x00], 20),
    ]
}

/// **What lands is handed as it landed**: a round hands the ring's units in the order they
/// came, each with its own octets, all of them and no more, and with the head that its Frame
/// Control says. A unit that is taken keeps its octets while the ring goes round behind it, and is
/// named by a place below the port's `STAGING`: whoever keeps units has a row for each.
pub fn what_lands_is_handed_as_it_landed<'id, H, const G: usize, const A: usize>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<G, A>>,
) where
    H: Harness<'id, StationLayout<G, A>>,
{
    let running = run(harness, &mut rights);
    let listening = listen(harness, &mut rights);
    let frames = three_frames();
    for frame in &frames {
        harness.land(frame);
    }
    let mut round = Round::open(harness.port(), NOW);
    let mut handed = Vec::new();
    let mut kept = None;
    while let Some(unit) = round.staged() {
        let view = round.unit(&unit);
        handed.push((view.bytes.to_vec(), Some(*view.head)));
        assert!(
            unit.place().get() < <H::Port as ReceivePort<'id>>::STAGING,
            "a place of the port's own"
        );
        match kept {
            None => kept = Some(unit),
            Some(_) => round.release(unit),
        }
    }
    let _ = round.close();
    let landed: Vec<_> = frames
        .iter()
        .map(|frame| (frame.clone(), RxHead::of(frame)))
        .collect();
    assert_eq!(
        handed, landed,
        "each unit's octets and head, in the ring's order"
    );
    let kept = kept.expect("the ring held a unit");
    for _ in 0..<H::Port as ReceivePort<'id>>::STAGING {
        harness.land(&frames[2]);
        rounds_until_quiet(harness, 1);
    }
    let round = Round::open(harness.port(), NOW);
    assert_eq!(
        round.unit(&kept).bytes,
        frames[0],
        "a unit that is taken keeps its octets"
    );
    let mut round = round;
    round.release(kept);
    let _ = round.close();
    stop(harness, &mut rights, running);
    listening.rest(&mut rights);
    let _released = retire_whole(harness, rights);
}

/// **6. A unit is in one of** the ring, a staging place (staged, taken or
/// lent), gone: a round hands what the ring held, a unit not taken goes
/// back, a lent one comes home when the network drops it.
pub fn a_unit_is_in_one_place<'id, H, const G: usize, const A: usize>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<G, A>>,
) where
    H: Harness<'id, StationLayout<G, A>>,
{
    let running = run(harness, &mut rights);
    let listening = listen(harness, &mut rights);
    harness.land(&data_mpdu(40));
    harness.land(&data_mpdu(40));
    let mut round = Round::open(harness.port(), NOW);
    let first = round.staged().expect("the ring held two units");
    // The second is not asked for.
    let unit = round.lend(lendable(first));
    let _ = round.close();
    assert!(
        harness.port().poll_units_home(&mut cx()).is_pending(),
        "a lent unit keeps the network's units out"
    );
    // The unit that was not taken went back: every place but the lent one takes another.
    let staging = <H::Port as ReceivePort<'id>>::STAGING;
    assert_eq!(
        places_free(harness),
        staging.saturating_sub(1),
        "the unit not taken left its place"
    );
    drop(unit);
    let round = Round::open(harness.port(), NOW);
    assert_eq!(round.reclaimed(), 1, "the lent unit came home");
    let _ = round.close();
    assert_eq!(places_free(harness), staging, "every place is free");
    assert!(harness.port().poll_units_home(&mut cx()).is_ready());
    stop(harness, &mut rights, running);
    listening.rest(&mut rights);
}

/// **A frame over several buffers is handed joined, whole and in its turn**: `long` octets behind a
/// frame's header lie over several, and `few` such units have a place at once. With each of those
/// places taken the next such unit stays in the ring with all that is behind it, whatever staging
/// places are free, and comes as one is given back.
pub fn a_frame_of_several_buffers_is_handed_joined<'id, H, const G: usize, const A: usize>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<G, A>>,
    long: usize,
    few: usize,
) where
    H: Harness<'id, StationLayout<G, A>>,
{
    let staging = <H::Port as ReceivePort<'id>>::STAGING;
    assert!(few < staging, "a staging place is free beside the joined");
    let running = run(harness, &mut rights);
    let listening = listen(harness, &mut rights);
    let tagged = |tag| tagged(long, tag);
    // What the rounds hand, each round's units one after the other and each given back.
    let handed = |harness: &mut H| {
        let mut rounds = Vec::new();
        loop {
            let mut round = Round::open(harness.port(), NOW);
            let mut units = Vec::new();
            while let Some(unit) = round.staged() {
                units.push(round.unit(&unit).bytes.to_vec());
                round.release(unit);
            }
            let rest = round.close();
            rounds.push(units);
            if rest == Rest::Signal {
                return rounds;
            }
        }
    };
    harness.land(&data_mpdu(20));
    harness.land_long(&tagged(1));
    harness.land(&data_mpdu(30));
    assert_eq!(
        handed(harness).concat(),
        [data_mpdu(20), tagged(1), data_mpdu(30)],
        "each as it landed, and the one over several buffers whole"
    );
    let longs = || (0_u8..).take(few.saturating_add(1)).map(tagged);
    longs().for_each(|frame| harness.land_long(&frame));
    harness.land(&data_mpdu(20));
    let rounds = handed(harness);
    assert_eq!(
        rounds.first().map(Vec::len),
        Some(few),
        "no place is left for another, and what is behind it waits"
    );
    let all: Vec<_> = longs().chain([data_mpdu(20)]).collect();
    assert_eq!(rounds.concat(), all, "each comes in its turn");
    stop(harness, &mut rights, running);
    listening.rest(&mut rights);
}

/// A data frame with `long` octets of body behind its header, each of which tells where it lies.
fn tagged(long: usize, tag: u8) -> Vec<u8> {
    let mut frame = data_mpdu(long);
    let body = frame.iter_mut().skip(QOS_DATA.len());
    for (octet, at) in body.zip(0_u8..=u8::MAX) {
        *octet = at ^ tag;
    }
    frame
}

/// The units that a round hands, taken.
fn taken<'id, H, L: Layout>(
    harness: &mut H,
) -> Vec<UnitHandle<'id, <H::Port as ReceivePort<'id>>::Held>>
where
    H: Harness<'id, L>,
{
    let mut round = Round::open(harness.port(), NOW);
    let units = core::iter::from_fn(|| round.staged()).collect();
    let _ = round.close();
    units
}

/// **All but one of the few places for joined units may be with the network**: as each of the `few` is
/// taken the first can be lent, and the last is said not to be; it stays its taker's, whole, over as many
/// rounds as its taker keeps it. A lent one comes home as any loan, whoever drops it, and frees its
/// place: the next is handed then, and can be lent. The controller is lent the last one too. One that is
/// out keeps the memory out past the radio's stop.
pub fn the_last_joined_unit_is_not_for_the_network<'id, H, const G: usize, const A: usize>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<G, A>>,
    long: usize,
    few: usize,
) where
    H: Harness<'id, StationLayout<G, A>>,
{
    let running = run(harness, &mut rights);
    let listening = listen(harness, &mut rights);
    let next = u8::try_from(few).expect("the places are few");
    (0..=next).for_each(|tag| harness.land_long(&tagged(long, tag)));
    let mut units = taken(harness);
    assert_eq!(units.len(), few, "each has a place");
    let last = units.pop().expect("there is one place at least");
    assert!(matches!(last, UnitHandle::Last(_)), "the last is not lent");
    let mut round = Round::open(harness.port(), NOW);
    let mut lent: Vec<_> = units
        .into_iter()
        .map(|unit| round.lend(lendable(unit)))
        .collect();
    let _ = round.close();
    let tags = (0_u8..).zip(&lent);
    tags.for_each(|(tag, unit)| assert_eq!(unit.as_ref(), tagged(long, tag)));
    assert!(taken(harness).is_empty(), "no place is left for the next");
    let round = Round::open(harness.port(), NOW);
    assert_eq!(
        round.unit(&last).bytes,
        tagged(long, next.saturating_sub(1)),
        "it is whole while its taker keeps it"
    );
    let _ = round.close();
    drop(lent.pop());
    let mut units = taken(harness);
    let unit = units.pop().expect("a loan that came home gave its place");
    assert!(units.is_empty());
    let mut round = Round::open(harness.port(), NOW);
    assert_eq!(round.unit(&unit).bytes, tagged(long, next));
    lent.push(round.lend(lendable(unit)));
    let up = round.lend_to_controller(last);
    assert_eq!(up.as_ref(), tagged(long, next.saturating_sub(1)));
    let _ = round.close();
    stop(harness, &mut rights, running);
    listening.rest(&mut rights);
    drop(lent);
    assert!(
        harness.port().poll_units_home(&mut cx()).is_pending(),
        "the controller's keeps the memory out"
    );
    drop(up);
    assert!(harness.port().poll_units_home(&mut cx()).is_ready());
    let running = run(harness, &mut rights);
    let listening = listen(harness, &mut rights);
    (0..next).for_each(|tag| harness.land_long(&tagged(long, tag)));
    let units = taken(harness);
    assert_eq!(units.len(), few, "every place is home behind the stop");
    let mut round = Round::open(harness.port(), NOW);
    units.into_iter().for_each(|unit| round.release(unit));
    let _ = round.close();
    stop(harness, &mut rights, running);
    listening.rest(&mut rights);
    let _released = retire_whole(harness, rights);
}

/// **A unit whose owner is dropped loses its place alone**: its buffer comes home by itself, so
/// that the memory is whole, and every other place goes on; its own stays taken until the radio's
/// stop, which frees it.
pub fn a_dropped_unit_keeps_its_place_until_the_stop<'id, H, const G: usize, const A: usize>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<G, A>>,
) where
    H: Harness<'id, StationLayout<G, A>>,
{
    let running = run(harness, &mut rights);
    let listening = listen(harness, &mut rights);
    let staging = <H::Port as ReceivePort<'id>>::STAGING;
    harness.land(&data_mpdu(40));
    let mut round = Round::open(harness.port(), NOW);
    let unit = lendable(round.staged().expect("the ring held a unit"));
    let _ = round.close();
    assert!(
        harness.port().poll_units_home(&mut cx()).is_pending(),
        "a unit that is taken keeps its buffer out"
    );
    drop(unit);
    assert_eq!(
        places_free(harness),
        staging.saturating_sub(1),
        "nobody learned whose place that was"
    );
    stop(harness, &mut rights, running);
    listening.rest(&mut rights);
    assert!(
        harness.port().poll_units_home(&mut cx()).is_ready(),
        "a buffer whose owner was dropped is home behind the stop"
    );
    let running = run(harness, &mut rights);
    let listening = listen(harness, &mut rights);
    assert_eq!(places_free(harness), staging, "the stop freed the place");
    stop(harness, &mut rights, running);
    listening.rest(&mut rights);
    let _released = retire_whole(harness, rights);
}

/// **A buffer being written keeps the memory out**: a transmit buffer lent in a run is
/// its writer's past the radio's stop, which waits for none; the memory is home once it
/// came back. A block keeps nothing out: it is its holder's, in the next installation too.
pub fn a_buffer_being_written_keeps_the_memory_out<'id, H, const G: usize, const A: usize>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<G, A>>,
) where
    H: Harness<'id, StationLayout<G, A>>,
{
    for (what, waits, why) in [
        (Lent::Room, true, "a buffer lent keeps the memory out"),
        (Lent::Block, false, "a block is its holder's"),
    ] {
        let running = run(harness, &mut rights);
        harness.lend(what);
        stop(harness, &mut rights, running);
        let home = harness.port().poll_units_home(&mut cx());
        assert_eq!(home.is_pending(), waits, "{why}");
        harness.written();
    }
    let _released = retire_whole(harness, rights);
}

/// A transmit buffer that a harness lends.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Lent {
    /// For a queue's next frame.
    Room,
    /// For no queue ([`TxPort::lend_block`](oer_protocols_ieee80211_contracts_lower_mac::TxPort::lend_block)).
    Block,
}

/// What the port says of the key the ring's one unit was verified under.
fn key_said<'id, H, L: Layout>(harness: &mut H) -> RxCryptoStatus
where
    H: Harness<'id, L>,
{
    let mut round = Round::open(harness.port(), NOW);
    let unit = round.staged().expect("the ring held a unit");
    let crypto = round.unit(&unit).meta.common().crypto;
    round.release(unit);
    let _ = round.close();
    match crypto {
        RxEvidence::HardwareObserved(status) | RxEvidence::ProtocolValidated(status) => status,
        RxEvidence::Unavailable => panic!("a protected unit without evidence of its key"),
    }
}

/// **What the port did not open it calls verified by no key**: a protected frame of a peer whose key
/// is not there, a management frame as data, while another's key is. An engine takes such a word for
/// the peer's own, and a forged Deauthentication would end its link.
pub fn a_sealed_frame_is_not_said_to_be_verified<'id, H, const G: usize, const A: usize>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<G, A>>,
) where
    H: Harness<'id, StationLayout<G, A>>,
{
    let running = run(harness, &mut rights);
    let mut data = listen(harness, &mut rights);
    let [pairwise] = data.pairwise;
    let mut key = KeyPlace::new(pairwise, None);
    let sealed = protected_mpdu(OWN, CcmpKeyId::PAIRWISE);
    let mut deauthentication = sealed.clone();
    deauthentication[..2].copy_from_slice(&[0xc0, 0x40]);
    let another = IndividualAddress::new(Eui48::new([2, 0, 0, 0, 0, 0x77]));
    for keyed in [false, true] {
        if keyed {
            let another = another.expect("one station's address");
            install_key(harness.port(), &mut key, another, 1);
        }
        for frame in [&sealed, &deauthentication] {
            harness.land_sealed(frame);
            let mut round = Round::open(harness.port(), NOW);
            let unit = round.staged().expect("the ring held a unit");
            let crypto = round.unit(&unit).meta.common().crypto;
            round.release(unit);
            let _ = round.close();
            assert_eq!(crypto, RxEvidence::Unavailable, "nobody opened it");
        }
    }
    remove_key(harness.port(), &mut key);
    data.pairwise = [home_slot(key)];
    stop(harness, &mut rights, running);
    data.rest(&mut rights);
}

/// **What the port has no key for is its header alone**: Data to an access point's own address that says it is sealed is handed
/// so where the rule asks for it (`ReceiveRule::Keyless`), without an octet, and by another rule never so; one to another address
/// not at all. Nobody can take it for a frame then.
pub fn a_frame_without_a_key_is_its_header_alone<
    'id,
    H,
    const P: usize,
    const G: usize,
    const A: usize,
>(
    harness: &mut H,
    mut rights: Rights<'id, StationAccessPointLayout<P, G, A>>,
    settings: TwoInterfaces<<H::Port as PortBase<'id>>::Caps>,
    asks: oer_protocols_ieee80211_contracts_lower_mac::AccessPointReceive<
        <H::Port as PortBase<'id>>::Caps,
    >,
) where
    H: Harness<'id, StationAccessPointLayout<P, G, A>>,
{
    const SEALED_TO_DS: [u8; 2] = [0x08, 0x41];
    let running = run(harness, &mut rights);
    let (station, access_point) = rights.data.take().expect("the rights are home");
    let mut rule = RulePlace::new(access_point.receive);
    let own = settings.access_point;
    set_rule(harness.port(), &mut rule, own, &settings.access_point_rule);
    let from = settings.client.get();
    let ours = frame_to(SEALED_TO_DS, [own.get(), from, own.get()]);
    let others = frame_to(SEALED_TO_DS, [settings.station.get(), from, own.get()]);
    let handed = |harness: &mut H, frame: &[u8]| {
        harness.land_sealed(frame);
        let mut round = Round::open(harness.port(), NOW);
        let handed = round.staged().map(|unit| {
            let given = round.unit(&unit);
            let told = (
                match given.head {
                    RxHead::Keyless(header) => Some(header.transmitter),
                    _ => None,
                },
                given.head.header().is_none(),
                given.bytes.len(),
            );
            round.release(unit);
            told
        });
        let _ = round.close();
        handed
    };
    let told = handed(harness, &ours).and_then(|(sender, ..)| sender);
    assert_eq!(told, None, "no rule asks for it");
    let RuleNow::Set(mut set) = rule.now() else {
        panic!("the rule is set");
    };
    set.change(harness.port(), &asks, SEALED);
    assert_eq!(
        handed(harness, &ours),
        Some((Some(from), true, 0)),
        "its sender alone is told"
    );
    assert_eq!(handed(harness, &others), None, "it is not ours");
    end_rule(harness.port(), &mut rule);
    stop(harness, &mut rights, running);
    let access_point = InterfaceRights {
        receive: rule.into_off().expect("the rule is off"),
        ..access_point
    };
    rights.data = Some((station, access_point));
    let _released = retire_whole(harness, rights);
}

/// **A unit says whether its key is still there**: a frame that began before its
/// key was replaced and lands after it, and one that lay in the ring meanwhile, are
/// told as verified under an earlier key; one that began after the write under the
/// present one, whatever is written of another key. After a removal alone a frame of
/// the key is an earlier key's too. The same of a group key put in under the ID it had.
pub fn a_unit_says_whether_its_key_is_still_there<'id, H, const G: usize, const A: usize>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<G, A>>,
) where
    H: Harness<'id, StationLayout<G, A>>,
{
    use RxCryptoStatus::{
        DecryptedAndIntegrityVerified as Present, VerifiedUnderAnEarlierKey as Earlier,
    };
    let running = run(harness, &mut rights);
    let mut data = listen(harness, &mut rights);
    let [pairwise] = data.pairwise;
    let mut key = KeyPlace::new(pairwise, None);
    let mut groups = Vec::from(data.groups);
    let mut group = GroupPlace::new(groups.remove(0));
    let peer = IndividualAddress::new(PEER).expect("one station's address");
    let own = protected_mpdu(OWN, CcmpKeyId::PAIRWISE);
    let group_key = CcmpKeyId::new(1).expect("a group key's Key ID");
    let to_all = protected_mpdu(Eui48::BROADCAST, group_key);

    install_key(harness.port(), &mut key, peer, 1);
    harness.begin_frame(&own);
    harness.end_frame();
    assert_eq!(key_said(harness), Present);
    // It runs as the key is replaced.
    harness.begin_frame(&own);
    remove_key(harness.port(), &mut key);
    install_key(harness.port(), &mut key, peer, 2);
    harness.end_frame();
    assert_eq!(key_said(harness), Earlier, "it began before the write");
    // It lies in the ring as the key is replaced.
    harness.begin_frame(&own);
    harness.end_frame();
    remove_key(harness.port(), &mut key);
    install_key(harness.port(), &mut key, peer, 3);
    assert_eq!(key_said(harness), Earlier, "it landed before the write");
    harness.begin_frame(&own);
    // Another key's write is nothing to it.
    install_group(harness.port(), &mut group, 1);
    harness.end_frame();
    assert_eq!(key_said(harness), Present, "it began after the write");

    harness.begin_frame(&to_all);
    remove_group(harness.port(), &mut group);
    install_group(harness.port(), &mut group, 2);
    harness.end_frame();
    assert_eq!(key_said(harness), Earlier, "one key ID, two keys");
    harness.begin_frame(&to_all);
    harness.end_frame();
    assert_eq!(key_said(harness), Present);

    // A removal alone.
    harness.begin_frame(&to_all);
    remove_group(harness.port(), &mut group);
    harness.end_frame();
    assert_eq!(key_said(harness), Earlier, "no key is there");
    harness.begin_frame(&own);
    remove_key(harness.port(), &mut key);
    harness.end_frame();
    assert_eq!(key_said(harness), Earlier, "no key is there");

    data.pairwise = [home_slot(key)];
    groups.insert(
        0,
        group.into_slot().expect("the group key's place is empty"),
    );
    data.groups = home(groups, "every group slot is back");
    stop(harness, &mut rights, running);
    data.rest(&mut rights);
}

/// **A loan that comes home is told where a place is waited for**: with no staging place free it
/// raises the receive fact until a round took it.
pub fn a_loan_that_frees_the_only_place_is_told<'id, H, const G: usize, const A: usize>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<G, A>>,
) where
    H: Harness<'id, StationLayout<G, A>>,
{
    let staging = <H::Port as ReceivePort<'id>>::STAGING;
    let running = run(harness, &mut rights);
    let listening = listen(harness, &mut rights);
    let mut lent = Vec::new();
    while lent.len() < staging {
        harness.land(&data_mpdu(20));
        let mut round = Round::open(harness.port(), NOW);
        let unit = round.staged().expect("a place is free");
        lent.push(round.lend(lendable(unit)));
        let _ = round.close();
    }
    assert_eq!(
        waits_for_receives(harness),
        Signal::Quiet,
        "all are the network's"
    );
    drop(lent.pop());
    assert!(harness.asked() == Asked::ToRun, "who waits is asked to run");
    for _ in 0..2 {
        assert_eq!(
            receive_fact(harness),
            Signal::Raised,
            "a place is free by it"
        );
    }
    let round = Round::open(harness.port(), NOW);
    assert_eq!(round.reclaimed(), 1);
    let _ = round.close();
    assert_eq!(receive_fact(harness), Signal::Quiet, "a round took it");
    drop(lent);
    stop(harness, &mut rights, running);
    listening.rest(&mut rights);
}

/// **A loan that nobody waits for asks nobody to run**, while a place is free and nothing lies before the
/// rounds: the next round takes it.
pub fn a_loan_that_nobody_waits_for_asks_nobody<'id, H, const G: usize, const A: usize>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<G, A>>,
) where
    H: Harness<'id, StationLayout<G, A>>,
{
    let running = run(harness, &mut rights);
    let listening = listen(harness, &mut rights);
    harness.land(&data_mpdu(20));
    let mut round = Round::open(harness.port(), NOW);
    let unit = round.staged().expect("a place is free");
    let lent = round.lend(lendable(unit));
    let _ = round.close();
    assert_eq!(waits_for_receives(harness), Signal::Quiet, "nothing waits");
    drop(lent);
    assert!(harness.asked() == Asked::Nothing, "nobody waits for it");
    stop(harness, &mut rights, running);
    listening.rest(&mut rights);
}

/// **A ring that stands goes on as a loan comes home**: with every place lent and `units` landed
/// behind them, each loan that comes home has a round, which is handed the next unit.
pub fn a_ring_that_stands_goes_on_as_a_loan_comes_home<'id, H, const G: usize, const A: usize>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<G, A>>,
    units: usize,
) where
    H: Harness<'id, StationLayout<G, A>>,
{
    let staging = <H::Port as ReceivePort<'id>>::STAGING;
    let running = run(harness, &mut rights);
    let listening = listen(harness, &mut rights);
    let mut lent = Vec::new();
    while lent.len() < staging {
        harness.land(&data_mpdu(20));
        let mut round = Round::open(harness.port(), NOW);
        let unit = round.staged().expect("a place is free");
        lent.push(round.lend(lendable(unit)));
        let _ = round.close();
    }
    for _ in 0..units {
        harness.land(&data_mpdu(20));
    }
    for _ in 0..units {
        assert_eq!(
            waits_for_receives(harness),
            Signal::Quiet,
            "no place is free"
        );
        drop(lent.remove(0));
        assert!(harness.asked() == Asked::ToRun, "who waits is asked to run");
        assert_eq!(receive_fact(harness), Signal::Raised, "one came home");
        let mut round = Round::open(harness.port(), NOW);
        let unit = round.staged().expect("the next of the ring");
        lent.push(round.lend(lendable(unit)));
        let _ = round.close();
    }
    drop(lent);
    stop(harness, &mut rights, running);
    listening.rest(&mut rights);
}

/// **A ring that stands for a joined unit goes on as a joined loan comes home**: with each of the `few`
/// places for such units out, the next one asks for no round, whatever staging places are free, until one
/// of them is home, and then it has one.
pub fn a_ring_that_stands_for_a_joined_unit_goes_on_as_a_loan_comes_home<
    'id,
    H,
    const G: usize,
    const A: usize,
>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<G, A>>,
    long: usize,
    few: usize,
) where
    H: Harness<'id, StationLayout<G, A>>,
{
    let running = run(harness, &mut rights);
    let listening = listen(harness, &mut rights);
    let next = u8::try_from(few).expect("the places are few");
    (0..=next).for_each(|tag| harness.land_long(&tagged(long, tag)));
    let mut units = taken(harness);
    let last = units.pop().expect("there is one place at least");
    let mut round = Round::open(harness.port(), NOW);
    let mut lent: Vec<_> = units
        .into_iter()
        .map(|unit| round.lend(lendable(unit)))
        .collect();
    let _ = round.close();
    let stands = |harness: &mut H| {
        let mut round = Round::open(harness.port(), NOW);
        assert_eq!(round.stands(), Signal::Quiet, "no service of this round");
        while let Some(unit) = round.staged() {
            round.release(unit);
        }
        let stands = round.stands();
        let _ = round.close();
        stands
    };
    assert_eq!(stands(harness), Signal::Raised, "a round says so");
    assert_eq!(
        waits_for_receives(harness),
        Signal::Quiet,
        "no place is free for it"
    );
    drop(lent.pop());
    assert!(harness.asked() == Asked::ToRun, "who waits is asked to run");
    assert_eq!(receive_fact(harness), Signal::Raised, "one came home");
    let units = taken(harness);
    assert_eq!(units.len(), 1, "the next of the ring");
    assert_eq!(stands(harness), Signal::Quiet, "nothing stands there");
    let mut round = Round::open(harness.port(), NOW);
    units.into_iter().for_each(|unit| round.release(unit));
    round.release(last);
    let _ = round.close();
    drop(lent);
    stop(harness, &mut rights, running);
    listening.rest(&mut rights);
}

/// **A stop waits for every loan, and each that comes home is told**: of a radio that does not run
/// the receive fact is the one word of it.
pub fn a_loan_that_a_stop_waits_for_is_told<'id, H, const G: usize, const A: usize>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<G, A>>,
) where
    H: Harness<'id, StationLayout<G, A>>,
{
    let running = run(harness, &mut rights);
    let listening = listen(harness, &mut rights);
    let mut lent = Vec::new();
    for _ in 0..3 {
        harness.land(&data_mpdu(20));
        let mut round = Round::open(harness.port(), NOW);
        let unit = round.staged().expect("a place is free");
        lent.push(round.lend(lendable(unit)));
        let _ = round.close();
    }
    stop(harness, &mut rights, running);
    let task = Caller::new(harness);
    assert!(harness.port().poll_units_home(&mut task.cx()).is_pending());
    // Who asks for the memory alone waits by that.
    drop(lent.pop());
    assert!(
        harness.asked() == Asked::ToRun,
        "who asked for the memory is asked to run"
    );
    assert!(harness.port().poll_units_home(&mut task.cx()).is_pending());
    while let Some(one) = lent.pop() {
        assert_eq!(waits_for_receives(harness), Signal::Quiet, "nothing came");
        drop(one);
        assert!(harness.asked() == Asked::ToRun, "who waits is asked to run");
        assert_eq!(receive_fact(harness), Signal::Raised, "one came home");
        assert_eq!(
            harness.port().poll_units_home(&mut task.cx()).is_ready(),
            lent.is_empty(),
            "the memory is home with the last"
        );
    }
    listening.rest(&mut rights);
}

/// **What lands without a free place is not forgotten**: the receive fact is quiet as it lands,
/// however often it is asked, and stands as a round that took nothing gave the places back.
pub fn a_unit_that_found_no_free_place_is_told_behind_the_round<
    'id,
    H,
    const G: usize,
    const A: usize,
>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<G, A>>,
) where
    H: Harness<'id, StationLayout<G, A>>,
{
    let staging = <H::Port as ReceivePort<'id>>::STAGING;
    let running = run(harness, &mut rights);
    let listening = listen(harness, &mut rights);
    let mut taken = Vec::new();
    while taken.len() < staging {
        harness.land(&data_mpdu(20));
        let mut round = Round::open(harness.port(), NOW);
        taken.push(round.staged().expect("a place is free"));
        let _ = round.close();
    }
    harness.land(&data_mpdu(20));
    for _ in 0..2 {
        assert_eq!(receive_fact(harness), Signal::Quiet, "no place is free");
    }
    let mut round = Round::open(harness.port(), NOW);
    for unit in taken {
        round.release(unit);
    }
    assert_eq!(
        round.close(),
        Rest::Round,
        "a unit waits, and the places are free"
    );
    assert_eq!(receive_fact(harness), Signal::Raised, "it waits still");
    let mut round = Round::open(harness.port(), NOW);
    let unit = round.staged().expect("the unit that waited");
    round.release(unit);
    let _ = round.close();
    assert_eq!(receive_fact(harness), Signal::Quiet, "nothing waits");
    stop(harness, &mut rights, running);
    listening.rest(&mut rights);
}

/// **8. A round's port calls are bounded**: with a full ring, a round
/// hands as many units as one service staged, and services the ring once.
pub fn a_round_services_the_ring_once<'id, H, const G: usize, const A: usize>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<G, A>>,
    places: usize,
    services: impl Fn(&H) -> u32,
) where
    H: Harness<'id, StationLayout<G, A>>,
{
    let running = run(harness, &mut rights);
    let listening = listen(harness, &mut rights);
    for _ in 0..places.saturating_add(2) {
        harness.land(&data_mpdu(20));
    }
    let before = services(harness);
    let mut round = Round::open(harness.port(), NOW);
    let mut handed = 0_usize;
    while let Some(unit) = round.staged() {
        round.release(unit);
        handed = handed.saturating_add(1);
    }
    let _ = round.close();
    assert_eq!(handed, places, "a round hands what one service staged");
    assert_eq!(
        services(harness).wrapping_sub(before),
        1,
        "a round services the ring once"
    );
    stop(harness, &mut rights, running);
    listening.rest(&mut rights);
}

/// **6. A frame that is no frame goes back at its staging**: a unit that
/// is neither a data, a management nor a control frame is counted and
/// returned to the ring; the round hands the others.
pub fn an_unclassifiable_frame_goes_back_at_its_staging<'id, H, const G: usize, const A: usize>(
    harness: &mut H,
    mut rights: Rights<'id, StationLayout<G, A>>,
    dropped: impl Fn(&H) -> u32,
) where
    H: Harness<'id, StationLayout<G, A>>,
{
    let running = run(harness, &mut rights);
    let listening = listen(harness, &mut rights);
    // Protocol version 3: no frame of this standard.
    harness.land(&[0xff; 24]);
    harness.land(&data_mpdu(20));
    let before = dropped(harness);
    let mut round = Round::open(harness.port(), NOW);
    let mut handed = 0_usize;
    while let Some(unit) = round.staged() {
        round.release(unit);
        handed = handed.saturating_add(1);
    }
    let _ = round.close();
    assert_eq!(handed, 1, "the data frame is handed");
    assert_eq!(
        dropped(harness).wrapping_sub(before),
        1,
        "the other is counted"
    );
    assert_eq!(
        places_free(harness),
        <H::Port as ReceivePort<'id>>::STAGING,
        "it keeps no place"
    );
    stop(harness, &mut rights, running);
    listening.rest(&mut rights);
}
