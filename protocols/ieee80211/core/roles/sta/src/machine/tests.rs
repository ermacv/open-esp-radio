//! The station's slice beside the real arbiter, on a host port the test
//! plays as the thin service would: scan, join of an open network,
//! connected, disconnect; alone and beside an access point.

use super::*;
use crate::join::test_support::{BSSID, LOCAL, answer_authentication, association_response};
use core::mem::MaybeUninit;
use oer_portable_crypto_contracts_engine::block::Aes128Engine as _;
use oer_portable_crypto_contracts_engine::engines::Pair;
use oer_portable_time_values::NonZeroDuration;
use oer_protocols_ieee80211_contracts_lower_mac::PhyFormat;
use oer_protocols_ieee80211_contracts_lower_mac::ReceiveRule;
use oer_protocols_ieee80211_contracts_lower_mac::Width;
use oer_protocols_ieee80211_contracts_lower_mac::{ArbiterPool, BssChannel};
use oer_protocols_ieee80211_contracts_lower_mac::{
    Channel, ChannelWidth, LowerMacCapabilities, RateSupport, RxMeta,
};
use oer_protocols_ieee80211_core_arbiter::{
    AccessPointCommand, AccessPointFact, Arbiter, ArbiterAction, ArbiterPolicy,
    CheckedArbiterPolicy, MoveDone, MoveOrder,
};
use oer_protocols_ieee80211_core_datapath::engine::GivenFrame;
use oer_protocols_ieee80211_core_datapath::engine::{
    Carrying, Done, EmptyRooms, FrameKeys, LetGo, STATION_COMMANDS, StationTickets, Then, TicketOf,
    kind,
};
use oer_protocols_ieee80211_core_security_rsn::frames::RsnTxFrame;
use oer_protocols_ieee80211_core_upper_mac::block_ack::{
    Agreed, AgreementAsk, Idleness, TxBlockAckPolicyValues, TxBlockAckRetry,
};
use oer_protocols_ieee80211_testing_model::engines::{HashRuns, Unstopped, software};
use oer_protocols_ieee80211_wire::channel::Band;
use oer_protocols_ieee80211_wire::eapol::{Nonce, ReplayCounter};
use oer_protocols_ieee80211_wire::extensions::wmm::{WmmParameterSet, parse_wmm_parameter_element};
use oer_protocols_ieee80211_wire::frame::FrameProtection;
use oer_protocols_ieee80211_wire::phy::{HeMcs, HtMcs, LegacyRate, PhyRate};
use oer_protocols_ieee80211_wire::qos::Priorities;
use oer_protocols_ieee80211_wire::qos::WmmAccessCategory;
use oer_protocols_ieee80211_wire::scan::ScanRecord;
use oer_protocols_ieee80211_wire::tsf::{BeaconInterval, TimeUnits};
use oer_protocols_radio_contracts_installation::{Mint, branded};
use std::boxed::Box;
use std::vec::Vec;

/// The arbiter's pools, and an empty pool at the configuration's path.
type TestPools = (ArbiterPool, ());
type TestArbiterPath<'id> = oer_protocols_radio_contracts_installation::Child<
    oer_protocols_radio_contracts_installation::Root<
        oer_protocols_radio_contracts_installation::LocalId<'id>,
    >,
    0,
>;
type TestConfigurationPath<'id> = oer_protocols_radio_contracts_installation::Child<
    oer_protocols_radio_contracts_installation::Root<
        oer_protocols_radio_contracts_installation::LocalId<'id>,
    >,
    1,
>;

fn installed<R>(body: impl for<'id> FnOnce(Mint<'id, TestPools>) -> R) -> R {
    let future = core::pin::pin!(branded::<TestPools, _>(async |mint, _grant| (
        ((), ()),
        body(mint)
    )));
    let mut cx = core::task::Context::from_waker(core::task::Waker::noop());
    match core::future::Future::poll(future, &mut cx) {
        core::task::Poll::Ready(value) => value,
        core::task::Poll::Pending => panic!("this fixture performs no async operation"),
    }
}

/// A 2.4 GHz backend.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Caps;

impl Ieee80211Capabilities for Caps {
    const CAPS: LowerMacCapabilities = LowerMacCapabilities {
        bands: Band::Ghz2_4.set().union(Band::Ghz5.set()),
        formats: oer_protocols_ieee80211_contracts_lower_mac::FormatWidths {
            non_ht: Width::Mhz20.set(),
            ht: Width::Mhz20.set().union(Width::Mhz40.set()),
            he: Width::Mhz20.set(),
        },
        rates: RateSupport {
            dsss_cck: oer_protocols_ieee80211_contracts_lower_mac::Support::Supported,
            ofdm: oer_protocols_ieee80211_contracts_lower_mac::Support::Supported,
            ht_max_mcs: HtMcs::new(7),
            ht_short_guard: Width::Mhz20.set().union(Width::Mhz40.set()),
            he_max_mcs: HeMcs::new(9),

            he_dcm: oer_protocols_ieee80211_contracts_lower_mac::Support::Unsupported,
            he_ldpc: oer_protocols_ieee80211_contracts_lower_mac::Support::Unsupported,
            spatial_streams: oer_protocols_ieee80211_wire::phy::SpatialStreams::ONE,
        },
        ampdu: oer_protocols_ieee80211_contracts_lower_mac::AmpduCapabilities::NONE,
        max_mpdu_length: oer_protocols_ieee80211_contracts_lower_mac::MpduOctets::constant::<2304>(
        ),
        station_receive_filters: ReceiveRule::BSS_MEMBER
            .union(ReceiveRule::OtherBssManagement.set()),
        access_point_receive_filters: ReceiveRule::BSS_MEMBER,
        rx_block_ack_max_tid: oer_protocols_ieee80211_wire::qos::Tid::constant::<7>(),
        rx_block_ack_max_window: Some(
            oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::constant::<64>(),
        ),
        rx_amsdu_in_ampdu: true,
        edca_max_aifsn: oer_portable_values_bounded::bits::U8::constant::<15>(),
        edca_max_cw_exponent: oer_portable_values_bounded::bits::U8::constant::<10>(),
        edca_max_txop_limit: oer_protocols_ieee80211_wire::extensions::wmm::TxopLimit::new(
            u16::MAX,
        ),
    };
}

/// The numbers of the world's pairwise key, as its engine keeps them: they
/// number the station's protected frames as a port's do.
type EngineKey = oer_protocols_ieee80211_core_upper_mac::ccmp::CcmpTxPacketNumber;

/// The numbers the station's installation makes.
fn engine_key() -> EngineKey {
    EngineKey::of_new_key()
}

/// The block that the world's port lends: as long as the test says.
#[derive(Debug)]
struct Block(Vec<u8>);

/// The octets of a block.
const BLOCK: usize = STA_FRAME_CAPACITY;

impl FrameRoom for Block {
    fn front(&self) -> oer_protocols_ieee80211_contracts_lower_mac::BeforePayload {
        oer_portable_values_bounded::Length::ZERO
    }

    fn octets(&mut self) -> &mut [u8] {
        &mut self.0
    }
}

/// The tickets of a lane that is the world's.
fn tickets() -> StationTickets<()> {
    StationTickets::of([(); STATION_COMMANDS])
}

/// An empty place for good, as a static of a composition.
fn leaked<T>() -> &'static mut MaybeUninit<T> {
    std::boxed::Box::leak(std::boxed::Box::new(MaybeUninit::uninit()))
}

/// What the world gives a station for its commands.
fn permits<'id>() -> StationPermits<Types<'id>, Caps> {
    StationPermits {
        tickets: tickets(),
        block: Block(std::vec![0; BLOCK]),
        link: leaked(),
        pairwise: leaked(),
        group: leaked(),
        curve: MayAsk,
    }
}

/// The metadata of a port that measures every frame's signal.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Measured(RxMeta);

impl oer_protocols_ieee80211_contracts_lower_mac::RxMetadata for Measured {
    fn common(&self) -> &RxMeta {
        &self.0
    }
}

impl oer_protocols_ieee80211_contracts_lower_mac::SignalMetadata for Measured {
    fn link_metric(&self) -> oer_protocols_ieee80211_contracts_lower_mac::LinkMetric {
        METRIC
    }
}

/// The signal of every frame over the noise floor.
const METRIC: oer_protocols_ieee80211_contracts_lower_mac::LinkMetric =
    oer_protocols_ieee80211_contracts_lower_mac::LinkMetric::new(
        oer_portable_values_power::Dbm::new(-40),
        oer_portable_values_power::Dbm::new(-95),
    );

/// The test's types: its arbiter's and command credits' paths.
struct Types<'id>(core::marker::PhantomData<fn(&'id ()) -> &'id ()>);

impl<'id> StaTypes for Types<'id> {
    type ArbiterPath = TestArbiterPath<'id>;
    type ConfigurationPath = TestConfigurationPath<'id>;
    type Ticket = ();
    type Block = Block;
    type RxMeta = Measured;
    type Curve = MayAsk;
}

/// The right to ask the curve engine.
struct MayAsk;

const SNONCE: oer_protocols_ieee80211_wire::eapol::Nonce =
    oer_protocols_ieee80211_wire::eapol::Nonce::new([
        3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 0x50, 0x6f,
        0x9a, 0, 0, 0x29,
    ]);

/// The source of the station's nonces.
struct Draws {
    draws: usize,
    gives: Gives,
}

/// What a source gives.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Gives {
    /// [`SNONCE`]'s octets.
    Octets,
    Zeros,
    Nothing,
}

impl RandomSource for Draws {
    fn fill(&mut self, octets: &mut [u8]) -> Result<(), RandomRefused> {
        self.draws += 1;
        match self.gives {
            Gives::Octets => octets.fill(SNONCE.octets()[0]),
            Gives::Zeros => octets.fill(0),
            Gives::Nothing => return Err(RandomRefused),
        }
        Ok(())
    }
}

const SSID: &[u8] = b"open-net";

static CAPABILITIES: AssociationCapabilities = AssociationCapabilities {
    ht: oer_protocols_ieee80211_wire::ht::HtLocalCapabilities::new(
        oer_protocols_ieee80211_wire::ht::HtCapabilityInfo::from_bytes([0; 2]),
        oer_protocols_ieee80211_wire::ht::HtAmpduParameters::from_bytes([0]),
    ),
    he: [0; 24],
    wmm: [0; 9],
};

/// The software block an image composes as an engine, counting its key
/// loads (one per key-data unwrap); with `refuse`, it refuses the key as a
/// failed accelerator does.
struct CountingBlocks {
    loads: usize,
    refuse: bool,
}
/// [`CountingBlocks`] with its key: the software block, which may
/// stop only because its engine may.
struct CountingKeyed(oer_portable_crypto_contracts_engine::Aes128Key);
impl oer_portable_crypto_contracts_engine::block::BlockEngine for CountingKeyed {
    type Stop = oer_portable_crypto_contracts_engine::block::EngineStopped;
    fn encrypt(
        &mut self,
        block: &mut oer_portable_crypto_contracts_engine::block::Block,
    ) -> Result<(), Self::Stop> {
        let Ok(Ok(())) = oer_portable_crypto_software_aes::SoftwareAes128
            .with_key(&self.0, |keyed| keyed.encrypt(block));
        Ok(())
    }
    fn decrypt(
        &mut self,
        block: &mut oer_portable_crypto_contracts_engine::block::Block,
    ) -> Result<(), Self::Stop> {
        let Ok(Ok(())) = oer_portable_crypto_software_aes::SoftwareAes128
            .with_key(&self.0, |keyed| keyed.decrypt(block));
        Ok(())
    }
}
impl oer_portable_crypto_contracts_engine::block::Aes128Engine for CountingBlocks {
    type Stop = oer_portable_crypto_contracts_engine::block::EngineStopped;
    type Keyed<'a>
        = CountingKeyed
    where
        Self: 'a;
    fn with_key<'a, T>(
        &'a mut self,
        key: &oer_portable_crypto_contracts_engine::Aes128Key,
        body: impl FnOnce(&mut Self::Keyed<'a>) -> T,
    ) -> Result<T, Self::Stop> {
        self.loads += 1;
        if self.refuse {
            return Err(oer_portable_crypto_contracts_engine::block::EngineStopped);
        }
        Ok(body(&mut CountingKeyed(
            oer_portable_crypto_contracts_engine::Aes128Key::copy_from(key.as_bytes()),
        )))
    }
}

/// The channels of the world's instance: it has an access point beside the station.
type Ours = BssChannel<Caps>;

fn channel(number: u8) -> Ours {
    active(Channel::ghz2_4(number, ChannelWidth::Mhz20).unwrap())
}

/// `channel` of an instance with an access point.
fn active<K: Ieee80211Capabilities>(channel: Channel) -> BssChannel<K> {
    oer_protocols_ieee80211_testing_model::channels::bss_channel(
        &oer_protocols_radio_regulatory::TEST_DOMAIN,
        channel,
    )
    .unwrap()
}

fn at(millis: u32) -> Instant {
    Instant::from_micros(u64::from(millis) * 1000)
}

/// The open network's Association Response: the join helper's, without
/// the Privacy capability.
fn open_association_response() -> [u8; 30] {
    let mut frame = association_response(0);
    frame[24..26].copy_from_slice(&0x0421_u16.to_le_bytes());
    frame
}

/// A beacon of the open network on channel 6.
fn beacon() -> [u8; 55] {
    beacon_on(6)
}

/// A beacon of the open network on the channel `number`.
fn beacon_on(number: u8) -> [u8; 55] {
    let mut frame = [0_u8; 55];
    frame[0..2].copy_from_slice(&0x0080_u16.to_le_bytes());
    frame[4..10].copy_from_slice(&[0xff; 6]);
    frame[10..16].copy_from_slice(&BSSID);
    frame[16..22].copy_from_slice(&BSSID);
    frame[32..34].copy_from_slice(&100_u16.to_le_bytes());
    frame[34..36].copy_from_slice(&0x0001_u16.to_le_bytes());
    frame[36] = 0;
    frame[37] = SSID.len() as u8;
    frame[38..46].copy_from_slice(SSID);
    frame[46] = 1;
    frame[47] = 4;
    frame[48..52].copy_from_slice(&[0x82, 0x84, 0x8b, 0x96]);
    frame[52] = 3;
    frame[53] = 1;
    frame[54] = number;
    frame
}

/// What the port reports of a received frame: its signal and the noise
/// floor.
fn meta() -> RxMeta {
    let mut meta = RxMeta::unavailable(Channel::ghz2_4(6, ChannelWidth::Mhz20).unwrap());
    meta.rssi_dbm = RxEvidence::HardwareObserved(oer_portable_values_power::Dbm::new(-40));
    meta.noise_floor_dbm = RxEvidence::HardwareObserved(oer_portable_values_power::Dbm::new(-95));
    meta
}

fn verified_meta() -> RxMeta {
    let mut meta = meta();
    meta.crypto = RxEvidence::HardwareObserved(
        oer_protocols_ieee80211_contracts_lower_mac::RxCryptoStatus::DecryptedAndIntegrityVerified,
    );
    meta
}

fn protected_received(mut frame: Vec<u8>, pn: u64) -> Vec<u8> {
    use oer_protocols_ieee80211_wire::ccmp::{CcmpHeader, CcmpKeyId, CcmpPacketNumber};
    frame[1] |= 0x40;
    let header = CcmpHeader::new(
        CcmpPacketNumber::new(pn).unwrap(),
        CcmpKeyId::new(0).unwrap(),
    );
    frame.splice(24..24, header.encode());
    frame
}

/// No time is set aside for what is on the air: this port's ends at once.
const POLICY: ArbiterPolicy = ArbiterPolicy {
    absence: Duration::from_millis(20),
    quiet: Duration::ZERO,
    retune: Duration::from_millis(2),
    lead: Duration::ZERO,
    ..ArbiterPolicy::DEFAULT
};

/// The radio that the arbiter orders to move.
struct TestPort<C> {
    on: C,
    moves: PortMoves<C>,
}

enum PortMoves<C> {
    Rests,
    Ordered(MoveOrder<C>),
    Away(Instant),
    Asleep(Instant),
}

/// What the world saw the station and the arbiter do.
#[derive(Debug, Eq, PartialEq)]
enum Seen {
    Retune(u8),
    /// The radio sleeps, its way back to begin at this microsecond; and it hears again.
    Sleeps(u64),
    Wakes,
    /// The engine was told to rest, and that this is over.
    Rests,
    RestOver,
    Configure(&'static str),
    Transmit {
        subtype: u16,
        on: u8,
    },
    Notify(StaNotice),
    /// Our access point was told to go to the channel, to start on it, or to stop.
    Switch(u8, ChannelSwitchMode),
    Start(u8),
    Stop,
    InstallPairwise([u8; 16]),
    InstallGroup(u8),
    RaiseGroup(u8, u64),
    RemoveKey,
    Edca(WmmParameterSet),
    He(oer_protocols_ieee80211_contracts_lower_mac::StationHe),
    /// The port is told what the network lets the station send at.
    Power(oer_protocols_ieee80211_wire::network_power::NetworkPower),
    /// The engine is told of the network's next silence, from when until when.
    Quiet(Option<(u64, u64)>),
}

/// A group key the port holds, received above `received`.
#[derive(Debug, Eq, PartialEq)]
struct GroupHeld {
    key_id: u8,
    material: [u8; 16],
    received: u64,
}

/// Counts the station's RSN input drops, each test's own.
#[derive(Default)]
struct Losses {
    scan: Option<crate::events::ScanOutcome>,
    /// Each change of the connect's step.
    steps: Vec<(ConnectStep, Option<u8>)>,
    heard: Option<(Instant, crate::events::ScanHeard)>,
    /// The scan probes built.
    built: u32,
    /// Each scan probe's end.
    probes: Vec<FrameEnd>,
    /// Why each beacon of the link was refused.
    refused: Vec<BeaconRefusal>,
    /// Each beacon that a sleeping station missed.
    missed: Vec<MissedBeacon>,
}

impl EventSink<StaEvent> for Losses {
    fn event(&mut self, event: StaEvent) {
        match event {
            StaEvent::ScanBssObserved(outcome) => self.scan = Some(outcome),
            StaEvent::ConnectStep { step, channel, .. } => {
                let channel = channel.map(Channel::number);
                if self.steps.last() != Some(&(step, channel)) {
                    self.steps.push((step, channel));
                }
            }
            StaEvent::ScanHeard { at, heard } => self.heard = Some((at, heard)),
            StaEvent::ScanProbeBuilt { .. } => self.built += 1,
            StaEvent::ScanProbeEnded { end, .. } => self.probes.push(end),
            StaEvent::BeaconRefused(why) => self.refused.push(why),
            StaEvent::BeaconMissed(what) => self.missed.push(what),
        }
    }
}

/// One of the test world's independent switches: the port's holds and
/// what the world owes.
#[derive(Clone, Copy, Debug)]
enum Switch {
    /// Let RX run while the current TX still owns its terminal resources.
    HoldTransmissions,
    /// A receive configuration the port has yet to confirm.
    Configuring,
    /// A stop of the interface that the port has yet to confirm.
    Stopping,
    /// The configurations and the stop wait for the test's confirmation.
    HoldConfigured,
    /// The end of a link waits for the test.
    HoldUnlinked,
    /// The next move of the radio does not begin.
    RefuseMove,
}

/// The switches that are on.
#[derive(Clone, Copy, Debug, Default)]
struct Switches(u8);

impl Switches {
    const fn bit(switch: Switch) -> u8 {
        1 << switch as u8
    }

    fn on(&mut self, switch: Switch) {
        self.0 |= Self::bit(switch);
    }

    fn off(&mut self, switch: Switch) {
        self.0 &= !Self::bit(switch);
    }

    const fn has(self, switch: Switch) -> bool {
        self.0 & Self::bit(switch) != 0
    }

    /// Whether `switch` was on; it is off after.
    fn take(&mut self, switch: Switch) -> bool {
        let was = self.has(switch);
        self.off(switch);
        was
    }

    /// Whether `switch` was on; it is on after.
    fn raise(&mut self, switch: Switch) -> bool {
        let was = self.has(switch);
        self.on(switch);
        was
    }
}

/// How long a frame waits that has no deadline of its own.
const LIFETIME: NonZeroDuration = NonZeroDuration::constant::<200_000>();

/// The application's numbers with this watch over the link.
fn waits(link: crate::link_monitor::StaLinkPolicy) -> StaPolicy {
    StaPolicy {
        frame: LIFETIME,
        link,
        ..crate::policy::tests::VALUES
    }
}

/// The loop the thin service runs, with the test as the port.
struct World<'id, const G: usize = 2, C: InstanceChannel<Caps = Caps> = Ours> {
    /// The port's holds and the world's owed steps (see [`Switch`]).
    switches: Switches,
    station: Occupied<'id, Station<'id, 'id, Types<'id>, C>>,
    /// The network that a Connect is given.
    joins: StaProfile<Caps>,
    /// What the station's calls reported.
    losses: Losses,
    arbiter: &'id mut Arbiter<'id, C, TestArbiterPath<'id>>,
    port: TestPort<C>,
    seen: Vec<Seen>,
    completed: Vec<ObservedCommandTerminal>,
    command_credits: CommandCredits<'id>,
    /// The transmissions in flight, which the port ends in order.
    submitted: Vec<Out>,
    /// The empty places of the keys that the frame out brought.
    rooms: EmptyRooms,
    /// The ends of links that wait for the test.
    unlinked: Vec<StaInput<'id, Types<'id>, C>>,
    /// The group keys the port holds, the oldest first: at most one of a key
    /// ID and `G` in all, as the data engine takes them.
    group_keys: Vec<GroupHeld>,
    /// The outcomes of the next transmissions; delivered once none is
    /// queued.
    outcomes: std::collections::VecDeque<FrameEnd>,
    /// The agreements the station asked for.
    asks: Vec<AgreementAsk>,
    /// The TIDs that the engine watches.
    /// What the engine was asked to wait for, and when it is so at the latest.
    idles: Option<(Instant, Idles)>,
    watch: Option<(TicketOf<kind::Watch, ()>, Priorities)>,
    /// The reason codes of the Deauthentications sent.
    deauthentications: Vec<ReasonCode>,
    /// Each EAPOL frame's Protected bit and whether it went under the key.
    eapol: Vec<(bool, bool)>,
    /// Every frame the station sent, in its buffer.
    frames: Vec<Vec<u8>>,
    /// The frames sent before the station said it associated, and its peer.
    associated: Option<(usize, Peer)>,
    /// The signal of the frames the world delivers.
    rssi: i8,
    /// The station's link while the world holds it.
    link: Option<TestLink>,
    /// The station's pairwise key, as the world's engine installed it.
    pairwise: Option<EngineKey>,
    /// The release that ends as the link is open, or over.
    awaits_opening: Option<TicketOf<kind::Release, ()>>,
    /// The SPP decision the station's last pairwise installation named.
    /// What the rule set last does with protected frames.
    protection: Option<InterfaceProtection>,
    /// Each receive rule that was set, with its protection.
    rules: Vec<(&'static str, InterfaceProtection)>,
    /// The network that the last of them names.
    network: Option<oer_protocols_ieee80211_wire::multiple_bssid::NamedBss>,
    /// The rule that stood as each link was made.
    ruled_at_link: Vec<(&'static str, InterfaceProtection)>,
    /// What the station told the link's holder, in order.
    link_actions: Vec<LinkSeen>,
    /// The packet numbers the link drew for the station's protected frames.
    packet_numbers: Vec<u64>,
    curve: CurveEngine,
    engines: Pair<CountingBlocks, HashRuns>,
    random: Draws,
}

/// What of the station's is on its way to the access point.
enum Out {
    Frame(GivenFrame<Block>),
    /// The word that the engine writes itself.
    Is,
}

impl From<GivenFrame<Block>> for Out {
    fn from(frame: GivenFrame<Block>) -> Self {
        Self::Frame(frame)
    }
}

/// The station's link as the test world, its engine, holds it.
struct TestLink {
    data: oer_protocols_ieee80211_core_datapath::plane::DataLink<Caps>,
    carrying: Carrying,
}

/// What the station told its link's holder.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum LinkSeen {
    HandOver,
    Hold,
    Release,
    Agreement(u8, Agreed),
    /// The network's rules of the air.
    Rules,
    Return,
    Ask(u8),
}

/// The policy of the tests' agreements.
static AGREEMENTS: TxBlockAckPolicy = match TxBlockAckPolicy::new(TxBlockAckPolicyValues {
    window: oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::constant::<32>(),
    negotiation_timeout: NonZeroDuration::constant::<100_000>(),
    retry: TxBlockAckRetry {
        attempts: core::num::NonZeroU8::new(2).unwrap(),
        interval: Duration::from_millis(10),
    },
    idle: Idleness::After(oer_protocols_ieee80211_wire::tsf::NonZeroTimeUnits::constant::<5_000>()),
    member_attempts: core::num::NonZeroU8::new(4).unwrap(),
}) {
    Ok(policy) => policy,
    Err(_) => panic!("the values are a policy"),
};

/// A station with room for `G` group keys and no profile yet.
fn build_station<'id, const G: usize, C: InstanceChannel<Caps = Caps>>(
    config: StaConfig<C>,
    resources: StationResources<'id, Types<'id>, C>,
) -> (
    Occupied<'id, Station<'id, 'id, Types<'id>, C>>,
    StaCommandCredits<'id, TestConfigurationPath<'id>>,
) {
    let room = std::boxed::Box::leak(std::boxed::Box::new(MaybeUninit::uninit()));
    Station::build(room, config, resources, GroupCapacity::<G>::new())
}

/// A personal profile's security: the password and its token, and an
/// unrelated PMK.
fn personal() -> StaSecurity {
    StaSecurity::Wpa2AndWpa3 {
        credential: crate::join::sae::peer::credential(SSID, b"password").into(),
        // Deliberately unrelated to the SAE password: a SAE handshake must
        // prove the negotiated PMK, never this provisioned PSK.
        pmk: Pmk::from_bytes(PMK),
    }
}

/// A profile's security by SAE alone, of the same password.
fn sae_alone() -> StaSecurity {
    StaSecurity::Wpa3 {
        credential: crate::join::sae::peer::credential(SSID, b"password").into(),
    }
}

/// What an engine answers, with the right again.
type Computed = (Completion<StationAsker>, MayAsk);

/// The curve engine beside the station.
enum CurveEngine {
    /// Each operation ends at once.
    Runs(crate::join::sae::peer::Curve),
    /// Each ends when the test hands its completion in, with the right that it was asked with.
    Holds(Vec<Computed>),
}

/// The test network, protected by `security`.
fn test_profile(security: StaSecurity) -> StaProfile<Caps> {
    StaProfile {
        ssid: heapless::Vec::from_slice(SSID).unwrap(),
        security,
        phy: request(PHY_NON_HT, Width::Mhz20),
    }
}

impl<'id> World<'id> {
    fn new(mint: Mint<'id, TestPools>, skipped_absences: u8) -> Self {
        Self::with_security(mint, skipped_absences, StaSecurity::Open)
    }

    fn with_security(
        mint: Mint<'id, TestPools>,
        skipped_absences: u8,
        security: StaSecurity,
    ) -> Self {
        Self::with_groups::<2>(mint, skipped_absences, security)
    }

    /// A world whose station has room for `G` group keys.
    fn with_groups<const G: usize>(
        mint: Mint<'id, TestPools>,
        skipped_absences: u8,
        security: StaSecurity,
    ) -> World<'id, G> {
        let mut world = Self::with_builder::<G>(mint, skipped_absences, build_station::<G, _>);
        world.joins = test_profile(security);
        world
    }

    fn with_builder<const G: usize>(
        mint: Mint<'id, TestPools>,
        skipped_absences: u8,
        build: impl FnOnce(
            StaConfig<Ours>,
            StationResources<'id, Types<'id>, Ours>,
        ) -> (
            Occupied<'id, Station<'id, 'id, Types<'id>, Ours>>,
            StaCommandCredits<'id, TestConfigurationPath<'id>>,
        ),
    ) -> World<'id, G> {
        Self::beside::<G>(mint, skipped_absences, POLICY, build)
    }

    /// The same over an arbiter of this policy.
    fn beside<const G: usize>(
        mint: Mint<'id, TestPools>,
        skipped_absences: u8,
        policy: ArbiterPolicy,
        build: impl FnOnce(
            StaConfig<Ours>,
            StationResources<'id, Types<'id>, Ours>,
        ) -> (
            Occupied<'id, Station<'id, 'id, Types<'id>, Ours>>,
            StaCommandCredits<'id, TestConfigurationPath<'id>>,
        ),
    ) -> World<'id, G> {
        const BEACONS: BeaconInterval = BeaconInterval::new(TimeUnits::new(100)).unwrap();
        World::over(
            mint,
            skipped_absences,
            policy.beside(BEACONS).unwrap(),
            [channel(1), channel(6)],
            build,
        )
    }
}

impl<'id, const G: usize, C: InstanceChannel<Caps = Caps>> World<'id, G, C> {
    /// A world of an instance with these channels, whose port stands on the first.
    fn over(
        mint: Mint<'id, TestPools>,
        skipped_absences: u8,
        policy: CheckedArbiterPolicy<C>,
        channels: [C; 2],
        build: impl FnOnce(
            StaConfig<C>,
            StationResources<'id, Types<'id>, C>,
        ) -> (
            Occupied<'id, Station<'id, 'id, Types<'id>, C>>,
            StaCommandCredits<'id, TestConfigurationPath<'id>>,
        ),
    ) -> Self {
        let [on, _] = channels;
        let (authority, ()) = mint.into_pools();
        let (arbiter, places) = Arbiter::place(
            Box::leak(Box::new(MaybeUninit::uninit())),
            policy,
            authority,
        );
        arbiter.begins(on);
        let channels = scans(channels.map(scanned));
        let config = StaConfig {
            address: oer_protocols_ieee80211_wire::address::OwnAddress::new(
                oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(LOCAL)).unwrap(),
            ),
            channels,
            wide_channels: &[],
            dwell: Duration::from_millis(10),
            scan_ends: ScanEnds::BehindTheLast,
            skipped_absences,
            access_point_margin: Decibels::new(6),
            supported_rates: Set::of_each([
                SupportedRate::Dsss1M,
                SupportedRate::Dsss2M,
                SupportedRate::Cck5M5,
                SupportedRate::Cck11M,
                SupportedRate::Ofdm6M,
                SupportedRate::Ofdm9M,
                SupportedRate::Ofdm12M,
                SupportedRate::Ofdm18M,
            ]),
            basic_rates: Set::of_each([
                SupportedRate::Dsss1M,
                SupportedRate::Dsss2M,
                SupportedRate::Cck5M5,
                SupportedRate::Cck11M,
            ]),
            association: &CAPABILITIES,
            power_save: PowerSave::Awake,
            listen_interval: StationListenInterval::new(10).unwrap(),
            tx_block_ack: None,
            // None is lost but where a test says so.
            policy: waits(crate::link_monitor::StaLinkPolicy {
                silence: NonZeroDuration::constant::<{ u64::MAX }>(),
                ..crate::link_monitor::tests::POLICY
            }),
        };
        let resources = StationResources {
            places,
            permits: permits(),
        };
        let (station, command_credits) = build(config, resources);
        World {
            joins: test_profile(StaSecurity::Open),
            station,
            engines: Pair {
                aes: CountingBlocks {
                    loads: 0,
                    refuse: false,
                },
                hash: HashRuns(usize::MAX),
            },
            random: Draws {
                draws: 0,
                gives: Gives::Octets,
            },
            losses: Losses::default(),
            command_credits: CommandCredits::new(command_credits),
            arbiter,
            port: TestPort {
                on,
                moves: PortMoves::Rests,
            },
            seen: Vec::new(),
            completed: Vec::new(),
            submitted: Vec::new(),
            rooms: EmptyRooms::NONE,
            unlinked: Vec::new(),
            switches: Switches::default(),
            group_keys: Vec::new(),
            outcomes: std::collections::VecDeque::new(),
            asks: Vec::new(),
            watch: None,
            idles: None,
            deauthentications: Vec::new(),
            eapol: Vec::new(),
            frames: Vec::new(),
            associated: None,
            rssi: i8::MIN,
            link: None,
            pairwise: None,
            awaits_opening: None,
            protection: None,
            rules: Vec::new(),
            network: None,
            ruled_at_link: Vec::new(),
            link_actions: Vec::new(),
            packet_numbers: Vec::new(),
            curve: CurveEngine::Runs(crate::join::sae::peer::Curve::default()),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct ObservedRequest {
    correlation: u64,
    command: StaCommand,
}
impl ObservedRequest {
    const fn new(correlation: u64, command: StaCommand) -> Self {
        Self {
            correlation,
            command,
        }
    }
    fn of<Path: PoolPath>(request: &StaRequest<'_, Path>) -> Self {
        Self::new(request.correlation(), request.command())
    }
    const fn correlation(&self) -> u64 {
        self.correlation
    }
    const fn command(&self) -> StaCommand {
        self.command
    }
}
#[derive(Debug, Eq, PartialEq)]
struct ObservedCommandTerminal {
    request: ObservedRequest,
    outcome: StaCommandOutcome,
}
#[derive(Debug, Eq, PartialEq)]
struct ObservedCommandRefused {
    request: ObservedRequest,
    reason: CommandRefusal,
}
struct CommandCredits<'id> {
    connect: Option<StaCommandCredit<'id, TestConfigurationPath<'id>, ConnectCommand>>,
    scan: Option<StaCommandCredit<'id, TestConfigurationPath<'id>, ScanCommand>>,
    disconnect: Option<StaCommandCredit<'id, TestConfigurationPath<'id>, DisconnectCommand>>,
}
impl<'id> CommandCredits<'id> {
    fn new(credits: StaCommandCredits<'id, TestConfigurationPath<'id>>) -> Self {
        Self {
            connect: Some(credits.connect),
            scan: Some(credits.scan),
            disconnect: Some(credits.disconnect),
        }
    }
    fn restore(&mut self, permission: StaCommandPermission<'id, TestConfigurationPath<'id>>) {
        match permission {
            StaCommandPermission::Connect(credit) => {
                assert!(self.connect.replace(credit).is_none())
            }
            StaCommandPermission::BackgroundScan(credit) => {
                assert!(self.scan.replace(credit).is_none())
            }
            StaCommandPermission::Disconnect(credit) => {
                assert!(self.disconnect.replace(credit).is_none())
            }
        }
    }
}

/// The station's next action at `now` behind every word of its link, which the world takes.
macro_rules! poll {
    ($world:ident, $now:expr) => {{
        loop {
            match $world.station.poll_action(
                $now,
                $world.arbiter,
                StaLent {
                    engines: &mut $world.engines,
                    random: &mut $world.random,
                },
                &mut $world.losses,
            ) {
                Some(StaAction::Command(
                    command @ (StationCommand::Link(..)
                    | StationCommand::Unlink(_)
                    | StationCommand::Release(..)),
                )) => $world.commanded($now, command),
                action => break action,
            }
        }
    }};
}

/// The data engine itself, in place of the world's: it is asked for what the
/// station asks, and what it tells comes with [`DataEngine::told`].
trait DataEngine {
    /// The port runs on this channel from now on.
    fn stands(&mut self, on: Channel, now: Instant);
    /// Take one of the station's commands: all but those of its receive rule and its HE state.
    fn command(&mut self, now: Instant, command: StationCommand<(), Block, Caps>);
    /// The station sets its interface's rule, which the world confirms.
    fn receives(&mut self, rule: &StationReceive<Caps>, protection: InterfaceProtection);
    fn told(&mut self) -> Option<EngineTold>;
}

/// What the data engine tells the station.
enum EngineTold {
    Ended(StationEnd<(), Block, Caps>),
    Frame(Vec<u8>, RxMeta),
}

/// The interface is empty.
fn stopped<'id, C: InstanceChannel<Caps = Caps>>() -> StaInput<'id, Types<'id>, C> {
    StaInput::Ended(StationEnd::Stopped(tickets().stop))
}

/// The receive rule is set.
fn configured<'id, C: InstanceChannel<Caps = Caps>>() -> StaInput<'id, Types<'id>, C> {
    StaInput::Ended(StationEnd::Receives(tickets().receive, Done::Done))
}

/// The access point's address.
fn the_bssid() -> Bssid {
    Bssid::new(IndividualAddress::new(Eui48::new(BSSID)).unwrap()).unwrap()
}

/// How a frame of a test goes.
const GOING: (LegacyRate, Instant) = (
    LegacyRate::Dsss1M,
    Instant::EPOCH.saturating_add(Duration::from_secs(60)),
);

/// The frame that `$world`'s station gives next at `$now`.
macro_rules! given {
    ($world:ident, $now:expr, $what:expr) => {
        match poll!($world, $now) {
            Some(StaAction::Command(StationCommand::Frame(_, frame))) => frame,
            _ => panic!($what),
        }
    };
}

impl<'id, const G: usize, C: InstanceChannel<Caps = Caps>> World<'id, G, C> {
    /// A frame of `purpose` is with the engine: until its end the station has no block.
    fn out(&mut self, purpose: TxPurpose) -> GivenFrame<Block> {
        let order = management_order(GOING, FrameProtection::Unprotected);
        let (mut context, _) = self.station.transition().unwrap();
        let Ok(StationCommand::Frame(_, frame)) =
            context.encode(purpose, order, |octets| octets.get_mut(..24))
        else {
            panic!("the station has its block");
        };
        frame
    }

    /// The station's block is `length` octets from now on.
    fn block_of(&mut self, length: usize) {
        let Courier::Holds(permits) = &mut self.station.courier else {
            panic!("the station has its permits");
        };
        let oer_protocols_ieee80211_core_datapath::engine::Permit::Home((_, block)) =
            &mut permits.frame
        else {
            panic!("the station has its block");
        };
        block.0.truncate(length);
    }

    /// The station's block is whole again.
    fn new_block(&mut self) {
        let Courier::Holds(permits) = &mut self.station.courier else {
            panic!("the station has its permits");
        };
        let oer_protocols_ieee80211_core_datapath::engine::Permit::Home((_, block)) =
            &mut permits.frame
        else {
            panic!("the station has its block");
        };
        block.0.resize(BLOCK, 0);
    }

    fn command(
        &mut self,
        now: Instant,
        correlation: u64,
        command: StaCommand,
    ) -> Result<(), ObservedCommandRefused> {
        let credits = &mut self.command_credits;
        let asked = match command {
            StaCommand::Connect => {
                let credit = credits.connect.take().expect("fixture owns connect credit");
                let connect = self.station.connect(now, correlation, credit, &self.joins);
                connect.map(|_| ())
            }
            StaCommand::BackgroundScan => {
                let credit = credits.scan.take().expect("fixture owns scan credit");
                let asked = OfALink::BackgroundScan(credit);
                self.station.command(now, correlation, asked)
            }
            StaCommand::Disconnect => {
                let credit = credits.disconnect.take();
                let credit = credit.expect("fixture owns disconnect credit");
                let asked = OfALink::Disconnect(credit);
                self.station.command(now, correlation, asked)
            }
        };
        asked.map_err(|refused| {
            let observation = ObservedCommandRefused {
                request: ObservedRequest::of(&refused.request),
                reason: refused.reason,
            };
            self.command_credits.restore(refused.request.into_parts().1);
            observation
        })
    }

    /// The station's transmit agreements stand as `tx` has them.
    fn makes_agreements(&mut self) {
        let mut tx = Negotiator::new(&AGREEMENTS);
        tx.associate(BlockAckAdmission::Admitted);
        self.station.tx_agreements = Some(Occupied::fill(leaked(), tx));
    }

    /// The TIDs that the engine watches say `what`.
    fn watched(&mut self, now: Instant, what: Watched) {
        let (ticket, _) = self.watch.take().expect("the station watches");
        self.input(now, StaInput::Ended(StationEnd::Watched(ticket, what)));
        self.run(now);
    }

    /// One command of the station's: the world records it, and holds a frame until its end.
    fn commanded(&mut self, now: Instant, command: StationCommand<(), Block, Caps>) {
        let end = match command {
            StationCommand::Frame(_, frame) => return self.transmitted(frame),
            StationCommand::Ask(ticket, ask, how) => {
                assert_eq!(
                    how.until,
                    now.saturating_add(self.station.config.policy.frame.get())
                );
                self.link_actions.push(LinkSeen::Ask(ask.tid.value()));
                self.asks.push(ask);
                let end = self.outcomes.pop_front().unwrap_or(FrameEnd::Delivered);
                StationEnd::Asked(ticket, end)
            }
            StationCommand::Agreement(ticket, tid, agreed) => {
                self.link_actions
                    .push(LinkSeen::Agreement(tid.value(), agreed));
                StationEnd::Agreed(ticket)
            }
            StationCommand::Watch(ticket, of) => {
                self.watch = Some((ticket, of));
                return;
            }
            StationCommand::Link(ticket, room) => {
                let (facts, room) = room.vacate();
                self.linked(facts);
                StationEnd::Linked(ticket, Done::Done, room)
            }
            StationCommand::Unlink(ticket) => {
                let keyed = self.pairwise.is_some();
                self.unlink();
                if let Some((ticket, _)) = self.watch.take() {
                    let over = StationEnd::Watched(ticket, Watched::Over);
                    self.input(now, StaInput::Ended(over));
                }
                self.opened(now, Done::Stopped);
                let end = StationEnd::Unlinked(ticket);
                if keyed && self.switches.has(Switch::HoldUnlinked) {
                    self.unlinked.push(StaInput::Ended(end));
                    return;
                }
                end
            }
            StationCommand::Release(ticket, LetGo::Now) => {
                self.releases();
                StationEnd::Released(ticket, Done::Done)
            }
            StationCommand::Rest(ticket) => {
                self.seen.push(Seen::Rests);
                StationEnd::Rested(ticket, Done::Done)
            }
            StationCommand::Release(ticket, LetGo::FromRest) => {
                self.seen.push(Seen::RestOver);
                StationEnd::Released(ticket, Done::Done)
            }
            StationCommand::Release(ticket, LetGo::AsShown) => {
                self.awaits_opening = Some(ticket);
                return;
            }
            StationCommand::He(ticket, he) => {
                self.seen.push(Seen::He(he));
                StationEnd::He(ticket, Done::Done)
            }
            StationCommand::Power(ticket, limit) => {
                self.seen.push(Seen::Power(limit));
                StationEnd::Power(ticket, Done::Done)
            }
            StationCommand::Quiet(ticket, next) => {
                let micros =
                    |next: QuietInterval| (next.from().as_micros(), next.until().as_micros());
                self.seen.push(Seen::Quiet(next.map(micros)));
                StationEnd::Quiet(ticket, Done::Done)
            }
            StationCommand::Receive(_, rule, protection) => {
                return self.configures(rule, protection);
            }
            StationCommand::Stop(_) => return self.stops(),
            StationCommand::Is(_, is, how) => return self.says(is, how),
            StationCommand::Idles(_, of) => {
                let until = match of {
                    Idles::Link(long) => now.saturating_add(long),
                    Idles::Group { until, .. } => until,
                };
                self.idles = Some((until, of));
                return;
            }
        };
        self.input(now, StaInput::Ended(end));
    }

    /// The station says where it is: the engine writes its Null, and the link's data rests from the
    /// word that it leaves on.
    fn says(&mut self, is: StationIs, how: SaysHow) {
        assert_eq!(how.plan.attempts(), 16);
        let on = self.port.on.channel().number();
        let link = self.link.as_mut().expect("it is said to a linked one");
        let carrying = match is {
            StationIs::Away => Carrying::Held,
            StationIs::Home => Carrying::Carrying,
        };
        if core::mem::replace(&mut link.carrying, carrying) != carrying {
            self.link_actions.push(match is {
                StationIs::Away => LinkSeen::Hold,
                StationIs::Home => LinkSeen::Release,
            });
        }
        let subtype = match is {
            StationIs::Away => NULL_POWER_SAVE,
            StationIs::Home => NULL_ACTIVE,
        };
        self.seen.push(Seen::Transmit { subtype, on });
        self.submitted.push(Out::Is);
    }

    /// Set the receive rule: the world confirms it, or the test.
    fn configures(&mut self, rule: StationReceive<Caps>, protection: InterfaceProtection) {
        self.network = match rule {
            StationReceive::OtherBssManagement => None,
            StationReceive::Bss { network, .. } => Some(network),
        };
        let seen = match rule {
            StationReceive::OtherBssManagement => "scan",
            StationReceive::Bss { filter, .. } if filter.get() == ReceiveRule::BSS_MEMBER => "bss",
            StationReceive::Bss { .. } => "bss+scan",
        };
        self.seen.push(Seen::Configure(seen));
        self.protection = Some(protection);
        self.rules.push((seen, protection));
        assert!(!self.switches.raise(Switch::Configuring));
    }

    /// Leave the interface empty: the world confirms it, or the test.
    fn stops(&mut self) {
        assert!(self.link.is_none(), "the link ended before");
        assert!(self.submitted.is_empty(), "every frame ended before");
        self.seen.push(Seen::Configure("off"));
        self.protection = None;
        assert!(!self.switches.raise(Switch::Stopping));
    }

    /// What the engine is told of the link.
    fn linked(&mut self, facts: LinkFacts<Caps>) {
        match facts {
            LinkFacts::Made(data) => {
                // Without the interface's rule no data of the link would go.
                let rule = self.rules.last().expect("the rule is set before the link");
                self.ruled_at_link.push(*rule);
                self.link_actions.push(LinkSeen::HandOver);
                // The set the link's chains contend by, from its making on.
                self.seen.push(Seen::Edca(data.bss.edca.get().wmm()));
                let link = TestLink {
                    data,
                    carrying: Carrying::Held,
                };
                assert!(self.link.replace(link).is_none(), "one link at a time");
            }
            LinkFacts::Follows(bss) => {
                let edca = bss.edca;
                self.link_actions.push(LinkSeen::Rules);
                self.seen.push(Seen::Edca(edca.get().wmm()));
                self.link.as_mut().unwrap().data.bss = bss;
            }
        }
    }

    /// What opened the link, or ended it, ends the release that waited for it.
    fn opened(&mut self, now: Instant, done: Done) {
        if let Some(ticket) = self.awaits_opening.take() {
            self.input(now, StaInput::Ended(StationEnd::Released(ticket, done)));
        }
    }

    /// The access point's first frame under the key opens the link.
    fn shows(&mut self, now: Instant) {
        self.releases();
        self.opened(now, Done::Done);
        self.run(now);
    }

    /// The link's data goes, while there is a link.
    fn releases(&mut self) {
        if let Some(link) = &mut self.link {
            self.link_actions.push(LinkSeen::Release);
            link.carrying = Carrying::Carrying;
        }
    }

    /// The link ends, its keys with it.
    fn unlink(&mut self) {
        self.link_actions.push(LinkSeen::Return);
        self.link.take().expect("one link ends once");
        for _ in self.group_keys.drain(..) {
            self.seen.push(Seen::RemoveKey);
        }
        if self.pairwise.take().is_some() {
            self.seen.push(Seen::RemoveKey);
        }
    }

    /// The engine writes `keys`, and has their places empty.
    fn written(&mut self, keys: FrameKeys) {
        if let Some(room) = keys.pairwise {
            self.seen.push(Seen::InstallPairwise(*room.key.as_bytes()));
            self.pairwise = Some(engine_key());
            self.rooms.pairwise = Some(room.vacate().1);
        }
        let Some(room) = keys.group else {
            return;
        };
        let (word, room) = room.vacate();
        self.rooms.group = Some(room);
        match word {
            GroupWord::Raise(key_id, received) => {
                self.seen
                    .push(Seen::RaiseGroup(key_id.get(), received.value()));
            }
            GroupWord::Key(key_id, key, received) => {
                let key_id = key_id.get();
                let of_its_id = |held: &GroupHeld| held.key_id == key_id;
                let leaves = match self.group_keys.iter().position(of_its_id) {
                    Some(at) => Some(at),
                    None => (self.group_keys.len() == G).then_some(0),
                };
                if let Some(at) = leaves {
                    self.group_keys.remove(at);
                    self.seen.push(Seen::RemoveKey);
                }
                self.seen.push(Seen::InstallGroup(key_id));
                self.group_keys.push(GroupHeld {
                    key_id,
                    material: *key.as_bytes(),
                    received: received.value(),
                });
            }
        }
    }

    /// One frame the station sent: the world records it and holds it until its end.
    fn transmitted(&mut self, mut given: GivenFrame<Block>) {
        let order = *given.order();
        let frame = given.mpdu().to_vec();
        let (block, before, then) = given.into_parts();
        self.written(before);
        let Ok(given) = GivenFrame::encode(block, order, |octets| octets.get_mut(..frame.len()))
        else {
            panic!("it was encoded so");
        };
        let on = self.port.on.channel().number();
        // The engine draws the packet number of each protected frame from its key.
        let keyed = order.sealed == FrameProtection::Protected;
        if keyed {
            assert!(self.link.is_some(), "it goes under the link's key");
            let numbered = self
                .pairwise
                .as_mut()
                .and_then(|key| key.allocate().ok())
                .expect("a protected frame goes under the engine's key");
            self.packet_numbers.push(numbered.value());
        }
        let subtype = u16::from_le_bytes([frame[0], frame[1]]) & 0x10fc;
        // A protected frame carries the CCMP header's room, a QoS one its QoS
        // Control field.
        let protected = frame[1] & 0x40 != 0;
        assert_eq!(
            protected, keyed,
            "encoded protection and actual key selection agree"
        );
        let qos = subtype & 0x0080 != 0;
        let ether_type = 30 + usize::from(qos) * 2 + usize::from(protected) * 8;
        let eapol = subtype & 0x000c == 0x0008
            && frame.get(ether_type..ether_type + 2) == Some(&[0x88, 0x8e][..]);
        if eapol {
            self.eapol.push((protected, keyed));
        }
        // The class says what the frame is, and with it who numbers and who answers it.
        assert!(
            match order.class {
                FrameClass::Eapol(_, peer) => eapol && (peer == PeerQos::Qos) == qos,
                FrameClass::Probe => subtype == 0x0040 && frame[4] & 1 == 1,
                FrameClass::Management => subtype & 0x000c == 0 && frame[4] & 1 == 0,
            },
            "{:?} {subtype:#x}",
            order.class
        );
        if subtype == 0x00c0 {
            let body = 24 + usize::from(protected) * 8;
            self.deauthentications
                .push(ReasonCodeField::from_bytes([frame[body], frame[body + 1]]).code());
        }
        self.frames.push(frame);
        self.seen.push(Seen::Transmit { subtype, on });
        self.submitted.push(given.then(then).into());
    }

    /// Run the loop at `now` until neither machine owes an action; the
    /// port confirms configurations and ends transmissions at once.
    fn run(&mut self, now: Instant) {
        self.run_over(now, None);
    }

    /// The same over `engine`, if there is one, instead of the world's own
    /// link and keys.
    fn run_over(&mut self, now: Instant, mut engine: Option<&mut dyn DataEngine>) {
        // The most actions a test's world takes in one run.
        const ACTIONS: usize = 12;
        let mut actions = 0;
        loop {
            let mut acted = false;
            while let Some(told) = match &mut engine {
                Some(engine) => engine.told(),
                None => None,
            } {
                acted = true;
                match told {
                    EngineTold::Ended(end) => {
                        if let StationEnd::Frame(..) = &end {
                            self.submitted.clear();
                        }
                        self.input(now, StaInput::Ended(end));
                    }
                    // A frame the station refuses is counted by its error.
                    EngineTold::Frame(frame, meta) => {
                        let _ = self.deliver(now, &frame, meta);
                    }
                }
            }
            while let Some(action) = self.station.poll_action(
                now,
                self.arbiter,
                StaLent {
                    engines: &mut self.engines,
                    random: &mut self.random,
                },
                &mut self.losses,
            ) {
                acted = true;
                if let StaAction::Compute(operation, right) = action {
                    match &mut self.curve {
                        CurveEngine::Runs(curve) => {
                            let completion = curve.run(operation);
                            self.station.computed(
                                now,
                                (completion, right),
                                StaLent {
                                    engines: &mut self.engines,
                                    random: &mut self.random,
                                },
                                &mut self.losses,
                            );
                        }
                        CurveEngine::Holds(held) => {
                            let completion = oer_portable_crypto_software_curve::run(operation);
                            held.push((completion, right));
                        }
                    }
                    continue;
                }
                actions += 1;
                assert!(actions <= ACTIONS, "the station settles");
                match action {
                    StaAction::Compute(..) => unreachable!("computed above"),
                    StaAction::Command(command) => match &mut engine {
                        Some(engine) => match command {
                            StationCommand::Frame(ticket, mut frame) => {
                                self.frames.push(frame.mpdu().to_vec());
                                engine.command(now, StationCommand::Frame(ticket, frame));
                            }
                            StationCommand::Receive(ticket, rule, protection) => {
                                engine.receives(&rule, protection);
                                let set = StationCommand::Receive(ticket, rule, protection);
                                self.commanded(now, set);
                            }
                            command @ (StationCommand::He(..)
                            | StationCommand::Power(..)
                            | StationCommand::Stop(_)) => {
                                self.commanded(now, command);
                            }
                            command => engine.command(now, command),
                        },
                        None => self.commanded(now, command),
                    },
                    StaAction::Notify(notice) => self.seen.push(Seen::Notify(notice)),
                    StaAction::CommandCompleted(terminal) => {
                        let observation = ObservedCommandTerminal {
                            request: ObservedRequest::of(&terminal.request),
                            outcome: terminal.outcome,
                        };
                        self.command_credits
                            .restore(terminal.request.into_parts().1);
                        self.completed.push(observation);
                    }
                    // The frames sent before the station associated.
                    StaAction::Associated(peer) => {
                        self.associated = Some((self.frames.len(), peer))
                    }
                }
            }
            while let Some(action) = self.arbiter.poll_action(now) {
                acted = true;
                match action {
                    ArbiterAction::Station(notice) => {
                        self.station
                            .input(now, StaInput::Arbiter(notice), &mut self.losses);
                    }
                    ArbiterAction::AccessPoint(command) => {
                        self.seen.push(match command {
                            AccessPointCommand::Switch { target, mode, .. } => {
                                Seen::Switch(target.channel().number(), mode)
                            }
                            AccessPointCommand::Start(on) => Seen::Start(on.channel().number()),
                            AccessPointCommand::Stop => Seen::Stop,
                        });
                    }
                    ArbiterAction::Move(order) => self.port.moves = PortMoves::Ordered(order),
                }
            }
            if let Some((until, _)) = self.idles
                && (until <= now || self.link.is_none())
            {
                self.idles = None;
                self.input(now, StaInput::Ended(StationEnd::Idle(tickets().idles)));
                acted = true;
            }
            if self.radio_moves(now) {
                if let Some(engine) = &mut engine {
                    engine.stands(self.port.on.channel(), now);
                }
                acted = true;
            }
            if !self.switches.has(Switch::HoldConfigured) && self.switches.take(Switch::Configuring)
            {
                self.input(now, configured());
                acted = true;
            }
            if !self.switches.has(Switch::HoldConfigured) && self.switches.take(Switch::Stopping) {
                self.input(now, stopped());
                acted = true;
            }
            // A radio that sleeps sends nothing.
            let asleep = matches!(self.port.moves, PortMoves::Asleep(_));
            if !self.switches.has(Switch::HoldTransmissions)
                && !asleep
                && !self.submitted.is_empty()
            {
                self.end_transmissions(now);
                acted = true;
            }
            if !acted {
                return;
            }
        }
    }

    /// The radio goes as it was ordered, once its time came: behind what is on the air, and home again
    /// by itself. What is given for the other channel waits for it.
    fn radio_moves(&mut self, now: Instant) -> bool {
        if matches!(self.port.moves, PortMoves::Ordered(_))
            && self.switches.take(Switch::RefuseMove)
        {
            self.port.moves = PortMoves::Rests;
            self.arbiter.moved(MoveDone::NotBegun);
            return true;
        }
        // What is given for the air ends a sleep.
        match &self.port.moves {
            PortMoves::Asleep(back) if *back <= now || !self.submitted.is_empty() => {
                self.port.moves = PortMoves::Rests;
                self.seen.push(Seen::Wakes);
                self.arbiter.woke(now);
                return true;
            }
            PortMoves::Ordered(MoveOrder::Sleep { back, .. }) => {
                self.seen.push(Seen::Sleeps(back.as_micros()));
                self.port.moves = PortMoves::Asleep(*back);
                return true;
            }
            _ => {}
        }
        let (to, next) = match core::mem::replace(&mut self.port.moves, PortMoves::Rests) {
            PortMoves::Ordered(
                MoveOrder::Home { to, from: at }
                | MoveOrder::Widens { to, from: at }
                | MoveOrder::Bss { to, at },
            ) if at <= now => (to, PortMoves::Rests),
            PortMoves::Ordered(MoveOrder::Absence { to, from, back, .. }) if from <= now => {
                (to, PortMoves::Away(back))
            }
            PortMoves::Away(back) if back <= now => {
                (self.arbiter.channel().expect("a run"), PortMoves::Rests)
            }
            waits => {
                self.port.moves = waits;
                return false;
            }
        };
        self.end_transmissions(now);
        self.port.on = to;
        self.seen.push(Seen::Retune(to.channel().number()));
        if let PortMoves::Rests = next {
            self.arbiter.moved(MoveDone::Moved);
        }
        self.port.moves = next;
        true
    }

    /// The next instant of the station, the arbiter or the radio.
    fn next(&self) -> Instant {
        let radio = match &self.port.moves {
            PortMoves::Rests => None,
            PortMoves::Ordered(
                MoveOrder::Home { from: at, .. }
                | MoveOrder::Widens { from: at, .. }
                | MoveOrder::Bss { at, .. }
                | MoveOrder::Absence { from: at, .. }
                | MoveOrder::Sleep { from: at, .. },
            )
            | PortMoves::Away(at)
            | PortMoves::Asleep(at) => Some(*at),
        };
        let idles = self.idles.map(|(until, _)| until);
        [
            idles,
            self.station.poll_deadline(),
            self.arbiter.poll_deadline(),
            radio,
        ]
        .into_iter()
        .flatten()
        .min()
        .expect("a machine waits for a deadline")
    }

    /// Whether the station has given the engine no key of a link that is there yet.
    fn no_keys(&self) -> bool {
        !self.station.keys.keyed() && matches!(self.station.link, LinkCustody::None)
    }

    /// The key-data unwraps the station ran, in its steps.
    fn unwraps(&self) -> usize {
        self.engines.aes.loads
    }

    /// The port stops: the key operations and the configuration out end
    /// with it, and no end of theirs comes.
    fn port_stopped(&mut self) {
        self.group_keys.clear();
        self.pairwise = None;
        self.link = None;
        for end in core::mem::take(&mut self.unlinked) {
            self.input(at(0), end);
        }
        if self.switches.take(Switch::Configuring) {
            self.input(at(0), configured());
        }
        if self.switches.take(Switch::Stopping) {
            self.input(at(0), stopped());
        }
    }

    /// The ID and the first octet of the material of each group key the port
    /// holds.
    fn groups(&self) -> Vec<(u8, u8)> {
        self.group_keys
            .iter()
            .map(|key| (key.key_id, key.material[0]))
            .collect()
    }

    fn input(&mut self, now: Instant, input: StaInput<'id, Types<'id>, C>) {
        self.station.input(now, input, &mut self.losses);
    }

    /// Take a received frame, as the data engine hands the station's over.
    fn deliver(
        &mut self,
        now: Instant,
        frame: &[u8],
        meta: RxMeta,
    ) -> Result<(), StaRxError<oer_portable_crypto_contracts_engine::block::EngineStopped>> {
        self.station.receive(
            now,
            frame,
            Measured(meta),
            StaLent {
                engines: &mut self.engines,
                random: &mut self.random,
            },
            &mut self.losses,
        )
    }

    /// The operation that was out ended.
    fn computed(&mut self, now: Instant, completion: Computed) {
        self.station.computed(
            now,
            completion,
            StaLent {
                engines: &mut self.engines,
                random: &mut self.random,
            },
            &mut self.losses,
        );
    }

    fn end_transmissions(&mut self, now: Instant) {
        for frame in core::mem::take(&mut self.submitted) {
            let end = self.outcomes.pop_front().unwrap_or(FrameEnd::Delivered);
            self.end_transmission(now, frame, end);
        }
    }

    /// What was `out` came to `end`: what follows it is done, and a frame's block is the next one's.
    fn end_transmission(&mut self, now: Instant, out: impl Into<Out>, end: FrameEnd) {
        let end = match out.into() {
            Out::Is => StationEnd::Is(tickets().is, end),
            Out::Frame(frame) => {
                let (block, _, then) = frame.into_parts();
                match (then, end) {
                    (Then::Release, FrameEnd::Delivered) => {
                        self.releases();
                        self.opened(now, Done::Done);
                    }
                    (Then::Keys(keys), FrameEnd::Delivered) => self.written(keys),
                    (Then::Keys(keys), _) => {
                        self.rooms.pairwise = keys.pairwise.map(|room| room.vacate().1);
                        self.rooms.group = keys.group.map(|room| room.vacate().1);
                    }
                    (Then::Unlink, _) => {
                        self.unlink();
                        self.opened(now, Done::Stopped);
                    }
                    (Then::Release | Then::Nothing, _) => {}
                    (Then::Farewell, _) => panic!("an access point's"),
                }
                let rooms = core::mem::replace(&mut self.rooms, EmptyRooms::NONE);
                StationEnd::Frame(tickets().frame, end, block, rooms)
            }
        };
        self.input(now, StaInput::Ended(end));
    }

    fn answer_authentication(&mut self, now: Instant, status: u16) {
        let response = self
            .frames
            .iter()
            .rev()
            .find(|frame| frame[0] & 0xfc == 0xb0)
            .and_then(|request| answer_authentication(request, status))
            .expect("the test AP requires a valid wire Authentication Request");
        self.receive(now, &response);
    }

    fn receive(&mut self, now: Instant, frame: &[u8]) {
        self.receive_on(now, frame, self.port.on.channel());
    }

    /// The same of a frame that came while the port stood on `on`.
    fn receive_on(&mut self, now: Instant, frame: &[u8], on: Channel) {
        let mut meta = meta();
        meta.channel = on;
        if self.rssi != i8::MIN {
            meta.rssi_dbm =
                RxEvidence::HardwareObserved(oer_portable_values_power::Dbm::new(self.rssi));
        }
        let _ = self.deliver(now, frame, meta);
        self.run(now);
    }

    /// The deadline that the station has beside the end of all time, at which its access point would be
    /// missed.
    fn deadline(&self) -> Option<Instant> {
        let deadline = self.station.poll_deadline();
        deadline.filter(|deadline| deadline.as_micros() != u64::MAX)
    }

    fn receive_verified(&mut self, now: Instant, frame: &[u8]) {
        self.deliver(now, frame, verified_meta()).unwrap();
        self.run(now);
    }

    fn take(&mut self) -> Vec<Seen> {
        core::mem::take(&mut self.seen)
    }

    /// Run until the next deadline of either machine.
    fn advance(&mut self) -> Instant {
        let next = self.next();
        self.station.input(next, StaInput::Tick, &mut self.losses);
        self.run(next);
        next
    }
}

/// A WMM Parameter element of `count` whose Best Effort record waits
/// `aifsn` with `ecw_max`; the other records are the standard's.
fn wmm_element(count: u8, aifsn: u8, ecw_max: u8) -> [u8; 26] {
    wmm_element_of(count, aifsn, 4, ecw_max)
}

/// [`wmm_element`] with Best Effort's `ecw_min` too.
fn wmm_element_of(count: u8, aifsn: u8, ecw_min: u8, ecw_max: u8) -> [u8; 26] {
    [
        221,
        24,
        0x00,
        0x50,
        0xf2,
        0x02,
        1,
        1,
        count,
        0,
        aifsn,
        (ecw_max << 4) | ecw_min,
        0,
        0,
        0x27,
        0xa4,
        0,
        0,
        0x42,
        0x43,
        94,
        0,
        0x62,
        0x32,
        47,
        0,
    ]
}

fn with_element(frame: &[u8], element: &[u8]) -> Vec<u8> {
    let mut frame = frame.to_vec();
    frame.extend_from_slice(element);
    frame
}

fn edca_seen(world: &mut World<'_>) -> Vec<WmmParameterSet> {
    world
        .take()
        .into_iter()
        .filter_map(|seen| match seen {
            Seen::Edca(edca) => Some(edca),
            _ => None,
        })
        .collect()
}

#[test]
fn the_station_contends_with_the_access_points_edca_set_and_follows_its_beacons() {
    installed(|mint| {
        let mut world = World::new(mint, 3);
        world.command(at(0), 1, StaCommand::Connect).unwrap();
        world.run(at(0));
        world.advance();
        let advertised = wmm_element(1, 3, 10);
        world.receive(at(13), &with_element(&beacon(), &advertised));
        world.advance();
        world.answer_authentication(at(30), 0);
        // The Association Response's set wins over the beacon's.
        let associated = wmm_element(2, 5, 10);
        world.receive(
            at(31),
            &with_element(&open_association_response(), &associated),
        );
        assert!(world.station.is_connected());
        assert_eq!(
            edca_seen(&mut world),
            [parse_wmm_parameter_element(&associated).unwrap()]
        );

        // A beacon repeating the set changes nothing.
        world.receive(at(32), &with_element(&beacon(), &associated));
        assert_eq!(edca_seen(&mut world), []);
        // A beacon announcing another set: the interface takes it.
        let updated = wmm_element(3, 6, 10);
        world.receive(at(33), &with_element(&beacon(), &updated));
        assert_eq!(
            edca_seen(&mut world),
            [parse_wmm_parameter_element(&updated).unwrap()]
        );
        // A window past the interface's largest is taken as that largest.
        world.receive(at(34), &with_element(&beacon(), &wmm_element(4, 7, 15)));
        assert_eq!(
            edca_seen(&mut world),
            [parse_wmm_parameter_element(&wmm_element(4, 7, 10)).unwrap()]
        );
        // A set that contradicts itself leaves the one in force, also where
        // both exponents pass the interface's largest.
        for (at_ms, ecw_min, ecw_max) in [(35, 4, 3), (36, 15, 12)] {
            let contradicting = wmm_element_of(5, 6, ecw_min, ecw_max);
            world.receive(at(at_ms), &with_element(&beacon(), &contradicting));
            assert_eq!(edca_seen(&mut world), []);
        }
        assert!(world.station.is_connected());
    });
}

/// A station whose Association Request an access point answered with a Best
/// Effort window of `ecw_min` and `ecw_max`.
fn answered_with<'id>(mint: Mint<'id, TestPools>, ecw_min: u8, ecw_max: u8) -> World<'id> {
    let mut world = World::new(mint, 3);
    world.command(at(0), 1, StaCommand::Connect).unwrap();
    world.run(at(0));
    world.advance();
    world.receive(at(13), &with_element(&beacon(), &wmm_element(1, 3, 10)));
    world.advance();
    world.answer_authentication(at(30), 0);
    world.receive(
        at(31),
        &with_element(
            &open_association_response(),
            &wmm_element_of(2, 5, ecw_min, ecw_max),
        ),
    );
    world.run(at(31));
    world
}

/// An Association Response whose ECWmax passes the interface's largest
/// connects, and no failure widens the link's window past that largest.
#[test]
fn an_association_whose_window_passes_the_interfaces_connects_with_the_largest() {
    installed(|mint| {
        let world = answered_with(mint, 4, 15);
        assert!(world.station.is_connected());
        let edca = world.link.as_ref().unwrap().data.bss.edca;
        let best_effort = oer_protocols_ieee80211_wire::qos::WmmAccessCategory::BestEffort;
        let mut window = edca.least(best_effort);
        assert_eq!(window.get().get(), 4);
        for _ in 0..16 {
            window = edca.widened(best_effort, window);
        }
        assert_eq!(window.get().get(), 10);
    });
}

/// An Association Response whose EDCA set contradicts itself, also where
/// both exponents pass the interface's largest, is refused where the set
/// enters: the station connects to nothing, hands no link over and reports
/// the refusal as its connect's failure.
#[test]
fn an_association_whose_edca_set_contradicts_itself_fails_the_connect() {
    for (ecw_min, ecw_max) in [(4, 3), (15, 12)] {
        installed(|mint| {
            let mut world = answered_with(mint, ecw_min, ecw_max);
            assert!(!world.station.is_connected());
            assert!(world.station.peer().is_none());
            assert!(!world.link_actions.contains(&LinkSeen::HandOver));
            assert!(world.associated.is_none(), "no association is told");
            let seen = world.take();
            assert!(
                !seen.iter().any(|seen| matches!(seen, Seen::Edca(_))),
                "{seen:?}"
            );
            assert!(world.completed.iter().any(|terminal| matches!(
                terminal.outcome,
                StaCommandOutcome::ConnectFailed(StaDisconnectReason::UnsupportedEdca)
            )));
        });
    }
}

#[test]
fn a_station_alone_scans_joins_an_open_network_and_leaves_it() {
    installed(|mint| {
        let mut world = World::new(mint, 3);
        world.command(at(0), 1, StaCommand::Connect).unwrap();
        world.run(at(0));
        // Channel 1, where the port is: the station listens and probes.
        assert_eq!(
            world.take(),
            [
                Seen::Configure("scan"),
                Seen::Transmit {
                    subtype: 0x0040,
                    on: 1
                },
            ]
        );
        // The lease ends after the dwell; channel 6 is next, where the beacon
        // arrives.
        world.advance();
        assert_eq!(
            world.take(),
            [
                Seen::Retune(6),
                Seen::Configure("scan"),
                Seen::Transmit {
                    subtype: 0x0040,
                    on: 6
                },
            ]
        );
        let now = at(13);
        assert_eq!(world.losses.scan, None);
        world.receive(now, &beacon());
        // The beacon is the scan's first BSS.
        assert_eq!(
            world.losses.scan,
            Some(crate::events::ScanOutcome::Inserted)
        );
        // The scan ends; the join leases channel 6, starts with HE off (an
        // access point without HE) and authenticates.
        world.advance();
        assert_eq!(
            world.take(),
            [
                Seen::He(oer_protocols_ieee80211_contracts_lower_mac::StationHe::Off),
                Seen::Configure("bss"),
                Seen::Transmit {
                    subtype: 0x00b0,
                    on: 6
                },
            ]
        );
        world.answer_authentication(at(30), 0);
        assert_eq!(
            world.take(),
            [Seen::Transmit {
                subtype: 0x0000,
                on: 6
            }]
        );
        assert!(world.station.peer().is_none());
        // The Association Response, 55 dB over the noise floor.
        let mut meta = meta();
        meta.rssi_dbm = RxEvidence::HardwareObserved(oer_portable_values_power::Dbm::new(-40));
        meta.noise_floor_dbm =
            RxEvidence::HardwareObserved(oer_portable_values_power::Dbm::new(-95));
        let _ = world.deliver(at(31), &open_association_response(), meta);
        world.run(at(31));
        assert_eq!(
            world.take(),
            [
                // A BSS without WMM: the interface contends by the DCF.
                Seen::Edca(WmmParameterSet::DCF),
                Seen::Notify(StaNotice::Connected {
                    bssid: oer_protocols_ieee80211_wire::address::Bssid::new(
                        oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(BSSID))
                            .unwrap()
                    )
                    .unwrap(),
                    channel: channel(6).channel(),
                    phy: oer_protocols_ieee80211_core_upper_mac::phy_mode::PhyMode::NON_HT,
                    security: LinkSecurity::Open,
                }),
            ]
        );
        assert!(world.station.is_connected());
        // What a rate selection starts from: the PHY the association made and
        // the signal of its response.
        let peer = world.station.peer().unwrap();
        assert_eq!(
            peer.associated.format.mode(),
            oer_protocols_ieee80211_core_upper_mac::phy_mode::PhyMode::NON_HT
        );
        assert_eq!(peer.metric, METRIC);

        // The application leaves: Deauthentication, receive off, the lease
        // back, then the report.
        world.command(at(40), 2, StaCommand::Disconnect).unwrap();
        world.run(at(40));
        assert_eq!(
            world.take(),
            [
                Seen::Transmit {
                    subtype: 0x00c0,
                    on: 6
                },
                Seen::Configure("off"),
                Seen::Notify(StaNotice::Disconnected(StaDisconnectReason::Requested)),
            ]
        );
        // Every token came back.
        assert!(world.submitted.is_empty());
        assert!(matches!(world.station.lease, LeaseRight::Home(_)));
    });
}

#[test]
fn a_scan_listens_its_dwell_from_the_ready_receiver_and_moves_on() {
    installed(|mint| {
        let mut world = World::new(mint, 3);
        world.command(at(0), 1, StaCommand::Connect).unwrap();
        world.run(at(0));
        let lease_end = world.arbiter.poll_deadline().expect("the lease ends");
        assert!(lease_end > at(10), "the lease outlasts the window");
        assert_eq!(world.station.poll_deadline(), Some(at(10)));
        world.take();
        assert_eq!(world.advance(), at(10));
        assert_eq!(
            world.take(),
            [
                Seen::Retune(6),
                Seen::Configure("scan"),
                Seen::Transmit {
                    subtype: 0x0040,
                    on: 6
                },
            ]
        );
    });
}

#[test]
fn a_delayed_receiver_starts_the_window_when_it_is_ready() {
    installed(|mint| {
        let mut world = World::new(mint, 3);
        world.switches.on(Switch::HoldConfigured);
        world.command(at(0), 1, StaCommand::Connect).unwrap();
        world.run(at(0));
        assert_eq!(world.station.poll_deadline(), None);
        world.switches.off(Switch::HoldConfigured);
        world.run(at(4));
        assert_eq!(world.station.poll_deadline(), Some(at(14)));
    });
}

#[test]
fn a_window_over_before_the_next_poll_builds_no_probe() {
    installed(|mint| {
        let mut world = World::new(mint, 3);
        world.switches.on(Switch::HoldConfigured);
        world.command(at(0), 1, StaCommand::Connect).unwrap();
        world.run(at(0));
        assert!(world.switches.take(Switch::Configuring), "the scan's rules");
        world.station.input(at(1), configured(), &mut world.losses);
        // The configurations stay held, so the next visit stops before its
        // own probe.
        world.run(at(11));
        assert!(world.take().contains(&Seen::Retune(6)));
        assert_eq!(world.losses.built, 0);
        assert_eq!(world.losses.probes, []);
    });
}

#[test]
fn a_probe_reports_what_it_came_to() {
    for end in [
        FrameEnd::Delivered,
        FrameEnd::NotAcknowledged,
        FrameEnd::NotSent(Unsent::Over),
    ] {
        installed(|mint| {
            let mut world = World::new(mint, 3);
            world.outcomes.push_back(end);
            world.command(at(0), 1, StaCommand::Connect).unwrap();
            world.run(at(0));
            assert_eq!(world.losses.built, 1);
            assert_eq!(world.losses.probes, [end]);
        });
    }
}

/// A probe names the configuration's rates, each once, the basic ones marked.
#[test]
fn a_probe_names_the_rates_that_the_station_is_given() {
    installed(|mint| {
        let mut world = World::new(mint, 3);
        world.command(at(0), 1, StaCommand::Connect).unwrap();
        world.run(at(0));
        let rates = [1, 8, 0x82, 0x84, 0x8b, 0x96, 0x0c, 0x12, 0x18, 0x24];
        let probe = &world.frames[0];
        assert_eq!(probe[0], 0x40);
        assert!(probe.windows(rates.len()).any(|element| element == rates));
    });
}

#[test]
fn the_lease_ends_a_window_it_cannot_hold() {
    installed(|mint| {
        let mut world = World::new(mint, 3);
        world.switches.on(Switch::HoldConfigured);
        world.command(at(0), 1, StaCommand::Connect).unwrap();
        world.run(at(0));
        let lease_end = world.arbiter.poll_deadline().expect("the lease ends");
        // Ready 1 ms before the lease's end: the window would outlast it.
        let ready = lease_end
            .checked_sub(Duration::from_millis(1))
            .expect("the lease ends after the epoch");
        world.switches.off(Switch::HoldConfigured);
        world.run(ready);
        world.take();
        assert_eq!(world.advance(), lease_end);
        assert_eq!(
            world.take().first(),
            Some(&Seen::Retune(6)),
            "the next channel follows at the lease's end"
        );
    });
}

#[test]
fn a_scan_that_hears_nothing_ends_not_found_after_one_window_per_channel() {
    installed(|mint| {
        let mut world = World::new(mint, 3);
        world.command(at(0), 1, StaCommand::Connect).unwrap();
        world.run(at(0));
        let mut ended = at(0);
        for _ in 0..16 {
            if world.seen.iter().any(|seen| {
                matches!(
                    seen,
                    Seen::Notify(StaNotice::Disconnected(StaDisconnectReason::NotFound {
                        scan: crate::machine::ScanCoverage::Complete
                    }))
                )
            }) {
                break;
            }
            ended = world.advance();
        }
        assert!(
            world.seen.iter().any(|seen| matches!(
                seen,
                Seen::Notify(StaNotice::Disconnected(StaDisconnectReason::NotFound {
                    scan: crate::machine::ScanCoverage::Complete
                }))
            )),
            "{:?}",
            world.seen
        );
        // Channels 1 and 6, a window each.
        assert_eq!(ended, at(20));
    });
}

#[test]
fn a_connect_reports_each_step_and_what_its_scan_heard() {
    use ConnectStep as Step;
    installed(|mint| {
        let mut world = World::new(mint, 3);
        world.command(at(0), 1, StaCommand::Connect).unwrap();
        world.run(at(0));
        world.advance();
        let now = at(13);
        let mut heard = meta();
        heard.rssi_dbm = RxEvidence::HardwareObserved(oer_portable_values_power::Dbm::new(-40));
        let _ = world.deliver(now, &beacon(), heard);
        assert_eq!(
            world.losses.heard,
            Some((
                now,
                crate::events::ScanHeard {
                    own: true,
                    frame: crate::events::ScanFrame::Beacon,
                    addressing: crate::events::Addressing::Overheard,
                    rssi: Some(Dbm::new(-40)),
                }
            ))
        );
        world.advance();
        world.answer_authentication(at(30), 0);
        let _ = world.deliver(at(31), &open_association_response(), meta());
        world.run(at(31));
        assert_eq!(
            world.losses.probes,
            [FrameEnd::Delivered; 2],
            "a probe per visit went out"
        );
        assert_eq!(world.losses.built, 2);
        let steps = core::mem::take(&mut world.losses.steps);
        let reached = |step, channel| {
            steps
                .iter()
                .position(|reached| *reached == (step, channel))
                .unwrap_or_else(|| panic!("{step:?} on {channel:?} in {steps:?}"))
        };
        let order = [
            // The first visit is asked for and granted in one call.
            reached(Step::ScanTune, Some(1)),
            reached(Step::ScanConfigure, Some(1)),
            reached(Step::ScanProbe, Some(1)),
            reached(Step::ScanListen, Some(1)),
            reached(Step::ScanAsk, Some(6)),
            reached(Step::ScanTune, Some(6)),
            reached(Step::ScanListen, Some(6)),
            reached(Step::JoinAsk, Some(6)),
            reached(Step::Authenticate, Some(6)),
            reached(Step::Associate, Some(6)),
            reached(Step::Connected, None),
        ];
        assert!(order.is_sorted(), "{steps:?}");
    });
}

#[test]
fn a_probe_response_addressed_to_the_station_is_reported_as_such() {
    installed(|mint| {
        let mut world = World::new(mint, 3);
        world.command(at(0), 1, StaCommand::Connect).unwrap();
        world.run(at(0));
        world.advance();
        let mut response = beacon();
        response[0] = 0x50;
        response[4..10].copy_from_slice(&LOCAL);
        let _ = world.deliver(at(13), &response, meta());
        let heard = world.losses.heard.map(|(_, heard)| heard).unwrap();
        assert_eq!(heard.frame, crate::events::ScanFrame::ProbeResponse);
        assert_eq!(heard.addressing, crate::events::Addressing::ToUs);
        assert!(heard.own);
        response[4..10].copy_from_slice(&[0x02; 6]);
        let _ = world.deliver(at(14), &response, meta());
        let heard = world.losses.heard.map(|(_, heard)| heard).unwrap();
        assert_eq!(heard.frame, crate::events::ScanFrame::ProbeResponse);
        assert_eq!(heard.addressing, crate::events::Addressing::Overheard);
    });
}

#[test]
fn a_scan_reports_another_networks_frame_as_not_its_own() {
    installed(|mint| {
        let mut world = World::new(mint, 3);
        world.command(at(0), 1, StaCommand::Connect).unwrap();
        world.run(at(0));
        world.advance();
        let mut frame = beacon();
        // The SSID element's first byte: another network's name.
        let ssid = frame
            .windows(4)
            .position(|bytes| bytes == &SSID[..4])
            .expect("the beacon names its network");
        frame[ssid] = b'T';
        let _ = world.deliver(at(13), &frame, meta());
        assert_eq!(world.losses.heard.map(|(_, heard)| heard.own), Some(false));
    });
}

#[test]
fn inappropriate_commands_return_without_changing_the_running_operation() {
    installed(|mint| {
        let mut world = World::new(mint, 3);
        for command in [StaCommand::BackgroundScan, StaCommand::Disconnect] {
            let refused = world.command(at(0), 71, command).unwrap_err();
            assert_eq!(refused.request.command(), command);
            assert_eq!(refused.reason, CommandRefusal::NotConnected);
        }
        world.command(at(0), 72, StaCommand::Connect).unwrap();
        assert!(
            world.command_credits.connect.is_none(),
            "active connect owns its credit"
        );
        assert!(poll!(world, at(0)).is_none());
        assert!(matches!(world.station.lease, LeaseRight::Visits(_)));
        assert!(world.completed.is_empty());
    });
}

#[test]
fn beside_an_access_point_the_scan_goes_in_absences_after_its_tbtts() {
    installed(|mint| {
        let mut world = World::new(mint, 3);
        world
            .arbiter
            .access_point(AccessPointFact::Running { next_tbtt: at(50) });
        world.command(at(0), 1, StaCommand::Connect).unwrap();
        world.run(at(0));
        // Channel 1 is the access point's: the station scans it at once.
        assert_eq!(
            world.take(),
            [
                Seen::Configure("scan"),
                Seen::Transmit {
                    subtype: 0x0040,
                    on: 1
                },
            ]
        );
        // Channel 6 only in the absence after the TBTT at 50 ms: the port
        // moves at 52 ms, and the station probes there.
        let ended = world.advance();
        assert_eq!(ended, at(10));
        assert_eq!(world.take(), []);
        let started = world.advance();
        assert_eq!(started, at(52));
        assert_eq!(
            world.take(),
            [
                Seen::Retune(6),
                Seen::Configure("scan"),
                Seen::Transmit {
                    subtype: 0x0040,
                    on: 6
                },
            ]
        );
        // The dwell lies between the two ways, and the absence ends before the next beacon: the
        // port is back home.
        let back = world.advance();
        assert_eq!(back, at(64));
        assert_eq!(world.take().first(), Some(&Seen::Retune(1)));
    });
}

#[test]
fn a_scan_ends_with_a_partial_result_after_skipped_absences() {
    installed(|mint| {
        let mut world = World::new(mint, 2);
        world
            .arbiter
            .access_point(AccessPointFact::Running { next_tbtt: at(50) });
        world.command(at(0), 1, StaCommand::Connect).unwrap();
        world.run(at(0));
        world.advance();
        world.take();
        // The access point stops before the absence, which cancels it, and
        // runs again before the station asks anew: twice in a row.
        for _ in 0..2 {
            world.arbiter.access_point(AccessPointFact::Stopped);
            world
                .arbiter
                .access_point(AccessPointFact::Running { next_tbtt: at(50) });
            world.run(at(20));
        }
        assert!(world.take().contains(&Seen::Notify(StaNotice::Disconnected(
            StaDisconnectReason::NotFound {
                scan: crate::machine::ScanCoverage::Partial
            }
        ))));
    });
}

/// The access point beside the station runs on channel 1.
fn access_point_on_1(world: &mut World<'_>) {
    world
        .arbiter
        .access_point(AccessPointFact::Running { next_tbtt: at(50) });
}

/// Advance until the world saw what `seen` matches; the instant then.
fn advance_until(world: &mut World<'_>, seen: impl Fn(&Seen) -> bool) -> Instant {
    for _ in 0..100 {
        let now = world.advance();
        if world.seen.iter().any(&seen) {
            return now;
        }
    }
    panic!("never seen: {:?}", world.seen);
}

fn announces(seen: &Seen) -> bool {
    matches!(seen, Seen::Switch(..))
}

#[test]
fn beside_an_access_point_a_join_elsewhere_moves_it_and_one_too_soon_after_waits() {
    installed(|mint| {
        let mut world = World::new(mint, 3);
        access_point_on_1(&mut world);
        world.command(at(0), 1, StaCommand::Connect).unwrap();
        world.run(at(0));
        // Channel 6 in the absence at 52 ms, where the network's beacon is.
        world.advance();
        world.advance();
        world.receive(at(53), &beacon_on(6));
        // The join waits for the access point's announced move.
        let asked = advance_until(&mut world, announces);
        assert!(
            world
                .take()
                .iter()
                .any(|seen| matches!(seen, Seen::Switch(6, _)))
        );
        assert_eq!(world.arbiter.channel(), Some(channel(1)));
        // The switch is due: the port moves, and the join authenticates there.
        world.arbiter.access_point(AccessPointFact::Switches {
            target: channel(6),
            at: at(650),
        });
        world.run(at(650));
        assert_eq!(
            world.take(),
            [
                Seen::Retune(6),
                Seen::He(oer_protocols_ieee80211_contracts_lower_mac::StationHe::Off),
                Seen::Configure("bss"),
                Seen::Transmit {
                    subtype: 0x00b0,
                    on: 6
                },
            ]
        );
        // The join fails; the access point stays where it moved.
        world.answer_authentication(at(660), 1);
        assert!(world.take().contains(&Seen::Notify(StaNotice::Disconnected(
            StaDisconnectReason::AuthenticationFailed
        ))));
        assert_eq!(world.arbiter.channel(), Some(channel(6)));

        // The network is now on channel 1, where the access point was: the
        // join there is refused within the follow interval, and the station
        // asks again once it passed.
        world.command(at(700), 1, StaCommand::Connect).unwrap();
        world.run(at(700));
        advance_until(&mut world, |seen| *seen == Seen::Retune(1));
        let now = world.arbiter.poll_deadline().unwrap_or(at(760));
        world.receive(now, &beacon_on(1));
        let retried = advance_until(&mut world, announces);
        assert!(retried >= asked.saturating_add(Duration::from_secs(30)));
        assert_eq!(world.arbiter.channel(), Some(channel(6)));
        assert!(
            world
                .take()
                .iter()
                .any(|seen| matches!(seen, Seen::Switch(1, _)))
        );
    });
}

/// The Null data frame's subtype in the seen frames, with and without PM.
const NULL_ACTIVE: u16 = 0x0048;
const NULL_POWER_SAVE: u16 = 0x1048;

/// A world whose station is connected to the open network on channel 6,
/// alone on the port.
fn connected_world<'id>(mint: Mint<'id, TestPools>) -> World<'id> {
    let world = World::new(mint, 3);
    connect_open_world(world)
}

/// The access point moves its network from channel 6. To channel 11 the link goes with it. To
/// channel 36 it does not: the station leaves on channel 6, the port moves nowhere for it,
/// and it connects anew.
#[test]
fn a_link_moves_inside_its_band_and_ends_with_it() {
    let announce = |world: &mut World<'_>, target: Channel| {
        world.arbiter.upstream(
            at(40),
            UpstreamFact::SwitchAnnounced {
                target: active(target),
                mode: oer_protocols_ieee80211_wire::channel_switch::ChannelSwitchMode::Continue,
                at: at(50),
            },
        );
        world.run(at(50));
        world.take()
    };
    installed(|mint| {
        let mut world = connected_world(mint);
        let eleven = Channel::ghz2_4(11, ChannelWidth::Mhz20).unwrap();
        let seen = announce(&mut world, eleven);
        assert!(seen.contains(&Seen::Retune(11)), "{seen:?}");
        assert!(world.station.is_connected());
    });
    installed(|mint| {
        let mut world = connected_world(mint);
        let in_5ghz = Channel::ghz5(36, ChannelWidth::Mhz20).unwrap();
        let seen = announce(&mut world, in_5ghz);
        assert!(
            !seen.iter().any(|seen| matches!(seen, Seen::Retune(_))),
            "{seen:?}"
        );
        let deauthentication = Seen::Transmit {
            subtype: 0x00c0,
            on: 6,
        };
        assert!(seen.contains(&deauthentication), "{seen:?}");
        let left = StaDisconnectReason::Arbiter(LeaveReason::AnotherBand);
        assert!(
            seen.iter().any(|seen| matches!(
                seen,
                Seen::Notify(StaNotice::Disconnected(reason)) if *reason == left
            )),
            "{seen:?}"
        );
        assert!(!world.station.is_connected());
    });
}

/// A Message 1 in front of the Association Response is nobody's, whoever sent it: it is refused, the join
/// goes on, and the one behind the response is answered.
#[test]
fn a_message1_in_front_of_the_association_response_is_refused() {
    installed(|mint| {
        let mut world = World::with_security(mint, 3, personal());
        world.command(at(0), 1, StaCommand::Connect).unwrap();
        world.run(at(0));
        world.advance();
        world.receive(at(13), &wpa2_beacon());
        world.advance();
        world.answer_authentication(at(30), 0);
        world.take();
        let message1 = RsnTxFrame::<512>::message1(
            oer_protocols_ieee80211_wire::security::rsn::Akm::Psk,
            Eui48::new(LOCAL),
            oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(1),
            ANONCE,
        )
        .unwrap();
        let message1 = eapol_frame(message1.as_bytes());
        let answers = |world: &mut World<'_>| {
            let data = |seen: &Seen| matches!(seen, Seen::Transmit { subtype, .. } if subtype & 0x0c == 0x08);
            world.take().iter().any(data)
        };
        assert!(world.deliver(at(30), &message1, meta()).is_err());
        world.run(at(30));
        assert!(!answers(&mut world));
        world.receive(at(31), &association_response(0));
        world.receive(at(32), &message1);
        assert!(answers(&mut world));
    });
}

/// An open network has no keys to exchange: an EAPOL frame of its access
/// point is refused, and the station stays as it is.
#[test]
fn a_station_of_an_open_network_refuses_eapol() {
    installed(|mint| {
        let mut world = connected_world(mint);
        world.run(at(40));
        world.take();
        let message1 = RsnTxFrame::<512>::message1(
            oer_protocols_ieee80211_wire::security::rsn::Akm::Psk,
            Eui48::new(LOCAL),
            oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(1),
            ANONCE,
        )
        .unwrap();
        let refused = world.deliver(at(40), &eapol_frame(message1.as_bytes()), meta());
        assert!(matches!(
            refused,
            Err(StaRxError::Frame(
                oer_protocols_ieee80211_core_upper_mac::receive::RxDropReason::Protection
            ))
        ));
        world.run(at(40));
        assert!(matches!(
            world.station.state,
            State::Associated(Associated {
                link: Link::Open(_) | Link::Rsn(_, RsnStep::Connected(..)),
                ..
            })
        ));
        assert!(world.take().is_empty());
    });
}

fn connect_open_world<const G: usize, C: InstanceChannel<Caps = Caps>>(
    mut world: World<'_, G, C>,
) -> World<'_, G, C> {
    world.command(at(0), 1, StaCommand::Connect).unwrap();
    world.run(at(0));
    world.advance();
    world.receive(at(13), &beacon());
    world.advance();
    world.answer_authentication(at(30), 0);
    world.receive(at(31), &open_association_response());
    assert!(world.station.is_connected());
    world.take();
    world
}

#[test]
fn association_advertises_the_configured_listen_interval() {
    for beacon_intervals in [1, 13, u16::MAX] {
        installed(|mint| {
            let mut world = World::new(mint, 3);
            world.station.config.listen_interval =
                StationListenInterval::new(beacon_intervals).unwrap();
            let mut world = connect_open_world(world);
            let requests = world
                .frames
                .iter()
                .filter(|frame| frame[0] & 0xfc == 0x00)
                .collect::<Vec<_>>();
            assert_eq!(requests.len(), 1);
            assert_eq!(
                u16::from_le_bytes(requests[0][26..28].try_into().unwrap()),
                beacon_intervals
            );
            assert!(
                world.completed.iter().any(|terminal| matches!(
                    terminal.outcome,
                    StaCommandOutcome::Connected { .. }
                ))
            );
            world.command(at(40), 2, StaCommand::Disconnect).unwrap();
            world.run(at(40));
            assert!(matches!(world.station.state, State::Idle));
        });
    }
}

#[test]
fn scan_without_a_ds_element_uses_the_received_channel_configuration() {
    fn receive_observation(world: &mut World<'_>, now: Instant, received_channel: u8) {
        let mut frame = beacon().to_vec();
        // This BSS omits DS Parameter Set. Its receive metadata still carries
        // the checked channel configured when this exact frame was captured.
        frame.truncate(52);
        let other_bssid = [0x02, 0, 0, 0, 0, received_channel];
        frame[10..16].copy_from_slice(&other_bssid);
        frame[16..22].copy_from_slice(&other_bssid);
        let mut metadata = meta();
        metadata.channel = channel(received_channel).channel();
        world.deliver(now, &frame, metadata).unwrap();
        let observation = world
            .station
            .scan
            .observations()
            .find(|observation| observation.record.bssid.get() == Eui48::new(other_bssid))
            .unwrap();
        assert_eq!(observation.channel, channel(received_channel).channel());
    }
    installed(|mint| {
        let mut world = World::new(mint, 3);
        world.command(at(0), 1, StaCommand::Connect).unwrap();
        world.run(at(0));
        // A delayed observation can outlive the lease that captured it.
        receive_observation(&mut world, at(1), 6);
    });
    installed(|mint| {
        let mut world = connected_world(mint);
        world
            .command(at(40), 3, StaCommand::BackgroundScan)
            .unwrap();
        world.run(at(40));
        let away = world.advance();
        receive_observation(&mut world, away, 11);
        let home = world.advance();
        receive_observation(&mut world, home, 1);
    });
}

/// A frame of the last connection has the station's block until its end, which says nothing to the
/// connection that is.
#[test]
fn a_frame_of_the_previous_connection_holds_the_block_until_its_end_which_changes_nothing_else() {
    installed(|mint| {
        let mut world = connected_world(mint);
        // Its end comes after the station left.
        let left = LinkEpochs::new().begin();
        let old = world.out(TxPurpose::Connected(Sending::SaQuery));
        let Courier::Holds(permits) = &mut world.station.courier else {
            unreachable!()
        };
        let oer_protocols_ieee80211_core_datapath::engine::Permit::Out(tag) = &mut permits.frame
        else {
            unreachable!()
        };
        tag.epoch = left;
        world.station.epochs.begin();
        world.command(at(82), 2, StaCommand::Disconnect).unwrap();
        assert!(poll!(world, at(82)).is_none());
        world.end_transmission(at(83), old, FrameEnd::NotSent(Unsent::Stopped));
        assert!(matches!(world.station.state, State::Leave(_)));
        let farewell = given!(world, at(83), "the connection's own Deauthentication");
        assert_eq!(farewell.order().class, FrameClass::Management);
    });
}

#[test]
fn a_connected_station_scans_in_an_absence_announced_with_nulls() {
    installed(|mint| {
        let mut world = connected_world(mint);
        world
            .command(at(40), 3, StaCommand::BackgroundScan)
            .unwrap();
        world.run(at(40));
        // PM=1 first; the absence waits for its readiness and the window.
        assert_eq!(
            world.take(),
            [Seen::Transmit {
                subtype: NULL_POWER_SAVE,
                on: 6
            }]
        );
        // Its start: the port on channel 1, a scan there; then home, the
        // network's receive rules and PM=0.
        world.advance();
        assert_eq!(
            world.take(),
            [
                // Away from home the receive rules hold no BSSID: the port's
                // scan policy, without the unicast BSSID check.
                Seen::Retune(1),
                Seen::Configure("scan"),
                Seen::Transmit {
                    subtype: 0x0040,
                    on: 1
                },
            ]
        );
        world.advance();
        assert_eq!(
            world.take(),
            [
                Seen::Retune(6),
                Seen::Configure("bss"),
                Seen::Transmit {
                    subtype: NULL_ACTIVE,
                    on: 6
                },
                // Channel 6 next, the network's own: no absence, the receive
                // rules widened to the other networks, and a probe.
                // At home they keep the BSSID, and with it the check.
                Seen::Configure("bss+scan"),
                Seen::Transmit {
                    subtype: 0x0040,
                    on: 6
                },
            ]
        );
        // The dwell ends: the network's rules again, and the scan ends only
        // once the port confirmed them.
        world.switches.on(Switch::HoldConfigured);
        let now = world.advance();
        assert_eq!(world.take(), [Seen::Configure("bss")]);
        assert!(world.station.commands.poll().is_none());
        world.switches.off(Switch::HoldConfigured);
        world.run(now);
        assert!(world.take().is_empty());
        assert_eq!(
            world.completed.last().unwrap(),
            &ObservedCommandTerminal {
                request: ObservedRequest::new(3, StaCommand::BackgroundScan),
                outcome: StaCommandOutcome::BackgroundScan { interrupted: None },
            }
        );
    });
}

#[test]
fn an_undelivered_sleep_null_cancels_the_absence_and_the_station_stays() {
    installed(|mint| {
        let mut world = connected_world(mint);
        world.outcomes.push_back(FrameEnd::NotAcknowledged);
        world
            .command(at(40), 3, StaCommand::BackgroundScan)
            .unwrap();
        world.run(at(40));
        world.take();
        // No readiness: the arbiter cancels the absence at its start; the port
        // stays on channel 6, and the station wakes its access point again.
        world.advance();
        let seen = world.take();
        assert!(!seen.iter().any(|seen| matches!(seen, Seen::Retune(_))));
        assert!(seen.contains(&Seen::Transmit {
            subtype: NULL_ACTIVE,
            on: 6
        }));
    });
}

#[test]
fn an_unsent_sleep_null_is_undelivered_and_the_station_stays() {
    installed(|mint| {
        let mut world = connected_world(mint);
        // The Null's time is over before the air took it: the station hears it as undelivered.
        world.outcomes.push_back(FrameEnd::NotSent(Unsent::Over));
        world
            .command(at(40), 3, StaCommand::BackgroundScan)
            .unwrap();
        world.run(at(40));
        world.take();
        world.advance();
        let seen = world.take();
        assert!(!seen.iter().any(|seen| matches!(seen, Seen::Retune(_))));
        assert!(seen.contains(&Seen::Transmit {
            subtype: NULL_ACTIVE,
            on: 6
        }));
        assert!(world.submitted.is_empty());
    });
}

#[test]
fn an_undelivered_wake_null_is_sent_again_when_the_tim_shows_buffered_frames() {
    installed(|mint| {
        let mut world = connected_world(mint);
        world
            .command(at(40), 3, StaCommand::BackgroundScan)
            .unwrap();
        world.run(at(40));
        // Channel 1's absence; back home, the PM=0 Null is not delivered.
        world.advance();
        world.outcomes.push_back(FrameEnd::NotAcknowledged);
        world.advance();
        // Channel 6, the network's own, without an absence.
        world.advance();
        assert_eq!(
            world.completed.last(),
            Some(&ObservedCommandTerminal {
                request: ObservedRequest::new(3, StaCommand::BackgroundScan),
                outcome: StaCommandOutcome::BackgroundScan { interrupted: None },
            })
        );
        world.take();
        // The access point's beacon shows the station's association identifier
        // (0xc02a & 0x3fff = 42: octet 5, bit 2) in its TIM, a partial virtual
        // bitmap from octet 4: PM=0 again.
        let mut tim_beacon = [0_u8; 62];
        tim_beacon[..55].copy_from_slice(&beacon());
        tim_beacon[55..62].copy_from_slice(&[5, 5, 0, 1, 4, 0, 0b100]);
        world.receive(at(200), &tim_beacon);
        assert_eq!(
            world.take(),
            [Seen::Transmit {
                subtype: NULL_ACTIVE,
                on: 6
            }]
        );
    });
}

/// The WPA2 network's RSN element: CCMP-128 with PSK.
const RSN: [u8; 22] = [
    0x30, 20, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 2, 0, 0,
];
const PMK: [u8; 32] = [7; 32];
const ANONCE: oer_protocols_ieee80211_wire::eapol::Nonce =
    oer_protocols_ieee80211_wire::eapol::Nonce::new([4; 32]);

/// A beacon of the WPA2 network on channel 6.
fn wpa2_beacon() -> [u8; 77] {
    let mut frame = [0_u8; 77];
    frame[..55].copy_from_slice(&beacon());
    // ESS and Privacy.
    frame[34..36].copy_from_slice(&0x0011_u16.to_le_bytes());
    frame[55..77].copy_from_slice(&RSN);
    frame
}

/// An EAPOL frame from the access point to the station, in a data frame
/// from the DS.
fn eapol_frame(eapol: &[u8]) -> std::vec::Vec<u8> {
    let mut frame = std::vec![0_u8; 24];
    frame[0..2].copy_from_slice(&0x0208_u16.to_le_bytes());
    frame[4..10].copy_from_slice(&LOCAL);
    frame[10..16].copy_from_slice(&BSSID);
    frame[16..22].copy_from_slice(&BSSID);
    frame.extend_from_slice(&[0xaa, 0xaa, 0x03, 0, 0, 0, 0x88, 0x8e]);
    frame.extend_from_slice(eapol);
    frame
}

#[test]
fn a_const_group_capacity_builds_a_station_that_takes_a_personal_network() {
    const CAPACITY: GroupCapacity<2> = GroupCapacity::new();
    installed(|mint| {
        let mut world = World::with_builder::<2>(mint, 3, |config, resources| {
            let room = std::boxed::Box::leak(std::boxed::Box::new(MaybeUninit::uninit()));
            Station::build(room, config, resources, CAPACITY)
        });
        world.joins = test_profile(personal());
        world.command(at(0), 1, StaCommand::Connect).unwrap();
        assert_eq!(
            world.station.policy(),
            Some(StaSecurityPolicy::Wpa2AndWpa3(SaeMethods::Either))
        );
    });
}

#[test]
fn a_station_joins_a_wpa2_network_through_the_four_way_handshake() {
    for psk_only in [false, true] {
        installed(|mint| {
            use oer_protocols_ieee80211_core_security_rsn::{PtkContext, frames::RsnTxFrame};
            use oer_protocols_ieee80211_wire::security::rsn::Akm;

            let mut world = World::with_security(
                mint,
                3,
                if psk_only {
                    StaSecurity::Wpa2 {
                        pmk: Pmk::from_bytes(PMK),
                    }
                } else {
                    personal()
                },
            );
            world.command(at(0), 1, StaCommand::Connect).unwrap();
            world.run(at(0));
            world.advance();
            world.receive(at(13), &wpa2_beacon());
            world.advance();
            world.answer_authentication(at(30), 0);
            // The association response with the Privacy capability.
            world.receive(at(31), &association_response(0));
            world.take();

            // Message 1: the station answers with Message 2 in a data frame.
            let message1 = RsnTxFrame::<512>::message1(
                Akm::Psk,
                Eui48::new(LOCAL),
                oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(1),
                ANONCE,
            )
            .unwrap();
            world.receive(at(32), &eapol_frame(message1.as_bytes()));
            assert_eq!(
                world.take(),
                [Seen::Transmit {
                    subtype: 0x0008,
                    on: 6
                }]
            );

            // Message 3, with the access point's RSN element and the GTK in its
            // key data: the station installs both keys, then sends Message 4.
            let ptk = Pmk::from_bytes(PMK)
                .derive_ptk(
                    Akm::Psk,
                    PtkContext {
                        authenticator_address: Eui48::new(BSSID),
                        supplicant_address: Eui48::new(LOCAL),
                        authenticator_nonce: ANONCE,
                        supplicant_nonce: SNONCE,
                    },
                    &mut software(),
                )
                .done();
            let mut plain = std::vec::Vec::new();
            plain.extend_from_slice(&RSN);
            // The GTK KDE of key 1.
            plain.extend_from_slice(&[0xdd, 22, 0x00, 0x0f, 0xac, 0x01, 0x01, 0x00]);
            plain.extend_from_slice(&[0x99; 16]);
            plain.extend_from_slice(&[0xdd, 0]);
            let wrapped = software_wrap(ptk.kek(), &plain).unwrap();
            let message3 = RsnTxFrame::<512>::message3(
                Akm::Psk,
                Eui48::new(LOCAL),
                oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(2),
                ANONCE,
                [0; 8],
                wrapped.as_bytes(),
            )
            .unwrap()
            .authenticate(&ptk, &mut software())
            .unwrap();
            world.receive(at(33), &eapol_frame(message3.as_bytes()));
            let seen = world.take();
            assert!(matches!(seen[0], Seen::InstallPairwise(_)));
            assert_eq!(
                seen[1..],
                [
                    Seen::InstallGroup(1),
                    Seen::Transmit {
                        subtype: 0x0008,
                        on: 6
                    },
                    Seen::Notify(StaNotice::Connected {
                        bssid: oer_protocols_ieee80211_wire::address::Bssid::new(
                            oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(BSSID))
                                .unwrap()
                        )
                        .unwrap(),
                        channel: channel(6).channel(),
                        phy: oer_protocols_ieee80211_core_upper_mac::phy_mode::PhyMode::NON_HT,
                        security: LinkSecurity::Rsn {
                            akm: Akm::Psk,
                            management: FrameProtection::Unprotected,
                        },
                    }),
                ]
            );
            assert!(world.station.is_connected());

            // Leaving removes both keys before the Deauthentication.
            world.command(at(40), 2, StaCommand::Disconnect).unwrap();
            world.run(at(40));
            assert_eq!(
                world.take()[..3],
                [
                    Seen::RemoveKey,
                    Seen::RemoveKey,
                    Seen::Transmit {
                        subtype: 0x00c0,
                        on: 6
                    },
                ]
            );
        });
    }
}

/// A WPA2 world whose station holds `group_slots` group key slots, up to
/// Message 3 at 33 ms; the PTK of its handshake.
fn wpa2_associated<'id, const G: usize>(
    mint: Mint<'id, TestPools>,
) -> (
    World<'id, G>,
    oer_protocols_ieee80211_core_security_rsn::Ptk,
) {
    wpa2_associated_by::<G>(mint, &wpa2_beacon())
}

/// [`wpa2_associated`] with the access point's `beacon`.
fn wpa2_associated_by<'id, const G: usize>(
    mint: Mint<'id, TestPools>,
    beacon: &[u8],
) -> (
    World<'id, G>,
    oer_protocols_ieee80211_core_security_rsn::Ptk,
) {
    use oer_protocols_ieee80211_core_security_rsn::{PtkContext, frames::RsnTxFrame};
    use oer_protocols_ieee80211_wire::security::rsn::Akm;

    let mut world = World::with_groups::<G>(mint, 3, personal());
    world.command(at(0), 1, StaCommand::Connect).unwrap();
    world.run(at(0));
    world.advance();
    world.receive(at(13), beacon);
    world.advance();
    world.answer_authentication(at(30), 0);
    world.receive(at(31), &association_response(0));
    let message1 = RsnTxFrame::<512>::message1(
        Akm::Psk,
        Eui48::new(LOCAL),
        oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(1),
        ANONCE,
    )
    .unwrap();
    world.receive(at(32), &eapol_frame(message1.as_bytes()));
    world.take();
    let ptk = Pmk::from_bytes(PMK)
        .derive_ptk(
            Akm::Psk,
            PtkContext {
                authenticator_address: Eui48::new(BSSID),
                supplicant_address: Eui48::new(LOCAL),
                authenticator_nonce: ANONCE,
                supplicant_nonce: SNONCE,
            },
            &mut software(),
        )
        .done();
    (world, ptk)
}

/// The world of [`wpa2_associated`], connected with group key 1.
fn wpa2_connected<'id, const G: usize>(
    mint: Mint<'id, TestPools>,
) -> (
    World<'id, G>,
    oer_protocols_ieee80211_core_security_rsn::Ptk,
) {
    wpa2_connected_by::<G>(mint, &wpa2_beacon())
}

/// [`wpa2_connected`] with the access point's `beacon`.
fn wpa2_connected_by<'id, const G: usize>(
    mint: Mint<'id, TestPools>,
    beacon: &[u8],
) -> (
    World<'id, G>,
    oer_protocols_ieee80211_core_security_rsn::Ptk,
) {
    use oer_protocols_ieee80211_core_security_rsn::frames::RsnTxFrame;
    use oer_protocols_ieee80211_wire::security::rsn::Akm;

    let (mut world, ptk) = wpa2_associated_by::<G>(mint, beacon);
    let mut plain = std::vec::Vec::new();
    plain.extend_from_slice(&RSN);
    plain.extend_from_slice(&[0xdd, 22, 0x00, 0x0f, 0xac, 0x01, 0x01, 0x00]);
    plain.extend_from_slice(&[0x99; 16]);
    plain.extend_from_slice(&[0xdd, 0]);
    let wrapped = software_wrap(ptk.kek(), &plain).unwrap();
    let message3 = RsnTxFrame::<512>::message3(
        Akm::Psk,
        Eui48::new(LOCAL),
        oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(2),
        ANONCE,
        [0; 8],
        wrapped.as_bytes(),
    )
    .unwrap()
    .authenticate(&ptk, &mut software())
    .unwrap();
    world.receive(at(33), &eapol_frame(message3.as_bytes()));
    assert!(world.station.is_connected());
    world.take();
    (world, ptk)
}

#[test]
fn a_bss_closing_every_access_category_ends_the_handshake_with_its_own_reason() {
    installed(|mint| {
        use oer_protocols_ieee80211_core_security_rsn::frames::RsnTxFrame;
        use oer_protocols_ieee80211_wire::security::rsn::Akm;

        let mut world = World::with_groups::<1>(mint, 3, personal());
        world.command(at(0), 1, StaCommand::Connect).unwrap();
        world.run(at(0));
        world.advance();
        world.receive(at(13), &wpa2_beacon());
        world.advance();
        world.answer_authentication(at(30), 0);
        // Admission control mandatory in all four AC records.
        let mut wmm = wmm_element(1, 2, 10);
        for record in [10, 14, 18, 22] {
            wmm[record] |= 0x10;
        }
        world.receive(at(31), &with_element(&association_response(0), &wmm));
        world.take();
        let message1 = RsnTxFrame::<512>::message1(
            Akm::Psk,
            Eui48::new(LOCAL),
            oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(1),
            ANONCE,
        )
        .unwrap();
        world.receive(at(32), &eapol_frame(message1.as_bytes()));
        let seen = world.take();
        assert!(!world.station.is_connected());
        assert!(seen.contains(&Seen::Notify(StaNotice::Disconnected(
            StaDisconnectReason::NoAdmittedAccessCategory
        ))));
    });
}

/// A Message 2 that its link no longer takes ends the attempt as its end is told, with no wait for the
/// handshake's time: no Message 1 comes over that link again. One whose own time was over is answered
/// again as the access point asks again.
#[test]
fn a_message2_that_was_not_sent_is_heard_of_at_once() {
    let message1 = |counter| {
        let message =
            oer_protocols_ieee80211_core_security_rsn::frames::RsnTxFrame::<512>::message1(
                oer_protocols_ieee80211_wire::security::rsn::Akm::Psk,
                Eui48::new(LOCAL),
                oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(counter),
                ANONCE,
            )
            .unwrap();
        eapol_frame(message.as_bytes())
    };
    for (why, ends) in [(Unsent::NoLink, true), (Unsent::Over, false)] {
        installed(|mint| {
            let (mut world, _) = wpa2_associated::<1>(mint);
            let sent = world.eapol.len();
            world.outcomes.push_back(FrameEnd::NotSent(why));
            world.receive(at(33), &message1(2));
            assert_eq!(world.eapol.len(), sent + 1);
            assert!(world.outcomes.is_empty(), "Message 2 was not sent");
            let left = world.take().contains(&Seen::Notify(StaNotice::Disconnected(
                StaDisconnectReason::HandshakeFailed,
            )));
            assert_eq!(left, ends, "{why:?}");
            assert_eq!(
                matches!(
                    world.station.state,
                    State::Associated(Associated {
                        link: Link::Rsn(_, RsnStep::Handshake(_)),
                        ..
                    })
                ),
                !ends
            );
            if !ends {
                world.receive(at(34), &message1(3));
                assert_eq!(world.eapol.len(), sent + 2);
            }
        });
    }
}

#[test]
fn m4_refused_before_admission_never_completes_the_handshake() {
    installed(|mint| {
        use oer_protocols_ieee80211_core_security_rsn::frames::RsnTxFrame;
        use oer_protocols_ieee80211_wire::security::rsn::Akm;

        let (mut world, ptk) = wpa2_associated::<2>(mint);
        let mut plain = Vec::new();
        plain.extend_from_slice(&RSN);
        plain.extend_from_slice(&[0xdd, 22, 0x00, 0x0f, 0xac, 0x01, 0x01, 0x00]);
        plain.extend_from_slice(&[0x99; 16]);
        plain.extend_from_slice(&[0xdd, 0]);
        let wrapped = software_wrap(ptk.kek(), &plain).unwrap();
        let message3 = RsnTxFrame::<512>::message3(
            Akm::Psk,
            Eui48::new(LOCAL),
            oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(2),
            ANONCE,
            [0; 8],
            wrapped.as_bytes(),
        )
        .unwrap()
        .authenticate(&ptk, &mut software())
        .unwrap();
        world.outcomes.push_back(FrameEnd::NotSent(Unsent::NoLink));
        world.receive(at(33), &eapol_frame(message3.as_bytes()));
        let seen = world.take();
        assert!(!world.station.is_connected());
        assert!(
            !seen
                .iter()
                .any(|event| matches!(event, Seen::Notify(StaNotice::Connected { .. })))
        );
        assert!(seen.contains(&Seen::Notify(StaNotice::Disconnected(
            StaDisconnectReason::HandshakeFailed
        ))));
        assert_eq!(
            seen.iter()
                .filter(|event| matches!(event, Seen::RemoveKey))
                .count(),
            2
        );
    });
}

#[test]
fn a_wpa2_gtk_kde_with_id_zero_uses_a_group_slot() {
    installed(|mint| {
        use oer_protocols_ieee80211_core_security_rsn::frames::RsnTxFrame;
        use oer_protocols_ieee80211_wire::security::rsn::Akm;

        let (mut world, ptk) = wpa2_associated::<1>(mint);
        let mut plain = Vec::from(RSN);
        // GTK KDE from Wireshark wpa2-psk-mfp frame 8, with KeyID
        // changed from 1 to 0 (IEEE 802.11-2024, 12.7.2). The unmodified
        // recorded M3 and its MIC are checked in rsn/frames/captured_m3.rs.
        plain.extend_from_slice(&[0xdd, 22, 0x00, 0x0f, 0xac, 0x01, 0x00, 0x00]);
        plain.extend_from_slice(&[
            0x70, 0xcd, 0xbf, 0x2e, 0x5b, 0xc0, 0xca, 0x22, 0xe5, 0x39, 0x30, 0x81, 0x8a, 0x5d,
            0x80, 0xe4,
        ]);
        plain.extend_from_slice(&[0xdd, 0]);
        let wrapped = software_wrap(ptk.kek(), &plain).unwrap();
        let message3 = RsnTxFrame::<512>::message3(
            Akm::Psk,
            Eui48::new(LOCAL),
            oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(2),
            ANONCE,
            [9, 0, 0, 0, 0, 0, 0, 0],
            wrapped.as_bytes(),
        )
        .unwrap()
        .authenticate(&ptk, &mut software())
        .unwrap();
        world.receive(at(33), &eapol_frame(message3.as_bytes()));
        assert!(world.station.is_connected());
        assert!(world.take().contains(&Seen::InstallGroup(0)));
        // Its frames are received above the Key RSC of the message.
        assert_eq!(world.group_keys[0].received, 9);
        assert_eq!(world.groups(), [(0, 0x70)]);
        world.command(at(34), 2, StaCommand::Disconnect).unwrap();
        world.run(at(34));
        assert_eq!(world.station.keys.pairwise, PairwiseKey::None);
        assert_eq!(world.groups(), []);
    });
}

/// Group Message 1 of key `key_id` with replay counter `replay`.
fn group_message1(
    ptk: &oer_protocols_ieee80211_core_security_rsn::Ptk,
    replay: u64,
    key_id: u8,
) -> std::vec::Vec<u8> {
    use oer_protocols_ieee80211_core_security_rsn::frames::RsnTxFrame;
    use oer_protocols_ieee80211_wire::security::rsn::Akm;

    let mut plain = std::vec::Vec::new();
    plain.extend_from_slice(&[0xdd, 22, 0x00, 0x0f, 0xac, 0x01, key_id, 0x00]);
    plain.extend_from_slice(&[0x77; 16]);
    plain.extend_from_slice(&[0xdd, 0, 0, 0, 0, 0, 0, 0]);
    let wrapped = software_wrap(ptk.kek(), &plain).unwrap();
    let message = RsnTxFrame::<512>::group_message1(
        Akm::Psk,
        Eui48::new(LOCAL),
        oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(replay),
        [0; 8],
        wrapped.as_bytes(),
    )
    .unwrap()
    .authenticate(ptk, &mut software())
    .unwrap();
    protected_received(eapol_frame(message.as_bytes()), replay)
}

#[test]
fn a_new_group_key_retains_the_old_installation_after_group_message_2() {
    installed(|mint| {
        let (mut world, ptk) = wpa2_connected::<2>(mint);
        world.receive_verified(at(50), &group_message1(&ptk, 3, 2));
        assert_eq!(
            world.take(),
            [
                Seen::InstallGroup(2),
                Seen::Transmit {
                    subtype: 0x0008,
                    on: 6
                },
            ]
        );
        assert!(world.station.is_connected());
        assert_eq!(world.groups(), [(1, 0x99), (2, 0x77)]);
    });
}

/// A group key told again under a new message is not installed again: what it says was sent
/// under the key since is taken alone, and only when that is more.
#[test]
fn a_group_key_told_again_raises_its_counter_alone() {
    installed(|mint| {
        let (mut world, ptk) = wpa2_connected::<2>(mint);
        world.take();
        let mut replay = 2;
        let mut told = |world: &mut World<'_>, used: u8| {
            replay += 1;
            let sequence = [used, 0, 0, 0, 0, 0, 0, 0];
            world.receive_verified(at(50), &message3_from(&ptk, replay, 1, 0x99, sequence));
            let mut seen = world.take();
            seen.retain(|seen| !matches!(seen, Seen::Transmit { .. }));
            seen
        };
        assert_eq!(told(&mut world, 7), [Seen::RaiseGroup(1, 7)]);
        assert_eq!(told(&mut world, 7), []);
        assert_eq!(told(&mut world, 3), []);
        assert_eq!(told(&mut world, 8), [Seen::RaiseGroup(1, 8)]);
        assert_eq!(world.groups(), [(1, 0x99)]);
    });
}

#[test]
fn the_station_says_it_associated_before_the_handshakes_first_message() {
    installed(|mint| {
        let (world, _) = wpa2_connected::<2>(mint);
        // After the Association Request, before Message 2.
        let (sent, peer) = world.associated.expect("the station associated");
        let subtype = |frame: &Vec<u8>| u16::from_le_bytes([frame[0], frame[1]]) & 0x00fc;
        assert_eq!(subtype(&world.frames[sent - 1]), 0x0000);
        assert_eq!(subtype(&world.frames[sent]), 0x0008);
        assert_eq!(peer.metric, METRIC);
    });
}

#[test]
fn the_handshakes_eapol_goes_unprotected_and_group_message_2_under_the_pairwise_key() {
    installed(|mint| {
        let (mut world, ptk) = wpa2_connected::<2>(mint);
        // Messages 2 and 4 of the four-way handshake: no key, no Protected bit.
        assert_eq!(world.eapol, [(false, false), (false, false)]);
        world.receive_verified(at(50), &group_message1(&ptk, 3, 2));
        // Group Message 2, once connected: under the pairwise key, with the
        // Protected bit and the CCMP header's room.
        assert_eq!(world.eapol[2..], [(true, true)]);
    });
}

/// On a BSS with QoS EAPOL under the key is Data of its TID, whose numbers the engine gives it.
#[test]
fn eapol_under_the_key_is_data_of_tid_7_on_a_bss_with_qos() {
    installed(|mint| {
        // A QoS BSS: the beacon advertises WMM.
        let mut beacon = wpa2_beacon().to_vec();
        beacon.extend_from_slice(&[0xdd, 7, 0x00, 0x50, 0xf2, 0x02, 0x00, 0x01, 0x00]);
        let (mut world, ptk) = wpa2_connected_by::<2>(mint, &beacon);
        world.switches.on(Switch::HoldTransmissions);
        world.receive_verified(at(50), &group_message1(&ptk, 3, 2));
        let [Out::Frame(message2)] = &mut world.submitted[..] else {
            panic!("Group Message 2 went");
        };
        assert_eq!(
            message2.order().class,
            FrameClass::Eapol(WmmUserPriority::UP7, PeerQos::Qos)
        );
        assert_eq!(message2.order().sealed, FrameProtection::Protected);
        assert_eq!((message2.mpdu()[0], message2.mpdu()[24] & 0x0f), (0x88, 7));
    });
}

/// The new key takes the only place once the last one left it.
#[test]
fn a_single_group_slot_is_freed_before_the_new_key_takes_it() {
    installed(|mint| {
        let (mut world, ptk) = wpa2_connected::<1>(mint);
        world.receive_verified(at(50), &group_message1(&ptk, 3, 2));
        assert_eq!(
            world.take(),
            [
                Seen::RemoveKey,
                Seen::InstallGroup(2),
                Seen::Transmit {
                    subtype: 0x0008,
                    on: 6
                },
            ]
        );
        assert!(world.station.is_connected());
        world.command(at(51), 2, StaCommand::Disconnect).unwrap();
        world.run(at(51));
        assert!(world.no_keys());
    });
}

/// A key installed again would be received from its beginning again: the
/// same material under its ID is answered and not written.
#[test]
fn identical_gtk_material_keeps_its_installation() {
    installed(|mint| {
        let (mut world, ptk) = wpa2_connected::<2>(mint);
        world.receive_verified(at(50), &group_message1(&ptk, 3, 2));
        world.take();
        world.receive_verified(at(51), &group_message1(&ptk, 4, 2));
        assert_eq!(
            world.seen,
            [Seen::Transmit {
                subtype: 0x0008,
                on: 6
            }],
            "an unchanged GTK immediately advances Install to Send in the same action poll",
        );
        assert_eq!(world.groups(), [(1, 0x99), (2, 0x77)]);
    });
}

#[test]
fn a_handshake_that_times_out_deauthenticates_with_its_reason() {
    installed(|mint| {
        let (mut world, _) = wpa2_associated::<2>(mint);
        // No Message 3: the handshake's deadline passes.
        world.advance();
        assert_eq!(
            world.deauthentications,
            [ReasonCode::FOUR_WAY_HANDSHAKE_TIMEOUT]
        );
        assert!(world.take().contains(&Seen::Notify(StaNotice::Disconnected(
            StaDisconnectReason::HandshakeFailed
        ))));
    });
}

#[test]
fn a_message_3_whose_key_data_does_not_unwrap_deauthenticates() {
    installed(|mint| {
        use oer_protocols_ieee80211_core_security_rsn::frames::RsnTxFrame;
        use oer_protocols_ieee80211_wire::security::rsn::Akm;

        let (mut world, ptk) = wpa2_associated::<2>(mint);
        let message3 = RsnTxFrame::<512>::message3(
            Akm::Psk,
            Eui48::new(LOCAL),
            oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(2),
            ANONCE,
            [0; 8],
            &[0x55; 24],
        )
        .unwrap()
        .authenticate(&ptk, &mut software())
        .unwrap();
        world.receive(at(33), &eapol_frame(message3.as_bytes()));
        assert_eq!(world.deauthentications, [ReasonCode::UNSPECIFIED]);
    });
}

/// The elements of Message 3 are not those of the beacon: the access point is told that, by its own code.
#[test]
fn a_first_message_3_with_other_elements_deauthenticates_by_its_code() {
    installed(|mint| {
        use oer_protocols_ieee80211_core_security_rsn::frames::RsnTxFrame;
        use oer_protocols_ieee80211_wire::security::rsn::Akm;

        let (mut world, ptk) = wpa2_associated::<2>(mint);
        let mut plain = Vec::from(RSN);
        plain[20] ^= 1;
        plain.extend_from_slice(&[0xdd, 22, 0x00, 0x0f, 0xac, 0x01, 1, 0x00]);
        plain.extend_from_slice(&[0x99; 16]);
        plain.extend_from_slice(&[0xdd, 0]);
        let wrapped = software_wrap(ptk.kek(), &plain).unwrap();
        let message3 = RsnTxFrame::<512>::message3(
            Akm::Psk,
            Eui48::new(LOCAL),
            oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(2),
            ANONCE,
            [0; 8],
            wrapped.as_bytes(),
        )
        .unwrap()
        .authenticate(&ptk, &mut software())
        .unwrap();
        world.receive(at(33), &eapol_frame(message3.as_bytes()));
        assert_eq!(
            world.deauthentications,
            [ReasonCode::HANDSHAKE_ELEMENT_MISMATCH]
        );
    });
}

#[test]
fn the_access_points_deauthentication_is_not_answered_with_one() {
    installed(|mint| {
        let (mut world, _) = wpa2_connected::<2>(mint);
        let mut deauthentication = [0_u8; 26];
        deauthentication[0..2].copy_from_slice(&0x00c0_u16.to_le_bytes());
        deauthentication[4..10].copy_from_slice(&LOCAL);
        deauthentication[10..16].copy_from_slice(&BSSID);
        deauthentication[16..22].copy_from_slice(&BSSID);
        deauthentication[24..26].copy_from_slice(&7_u16.to_le_bytes());
        world.receive(at(50), &deauthentication);
        let seen = world.take();
        // Both keys removed, no Deauthentication back.
        assert_eq!(
            seen.iter().filter(|seen| **seen == Seen::RemoveKey).count(),
            2
        );
        assert!(world.deauthentications.is_empty());
        assert!(seen.contains(&Seen::Notify(StaNotice::Disconnected(
            StaDisconnectReason::Peer {
                reason_code: oer_protocols_ieee80211_wire::status::ReasonCode::INVALID_CLASS3_FRAME
            }
        ))));
    });
}

#[test]
fn disconnects_to_other_receivers_never_end_handshake_or_connection() {
    for connected in [false, true] {
        for subtype in [0xa0, 0xc0] {
            installed(|mint| {
                let (mut world, _) = if connected {
                    wpa2_connected::<2>(mint)
                } else {
                    wpa2_associated::<2>(mint)
                };
                world.take();
                let mut base = [0; 26];
                base[0] = subtype;
                base[4..10].copy_from_slice(&LOCAL);
                base[10..16].copy_from_slice(&BSSID);
                base[16..22].copy_from_slice(&BSSID);
                base[24..26].copy_from_slice(&7_u16.to_le_bytes());
                for (offset, byte) in [(4, 4), (4, 1), (10, 4), (16, 4), (1, 0x40)] {
                    let mut frame = base;
                    frame[offset] = byte;
                    // Even descriptor integrity evidence cannot turn a
                    // protected body into unprotected management admission.
                    world.deliver(at(50), &frame, verified_meta()).unwrap();
                    world.run(at(50));
                    assert!(matches!(world.station.state, State::Associated(_)));
                    assert_eq!(world.station.is_connected(), connected);
                    assert!(world.take().is_empty());
                }
                world.receive(at(50), &base[..25]);
                assert!(world.take().is_empty());
                assert!(matches!(world.station.state, State::Associated(_)));
            });
        }
    }
}

#[test]
fn local_or_broadcast_disconnect_from_selected_bss_ends_the_link() {
    for connected in [false, true] {
        for receiver in [LOCAL, [0xff; 6]] {
            for subtype in [0xa0, 0xc0] {
                installed(|mint| {
                    let (mut world, _) = if connected {
                        wpa2_connected::<2>(mint)
                    } else {
                        wpa2_associated::<2>(mint)
                    };
                    world.take();
                    let mut frame = [0; 26];
                    frame[0] = subtype;
                    frame[4..10].copy_from_slice(&receiver);
                    frame[10..16].copy_from_slice(&BSSID);
                    frame[16..22].copy_from_slice(&BSSID);
                    frame[24..26].copy_from_slice(&7_u16.to_le_bytes());
                    world.receive(at(50), &frame);
                    assert!(world.no_keys());
                    assert!(world.deauthentications.is_empty());
                    assert!(world.take().contains(&Seen::Notify(StaNotice::Disconnected(
                        StaDisconnectReason::Peer { reason_code: oer_protocols_ieee80211_wire::status::ReasonCode::INVALID_CLASS3_FRAME }
                    ))));
                });
            }
        }
    }
}

#[test]
fn leaving_on_request_deauthenticates_as_leaving() {
    installed(|mint| {
        let (mut world, _) = wpa2_connected::<2>(mint);
        world.command(at(50), 2, StaCommand::Disconnect).unwrap();
        world.run(at(50));
        assert_eq!(world.deauthentications, [ReasonCode::DEAUTH_LEAVING]);
    });
}

/// A beacon of the open network from `bssid` on the channel `number`.
fn beacon_from(bssid: [u8; 6], number: u8) -> [u8; 55] {
    let mut frame = beacon_on(number);
    frame[10..16].copy_from_slice(&bssid);
    frame[16..22].copy_from_slice(&bssid);
    frame
}

/// The network on channel 1, where the access point beside the station
/// runs, at `beside` dBm and on channel 6 at -56 dBm: the channel the join
/// goes to, and whether the access point announces a move.
fn joined_beside<'id>(mint: Mint<'id, TestPools>, beside: i8) -> (u8, bool) {
    let mut world = World::new(mint, 3);
    access_point_on_1(&mut world);
    world.command(at(0), 1, StaCommand::Connect).unwrap();
    world.run(at(0));
    world.rssi = beside;
    world.receive(at(1), &beacon_from([2, 0, 0, 0, 0, 0xbb], 1));
    world.advance();
    world.advance();
    world.rssi = -56;
    world.receive(at(53), &beacon_from(BSSID, 6));
    let now = advance_until(&mut world, |seen| {
        matches!(
            seen,
            Seen::Transmit {
                subtype: 0x00b0,
                ..
            }
        ) || announces(seen)
    });
    let _ = now;
    let seen = world.take();
    let announced = seen.iter().any(announces);
    let on = seen
        .iter()
        .find_map(|seen| match seen {
            Seen::Transmit {
                subtype: 0x00b0,
                on,
            } => Some(*on),
            _ => None,
        })
        .unwrap_or(6);
    (on, announced)
}

#[test]
fn a_candidate_on_the_access_points_channel_wins_within_the_margin() {
    installed(|mint| {
        // 4 dB weaker: within 6 dB, the join stays on the access point's
        // channel and nothing moves.
        assert_eq!(joined_beside(mint, -60), (1, false));
    });
    installed(|mint| {
        // 14 dB weaker: the strongest wins, and the access point announces its
        // move.
        assert_eq!(joined_beside(mint, -70), (6, true));
    });
}

/// The keys of Message 3 go to the engine with Message 4 alone: a station that leaves while the
/// frame before that is out has given it none, and says its farewell open.
#[test]
fn a_link_that_ends_before_message_4_went_has_no_key() {
    installed(|mint| {
        let (mut world, ptk) = wpa2_associated::<2>(mint);
        let before = world.out(TxPurpose::HandshakeResponse);
        world.receive(at(33), &retry_message3(&ptk, 2, 0x99));
        world.command(at(34), 2, StaCommand::Disconnect).unwrap();
        world.run(at(34));
        assert!(world.link.is_none());
        assert!(matches!(world.station.state, State::Leave(_)));
        assert!(world.command_credits.connect.is_none());
        let sent = world.frames.len();
        world.end_transmission(at(35), before, FrameEnd::Delivered);
        world.run(at(35));
        assert_eq!(world.frames[sent][..2], [0xc0, 0]);
        assert!(world.no_keys());
        assert!(matches!(world.station.state, State::Idle));
        let keys = |seen: &Seen| {
            matches!(
                seen,
                Seen::InstallPairwise(_) | Seen::InstallGroup(_) | Seen::RemoveKey
            )
        };
        assert!(!world.seen.iter().any(keys));
        world.command(at(36), 1, StaCommand::Connect).unwrap();
        assert!(connection(&world.station.state, &world.station.epochs).is_some());
    });
}

/// The end of a rule that was being set as the station left completes no step of its leave: that
/// waits for the end of its own stop, which it gave without waiting.
#[test]
fn the_end_of_an_old_rule_does_not_complete_a_leave() {
    installed(|mint| {
        let mut world = World::new(mint, 2);
        world.switches.on(Switch::HoldConfigured);
        world.command(at(0), 1, StaCommand::Connect).unwrap();
        world.run(at(0));
        // The scan's rules are being set.
        assert!(world.switches.take(Switch::Configuring));
        world.command(at(1), 2, StaCommand::Disconnect).unwrap();
        world.run(at(1));
        assert!(world.seen.contains(&Seen::Configure("off")));
        assert!(world.switches.take(Switch::Stopping));
        world.input(at(2), configured());
        world.run(at(2));
        assert!(matches!(world.station.state, State::Leave(_)));
        world.input(at(3), stopped());
        world.run(at(3));
        assert!(matches!(world.station.state, State::Idle));
    });
}

#[test]
fn authentication_transmitter_is_station() {
    installed(|mint| {
        let world = connected_world(mint);
        let auth = world.frames.iter().find(|frame| frame[0] == 0xb0).unwrap();
        assert_eq!(u16::from_le_bytes([auth[0], auth[1]]) & !0x0800, 0x00b0);
        assert_eq!(&auth[4..10], &BSSID);
        assert_eq!(&auth[10..16], &LOCAL);
        assert_eq!(&auth[16..22], &BSSID);
        assert!(answer_authentication(auth, 0).is_some());
        for offset in [4, 10, 16] {
            let mut malformed = auth.clone();
            malformed[offset] ^= 2;
            assert!(answer_authentication(&malformed, 0).is_none());
        }
    });
}

#[test]
fn leave_without_lease_reports_before_waiting() {
    installed(|mint| {
        let mut world = World::new(mint, 3);
        world.command(at(0), 1, StaCommand::Connect).unwrap();
        world.command(at(0), 2, StaCommand::Disconnect).unwrap();
        let Some(StaAction::Command(StationCommand::Stop(_))) = poll!(world, at(0)) else {
            panic!("disconnect first disables reception");
        };
        world.input(at(0), stopped());
        for (correlation, outcome) in [
            (
                1,
                StaCommandOutcome::ConnectFailed(StaDisconnectReason::Requested),
            ),
            (
                2,
                StaCommandOutcome::Disconnected(StaDisconnectReason::Requested),
            ),
        ] {
            let Some(StaAction::CommandCompleted(terminal)) = poll!(world, at(0)) else {
                panic!()
            };
            assert_eq!(terminal.request.correlation(), correlation);
            assert_eq!(terminal.outcome, outcome);
        }
        assert!(matches!(
            poll!(world, at(0)),
            Some(StaAction::Notify(StaNotice::Disconnected(
                StaDisconnectReason::Requested
            )))
        ));
        assert!(poll!(world, at(0)).is_none());
        assert!(world.station.poll_deadline().is_none());
    });
}

/// A farewell waits for the frame before it, which has the station's one block and ends by its
/// own time at the latest.
#[test]
fn a_farewell_goes_behind_the_frame_that_is_out() {
    installed(|mint| {
        let mut world = connect_open_world(World::with_groups::<1>(mint, 3, StaSecurity::Open));
        let query = world.out(TxPurpose::Connected(Sending::SaQuery));
        world.command(at(50), 2, StaCommand::Disconnect).unwrap();
        assert!(poll!(world, at(50)).is_none());
        world.end_transmission(at(51), query, FrameEnd::NotSent(Unsent::Over));
        let farewell = given!(world, at(51), "the Deauthentication");
        assert_eq!(
            farewell.order().until,
            at(51).saturating_add(LIFETIME.get())
        );
        world.transmitted(farewell);
        world.run(at(51));
        assert_eq!(world.deauthentications, [ReasonCode::DEAUTH_LEAVING]);
        assert!(world.take().contains(&Seen::Notify(StaNotice::Disconnected(
            StaDisconnectReason::Requested
        ))));
    });
}

#[test]
fn disconnect_during_an_absence_sends_deauthentication_only_after_returning_home() {
    installed(|mint| {
        let mut world = connected_world(mint);
        world
            .command(at(40), 3, StaCommand::BackgroundScan)
            .unwrap();
        world.run(at(40));
        let now = world.advance();
        assert_eq!(world.port.on.channel().number(), 1);
        world.take();
        world.command(now, 2, StaCommand::Disconnect).unwrap();
        world.run(now);
        assert!(
            world.take().is_empty(),
            "no leave frame or configuration while away"
        );
        world.advance();
        let seen = world.take();
        assert!(seen.contains(&Seen::Transmit {
            subtype: 0x00c0,
            on: 6
        }));
        assert!(!seen.contains(&Seen::Transmit {
            subtype: 0x00c0,
            on: 1
        }));
        assert!(seen.contains(&Seen::Notify(StaNotice::Disconnected(
            StaDisconnectReason::Requested
        ))));
    });
}

#[test]
fn associated_is_the_first_action_after_the_association_response() {
    for protected in [false, true] {
        installed(|mint| {
            let security = if protected {
                personal()
            } else {
                StaSecurity::Open
            };
            let mut world = World::with_security(mint, 3, security);
            world.command(at(0), 1, StaCommand::Connect).unwrap();
            world.run(at(0));
            world.advance();
            if protected {
                world.receive(at(13), &wpa2_beacon());
            } else {
                world.receive(at(13), &beacon());
            }
            world.advance();
            world.answer_authentication(at(30), 0);
            let response = if protected {
                association_response(0)
            } else {
                open_association_response()
            };
            world.deliver(at(31), &response, meta()).unwrap();
            assert!(matches!(
                poll!(world, at(31)),
                Some(StaAction::Associated(_))
            ));
            if protected {
                // The link is next, before any key.
                assert!(world.link.is_none());
                assert!(poll!(world, at(31)).is_none());
                assert_eq!(world.link_actions, [LinkSeen::HandOver]);
                assert!(matches!(
                    world.station.state,
                    State::Associated(Associated {
                        link: Link::Rsn(_, RsnStep::Handshake(_)),
                        ..
                    })
                ));
                assert!(
                    world.station.poll_deadline().is_some(),
                    "waiting for M1 has a deadline"
                );
            } else {
                assert!(matches!(
                    poll!(world, at(31)),
                    Some(StaAction::CommandCompleted(StaCommandTerminal {
                        outcome: StaCommandOutcome::Connected { .. },
                        ..
                    }))
                ));
                assert!(matches!(
                    poll!(world, at(31)),
                    Some(StaAction::Notify(StaNotice::Connected { .. }))
                ));
            }
        });
    }
}

/// The Open System authentication of a station that joins.
fn authentication<'w, const G: usize>(world: &'w World<'_, G>) -> &'w StaOpenAuthentication {
    let State::Join(Join {
        step: JoinStep::Authenticate(authentication, _),
        ..
    }) = &world.station.state
    else {
        panic!("it authenticates");
    };
    authentication
}

#[test]
fn irrelevant_management_while_authentication_waits_for_its_frame_preserves_join() {
    installed(|mint| {
        let mut world = World::new(mint, 3);
        world.command(at(0), 1, StaCommand::Connect).unwrap();
        world.run(at(0));
        world.advance();
        world.receive(at(13), &beacon());
        world.switches.on(Switch::HoldConfigured);
        let now = world.advance();
        assert!(world.switches.take(Switch::Configuring));
        // A frame of an earlier attempt is still out.
        let earlier = world.out(TxPurpose::Authentication);
        world.input(now, configured());
        assert!(poll!(world, now).is_none());
        assert!(matches!(world.station.state, State::Join(_)));
        assert!(poll!(world, now).is_none());
        let mut probe = beacon();
        probe[0] = 0x50;
        let mut foreign_auth = crate::join::test_support::authentication_response(0);
        foreign_auth[4..10].copy_from_slice(&[2, 0, 0, 0, 0, 0x7a]);
        for input in [&beacon()[..], &probe[..], &foreign_auth[..]] {
            world.deliver(now, input, meta()).unwrap();
            assert!(authentication(&world).owes_request());
            assert!(poll!(world, now).is_none());
        }
        world.end_transmission(now, earlier, FrameEnd::NotAcknowledged);
        let first = given!(world, now, "the frame's end continues the unsent attempt");
        assert!(authentication(&world).request_out());
        // Waiting took no attempt: two are left.
        world.end_transmission(now, first, FrameEnd::NotAcknowledged);
        for _ in 0..2 {
            let again = given!(world, now, "the next attempt");
            world.end_transmission(now, again, FrameEnd::NotAcknowledged);
        }
        world.switches.off(Switch::HoldConfigured);
        world.run(now);
        assert!(world.take().contains(&Seen::Notify(StaNotice::Disconnected(
            StaDisconnectReason::AuthenticationFailed
        ))));
    });
}

#[test]
fn association_waits_for_its_frame_without_consuming_a_request() {
    installed(|mint| {
        let mut world = connected_world(mint);
        // An association request is still out.
        let earlier = world.out(TxPurpose::Association);
        let observation = *world.station.scan.observations().next().unwrap();
        let access_point = observation.record;
        let join = || Join {
            overriding: crate::scan::Overriding::Nothing,
            rsn: select_association_rsn(&access_point, world.station.policy().unwrap()).unwrap(),
            access_point: oer_protocols_ieee80211_wire::scan::JoinRecord::of(&access_point),
            erp: observation.erp,
            channel: world.station.config.channels.first.channel,
            phy: NegotiatedPhy::NonHt,
            power: test_he_power().power_capability,
            step: JoinStep::Associate(
                StaAssociationRuntime::new(
                    oer_protocols_ieee80211_wire::address::OwnAddress::new(
                        oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(LOCAL))
                            .unwrap(),
                    ),
                    oer_protocols_ieee80211_wire::address::Bssid::new(
                        oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(BSSID))
                            .unwrap(),
                    )
                    .unwrap(),
                    oer_protocols_ieee80211_wire::security::LinkProtection::Open,
                    &crate::policy::tests::VALUES.association,
                ),
                AssociationKey::Open,
            ),
        };
        world.station.state = State::Join(join());
        // The fixture's link is the connected station's: this join has none.
        world.station.link = LinkCustody::None;
        assert!(poll!(world, at(100)).is_none());
        world.end_transmission(at(100), earlier, FrameEnd::NotAcknowledged);
        let first = given!(world, at(100), "the frame's end resumes the first request");
        assert_eq!(first.order().until, at(1100));
        // Waiting took no request: two are left behind it. One that nobody heard goes again at once.
        world.end_transmission(at(110), first, FrameEnd::NotAcknowledged);
        let second = given!(world, at(110), "the second request");
        // One that was heard has its time, and a tick within changes nothing.
        world.end_transmission(at(120), second, FrameEnd::Delivered);
        world.input(at(320), StaInput::Tick);
        assert!(poll!(world, at(320)).is_none());
        assert_eq!(world.station.poll_deadline(), Some(at(1120)));
        world.input(at(1120), StaInput::Tick);
        let third = given!(world, at(1120), "the third request");
        world.end_transmission(at(1121), third, FrameEnd::NotAcknowledged);
        let Some(StaAction::Command(StationCommand::Stop(_))) = poll!(world, at(1121)) else {
            panic!("the association must leave behind its last request")
        };
        world.input(at(1121), stopped());
        world.run(at(1121));
        assert_eq!(
            world
                .take()
                .iter()
                .filter(|event| matches!(
                    event,
                    Seen::Notify(StaNotice::Disconnected(
                        StaDisconnectReason::AssociationFailed
                    ))
                ))
                .count(),
            1
        );
    });
}

#[test]
fn handshake_deadline_covers_every_message_key_and_tx_wait() {
    use oer_protocols_ieee80211_core_security_rsn::{PtkContext, frames::RsnTxFrame};
    use oer_protocols_ieee80211_wire::security::rsn::Akm;
    for point in 0..6 {
        installed(|mint| {
            let mut world = World::with_security(mint, 3, personal());
            world.command(at(0), 1, StaCommand::Connect).unwrap();
            world.run(at(0));
            world.advance();
            world.receive(at(13), &wpa2_beacon());
            world.advance();
            world.answer_authentication(at(30), 0);
            world.receive(at(31), &association_response(0));
            let message1 = RsnTxFrame::<512>::message1(
                Akm::Psk,
                Eui48::new(LOCAL),
                oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(1),
                ANONCE,
            )
            .unwrap();
            let _ = world.deliver(at(32), &eapol_frame(message1.as_bytes()), meta());
            // A frame handed out stays out until the world ends it.
            if point >= 1 {
                let tx = given!(world, at(32), "M2");
                world.transmitted(tx);
            }
            if point >= 2 {
                world.end_transmissions(at(32));
            }
            if point >= 3 {
                let ptk = Pmk::from_bytes(PMK)
                    .derive_ptk(
                        Akm::Psk,
                        PtkContext {
                            authenticator_address: Eui48::new(BSSID),
                            supplicant_address: Eui48::new(LOCAL),
                            authenticator_nonce: ANONCE,
                            supplicant_nonce: SNONCE,
                        },
                        &mut software(),
                    )
                    .done();
                let mut plain = RSN.to_vec();
                plain.extend_from_slice(&[0xdd, 22, 0, 0x0f, 0xac, 1, 1, 0]);
                plain.extend_from_slice(&[0x99; 16]);
                plain.extend_from_slice(&[0xdd, 0]);
                let wrapped = software_wrap(ptk.kek(), &plain).unwrap();
                let message3 = RsnTxFrame::<512>::message3(
                    Akm::Psk,
                    Eui48::new(LOCAL),
                    oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(2),
                    ANONCE,
                    [0; 8],
                    wrapped.as_bytes(),
                )
                .unwrap()
                .authenticate(&ptk, &mut software())
                .unwrap();
                let _ = world.deliver(at(33), &eapol_frame(message3.as_bytes()), meta());
            }
            // Message 3's key data was unwrapped in its receive.
            if point >= 4 {
                assert_eq!(world.unwraps(), 1);
            }
            if point >= 5 {
                let tx = given!(world, at(33), "M4");
                world.transmitted(tx);
            }
            assert_eq!(
                world.station.poll_deadline(),
                Some(at(6032)),
                "handshake step {point}"
            );
            world.input(at(6032), StaInput::Tick);
            assert!(
                matches!(world.station.state, State::Leave(_)),
                "step {point} must expire"
            );
            assert!(world.station.poll_deadline().is_none());
            world.run(at(6032));
            world.input(at(6033), StaInput::Tick);
            world.run(at(6033));
            assert!(world.no_keys());
            let seen = world.take();
            assert_eq!(
                seen.iter()
                    .filter(|event| matches!(
                        event,
                        Seen::Notify(StaNotice::Disconnected(
                            StaDisconnectReason::HandshakeFailed
                        ))
                    ))
                    .count(),
                1
            );
            assert!(
                !seen
                    .iter()
                    .any(|event| matches!(event, Seen::Notify(StaNotice::Connected { .. })))
            );
        });
    }
}

/// A key that signs a message no test reads.
fn any_ptk() -> oer_protocols_ieee80211_core_security_rsn::Ptk {
    use oer_protocols_ieee80211_core_security_rsn::PtkContext;
    Pmk::from_bytes(PMK)
        .derive_ptk(
            oer_protocols_ieee80211_wire::security::rsn::Akm::Psk,
            PtkContext {
                authenticator_address: Eui48::new(BSSID),
                supplicant_address: Eui48::new(LOCAL),
                authenticator_nonce: Nonce::new([1; 32]),
                supplicant_nonce: Nonce::new([2; 32]),
            },
            &mut software(),
        )
        .done()
}

/// Each of the station's frames waits for the one block, whatever the frame that has it is for, and
/// says what it is, who seals it and until when it goes.
#[test]
fn every_encoder_waits_for_the_block_and_orders_its_frame() {
    const OPEN: FrameProtection = FrameProtection::Unprotected;
    const SEALED: FrameProtection = FrameProtection::Protected;
    let seventh = WmmUserPriority::UP7;
    for (encoding, class, sealed, attempts) in [
        (0, FrameClass::Eapol(seventh, PeerQos::NonQos), OPEN, 7),
        (1, FrameClass::Eapol(seventh, PeerQos::Qos), OPEN, 7),
        (2, FrameClass::Eapol(seventh, PeerQos::NonQos), SEALED, 7),
        (3, FrameClass::Eapol(seventh, PeerQos::Qos), SEALED, 7),
        (4, FrameClass::Probe, OPEN, 1),
        (5, FrameClass::Management, OPEN, 7),
        (6, FrameClass::Management, SEALED, 7),
    ] {
        installed(|mint| {
            let mut world = connected_world(mint);
            let admission = AcAdmission::OPEN;
            let ptk = any_ptk();
            let message4 = RsnSigned::message4_of(&ptk, ReplayCounter::new(1));
            let encode = |world: &mut World<'_>| {
                let (mut context, _) = world.station.transition().unwrap();
                let given = match encoding {
                    0..=3 => context
                        .encode_eapol(
                            (
                                the_bssid(),
                                if matches!(encoding, 0 | 2) {
                                    PeerQos::NonQos
                                } else {
                                    PeerQos::Qos
                                },
                            ),
                            admission,
                            (
                                match sealed {
                                    OPEN => EapolProtection::Open,
                                    SEALED => EapolProtection::Pairwise,
                                },
                                &message4,
                            ),
                            GOING,
                            TxPurpose::HandshakeResponse,
                            &mut world.engines,
                        )
                        .ok(),
                    4 => context
                        .encode_probe(
                            Asks::Everybody(channel(1).active().unwrap()),
                            None,
                            GOING.1,
                            TxPurpose::Probe,
                        )
                        .ok(),
                    _ => context
                        .encode_management(
                            StaManagementSubtype::Deauthentication,
                            the_bssid(),
                            &ReasonCodeField::of(ReasonCode::UNSPECIFIED).to_bytes(),
                            GOING,
                            TxPurpose::Deauthentication(Ends::Nothing),
                            sealed,
                        )
                        .ok(),
                };
                given.map(|command| match command {
                    StationCommand::Frame(_, frame) => frame,
                    _ => panic!("a frame"),
                })
            };
            let out = world.out(TxPurpose::Connected(Sending::SaQuery));
            for _ in 0..2 {
                assert!(encode(&mut world).is_none());
            }
            world.end_transmission(at(50), out, FrameEnd::Delivered);
            let frame = encode(&mut world).unwrap();
            assert_eq!(
                *frame.order(),
                FrameOrder {
                    class,
                    sealed,
                    plan: ManagementTxPlan::new(
                        LegacyRate::Dsss1M,
                        core::num::NonZeroU8::new(attempts).unwrap()
                    ),
                    until: GOING.1,
                    goes: match class {
                        FrameClass::Probe => FrameGoes::On(channel(1).channel()),
                        FrameClass::Management | FrameClass::Eapol(..) => FrameGoes::Home,
                    },
                },
                "{encoding}"
            );
            assert!(encode(&mut world).is_none(), "it has the block");
            world.end_transmission(at(50), frame, FrameEnd::Delivered);
            assert!(encode(&mut world).is_some());
        });
    }
}

#[test]
fn unsuccessful_scan_disables_reception_before_reporting() {
    for unsupported_channel in [false, true] {
        installed(|mint| {
            let mut world = World::new(mint, 3);
            world.command(at(0), 1, StaCommand::Connect).unwrap();
            world.run(at(0));
            if unsupported_channel {
                world.receive(at(1), &beacon_on(3));
            }
            world.advance();
            world.advance();
            let seen = world.take();
            let off = seen
                .iter()
                .position(|event| *event == Seen::Configure("off"));
            let reported = seen.iter().position(|event| {
                matches!(
                    event,
                    Seen::Notify(StaNotice::Disconnected(
                        StaDisconnectReason::NotFound { .. }
                    ))
                )
            });
            assert!(off.is_some(), "scan reception must be disabled: {seen:?}");
            assert!(off < reported, "Off precedes NotFound: {seen:?}");
            assert!(matches!(world.station.state, State::Idle));
            assert!(poll!(world, at(100)).is_none());
        });
    }
}

#[test]
fn a_lease_terminal_during_leave_preserves_deauthentication_and_configuration() {
    for protected in [false, true] {
        installed(|mint| {
            let mut world = if protected {
                wpa2_connected::<2>(mint).0
            } else {
                connected_world(mint)
            };
            world.command(at(50), 2, StaCommand::Disconnect).unwrap();
            // The lease terminal races the existing Leave, before the key
            // removals or the deauthentication have been taken as actions.
            let (mut context, state) = world.station.transition().unwrap();
            let change = context.lease_ended(state, super::LeaseEnd::Ended);
            state.apply(change);
            world.run(at(50));
            let seen = world.take();
            let sent = seen.iter().position(|event| {
                matches!(
                    event,
                    Seen::Transmit {
                        subtype: 0x00c0,
                        ..
                    }
                )
            });
            let off = seen
                .iter()
                .position(|event| *event == Seen::Configure("off"));
            let reported = seen.iter().position(|event| {
                matches!(
                    event,
                    Seen::Notify(StaNotice::Disconnected(StaDisconnectReason::Requested))
                )
            });
            assert!(
                sent.is_some(),
                "the leave must retain its deauthentication: {seen:?}"
            );
            assert!(
                sent < off && off < reported,
                "deauthentication, Off, notice: {seen:?}"
            );
            assert!(world.no_keys());
        });
    }
}

fn retry_message3(
    ptk: &oer_protocols_ieee80211_core_security_rsn::Ptk,
    counter: u64,
    material: u8,
) -> Vec<u8> {
    message3_of(ptk, counter, 1, material)
}

/// A Message 3 whose counter was used draws no answer, however often it is played. One that
/// counts on is answered once, and writes no key.
#[test]
fn a_message3_that_comes_again_is_answered_once_it_counts_on() {
    installed(|mint| {
        let (mut world, ptk) = wpa2_connected::<2>(mint);
        let before = world.frames.len();
        for _ in 0..3 {
            let copy = world.deliver(at(50), &retry_message3(&ptk, 2, 0x99), meta());
            assert_eq!(
                copy,
                Err(StaRxError::Security(
                    RsnConnectedSupplicantError::StaleReplayCounter
                ))
            );
            world.run(at(50));
            assert_eq!(world.frames.len(), before);
        }
        world.receive(at(51), &retry_message3(&ptk, 3, 0x99));
        assert!(world.station.is_connected());
        assert_eq!(world.frames.len(), before + 1);
        assert_eq!(world.eapol.last(), Some(&(false, false)));
        assert!(!world.take().iter().any(|event| matches!(
            event,
            Seen::InstallPairwise(_) | Seen::InstallGroup(_) | Seen::RemoveKey
        )));
        let State::Associated(Associated {
            link: Link::Rsn(_, RsnStep::Connected(_, rsn)),
            ..
        }) = &mut world.station.state
        else {
            panic!()
        };
        assert_eq!(rsn.supplicant.replay_counter().get(), 3);
    });
}

/// Message 3 with the group key `material` under `key_id`, not used yet.
fn message3_of(
    ptk: &oer_protocols_ieee80211_core_security_rsn::Ptk,
    counter: u64,
    key_id: u8,
    material: u8,
) -> Vec<u8> {
    message3_from(ptk, counter, key_id, material, [0; 8])
}

/// Message 3 with the group key `material` under `key_id`, whose Key RSC is
/// `sequence`.
fn message3_from(
    ptk: &oer_protocols_ieee80211_core_security_rsn::Ptk,
    counter: u64,
    key_id: u8,
    material: u8,
    sequence: [u8; 8],
) -> Vec<u8> {
    use oer_protocols_ieee80211_core_security_rsn::frames::RsnTxFrame;
    use oer_protocols_ieee80211_wire::security::rsn::Akm;
    let mut plain = Vec::from(RSN);
    plain.extend_from_slice(&[0xdd, 22, 0x00, 0x0f, 0xac, 0x01, key_id, 0x00]);
    plain.extend_from_slice(&[material; 16]);
    plain.extend_from_slice(&[0xdd, 0]);
    let wrapped = software_wrap(ptk.kek(), &plain).unwrap();
    let message = RsnTxFrame::<512>::message3(
        Akm::Psk,
        Eui48::new(LOCAL),
        oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(counter),
        ANONCE,
        sequence,
        wrapped.as_bytes(),
    )
    .unwrap()
    .authenticate(ptk, &mut software())
    .unwrap();
    eapol_frame(message.as_bytes())
}

/// A Key RSC past the 48 bits of a packet number is none: the key is not
/// installed from a number cut out of it, and the handshake fails.
#[test]
fn a_key_rsc_that_is_no_packet_number_installs_nothing() {
    installed(|mint| {
        let (mut world, ptk) = wpa2_associated::<2>(mint);
        let beyond = [9, 0, 0, 0, 0, 0, 1, 0];
        world.receive(at(33), &message3_from(&ptk, 2, 1, 0x99, beyond));
        assert!(!world.station.is_connected());
        let seen = world.take();
        assert!(!seen.contains(&Seen::InstallGroup(1)));
        assert!(seen.contains(&Seen::Notify(StaNotice::Disconnected(
            StaDisconnectReason::HandshakeFailed
        ))));
        assert!(world.no_keys());
    });
}

#[test]
fn connected_eapol_rejects_changed_m3_and_unprotected_group_message1() {
    installed(|mint| {
        let (mut world, ptk) = wpa2_connected::<2>(mint);
        let before = world.frames.len();
        let mut forged = retry_message3(&ptk, 3, 0x99);
        *forged.last_mut().unwrap() ^= 1;
        let mut unprotected_group = group_message1(&ptk, 3, 2);
        unprotected_group[1] &= !0x40;
        unprotected_group.drain(24..32);
        for (frame, reason) in [
            (forged, RsnConnectedSupplicantError::InvalidMic),
            (
                retry_message3(&ptk, 1, 0x99),
                RsnConnectedSupplicantError::StaleReplayCounter,
            ),
            (
                retry_message3(&ptk, 2, 0x55),
                RsnConnectedSupplicantError::StaleReplayCounter,
            ),
            (
                unprotected_group,
                RsnConnectedSupplicantError::UnsupportedMessage,
            ),
        ] {
            assert_eq!(
                world.deliver(at(50), &frame, meta()),
                Err(StaRxError::Security(reason))
            );
            world.run(at(50));
            assert!(world.station.is_connected());
            assert!(world.take().is_empty());
        }
        assert_eq!(world.frames.len(), before);
    });
}

#[test]
fn a_frame_without_its_key_ends_the_link_without_a_deauthentication() {
    installed(|mint| {
        let (mut world, ptk) = wpa2_associated::<2>(mint);
        world.outcomes.push_back(FrameEnd::NotSent(Unsent::NoKey));
        world.receive(at(33), &retry_message3(&ptk, 2, 0x99));
        assert!(!world.station.is_connected());
        // It leaves for that reason, its keys asked off, and sends no
        // Deauthentication (Frame Control 0x00c0) under a key that is gone.
        assert!(world.seen.iter().any(|seen| matches!(
            seen,
            Seen::Notify(StaNotice::Disconnected(
                StaDisconnectReason::TransmitRefused(TxRefusal::NoKey)
            ))
        )));
        assert!(
            !world.seen.iter().any(|seen| matches!(
                seen,
                Seen::Transmit {
                    subtype: 0x00c0,
                    ..
                }
            )),
            "{:?}",
            world.seen
        );
        assert_eq!(
            world
                .seen
                .iter()
                .filter(|seen| matches!(seen, Seen::RemoveKey))
                .count(),
            2
        );
    });
}

#[test]
fn only_delivered_m4_connects_and_other_terminals_keep_the_original_deadline() {
    for outcome in [
        FrameEnd::Delivered,
        FrameEnd::NotAcknowledged,
        FrameEnd::NotSent(Unsent::Over),
        FrameEnd::NotSent(Unsent::Stopped),
    ] {
        installed(|mint| {
            let (mut world, ptk) = wpa2_associated::<2>(mint);
            let deadline = world.station.poll_deadline().unwrap();
            world.outcomes.push_back(outcome);
            world.receive(at(33), &retry_message3(&ptk, 2, 0x99));
            if outcome == FrameEnd::Delivered {
                assert!(world.station.is_connected());
                return;
            }
            assert!(!world.station.is_connected(), "{outcome:?}");
            assert!(
                !world
                    .seen
                    .iter()
                    .any(|s| matches!(s, Seen::Notify(StaNotice::Connected { .. })))
            );
            if outcome == FrameEnd::NotSent(Unsent::Stopped) {
                assert!(matches!(
                    world.station.state,
                    State::Leave(ref leave) if leave.step == LeaveStep::Disabled
                ));
                assert!(poll!(world, at(34)).is_none());
                assert!(world.link.is_none(), "its last word ends the link");
                world
                    .station
                    .finish(StaDisconnectReason::Requested, world.arbiter);
                return;
            }
            assert_eq!(world.station.poll_deadline(), Some(deadline));
            let first = world.take();
            assert_eq!(
                first
                    .iter()
                    .filter(|s| matches!(s, Seen::InstallPairwise(_)))
                    .count(),
                1
            );
            assert_eq!(
                first
                    .iter()
                    .filter(|s| matches!(s, Seen::InstallGroup(_)))
                    .count(),
                1
            );
            world.run(at(34));
            assert!(world.take().is_empty());
            if outcome == FrameEnd::NotAcknowledged {
                world.input(deadline, StaInput::Tick);
                world.run(deadline);
                assert_eq!(
                    world
                        .take()
                        .iter()
                        .filter(|s| **s
                            == Seen::Notify(StaNotice::Disconnected(
                                StaDisconnectReason::HandshakeFailed
                            )))
                        .count(),
                    1
                );
                world.input(deadline, StaInput::Tick);
                world.run(deadline);
                assert!(world.take().is_empty());
                assert!(world.no_keys());
            } else {
                let mut forged = retry_message3(&ptk, 100, 0x99);
                *forged.last_mut().unwrap() ^= 1;
                world.receive(at(34), &forged);
                assert_eq!(world.station.poll_deadline(), Some(deadline));
                assert!(world.take().is_empty());
                world.receive(at(35), &retry_message3(&ptk, 3, 0x99));
                assert!(world.station.is_connected());
                assert!(!world.take().iter().any(|s| matches!(
                    s,
                    Seen::InstallPairwise(_) | Seen::InstallGroup(_) | Seen::RemoveKey
                )));
            }
        });
    }
}

#[test]
fn a_repeated_m3_can_replace_group_material_without_reinstalling_the_ptk() {
    fn exercise<const G: usize>() {
        installed(|mint| {
            let (mut world, ptk) = wpa2_associated::<G>(mint);
            world.outcomes.push_back(FrameEnd::NotAcknowledged);
            world.receive(at(33), &retry_message3(&ptk, 2, 0x99));
            assert!(!world.station.is_connected());
            assert_eq!(
                world
                    .take()
                    .iter()
                    .filter(|s| matches!(s, Seen::InstallPairwise(_)))
                    .count(),
                1
            );
            world.receive(at(34), &retry_message3(&ptk, 3, 0x55));
            assert!(world.station.is_connected());
            let seen = world.take();
            assert!(!seen.iter().any(|s| matches!(s, Seen::InstallPairwise(_))));
            // Its ID's last key goes first, whatever place is free.
            let keys: Vec<_> = seen
                .into_iter()
                .filter(|s| matches!(s, Seen::RemoveKey | Seen::InstallGroup(_)))
                .collect();
            assert_eq!(keys, [Seen::RemoveKey, Seen::InstallGroup(1)]);
            assert_eq!(world.groups(), [(1, 0x55)]);
            world.command(at(35), 2, StaCommand::Disconnect).unwrap();
            world.run(at(35));
            assert!(world.no_keys());
        });
    }
    exercise::<1>();
    exercise::<2>();
}

/// The service's stop: the link back, the arbiter and the station finished, the places through the stopped
/// arbiter.
fn port_stops<const G: usize>(world: &mut World<'_, G>) {
    use oer_protocols_ieee80211_core_arbiter::ArbiterEnd;
    world.port_stopped();
    // What the engine has yet ends with the port, and the permits are whole.
    for frame in core::mem::take(&mut world.submitted) {
        world.end_transmission(at(50), frame, FrameEnd::NotAcknowledged);
    }
    world.arbiter.ends(ArbiterEnd::Stopped);
    world
        .station
        .finish(StaDisconnectReason::Requested, world.arbiter);
    while let Some(action) = world.arbiter.poll_action(at(50)) {
        if let ArbiterAction::Station(notice) = action {
            world.input(at(50), StaInput::Arbiter(notice));
        }
    }
}

/// The service's stop and the next run ([`port_stops`]), the station restarted in place with its outputs
/// taken.
fn restarted<'id, const G: usize>(mut world: World<'id, G>) -> World<'id, G> {
    port_stops(&mut world);
    restarts(world)
}

/// The next run of a finished station.
fn restarts<'id, const G: usize>(mut world: World<'id, G>) -> World<'id, G> {
    let mut permits = None;
    while let Some(output) = world.station.poll_output() {
        match output {
            StaFinalOutput::Permits(whole) => permits = Some(whole),
            StaFinalOutput::CommandCompleted(terminal) => {
                world
                    .command_credits
                    .restore(terminal.request.into_parts().1);
            }
            StaFinalOutput::Notify(_) => {}
        }
    }
    world.arbiter.begins(channel(6));
    world.port.on = channel(6);
    world.port.moves = PortMoves::Rests;
    let permits = permits.expect("every command ended");
    let Ok(rested) = world.station.rested() else {
        panic!("everything came back");
    };
    rested.restart(permits);
    world
}

/// The station leaves once every key of its link ended.
#[test]
fn a_leave_waits_for_the_end_of_the_links_keys() {
    installed(|mint| {
        let (mut world, _) = wpa2_connected::<2>(mint);
        world.switches.on(Switch::HoldUnlinked);
        let sent = world.frames.len();
        world.command(at(50), 2, StaCommand::Disconnect).unwrap();
        world.run(at(50));
        assert_eq!(world.link_actions.last(), Some(&LinkSeen::Return));
        // The pairwise key is still being removed.
        assert!(!world.no_keys());
        assert_eq!(world.frames.len(), sent);
        let ended = world.unlinked.pop().unwrap();
        world.input(at(52), ended);
        world.run(at(52));
        // The Deauthentication went after it, open.
        assert_eq!(world.frames.last().unwrap()[..2], [0xc0, 0]);
        assert!(world.no_keys());
        assert!(matches!(world.station.state, State::Idle));
    });
}

#[test]
fn a_retry_waits_for_the_previous_attempts_end_which_cannot_finish_it() {
    for outcome in [
        FrameEnd::Delivered,
        FrameEnd::NotAcknowledged,
        FrameEnd::NotSent(Unsent::Over),
        FrameEnd::NotSent(Unsent::NoLink),
    ] {
        installed(|mint| {
            let mut world = World::with_groups::<1>(mint, 3, StaSecurity::Open);
            world.command(at(0), 92, StaCommand::Connect).unwrap();
            world.run(at(0));
            world.advance();
            world.receive(at(13), &beacon());
            world.switches.on(Switch::HoldConfigured);
            let now = world.advance();
            assert!(world.switches.take(Switch::Configuring));
            world.input(now, configured());
            let first = given!(world, now, "first authentication");
            let mut peer_reset = [0; 26];
            peer_reset[..2].copy_from_slice(&0x00c0_u16.to_le_bytes());
            peer_reset[4..10].copy_from_slice(&LOCAL);
            peer_reset[10..16].copy_from_slice(&BSSID);
            peer_reset[16..22].copy_from_slice(&BSSID);
            peer_reset[24..26].copy_from_slice(&7_u16.to_le_bytes());
            world.deliver(now, &peer_reset, meta()).unwrap();
            // The retry waits for the first attempt's frame to end.
            assert!(poll!(world, now).is_none());
            world.end_transmission(now, first, outcome);
            let second = given!(world, now, "retry authentication");
            world.transmitted(second);
            assert!(
                authentication(&world).request_out(),
                "old {outcome:?} ended the second attempt"
            );
            let response = answer_authentication(world.frames.last().unwrap(), 0).unwrap();
            world.end_transmissions(now);
            world.deliver(now, &response, meta()).unwrap();
            assert!(matches!(
                &world.station.state,
                State::Join(Join {
                    step: JoinStep::Associate(_, _),
                    ..
                })
            ));
            assert!(world.completed.is_empty());
        });
    }
}

#[test]
fn review_negotiated_pmf_rejects_unprotected_deauthentication() {
    use oer_protocols_ieee80211_core_security_rsn::frames::RsnTxFrame;
    use oer_protocols_ieee80211_wire::security::rsn::Akm;
    installed(|mint| {
        let mut advertised_rsn = RSN;
        advertised_rsn[20] |= 0x80;
        let mut advertised_beacon = wpa2_beacon();
        advertised_beacon[55..].copy_from_slice(&advertised_rsn);
        let (mut world, ptk) = wpa2_associated_by::<2>(mint, &advertised_beacon);
        match &world.station.state {
            State::Associated(Associated {
                link: Link::Rsn(kept, RsnStep::Handshake(_)),
                ..
            }) => {
                assert!(kept.association.group_management().is_some())
            }
            _ => panic!("expected handshake"),
        }
        let mut plain = Vec::from(advertised_rsn);
        plain.extend_from_slice(&[0xdd, 22, 0x00, 0x0f, 0xac, 0x01, 0x01, 0x00]);
        plain.extend_from_slice(&[0x99; 16]);
        plain.extend_from_slice(&[0xdd, 28, 0, 0x0f, 0xac, 9, 4, 0, 1, 0, 0, 0, 0, 0]);
        plain.extend_from_slice(&[0x77; 16]);
        // RFC3394 padding to an eight-octet boundary.
        while plain.len() % 8 != 0 {
            plain.push(if plain.len() == 76 { 0xdd } else { 0 });
        }
        let wrapped = software_wrap(ptk.kek(), &plain).unwrap();
        let m3 = RsnTxFrame::<512>::message3(
            Akm::Psk,
            Eui48::new(LOCAL),
            oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(2),
            ANONCE,
            [0; 8],
            wrapped.as_bytes(),
        )
        .unwrap()
        .authenticate(&ptk, &mut software())
        .unwrap();
        world.receive(at(33), &eapol_frame(m3.as_bytes()));
        assert!(
            world.station.is_connected(),
            "PMF-capable peer completed handshake"
        );
        let mut deauthentication = [0; 26];
        deauthentication[..2].copy_from_slice(&0x00c0_u16.to_le_bytes());
        deauthentication[4..10].copy_from_slice(&LOCAL);
        deauthentication[10..16].copy_from_slice(&BSSID);
        deauthentication[16..22].copy_from_slice(&BSSID);
        deauthentication[24..26].copy_from_slice(&7_u16.to_le_bytes());
        world.receive(at(50), &deauthentication);
        assert!(
            world.station.is_connected(),
            "unprotected deauth must not tear down negotiated PMF association"
        );
    });
}

#[test]
fn each_receive_rule_names_the_associations_spp() {
    use oer_protocols_ieee80211_core_security_rsn::frames::RsnTxFrame;
    use oer_protocols_ieee80211_wire::security::{
        Spp,
        rsn::{Akm, RsnCapabilities},
    };
    let nothing: &[u8] = &[];
    for (capabilities, rsnxe, expected) in [
        (RsnCapabilities::NONE, nothing, Spp::NotNegotiated),
        (
            RsnCapabilities::NONE.with_spp_capable(true),
            nothing,
            Spp::Negotiated,
        ),
        (
            RsnCapabilities::NONE,
            &[244, 2, 0x01, 0x40],
            Spp::Negotiated,
        ),
    ] {
        installed(|mint| {
            let mut rsn = RSN;
            rsn[20..22].copy_from_slice(&capabilities.to_bytes());
            let mut beacon = wpa2_beacon().to_vec();
            beacon.truncate(55);
            beacon.extend_from_slice(&rsn);
            beacon.extend_from_slice(rsnxe);
            let (mut world, ptk) = wpa2_associated_by::<2>(mint, &beacon);
            let mut plain = rsn.to_vec();
            plain.extend_from_slice(rsnxe);
            plain.extend_from_slice(&[0xdd, 22, 0, 0x0f, 0xac, 1, 1, 0]);
            plain.extend_from_slice(&[0x99; 16]);
            plain.extend_from_slice(&[0xdd, 0]);
            // Its padding goes to the wrap's blocks.
            plain.resize(plain.len().next_multiple_of(8), 0);
            let wrapped = software_wrap(ptk.kek(), &plain).unwrap();
            let message3 = RsnTxFrame::<512>::message3(
                Akm::Psk,
                Eui48::new(LOCAL),
                oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(2),
                ANONCE,
                [0; 8],
                wrapped.as_bytes(),
            )
            .unwrap()
            .authenticate(&ptk, &mut software())
            .unwrap();
            world.receive(at(33), &eapol_frame(message3.as_bytes()));
            assert_eq!(
                world.protection,
                Some(InterfaceProtection::Ccmp128(expected))
            );
            assert!(world.station.is_connected());
            // The four rules of a background scan leave it as it is: it changes under no key.
            world.rules.clear();
            world
                .command(at(34), 3, StaCommand::BackgroundScan)
                .unwrap();
            world.run(at(34));
            for _ in 0..3 {
                world.advance();
            }
            let expected = InterfaceProtection::Ccmp128(expected);
            assert_eq!(
                world.rules,
                ["scan", "bss", "bss+scan", "bss"].map(|rule| (rule, expected))
            );
            let now = at(5_000);
            world.command(now, 2, StaCommand::Disconnect).unwrap();
            world.run(now);
            assert!(
                world.no_keys(),
                "every key is removed for another association"
            );
        });
    }
}

fn downlink_amsdu(subframes: &[([u8; 6], u16, &[u8])]) -> Vec<u8> {
    let mut frame = eapol_frame(&[]);
    frame.truncate(24);
    frame[0] = 0x88;
    frame.extend_from_slice(&[0x80, 0]);
    for (index, (destination, ether_type, payload)) in subframes.iter().enumerate() {
        if index != 0 {
            while !(frame.len() - 26).is_multiple_of(4) {
                frame.push(0);
            }
        }
        frame.extend_from_slice(destination);
        frame.extend_from_slice(&BSSID);
        frame.extend_from_slice(&u16::try_from(8 + payload.len()).unwrap().to_be_bytes());
        frame.extend_from_slice(&[0xaa, 0xaa, 3, 0, 0, 0]);
        frame.extend_from_slice(&ether_type.to_be_bytes());
        frame.extend_from_slice(payload);
    }
    frame
}

#[test]
fn plaintext_amsdu_eapol_in_a_protected_bss_requires_own_or_pae_destination() {
    use oer_protocols_ieee80211_core_security_rsn::frames::RsnTxFrame;
    use oer_protocols_ieee80211_wire::security::rsn::Akm;
    // IEEE 802.1X PAE group address; Linux's ieee80211_frame_allowed checks
    // the decapsulated destination before bypassing the protected-data rule.
    for (destination, accepted) in [
        (LOCAL, true),
        ([1, 0x80, 0xc2, 0, 0, 3], true),
        ([2, 0, 0, 0, 0, 99], false),
        ([0xff; 6], false),
    ] {
        installed(|mint| {
            let (mut world, _) = wpa2_associated::<2>(mint);
            let before = world.eapol.len();
            let m1 = RsnTxFrame::<512>::message1(
                Akm::Psk,
                Eui48::new(LOCAL),
                oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(1),
                ANONCE,
            )
            .unwrap();
            world.receive(
                at(32),
                &downlink_amsdu(&[(destination, 0x888e, m1.as_bytes())]),
            );
            assert_eq!(world.eapol.len() - before, usize::from(accepted));
        });
    }
}

#[test]
fn an_amsdu_with_a_malformed_tail_cannot_start_the_handshake() {
    use oer_protocols_ieee80211_core_security_rsn::frames::RsnTxFrame;
    use oer_protocols_ieee80211_wire::security::rsn::Akm;
    installed(|mint| {
        let (mut world, _) = wpa2_associated::<2>(mint);
        let before = world.eapol.len();
        let m1 = RsnTxFrame::<512>::message1(
            Akm::Psk,
            Eui48::new(LOCAL),
            oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(1),
            ANONCE,
        )
        .unwrap();
        let mut frame = downlink_amsdu(&[(LOCAL, 0x888e, m1.as_bytes()), (LOCAL, 0x0800, b"data")]);
        frame.pop();
        world.receive(at(32), &frame);
        assert_eq!(world.eapol.len(), before);
    });
}

/// What the station refuses in an A-MSDU is told, and what follows it there is taken all the same.
#[test]
fn an_eapol_packet_behind_a_refused_one_of_its_amsdu_is_taken() {
    use oer_protocols_ieee80211_core_security_rsn::frames::RsnTxFrame;
    use oer_protocols_ieee80211_core_upper_mac::receive::RxDropReason;
    use oer_protocols_ieee80211_wire::security::rsn::Akm;
    installed(|mint| {
        let (mut world, _) = wpa2_associated::<2>(mint);
        let before = world.eapol.len();
        let m1 = RsnTxFrame::<512>::message1(
            Akm::Psk,
            Eui48::new(LOCAL),
            oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(1),
            ANONCE,
        )
        .unwrap();
        // It is no EAPOL-Key packet.
        let none = [0; 100];
        let frame = downlink_amsdu(&[(LOCAL, 0x888e, &none), (LOCAL, 0x888e, m1.as_bytes())]);
        assert_eq!(
            world.deliver(at(32), &frame, meta()),
            Err(RxDropReason::Payload.into())
        );
        world.run(at(32));
        assert_eq!(world.eapol.len(), before + 1, "Message 2 went");
    });
}

/// Data is the data engine's: the station takes none, and owes nothing for
/// it.
#[test]
fn data_is_not_the_stations() {
    use oer_protocols_ieee80211_core_upper_mac::receive::RxDropReason;
    installed(|mint| {
        let mut world = connected_world(mint);
        assert!(poll!(world, at(40)).is_none());
        let deadline = world.station.poll_deadline();
        let frame = downlink_amsdu(&[(LOCAL, 0x0800, b"one"), (LOCAL, 0x0800, b"two")]);
        assert_eq!(
            world.deliver(at(41), &frame, meta()),
            Err(RxDropReason::Data.into())
        );
        assert_eq!(world.station.poll_deadline(), deadline);
        assert!(poll!(world, at(41)).is_none());
        assert_eq!(world.deliver(at(42), &beacon(), meta()), Ok(()));
    });
}

#[test]
fn a_key_exchange_message_among_data_is_an_input() {
    use oer_protocols_ieee80211_core_security_rsn::frames::RsnTxFrame;
    use oer_protocols_ieee80211_wire::security::rsn::Akm;
    installed(|mint| {
        let (mut world, _) = wpa2_associated::<2>(mint);
        let m1 = RsnTxFrame::<512>::message1(
            Akm::Psk,
            Eui48::new(LOCAL),
            oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(1),
            ANONCE,
        )
        .unwrap();
        let frame = downlink_amsdu(&[(LOCAL, 0x888e, m1.as_bytes())]);
        assert_eq!(world.deliver(at(32), &frame, meta()), Ok(()));
    });
}

#[test]
fn eapol_under_a_closed_voice_category_contends_as_video_in_tid_five() {
    use oer_protocols_ieee80211_wire::extensions::wmm::{WmmAcParameters, WmmParameterSet};
    fn closed(restricted: &[WmmAccessCategory]) -> AcAdmission {
        let defaults = WmmParameterSet::WMM_DEFAULT;
        AcAdmission::from_edca(WmmParameterSet::new(
            oer_portable_values_bounded::bits::U8::constant::<1>(),
            oer_protocols_ieee80211_wire::extensions::wmm::Uapsd::NotSupported,
            WmmAccessCategory::ALL.map(|category| WmmAcParameters {
                admission_control_mandatory: restricted.contains(&category),
                ..defaults.access_category(category)
            }),
        ))
    }
    installed(|mint| {
        let mut world = connected_world(mint);
        let ptk = any_ptk();
        let message4 = RsnSigned::message4_of(&ptk, ReplayCounter::new(1));
        let voice = closed(&[WmmAccessCategory::Voice]);
        let fifth = WmmUserPriority::new(5).unwrap();
        for qos in [PeerQos::Qos, PeerQos::NonQos] {
            let (mut context, _) = world.station.transition().unwrap();
            let given = context.encode_eapol(
                (the_bssid(), qos),
                voice,
                (EapolProtection::Pairwise, &message4),
                GOING,
                TxPurpose::Connected(Sending::GroupResponse),
                &mut world.engines,
            );
            let Ok(StationCommand::Frame(_, frame)) = given else {
                panic!("EAPOL has a category");
            };
            assert_eq!(frame.order().class, FrameClass::Eapol(fifth, qos));
            world.end_transmission(at(50), frame, FrameEnd::Delivered);
        }
        let (mut context, _) = world.station.transition().unwrap();
        let purpose = TxPurpose::HandshakeResponse;
        let bss = (the_bssid(), PeerQos::Qos);
        let open = (EapolProtection::Open, &message4);
        let given = context.encode_eapol(bss, voice, open, GOING, purpose, &mut world.engines);
        let Ok(StationCommand::Frame(_, went)) = given else {
            panic!("EAPOL has a category");
        };
        assert_eq!(went.order().class, FrameClass::Eapol(fifth, PeerQos::Qos));
        world.end_transmission(at(60), went, FrameEnd::Delivered);

        // A BSS that closes every category leaves EAPOL none, and the block stays.
        let (mut context, _) = world.station.transition().unwrap();
        assert!(matches!(
            context.encode_eapol(
                bss,
                closed(&WmmAccessCategory::ALL),
                open,
                GOING,
                purpose,
                &mut world.engines
            ),
            Err(EapolUnsent::NoAdmittedAccessCategory)
        ));
        assert!(world.station.courier.has_block());
        assert_eq!(
            EapolUnsent::NoAdmittedAccessCategory.disconnect_reason(),
            Some(StaDisconnectReason::NoAdmittedAccessCategory)
        );
        for goes_on in [NotGiven::NotMade, NotGiven::Out] {
            assert_eq!(EapolUnsent::NotGiven(goes_on).disconnect_reason(), None);
        }
    });
}

/// A 2.4 GHz backend that also tunes 40 MHz.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct WideCaps;

impl Ieee80211Capabilities for WideCaps {
    const CAPS: LowerMacCapabilities = LowerMacCapabilities {
        formats: oer_protocols_ieee80211_contracts_lower_mac::FormatWidths {
            non_ht: Width::Mhz20.set(),
            ht: Width::Mhz20.set().union(Width::Mhz40.set()),
            he: Width::Mhz20.set(),
        },
        ..Caps::CAPS
    };
}

fn wide(number: u8, width: ChannelWidth) -> BssChannel<WideCaps> {
    active(Channel::ghz2_4(number, width).unwrap())
}

/// An access point on channel 13 with HT Capabilities and an HT Operation
/// of `operation_width`, or a legacy one without either.
fn ht_access_point(operation_width: Option<ChannelWidth>) -> ScanRecord {
    use oer_protocols_ieee80211_wire::ht::{
        HtLocalCapabilities, ht_capability_ie, ht_operation_ie,
    };
    let mut record = ScanRecord::new(
        oer_protocols_ieee80211_wire::address::Bssid::new(
            oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(BSSID)).unwrap(),
        )
        .unwrap(),
        crate::scan::tests::INTERVAL,
    );
    if let Some(width) = operation_width {
        let channel = Channel::ghz2_4(13, width).unwrap();
        let local = HtLocalCapabilities::new(
            oer_protocols_ieee80211_wire::ht::HtCapabilityInfo::from_bytes([0x00, 0x00]),
            oer_protocols_ieee80211_wire::ht::HtAmpduParameters::from_bytes([0]),
        );
        let wide = Channel::ghz2_4(13, ChannelWidth::Mhz40Below).unwrap();
        record.set_ht_capability_ie(Some(ht_capability_ie(local, wide)));
        record.set_ht_operation_ie(Some(ht_operation_ie(channel, Default::default())));
    }
    record
}

#[test]
fn a_40_mhz_join_tunes_the_secondary_the_access_point_names() {
    use oer_protocols_ieee80211_core_upper_mac::phy_mode::PhyMode;
    let scanned = wide(13, ChannelWidth::Mhz20);
    let below = wide(13, ChannelWidth::Mhz40Below);
    let offered = ht_access_point(Some(ChannelWidth::Mhz40Below));
    let ht40 = request::<WideCaps>(PHY_NON_HT_AND_HT, Width::Mhz40);
    let decided = |request: &_, access_point: &_, wide: &[_]| {
        negotiate(
            request,
            (Some(test_he_power().ul_mu_power), UnmetHe::Binding),
            access_point,
            wide,
            scanned,
        )
        .map(|(channel, phy)| (channel, phy.mode()))
    };
    assert_eq!(
        decided(&ht40, &offered, &[below]),
        Ok((below, PhyMode::ht(Width::Mhz40)))
    );
    // Without the permitted 40 MHz channel of that secondary the join stays on the scanned channel at HT20.
    let above = wide(9, ChannelWidth::Mhz40Above);
    assert_eq!(
        decided(&ht40, &offered, &[above]),
        Ok((scanned, PhyMode::ht(Width::Mhz20)))
    );
    // One that is able of 40 MHz and runs at 20 is joined on the scanned channel by a station that says
    // that it is able of 40 too, where it has a channel of that width with this primary.
    let narrow = ht_access_point(Some(ChannelWidth::Mhz20));
    for (wide, width) in [(below, Width::Mhz40), (above, Width::Mhz20)] {
        assert_eq!(
            decided(&ht40, &narrow, &[wide]),
            Ok((scanned, PhyMode::ht(width)))
        );
    }
    // An access point without HT is non-HT.
    assert_eq!(
        decided(&ht40, &ht_access_point(None), &[below]),
        Ok((scanned, PhyMode::NON_HT))
    );
    // A request of 20 MHz keeps the scanned channel.
    assert_eq!(
        decided(
            &request(PHY_NON_HT_AND_HT, Width::Mhz20),
            &offered,
            &[below]
        ),
        Ok((scanned, PhyMode::ht(Width::Mhz20)))
    );
    // An HT Capabilities element without a one-stream MCS is none.
    let mut empty = offered;
    let mut element = *offered.ht_capability_ie_bytes().unwrap();
    element[5] = 0;
    empty.set_ht_capability_ie(Some(element));
    assert_eq!(
        decided(&ht40, &empty, &[below]),
        Ok((scanned, PhyMode::NON_HT))
    );
}

/// The elements of the last of `frames` that has the first octet `kind`, from its `fixed` octets on.
fn elements(frames: &[Vec<u8>], kind: u8, fixed: usize) -> Vec<(u8, Vec<u8>)> {
    let frame = frames.iter().rev().find(|frame| frame[0] == kind).unwrap();
    let mut rest = &frame[fixed..];
    let mut elements = Vec::new();
    while let [id, length, ..] = *rest {
        let (element, behind) = rest.split_at(2 + usize::from(length));
        elements.push((id, element[2..].to_vec()));
        rest = behind;
    }
    elements
}

/// Where the basic HT rates of the network are not the station's, it is no HT station there: it joins as
/// a non-HT one where its request admits that, and not at all where it does not.
#[test]
fn an_ht_join_needs_the_basic_ht_rates_of_the_network() {
    use oer_protocols_ieee80211_core_upper_mac::phy_mode::PhyMode;
    let scanned = wide(13, ChannelWidth::Mhz20);
    let below = wide(13, ChannelWidth::Mhz40Below);
    let decided = |formats, basic: [u8; 2]| {
        let mut offered = ht_access_point(Some(ChannelWidth::Mhz40Below));
        let mut operation = *offered.ht_operation_ie_bytes().unwrap();
        operation[8..10].copy_from_slice(&basic);
        offered.set_ht_operation_ie(Some(operation));
        negotiate(
            &request::<WideCaps>(formats, Width::Mhz40),
            (Some(test_he_power().ul_mu_power), UnmetHe::Binding),
            &offered,
            &[below],
            scanned,
        )
        .map(|(channel, phy)| (channel, phy.mode()))
    };
    let ht40 = Ok((below, PhyMode::ht(Width::Mhz40)));
    assert_eq!(decided(PHY_NON_HT_AND_HT, [0xff, 0]), ht40);
    // MCS 8 takes two streams.
    assert_eq!(
        decided(PHY_NON_HT_AND_HT, [0x01, 0x01]),
        Ok((scanned, PhyMode::NON_HT))
    );
    assert_eq!(
        decided(PHY_HT, [0x01, 0x01]),
        Err(NotNegotiated::NoAdmittedFormat)
    );
}

const PHY_NONE: oer_portable_values_bounded::Set<PhyFormat> =
    oer_portable_values_bounded::Set::<PhyFormat>::EMPTY;
const PHY_NON_HT: oer_portable_values_bounded::Set<PhyFormat> =
    oer_protocols_ieee80211_contracts_lower_mac::PhyFormat::NonHt.set();
const PHY_HT: oer_portable_values_bounded::Set<PhyFormat> =
    oer_protocols_ieee80211_contracts_lower_mac::PhyFormat::Ht.set();
const PHY_HE: oer_portable_values_bounded::Set<PhyFormat> =
    oer_protocols_ieee80211_contracts_lower_mac::PhyFormat::He.set();
const PHY_NON_HT_AND_HT: oer_portable_values_bounded::Set<PhyFormat> = PHY_NON_HT.union(PHY_HT);

/// A request of `formats` up to `widest`, checked against `K`.
fn request<K: Ieee80211Capabilities>(
    formats: oer_portable_values_bounded::Set<PhyFormat>,
    widest: Width,
) -> StaPhyRequest<K> {
    StaPhyRequest::new(formats, widest).unwrap()
}

/// The scan of these channels.
fn scans<C: InstanceChannel, const N: usize>(channels: [ScanChannel<C>; N]) -> ScanChannels<C> {
    ScanChannels::new(Vec::from(channels).leak()).expect("a scan visits a channel")
}

/// `channel` of a scan, with the tests' power elements.
fn scanned<C: InstanceChannel>(channel: C) -> ScanChannel<C> {
    ScanChannel::with_he(channel, test_he_power())
}

/// The station's power elements in the tests.
fn test_he_power() -> crate::association::StaHePower {
    use oer_protocols_ieee80211_wire::station::{HeUlMuPowerCapability, StaPowerCapability};
    crate::association::StaHePower {
        power_capability: StaPowerCapability::new(
            oer_portable_values_power::Dbm::new(-11),
            oer_portable_values_power::Dbm::new(20),
        )
        .unwrap(),
        ul_mu_power: HeUlMuPowerCapability::new(
            [20, 20, 20, 20, 19, 19, 18, 18, 16, 15].map(oer_portable_values_power::Dbm::new),
        )
        .unwrap(),
    }
}

mod beacons;
mod block_ack;
mod deadlines;
mod engine;
mod first_handshake;
mod he_join;
mod key_unwrap;
mod lent;
mod link;
mod listens;
mod lost;
mod management;
mod of_a_set;
mod overlap;
mod profile;
mod quiet;
mod renewal;
mod repeated_message3;
mod restart;
mod rights;
mod sae;
mod scan_order;
mod sleep;
mod spectrum;
mod switch;
mod transition;
mod turns;

/// A Block Ack agreement needs a QoS association of an HT or HE format:
/// neither alone admits one.
#[test]
fn block_ack_agreements_need_both_qos_and_an_ht_format() {
    use oer_protocols_ieee80211_contracts_lower_mac::Width;
    use oer_protocols_ieee80211_core_upper_mac::phy_mode::PeerFormat;
    installed(|mint| {
        let mut world = connected_world(mint);
        let State::Associated(Associated { member, .. }) = &mut world.station.state else {
            panic!("connected")
        };
        let element = [&[45, 26, 0, 0, 0, 0xff][..], &[0; 22]].concat();
        let ht = PeerFormat::Ht {
            width: Width::Mhz20,
            ht: oer_protocols_ieee80211_wire::ht::ht_peer_capabilities(&element).unwrap(),
        };
        for (qos, format, expected) in [
            (PeerQos::Qos, ht, BlockAckAdmission::Admitted),
            (PeerQos::NonQos, ht, BlockAckAdmission::Refused),
            (PeerQos::Qos, PeerFormat::NonHt, BlockAckAdmission::Refused),
            (
                PeerQos::NonQos,
                PeerFormat::NonHt,
                BlockAckAdmission::Refused,
            ),
        ] {
            member.peer.associated.format = format;
            assert_eq!(super::block_ack_admission(qos, &member.peer), expected);
        }
    });
}

/// Key data a test helper made: its bytes.
struct KeyBytes(std::vec::Vec<u8>);

impl KeyBytes {
    fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

/// RFC 3394 wrap over the software engine, as a composition runs it.
fn software_wrap(
    kek: &oer_protocols_ieee80211_core_security_rsn::Kek,
    plaintext: &[u8],
) -> Result<KeyBytes, oer_portable_crypto_modes::rfc3394::KeyWrapError<core::convert::Infallible>> {
    let mut buffer = oer_protocols_ieee80211_core_security_cipher::key_data::RsnKeyData::new();
    let buffer = buffer.plaintext(plaintext).unwrap();
    oer_portable_crypto_modes::rfc3394::wrap(
        &mut oer_portable_crypto_software_aes::SoftwareAes128,
        &oer_portable_crypto_contracts_engine::Aes128Key::copy_from(kek.as_bytes()),
        buffer,
    )?;
    Ok(KeyBytes(buffer.to_vec()))
}
