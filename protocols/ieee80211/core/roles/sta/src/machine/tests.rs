//! The station's slice beside the real arbiter, on a host port the test
//! plays as the thin service would: scan, join of an open network,
//! connected, disconnect; alone and beside an access point.

use super::*;
use crate::join::test_support::{BSSID, LOCAL, answer_authentication, association_response};
use core::num::NonZeroU16;
use oer_portable_aes_software::SoftwareAes128;
use oer_protocols_ieee80211_contracts_port::ArbiterPool;
use oer_protocols_ieee80211_contracts_port::PhyFormat;
use oer_protocols_ieee80211_contracts_port::ReceiveRule;
use oer_protocols_ieee80211_contracts_port::Width;
use oer_protocols_ieee80211_contracts_port::{
    Channel, ChannelWidth, GateIssuer, HardwareService, LowerMacCapabilities, RateSupport, RxMeta,
};
use oer_protocols_ieee80211_core_arbiter::{
    AccessPointCommand, AccessPointFact, Arbiter, ArbiterAction, ArbiterPolicy, NoReservation,
};
use oer_protocols_ieee80211_wire::channel::Band;
use oer_protocols_ieee80211_wire::extensions::wmm::{WmmParameterSet, parse_wmm_parameter_element};
use oer_protocols_ieee80211_wire::phy::{HeMcs, HtMcs, LegacyRate, PhyRate};
use oer_protocols_ieee80211_wire::qos::Tid;
use oer_protocols_radio_port::{Mint, branded};
use std::vec::Vec;

/// The arbiter's pools, and an empty pool at the configuration's path.
type TestPools = (ArbiterPool, ());
type TestGatePath<'id> =
    oer_protocols_radio_port::Child<Root<oer_protocols_radio_port::LocalId<'id>>, 0>;
type TestConfigurationPath<'id> =
    oer_protocols_radio_port::Child<Root<oer_protocols_radio_port::LocalId<'id>>, 1>;

fn installed<R>(body: impl for<'id> FnOnce(Mint<'id, TestPools>) -> R) -> R {
    let future = core::pin::pin!(branded(async |mint, _grant| body(mint)));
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
    type SppScope = oer_protocols_ieee80211_wire::security::spp::Association;
    const CAPS: LowerMacCapabilities = LowerMacCapabilities {
        bands: Band::Ghz2_4.set(),
        formats: oer_protocols_ieee80211_contracts_port::FormatWidths {
            non_ht: Width::Mhz20.set(),
            ht: Width::Mhz20.set().union(Width::Mhz40.set()),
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
        tx_power_ceiling_min_dbm: Some(oer_protocols_ieee80211_wire::power::Dbm::new(0)),
        individual_no_ack: PhyFormat::NonHt.set(),
        station_receive_filters: ReceiveRule::BSS_MEMBER
            .union(ReceiveRule::OtherBssManagement.set()),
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

/// The world's pairwise key, as its engine keeps it: it numbers the
/// station's protected frames as a port's does.
#[derive(Debug, Eq, PartialEq)]
struct Key;

impl oer_protocols_ieee80211_core_upper_mac::ccmp::SoftwareCcmpKey for Key {}

/// The world's engine key, installed.
type EngineKey = oer_protocols_ieee80211_core_upper_mac::ccmp::InstalledCcmpTxKey<Key>;

/// The engine key the station's installation makes.
fn engine_key() -> EngineKey {
    oer_protocols_ieee80211_core_upper_mac::ccmp::InstalledCcmpTxKey::install(
        Key,
        oer_protocols_ieee80211_core_upper_mac::ccmp::CcmpPacketNumberStep::ONE,
    )
}

/// The test's types: its arbiter's and command credits' paths, and no
/// evidence of a frame's end.
struct Types<'id>(core::marker::PhantomData<fn(&'id ()) -> &'id ()>);

impl<'id> StaTypes for Types<'id> {
    type GatePath = TestGatePath<'id>;
    type ConfigurationPath = TestConfigurationPath<'id>;
    type AckEvidence = ();
    type AirDenied = ();
    type RxMeta = RxMeta;
}

const SNONCE: oer_protocols_ieee80211_wire::eapol::Nonce =
    oer_protocols_ieee80211_wire::eapol::Nonce::new([3; 32]);

struct Callbacks {
    nonce_calls: usize,
    blocks: CountingBlocks,
}
impl StaCallbacks for Callbacks {
    type AesEngine = CountingBlocks;
    fn nonce(&mut self) -> [u8; 32] {
        self.nonce_calls += 1;
        *SNONCE.octets()
    }
    fn aes_engine(&mut self) -> &mut CountingBlocks {
        &mut self.blocks
    }
}

const SSID: &[u8] = b"open-net";

static CAPABILITIES: AssociationCapabilities = AssociationCapabilities {
    ht: oer_protocols_ieee80211_wire::station::HtCapabilityElements {
        mhz20: [0; 28],
        mhz40: [0; 28],
    },
    ht_with_he: [0; 28],
    he: [0; 24],
    he_extended: None,
    wmm: [0; 9],
};

/// The software block an image composes as an engine, counting its key
/// loads (one per key-data unwrap); with `refuse`, it refuses the key as a
/// failed accelerator does.
struct CountingBlocks {
    loads: usize,
    refuse: bool,
}
/// [`CountingBlocks`] with a key loaded: the software block, which may
/// stop only because its engine may.
struct CountingKeyed(oer_portable_aes_software::SoftwareAes128Keyed);
impl oer_portable_crypto::block::BlockEngine for CountingKeyed {
    type Stop = oer_portable_crypto::block::EngineStopped;
    fn encrypt(&mut self, block: &mut oer_portable_crypto::block::Block) -> Result<(), Self::Stop> {
        let Ok(()) = self.0.encrypt(block);
        Ok(())
    }
    fn decrypt(&mut self, block: &mut oer_portable_crypto::block::Block) -> Result<(), Self::Stop> {
        let Ok(()) = self.0.decrypt(block);
        Ok(())
    }
}
impl oer_portable_crypto::block::Aes128Engine for CountingBlocks {
    type Stop = oer_portable_crypto::block::EngineStopped;
    type Keyed<'a>
        = CountingKeyed
    where
        Self: 'a;
    fn load(
        &mut self,
        key: &oer_portable_crypto::Aes128Key,
    ) -> Result<Self::Keyed<'_>, Self::Stop> {
        self.loads += 1;
        if self.refuse {
            return Err(oer_portable_crypto::block::EngineStopped);
        }
        let Ok(keyed) = oer_portable_crypto::block::Aes128Engine::load(
            &mut oer_portable_aes_software::SoftwareAes128,
            key,
        );
        Ok(CountingKeyed(keyed))
    }
}

fn channel<K: Ieee80211Capabilities>(number: u8) -> SupportedChannel<K> {
    SupportedChannel::new(
        oer_protocols_radio_regulatory::TEST_DOMAIN
            .permit(
                oer_protocols_ieee80211_contracts_port::RegulatedChannel::from(
                    Channel::ghz2_4(number, ChannelWidth::Mhz20).unwrap(),
                ),
            )
            .unwrap(),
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
    meta.rssi_dbm =
        RxEvidence::HardwareObserved(oer_protocols_ieee80211_wire::power::Dbm::new(-40));
    meta.noise_floor_dbm =
        RxEvidence::HardwareObserved(oer_protocols_ieee80211_wire::power::Dbm::new(-95));
    meta
}

fn verified_meta() -> RxMeta {
    let mut meta = meta();
    meta.crypto = RxEvidence::HardwareObserved(
        oer_protocols_ieee80211_contracts_port::RxCryptoStatus::DecryptedAndIntegrityVerified,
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

/// What the world saw the station and the arbiter do.
#[derive(Debug, Eq, PartialEq)]
enum Seen {
    Retune(u8),
    Configure(&'static str),
    Transmit { subtype: u16, on: u8 },
    Notify(StaNotice),
    AccessPoint(AccessPointCommand<Caps>),
    Upstream(UpstreamFact<Caps>),
    InstallPairwise([u8; 16]),
    InstallGroup(u8),
    ReplaceGroup(u8),
    SelectGroup,
    RemoveKey,
    Edca(WmmParameterSet),
    He(oer_protocols_ieee80211_contracts_port::StationHe),
}

/// Counts the station's token losses and RSN input drops, each test's own.
#[derive(Default)]
struct Losses {
    places: u32,
    rsn: u32,
    scan: Option<crate::events::ScanOutcome>,
    /// Each change of the connect's step.
    steps: Vec<(ConnectStep, Option<u8>)>,
    heard: Option<(Instant, crate::events::ScanHeard)>,
    /// The scan probes built.
    built: u32,
    /// Each scan probe's end.
    probes: Vec<crate::events::ScanProbeEnd>,
}

impl EventSink<StaEvent> for Losses {
    fn event(&mut self, event: StaEvent) {
        match event {
            StaEvent::PlaceLost => self.places += 1,
            StaEvent::RsnInputDropped(_) => self.rsn += 1,
            StaEvent::ScanBssObserved(outcome) => self.scan = Some(outcome),
            StaEvent::BlockAckRequestSent => {}
            StaEvent::ConnectStep { step, channel, .. } => {
                if self.steps.last() != Some(&(step, channel)) {
                    self.steps.push((step, channel));
                }
            }
            StaEvent::ScanHeard { at, heard } => self.heard = Some((at, heard)),
            StaEvent::ScanProbeBuilt { .. } => self.built += 1,
            StaEvent::ScanProbeEnded { end, .. } => self.probes.push(end),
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
    /// The configurations wait for the test's confirmation.
    HoldConfigured,
    HoldKeyInstalls,
    HoldGroupRemovals,
    /// The link's return waits for the test.
    HoldLinkReturn,
    /// The station asked for its link back while the return is held.
    ReturnOwed,
    /// The next frame does not go: the service refuses it.
    UnsendNext,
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

/// The loop the thin service runs, with the test as the port.
struct World<'id, const G: usize = 2> {
    /// The port's holds and the world's owed steps (see [`Switch`]).
    switches: Switches,
    station: Station<'id, Types<'id>, Caps, Callbacks>,
    /// What the station's calls reported.
    losses: Losses,
    arbiter: Arbiter<'id, Caps, NoReservation, TestGatePath<'id>>,
    gate_issuer: GateIssuer<'id, TestGatePath<'id>>,
    seen: Vec<Seen>,
    completed: Vec<ObservedCommandTerminal>,
    command_credits: CommandCredits<'id>,
    /// The transmissions in flight, which the port ends in order.
    submitted: Vec<StaTxTag>,
    pending_installs: Vec<StaInput<'id, Types<'id>, Caps>>,
    /// The port's ends of key installations, replacements and selections.
    install_outcome: StaKeyOutcome,
    /// The port's ends of key removals.
    removal_outcome: StaKeyOutcome,
    pending_removals: Vec<StaInput<'id, Types<'id>, Caps>>,
    /// The outcomes of the next transmissions; delivered once none is
    /// queued.
    outcomes: std::collections::VecDeque<(Outcome, bool)>,
    /// The reason codes of the Deauthentications sent.
    deauthentications: Vec<ReasonCode>,
    /// Each EAPOL frame's Protected bit and whether it went under the key.
    eapol: Vec<(bool, bool)>,
    /// Every frame the station sent, in its buffer.
    frames: Vec<Vec<u8>>,
    /// The frames sent before the station said it associated, and its peer.
    associated: Option<(usize, Peer<RxMeta>)>,
    /// The signal of the frames the world delivers.
    rssi: i8,
    /// The station's link while the world holds it.
    link: Option<TestLink>,
    /// The station's pairwise key, as the world's engine installed it.
    pairwise: Option<EngineKey>,
    /// The SPP decision the station's last pairwise installation named.
    pairwise_spp: Option<oer_protocols_ieee80211_wire::security::Spp>,
    /// What the station told the link's holder, in order.
    link_actions: Vec<LinkSeen>,
    /// The packet numbers the link drew for the station's protected frames.
    packet_numbers: Vec<u64>,
}

/// The station's link as the test world holds it.
type TestLink = crate::link::LinkHandover<EngineKey>;

/// What the station told its link's holder.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum LinkSeen {
    HandOver,
    Hold,
    Release,
    Agreement(
        u8,
        Option<oer_protocols_ieee80211_core_datapath::plane::TxWindow>,
    ),
    Return,
    Sequence(u8),
}

/// A station with room for `G` group keys and no profile yet.
fn build_station<'id, const G: usize>(
    config: StaConfig<Caps, Callbacks>,
    resources: StationResources<'id, Types<'id>>,
) -> (
    Station<'id, Types<'id>, Caps, Callbacks>,
    StaCommandCredits<'id, TestConfigurationPath<'id>>,
) {
    #[cfg(not(feature = "placement"))]
    {
        Station::new(config, resources, GroupCapacity::<G>::new())
    }
    #[cfg(feature = "placement")]
    {
        let mut storage = core::mem::MaybeUninit::uninit();
        let mut credits = None;
        let station = oer_portable_memory::Placed::init(&mut storage, |storage| {
            let (station, granted) =
                Station::init(storage, config, resources, GroupCapacity::<G>::new());
            credits = Some(granted);
            station
        });
        (
            station.read(),
            credits.expect("placed station command credits"),
        )
    }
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
        Self::with_builder::<G>(mint, skipped_absences, |config, resources| {
            let (mut station, credits) = build_station::<G>(config, resources);
            station
                .set_profile(test_profile(security))
                .expect("an idle station takes its profile");
            (station, credits)
        })
    }

    fn with_builder<const G: usize>(
        mint: Mint<'id, TestPools>,
        skipped_absences: u8,
        build: impl FnOnce(
            StaConfig<Caps, Callbacks>,
            StationResources<'id, Types<'id>>,
        ) -> (
            Station<'id, Types<'id>, Caps, Callbacks>,
            StaCommandCredits<'id, TestConfigurationPath<'id>>,
        ),
    ) -> World<'id, G> {
        let channels = heapless::Vec::from_slice(&[scan(1), scan(6)]).unwrap();
        let ((gate, gate_issuer, authority), ()) = mint.into_pools();
        // The pool gives the gate closed; the arbiter is built with it open.
        let gate = gate_issuer.open(gate);
        let (arbiter, place, absence) = Arbiter::new(
            ArbiterPolicy::DEFAULT.checked(Duration::ZERO).unwrap(),
            channel(1),
            authority,
            gate,
        );
        let config = StaConfig {
            address: oer_protocols_ieee80211_wire::address::OwnAddress::new(
                oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(LOCAL)).unwrap(),
            ),
            channels,
            wide_channels: heapless::Vec::new(),
            dwell: Duration::from_millis(10),
            skipped_absences,
            access_point_margin_db: 6,
            supported_rates: [0x82, 0x84, 0x8b, 0x96, 0x0c, 0x12, 0x18, 0x24],
            association: &CAPABILITIES,
            listen_interval: StationListenInterval::new(10).unwrap(),
            tx_block_ack: None,
            callbacks: Callbacks {
                nonce_calls: 0,
                blocks: CountingBlocks {
                    loads: 0,
                    refuse: false,
                },
            },
        };
        let resources = StationResources {
            place,
            absence_place: absence,
        };
        let (station, command_credits) = build(config, resources);
        World {
            station,
            losses: Losses::default(),
            command_credits: CommandCredits::new(command_credits),
            arbiter,
            gate_issuer,
            seen: Vec::new(),
            completed: Vec::new(),
            submitted: Vec::new(),
            pending_installs: Vec::new(),
            install_outcome: StaKeyOutcome::Done,
            removal_outcome: StaKeyOutcome::Done,
            switches: Switches::default(),
            pending_removals: Vec::new(),
            outcomes: std::collections::VecDeque::new(),
            deauthentications: Vec::new(),
            eapol: Vec::new(),
            frames: Vec::new(),
            associated: None,
            rssi: i8::MIN,
            link: None,
            pairwise: None,
            pairwise_spp: None,
            link_actions: Vec::new(),
            packet_numbers: Vec::new(),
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
    fn take(&mut self, kind: StaCommand) -> StaCommandPermission<'id, TestConfigurationPath<'id>> {
        match kind {
            StaCommand::Connect => self
                .connect
                .take()
                .expect("fixture owns connect credit")
                .into(),
            StaCommand::BackgroundScan => {
                self.scan.take().expect("fixture owns scan credit").into()
            }
            StaCommand::Disconnect => self
                .disconnect
                .take()
                .expect("fixture owns disconnect credit")
                .into(),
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

/// What the world records of a frame the station hands out, borrowed beside
/// the station whose buffer the frame is in.
struct Record<'w> {
    frames: &'w mut Vec<Vec<u8>>,
    seen: &'w mut Vec<Seen>,
    eapol: &'w mut Vec<(bool, bool)>,
    deauthentications: &'w mut Vec<ReasonCode>,
    submitted: &'w mut Vec<StaTxTag>,
    packet_numbers: &'w mut Vec<u64>,
    pairwise: &'w mut Option<EngineKey>,
    link: &'w mut Option<TestLink>,
    on: u8,
}

/// The station's next action at `now` after every change of its link that
/// the service takes first ([`Station::poll_link`]), with only the station
/// borrowed.
macro_rules! poll {
    ($world:ident, $now:expr) => {{
        $world.drain_link();
        $world.station.poll_action($now, &mut $world.losses)
    }};
}

/// The world's record of a frame, from its fields beside the station.
macro_rules! record {
    ($world:ident) => {
        Record {
            frames: &mut $world.frames,
            seen: &mut $world.seen,
            eapol: &mut $world.eapol,
            deauthentications: &mut $world.deauthentications,
            submitted: &mut $world.submitted,
            packet_numbers: &mut $world.packet_numbers,
            pairwise: &mut $world.pairwise,
            link: &mut $world.link,
            on: $world.arbiter.channel().map_or(0, |c| c.channel().number()),
        }
    };
}

/// Whether a frame the station sent goes under its pairwise key.
#[derive(Clone, Copy, PartialEq)]
enum Sealing {
    Pairwise,
    Open,
}

/// One frame the station sent: the world records it and holds its tag
/// until its end.
fn transmitted(record: Record<'_>, mut transmit: StaTransmit<'_, Caps>, sealing: Sealing) {
    // The link's holder numbers the link's frames as it submits them.
    let keyed = sealing == Sealing::Pairwise
        || matches!(
            transmit.number,
            crate::link::FrameNumber::Link {
                protected: true,
                ..
            }
        );
    if let crate::link::FrameNumber::Link { .. } = transmit.number {
        let link = record
            .link
            .as_mut()
            .expect("a frame the link numbers goes while the world holds the link");
        crate::link::number(link.numbers_mut(), &mut transmit)
            .expect("the link numbers the station's frame");
    }
    // The engine draws every protected frame's packet number from its key:
    // the link's holder for the link's frames, the port for the station's.
    if keyed {
        let key = match transmit.number {
            crate::link::FrameNumber::Link { .. } => record
                .link
                .as_mut()
                .and_then(|link| link.numbers_and_key().1),
            crate::link::FrameNumber::Open => record.pairwise.as_mut(),
        };
        let numbered = key
            .and_then(|key| key.allocate().ok())
            .expect("a protected frame goes under the engine's key");
        record.packet_numbers.push(numbered.value());
    }
    let frame: &[u8] = transmit.bytes;
    let length = match &transmit.frame {
        StaFrame::Individual(frame) => frame.len().get(),
        StaFrame::Group(frame) => frame.len().get(),
        // The port encodes a BlockAckReq; the buffer holds no bytes of it.
        StaFrame::BlockAckRequest { .. } => 0,
    };
    if length == 0 {
        record.frames.push(Vec::new());
        record.seen.push(Seen::Transmit {
            subtype: 0x0084,
            on: record.on,
        });
        record.submitted.push(transmit.tag);
        return;
    }
    // A Null's PM bit tells its power state apart.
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
        && frame[..length].get(ether_type..ether_type + 2) == Some(&[0x88, 0x8e][..]);
    if eapol {
        record.eapol.push((protected, keyed));
    }
    record.frames.push(frame[..length].to_vec());
    // Authentication, Association and EAPOL are the connection's frames.
    assert_eq!(
        transmit.class,
        match subtype {
            _ if eapol => StaFrameClass::Connection(ConnectionFrame::Eapol),
            0x00b0 => StaFrameClass::Connection(ConnectionFrame::Authentication),
            0x0000 => StaFrameClass::Connection(ConnectionFrame::Association),
            _ => StaFrameClass::Normal,
        }
    );
    if subtype == 0x00c0 {
        let body = 24 + usize::from(protected) * 8;
        record
            .deauthentications
            .push(ReasonCodeField::from_bytes([frame[body], frame[body + 1]]).code());
    }
    record.seen.push(Seen::Transmit {
        subtype,
        on: record.on,
    });
    record.submitted.push(transmit.tag);
}

impl<'id, const G: usize> World<'id, G> {
    fn command(
        &mut self,
        now: Instant,
        correlation: u64,
        command: StaCommand,
    ) -> Result<(), ObservedCommandRefused> {
        let permission = self.command_credits.take(command);
        self.station
            .command(now, StaRequest::new(correlation, permission))
            .map_err(|refused| {
                let observation = ObservedCommandRefused {
                    request: ObservedRequest::of(&refused.request),
                    reason: refused.reason,
                };
                self.command_credits.restore(refused.request.into_parts().1);
                observation
            })
    }

    /// Run the loop at `now` until neither machine owes an action; the
    /// port confirms configurations and ends transmissions at once.
    fn run(&mut self, now: Instant) {
        // The most actions a test's world takes in one run.
        const ACTIONS: usize = 12;
        let mut actions = 0;
        loop {
            let mut acted = false;
            while let Some(action) = self.station.poll_action(now, &mut self.losses) {
                acted = true;
                actions += 1;
                assert!(actions <= ACTIONS, "the station settles");
                match action {
                    StaAction::Link(action) => {
                        let seen = match &action {
                            crate::link::LinkAction::HandOver(_) => LinkSeen::HandOver,
                            crate::link::LinkAction::Hold => LinkSeen::Hold,
                            crate::link::LinkAction::Release => LinkSeen::Release,
                            crate::link::LinkAction::Agreement { tid, window } => {
                                LinkSeen::Agreement(tid.value(), *window)
                            }
                            crate::link::LinkAction::Return => LinkSeen::Return,
                            crate::link::LinkAction::Sequence(tid) => {
                                LinkSeen::Sequence(tid.value())
                            }
                        };
                        self.link_actions.push(seen);
                        self.link_action(action);
                    }
                    StaAction::RequestChannel(request, place) => {
                        let answer = self.arbiter.request(now, request, place);
                        self.station
                            .input(now, StaInput::Answer(answer), &mut self.losses);
                    }
                    StaAction::ReleaseChannel(lease) => self.arbiter.release(lease),
                    StaAction::RequestAbsence {
                        request,
                        home,
                        place,
                    } => {
                        let answer = self.arbiter.request_absence(now, request, home, place);
                        self.station
                            .input(now, StaInput::AbsenceAnswer(answer), &mut self.losses);
                    }
                    StaAction::BlockAck(request) => {
                        if matches!(
                            request.action(),
                            oer_protocols_ieee80211_wire::block_ack::frame::BlockAckAction::AddbaRequest { .. }
                        ) {
                            let reply = request.decline().map_err(|_| "valid request").unwrap();
                            let action = self
                                .station
                                .try_block_ack_reply(reply)
                                .map_err(|(_, reason)| reason)
                                .unwrap();
                            match action {
                                StaAction::Transmit(transmit) => {
                                    transmitted(record!(self), transmit, Sealing::Open)
                                }
                                StaAction::TransmitProtected(transmit) => {
                                    transmitted(record!(self), transmit, Sealing::Pairwise)
                                }
                                _ => panic!("a Block Ack response is a control transmission"),
                            }
                        }
                    }
                    StaAction::Ready(id) => self.arbiter.ready(id),
                    StaAction::SetEdca(edca) => self.seen.push(Seen::Edca(edca.get().wmm())),
                    StaAction::SetHe(he) => self.seen.push(Seen::He(he)),
                    StaAction::InstallPairwiseKey { key, spp, .. } => {
                        self.seen.push(Seen::InstallPairwise(*key.as_bytes()));
                        self.pairwise_spp = Some(spp);
                        self.pairwise = Some(engine_key());
                        self.installed(now, StaInput::PairwiseKeyEnded(self.install_outcome));
                    }
                    StaAction::InstallGroupKey { place, key_id, .. } => {
                        self.seen.push(Seen::InstallGroup(key_id.get()));
                        self.installed(now, StaInput::GroupKeyEnded { place, outcome: self.install_outcome });
                    }
                    StaAction::RemovePairwiseKey => {
                        self.seen.push(Seen::RemoveKey);
                        self.pairwise = None;
                        self.station
                            .input(now, StaInput::PairwiseKeyEnded(self.removal_outcome), &mut self.losses);
                    }
                    StaAction::RemoveGroupKey { place } => {
                        self.seen.push(Seen::RemoveKey);
                        let removed = StaInput::GroupKeyEnded { place, outcome: self.removal_outcome };
                        if self.switches.has(Switch::HoldGroupRemovals) {
                            self.pending_removals.push(removed);
                        } else {
                            self.input(now, removed);
                        }
                    }
                    StaAction::SelectGroupKey { place, .. } => {
                        self.seen.push(Seen::SelectGroup);
                        self.installed(now, StaInput::GroupKeyEnded { place, outcome: self.install_outcome });
                    }
                    StaAction::ReplaceGroupKey { place, key_id, .. } => {
                        self.seen.push(Seen::ReplaceGroup(key_id.get()));
                        self.installed(now, StaInput::GroupKeyEnded { place, outcome: self.install_outcome });
                    }
                    StaAction::ExchangeLease(old) => {
                        let new = self.arbiter.exchange(old);
                        self.station
                            .input(now, StaInput::Exchanged(new), &mut self.losses);
                    }
                    StaAction::Upstream(fact) => {
                        self.seen.push(Seen::Upstream(fact));
                        self.arbiter.upstream(now, fact);
                    }
                    StaAction::Configure(receive) => {
                        self.seen.push(Seen::Configure(match receive {
                            StaReceive::Off => "off",
                            StaReceive::Rule(StationReceive::OtherBssManagement) => "scan",
                            StaReceive::Rule(StationReceive::Bss { filter, .. })
                                if filter.get() == ReceiveRule::BSS_MEMBER =>
                            {
                                "bss"
                            }
                            StaReceive::Rule(StationReceive::Bss { .. }) => "bss+scan",
                        }));
                        assert!(!self.switches.raise(Switch::Configuring));
                    }
                    StaAction::Transmit(transmit) => {
                        transmitted(record!(self), transmit, Sealing::Open)
                    }
                    // A frame under the key goes as any other; the world's
                    // engine numbers it.
                    StaAction::TransmitProtected(transmit) => {
                        transmitted(record!(self), transmit, Sealing::Pairwise)
                    }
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
                        self.seen.push(Seen::AccessPoint(command));
                    }
                    // The gate closes once every transmission ended.
                    ArbiterAction::CloseGate { gate, .. } => {
                        self.end_transmissions(now);
                        self.arbiter.gate_closed(self.gate_issuer.close(gate));
                    }
                    ArbiterAction::Retune(to) => {
                        self.seen
                            .push(Seen::Retune(to.channel().channel().number()));
                        self.arbiter.retuned(to);
                    }
                    ArbiterAction::OpenGate(closed) => {
                        self.arbiter.gate_opened(self.gate_issuer.open(closed))
                    }
                }
            }
            if !self.switches.has(Switch::HoldConfigured) && self.switches.take(Switch::Configuring)
            {
                self.station
                    .input(now, StaInput::Configured, &mut self.losses);
                acted = true;
            }
            if !self.switches.has(Switch::HoldTransmissions) && !self.submitted.is_empty() {
                self.end_transmissions(now);
                acted = true;
            }
            if !acted {
                return;
            }
        }
    }

    /// The key-data unwraps the station ran, in its steps.
    fn unwraps(&self) -> usize {
        self.station.config.callbacks.blocks.loads
    }

    fn installed(&mut self, now: Instant, input: StaInput<'id, Types<'id>, Caps>) {
        if self.switches.has(Switch::HoldKeyInstalls) {
            self.pending_installs.push(input);
        } else {
            self.input(now, input);
        }
    }

    /// Take one change the station made to its link, as the service does.
    fn link_action(&mut self, action: crate::link::LinkAction) {
        match action {
            // The engine's key goes with a protected link and comes back
            // with it.
            crate::link::LinkAction::HandOver(link) => {
                let key = if link.protection()
                    == oer_protocols_ieee80211_wire::security::LinkProtection::Ccmp
                {
                    self.pairwise.take()
                } else {
                    None
                };
                assert!(
                    self.link.replace(link.with_key(key)).is_none(),
                    "one link at a time"
                );
            }
            crate::link::LinkAction::Hold => self
                .link
                .as_mut()
                .unwrap()
                .carry(crate::link::Carriage::Held),
            crate::link::LinkAction::Release => self
                .link
                .as_mut()
                .unwrap()
                .carry(crate::link::Carriage::Carries),
            crate::link::LinkAction::Agreement { tid, window } => {
                let _ = self.link.as_mut().unwrap().agreement(tid, window);
            }
            crate::link::LinkAction::Return if self.switches.has(Switch::HoldLinkReturn) => {
                self.switches.on(Switch::ReturnOwed)
            }
            crate::link::LinkAction::Return => {
                let link = self.link.take().expect("the station lent its link");
                let (link, key) = link.into_return();
                if key.is_some() {
                    self.pairwise = key;
                }
                self.station.link_returned(link);
            }
            crate::link::LinkAction::Sequence(tid) => {
                let next = self
                    .link
                    .as_ref()
                    .expect("the station asks the link's holder")
                    .numbers()
                    .next(tid);
                self.station.tx_sequence(tid, next);
            }
        }
    }

    /// The replay check of the station's keys: its link's once the
    /// station lent it, the station's own before.
    fn replay(&mut self) -> &mut CcmpRxReplayEpoch {
        match self.link.as_mut() {
            Some(link) => link.replay_mut().expect("a protected link"),
            None => active_replay(&mut self.station.state).expect("a protected station"),
        }
    }

    /// Take every change of the station's link the service takes before
    /// its next step.
    fn drain_link(&mut self) {
        while let Some(action) = self.station.poll_link() {
            self.link_action(action);
        }
    }

    /// Give the station its link back, as the service does before the
    /// station finishes.
    fn return_link(&mut self) {
        if let Some(link) = self.link.take() {
            let (link, key) = link.into_return();
            if key.is_some() {
                self.pairwise = key;
            }
            self.station.link_returned(link);
        }
    }

    /// Feed the station an input as the service does: a group key's
    /// terminal reaches the link's replay check first.
    fn input(&mut self, now: Instant, input: StaInput<'id, Types<'id>, Caps>) {
        if let Some(link) = self.link.as_mut() {
            link.group_terminal(&mut self.station, &input);
        }
        self.station.input(now, input, &mut self.losses);
    }

    /// Take a received frame as the service does: the station's link admits
    /// its data and hands EAPOL to the station; any other frame is the
    /// station's.
    fn deliver(
        &mut self,
        now: Instant,
        frame: &[u8],
        meta: RxMeta,
    ) -> Result<StaReceived, StaRxError<oer_portable_crypto::block::EngineStopped>> {
        self.deliver_with(now, frame, meta, |_| {})
    }

    /// [`Self::deliver`], each data MSDU to `deliver`.
    fn deliver_with<'f>(
        &mut self,
        now: Instant,
        frame: &'f [u8],
        meta: RxMeta,
        deliver: impl FnMut(crate::data::MsduDelivery<'f>),
    ) -> Result<StaReceived, StaRxError<oer_portable_crypto::block::EngineStopped>> {
        let station = &mut self.station;
        let routed = match self.link.as_mut() {
            Some(link) => link.receive(
                oer_protocols_ieee80211_wire::frame::DecodedHeader::decode(frame),
                &meta,
                deliver,
                |payload, protection| station.eapol(payload, protection),
            ),
            None => crate::link::LinkRx::Station,
        };
        match routed {
            crate::link::LinkRx::Taken(result) => result,
            crate::link::LinkRx::Station => {
                self.station.receive(now, frame, meta, &mut self.losses)
            }
        }
    }

    fn end_transmissions(&mut self, now: Instant) {
        for tag in self.submitted.drain(..).collect::<Vec<_>>() {
            // The service did not send it: it ends refused.
            if self.switches.take(Switch::UnsendNext) {
                self.station.input(
                    now,
                    StaInput::FrameEnded {
                        tag,
                        end: StaFrameEnd::Refused(crate::machine::TxRefusal::NoRate),
                    },
                    &mut self.losses,
                );
                continue;
            }
            let (completion, _published) = self
                .outcomes
                .pop_front()
                .unwrap_or((ended(End::Delivered), true));
            self.station.input(
                now,
                StaInput::FrameEnded {
                    tag,
                    end: StaFrameEnd::Sent(completion),
                },
                &mut self.losses,
            );
        }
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
        let mut meta = meta();
        if self.rssi != i8::MIN {
            meta.rssi_dbm = RxEvidence::HardwareObserved(
                oer_protocols_ieee80211_wire::power::Dbm::new(self.rssi),
            );
        }
        let _ = self.deliver(now, frame, meta);
        self.run(now);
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
        let next = [self.station.poll_deadline(), self.arbiter.poll_deadline()]
            .into_iter()
            .flatten()
            .min()
            .expect("a machine waits for a deadline");
        self.station.input(next, StaInput::Tick, &mut self.losses);
        self.run(next);
        next
    }
}

/// A WMM Parameter element of `count` whose Best Effort record waits
/// `aifsn` with `ecw_max`; the other records are the standard's.
fn wmm_element(count: u8, aifsn: u8, ecw_max: u8) -> [u8; 26] {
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
        (ecw_max << 4) | 4,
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
        // A set beyond the backend's contention window leaves the current
        // one.
        world.receive(at(34), &with_element(&beacon(), &wmm_element(4, 6, 15)));
        assert_eq!(edca_seen(&mut world), []);
        assert!(world.station.is_connected());
    });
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
                Seen::He(oer_protocols_ieee80211_contracts_port::StationHe::Off),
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
        meta.rssi_dbm =
            RxEvidence::HardwareObserved(oer_protocols_ieee80211_wire::power::Dbm::new(-40));
        meta.noise_floor_dbm =
            RxEvidence::HardwareObserved(oer_protocols_ieee80211_wire::power::Dbm::new(-95));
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
                    channel: 6,
                    phy: oer_protocols_ieee80211_core_upper_mac::phy_mode::NegotiatedPhy::NonHt
                        .mode(),
                }),
                Seen::Upstream(UpstreamFact::Connected(channel(6))),
            ]
        );
        assert!(world.station.is_connected());
        // What a rate selection starts from: the PHY the association made and
        // the metadata its response arrived with.
        let peer = world.station.peer().unwrap();
        assert_eq!(
            peer.associated.phy,
            oer_protocols_ieee80211_core_upper_mac::phy_mode::NegotiatedPhy::NonHt.mode()
        );
        assert_eq!(peer.response, meta);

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
        assert!(world.station.place.is_some());
    });
}

#[test]
fn refused_background_absence_returns_the_original_request_and_exact_reason() {
    use oer_protocols_ieee80211_core_arbiter::AbsenceRefusal;
    for reason in [
        AbsenceRefusal::ScheduleExhausted,
        AbsenceRefusal::NotConnected,
        AbsenceRefusal::PrimaryEnds { at: at(99) },
        AbsenceRefusal::IdentityExhausted,
    ] {
        installed(|mint| {
            let mut world = connected_world(mint);
            world.completed.clear();
            world
                .command(at(50), 42, StaCommand::BackgroundScan)
                .unwrap();
            assert!(world.command_credits.scan.is_none());
            let Some(StaAction::RequestAbsence { place, .. }) = poll!(world, at(50)) else {
                panic!()
            };
            world.input(
                at(50),
                StaInput::AbsenceAnswer(AbsenceAnswer::Refused(reason, place)),
            );
            assert!(
                world.command_credits.scan.is_none(),
                "terminal still owns the scan credit"
            );
            // A second kind of command cannot overwrite the scan's terminal.
            world.command(at(50), 45, StaCommand::Disconnect).unwrap();
            world.run(at(50));
            assert_eq!(
                world.completed,
                [
                    ObservedCommandTerminal {
                        request: ObservedRequest::new(42, StaCommand::BackgroundScan),
                        outcome: StaCommandOutcome::BackgroundScan {
                            interrupted: Some(BackgroundScanEnd::AbsenceRefused(reason))
                        },
                    },
                    ObservedCommandTerminal {
                        request: ObservedRequest::new(45, StaCommand::Disconnect),
                        outcome: StaCommandOutcome::Disconnected(StaDisconnectReason::Requested),
                    },
                ]
            );
            assert!(world.station.absence_place.is_some());
            assert!(poll!(world, at(50)).is_none());
            assert!(world.station.poll_deadline().is_none());
        });
    }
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
        world
            .station
            .input(at(1), StaInput::Configured, &mut world.losses);
        // The configurations stay held, so the next visit stops before its
        // own probe.
        world.run(at(11));
        assert!(world.take().contains(&Seen::Retune(6)));
        assert_eq!(world.losses.built, 0);
        assert_eq!(world.losses.probes, []);
    });
}

#[test]
fn a_probe_reports_what_its_end_says_of_the_air() {
    use crate::events::ScanProbeEnd;
    use oer_protocols_ieee80211_contracts_port::{IndeterminateCause, WithdrawCause};
    for (outcome, expected) in [
        (Some(ended(End::Delivered)), ScanProbeEnd::Transmitted),
        (Some(ended(End::ContentionLimit)), ScanProbeEnd::Transmitted),
        (
            Some(TxOutcome::Indeterminate(
                IndeterminateCause::HardwareTimeout,
            )),
            ScanProbeEnd::Unknown,
        ),
        (None, ScanProbeEnd::NotTransmitted),
    ] {
        installed(|mint| {
            let mut world = World::new(mint, 3);
            match outcome {
                Some(outcome) => world.outcomes.push_back((outcome, true)),
                None => world.switches.on(Switch::UnsendNext),
            }
            world.command(at(0), 1, StaCommand::Connect).unwrap();
            world.run(at(0));
            assert_eq!(world.losses.built, 1);
            assert_eq!(world.losses.probes, [expected]);
        });
    }
    let air = oer_protocols_ieee80211_contracts_port::Air {
        transmissions: NonZeroU16::MIN,
        rate: PhyRate::Legacy(LegacyRate::Ofdm6M),
    };
    let of = |end: SingleEnd<(), ()>| ScanProbeEnd::of(&TxOutcome::Ended(end));
    for end in [
        SingleEnd::AckTimeout(air),
        SingleEnd::CtsTimeout(Some(air)),
        SingleEnd::ContentionLimit(Some(air)),
        SingleEnd::AirDenied {
            denial: (),
            air: Some(air),
        },
    ] {
        assert_eq!(of(end), ScanProbeEnd::Transmitted);
    }
    for end in [
        SingleEnd::CtsTimeout(None),
        SingleEnd::ContentionLimit(None),
        SingleEnd::AirDenied {
            denial: (),
            air: None,
        },
    ] {
        assert_eq!(of(end), ScanProbeEnd::NotTransmitted);
    }
    for outcome in [
        Outcome::Expired { msdus: 1 },
        Outcome::Withdrawn(WithdrawCause::GateClosed),
        Outcome::Indeterminate(IndeterminateCause::KeyRefused),
    ] {
        assert_eq!(ScanProbeEnd::of(&outcome), ScanProbeEnd::Unknown);
    }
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
        heard.rssi_dbm =
            RxEvidence::HardwareObserved(oer_protocols_ieee80211_wire::power::Dbm::new(-40));
        let _ = world.deliver(now, &beacon(), heard);
        assert_eq!(
            world.losses.heard,
            Some((
                now,
                crate::events::ScanHeard {
                    own: true,
                    frame: crate::events::ScanFrame::Beacon,
                    addressing: crate::events::Addressing::Overheard,
                    rssi: Some(-40),
                }
            ))
        );
        world.advance();
        world.answer_authentication(at(30), 0);
        let _ = world.deliver(at(31), &open_association_response(), meta());
        world.run(at(31));
        assert_eq!(
            world.losses.probes,
            [crate::events::ScanProbeEnd::Transmitted; 2],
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
            reached(Step::ScanAsk, Some(1)),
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
fn absence_schedule_exhaustion_completes_the_accepted_background_scan() {
    use oer_protocols_ieee80211_core_arbiter::AbsenceRefusal;
    installed(|mint| {
        let mut world = connected_world(mint);
        // The dwell itself fits, but the arbiter's preparation and return do not.
        let now = Instant::from_micros(u64::MAX - world.station.config.dwell.as_micros());
        world.command(now, 61, StaCommand::BackgroundScan).unwrap();
        world.drain_link();
        let Some(StaAction::RequestAbsence {
            request,
            home,
            place,
        }) = world.station.poll_action(now, &mut world.losses)
        else {
            panic!()
        };
        let answer = world.arbiter.request_absence(now, request, home, place);
        assert!(matches!(
            answer,
            AbsenceAnswer::Refused(AbsenceRefusal::ScheduleExhausted, _)
        ));
        world.input(now, StaInput::AbsenceAnswer(answer));
        let Some(StaAction::CommandCompleted(terminal)) = poll!(world, now) else {
            panic!()
        };
        assert_eq!(terminal.request.correlation(), 61);
        assert_eq!(
            terminal.outcome,
            StaCommandOutcome::BackgroundScan {
                interrupted: Some(BackgroundScanEnd::AbsenceRefused(
                    AbsenceRefusal::ScheduleExhausted
                ))
            }
        );
        assert!(world.station.is_connected());
        assert!(poll!(world, now).is_none());
        assert!(world.station.poll_deadline().is_none());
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
        assert!(matches!(
            poll!(world, at(0)),
            Some(StaAction::RequestChannel(..))
        ));
        assert!(world.completed.is_empty());
    });
}

#[test]
fn beside_an_access_point_the_scan_goes_in_absences_after_its_tbtts() {
    installed(|mint| {
        let mut world = World::new(mint, 3);
        world.arbiter.access_point(
            at(0),
            AccessPointFact::Running {
                channel: channel(1),
                next_tbtt: at(50),
                beacon_interval:
                    oer_protocols_ieee80211_core_arbiter::coordinator::BeaconInterval::new(
                        Duration::from_millis(100),
                    )
                    .unwrap(),
            },
        );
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
        // The absence ends before the next beacon: the port is back home.
        let back = world.advance();
        assert_eq!(back, at(62));
        assert_eq!(world.take().first(), Some(&Seen::Retune(1)));
    });
}

#[test]
fn a_scan_ends_with_a_partial_result_after_skipped_absences() {
    installed(|mint| {
        let mut world = World::new(mint, 2);
        world.arbiter.access_point(
            at(0),
            AccessPointFact::Running {
                channel: channel(1),
                next_tbtt: at(50),
                beacon_interval:
                    oer_protocols_ieee80211_core_arbiter::coordinator::BeaconInterval::new(
                        Duration::from_millis(100),
                    )
                    .unwrap(),
            },
        );
        world.command(at(0), 1, StaCommand::Connect).unwrap();
        world.run(at(0));
        world.advance();
        world.take();
        // The access point stops before the absence, which cancels it, and
        // runs again before the station asks anew: twice in a row.
        for _ in 0..2 {
            world.arbiter.access_point(at(20), AccessPointFact::Stopped);
            world.arbiter.access_point(
                at(20),
                AccessPointFact::Running {
                    channel: channel(1),
                    next_tbtt: at(50),
                    beacon_interval:
                        oer_protocols_ieee80211_core_arbiter::coordinator::BeaconInterval::new(
                            Duration::from_millis(100),
                        )
                        .unwrap(),
                },
            );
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
    world.arbiter.access_point(
        at(0),
        AccessPointFact::Running {
            channel: channel(1),
            next_tbtt: at(50),
            beacon_interval:
                oer_protocols_ieee80211_core_arbiter::coordinator::BeaconInterval::new(
                    Duration::from_millis(100),
                )
                .unwrap(),
        },
    );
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
    matches!(
        seen,
        Seen::AccessPoint(AccessPointCommand::AnnounceSwitch { .. })
    )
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
                .contains(&Seen::AccessPoint(AccessPointCommand::AnnounceSwitch {
                    target: channel(6),
                    mode: oer_protocols_ieee80211_core_arbiter::SwitchMode::Continue,
                    count: 5,
                }))
        );
        assert_eq!(world.arbiter.channel(), Some(channel(1)));
        // The switch is due: the port moves, and the join authenticates there.
        world
            .arbiter
            .access_point(at(650), AccessPointFact::SwitchDue(channel(6)));
        world.run(at(650));
        assert_eq!(
            world.take(),
            [
                Seen::Retune(6),
                Seen::He(oer_protocols_ieee80211_contracts_port::StationHe::Off),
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
                .contains(&Seen::AccessPoint(AccessPointCommand::AnnounceSwitch {
                    target: channel(1),
                    mode: oer_protocols_ieee80211_core_arbiter::SwitchMode::Continue,
                    count: 5,
                }))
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

#[test]
fn refused_lease_exchange_releases_the_original_lease_and_resources() {
    installed(|mint| {
        let mut world = connected_world(mint);
        let Held::Lease(original) = core::mem::replace(&mut world.station.lease, Held::None) else {
            panic!("connected station owns its lease")
        };
        // No move occurred: the public arbiter API returns the same owner in
        // Err. Feed that refusal through the actual station cleanup path.
        let refused = world.arbiter.exchange(original);
        assert!(refused.is_err());
        world.input(at(40), StaInput::Exchanged(refused));
        world.run(at(40));
        let events = world.take();
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(
                    event,
                    Seen::Notify(StaNotice::Disconnected(
                        StaDisconnectReason::LeaseExchangeRefused
                    ))
                ))
                .count(),
            1
        );
        assert!(matches!(world.station.state, State::Idle));
        assert!(world.station.place.is_some());
        assert!(poll!(world, at(40)).is_none());
    });
}

fn connect_open_world<const G: usize>(mut world: World<'_, G>) -> World<'_, G> {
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
        metadata.channel = channel::<Caps>(received_channel).channel();
        world.deliver(now, &frame, metadata).unwrap();
        let observation = world
            .station
            .scan
            .observations()
            .find(|observation| observation.record.bssid.get() == Eui48::new(other_bssid))
            .unwrap();
        assert_eq!(observation.channel, received_channel);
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

#[test]
fn a_null_encoding_failure_leaves_once() {
    installed(|mint| {
        let mut world = connected_world(mint);
        // No frame fits the station's buffer now.
        world.station.frame.limit = 1;
        let State::Connected(connected) = &mut world.station.state else {
            panic!()
        };
        connected.wake = super::Owing::Owed;
        world.run(at(40));
        assert!(!world.station.is_connected());
        assert_eq!(
            world
                .seen
                .iter()
                .filter(|event| matches!(
                    event,
                    Seen::Notify(StaNotice::Disconnected(StaDisconnectReason::Encode))
                ))
                .count(),
            1
        );
        assert!(poll!(world, at(41)).is_none());
        assert_eq!(world.station.poll_deadline(), None);
    });
}

#[test]
fn a_frame_of_the_previous_connection_holds_its_place_until_its_end_which_changes_nothing_else() {
    installed(|mint| {
        let mut world = connected_world(mint);
        let old = world
            .station
            .transition()
            .0
            .encode_null(
                oer_protocols_ieee80211_wire::address::Bssid::new(
                    oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(BSSID)).unwrap(),
                )
                .unwrap(),
                StaPowerManagement::Active,
            )
            .unwrap();
        world.command(at(40), 2, StaCommand::Disconnect).unwrap();
        world.run(at(40));
        world.command(at(50), 1, StaCommand::Connect).unwrap();
        world.run(at(50));
        world.advance();
        world.receive(at(63), &beacon());
        world.advance();
        world.answer_authentication(at(80), 0);
        world.receive(at(81), &open_association_response());
        assert!(world.station.is_connected());
        let State::Connected(connected) = &mut world.station.state else {
            unreachable!()
        };
        connected.wake = super::Owing::Owed;
        // The old Null holds the connected station's place.
        assert!(poll!(world, at(82)).is_none());
        assert!(!world.station.is_current(&old.tag));
        world.input(
            at(83),
            StaInput::FrameEnded {
                tag: old.tag,
                end: StaFrameEnd::Sent(ended(End::Delivered)),
            },
        );
        let Some(StaAction::Transmit(current)) = poll!(world, at(83)) else {
            panic!("the new connection owes its own wake Null");
        };
        let current = current.tag;
        assert!(world.station.is_current(&current));
        let State::Connected(connected) = &world.station.state else {
            unreachable!()
        };
        assert!(
            connected.transmission == super::Transmission::Waking,
            "the new Null is outstanding"
        );
        world.input(
            at(84),
            StaInput::FrameEnded {
                tag: current,
                end: StaFrameEnd::Refused(crate::machine::TxRefusal::NoRate),
            },
        );
        let State::Connected(connected) = &world.station.state else {
            unreachable!()
        };
        assert_eq!(connected.transmission, super::Transmission::Free);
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
        world.outcomes.push_back((ended(End::AckTimeout), true));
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
        // The service cannot send the Null (no rate of its plan on the
        // channel): the station hears it as undelivered.
        world.switches.on(Switch::UnsendNext);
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
        world.outcomes.push_back((ended(End::AckTimeout), true));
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
fn a_const_group_capacity_builds_a_station_that_takes_a_personal_profile() {
    const CAPACITY: GroupCapacity<2> = GroupCapacity::new();
    installed(|mint| {
        let world = World::with_builder::<2>(mint, 3, |config, resources| {
            let (mut station, credits) = Station::new(config, resources, CAPACITY);
            station
                .set_profile(test_profile(StaSecurity::Personal {
                    password: oer_protocols_ieee80211_core_security_rsn::sae::SaePassword::new(
                        b"password",
                    )
                    .unwrap(),
                    pmk: Pmk::from_bytes(PMK),
                }))
                .unwrap();
            (station, credits)
        });
        assert_eq!(
            world.station.policy(),
            Some(StaSecurityPolicy::Wpa2Personal)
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
                    StaSecurity::Wpa2Personal {
                        pmk: Pmk::from_bytes(PMK),
                    }
                } else {
                    StaSecurity::Personal {
                        password: oer_protocols_ieee80211_core_security_rsn::sae::SaePassword::new(
                            b"password",
                        )
                        .unwrap(),
                        pmk: Pmk::from_bytes(PMK),
                    }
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
            let ptk = Pmk::from_bytes(PMK).derive_ptk(
                Akm::Psk,
                PtkContext {
                    authenticator_address: Eui48::new(BSSID),
                    supplicant_address: Eui48::new(LOCAL),
                    authenticator_nonce: ANONCE,
                    supplicant_nonce: SNONCE,
                },
            );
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
            .authenticate(&ptk, &mut SoftwareAes128)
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
                        channel: 6,
                        phy: oer_protocols_ieee80211_core_upper_mac::phy_mode::NegotiatedPhy::NonHt
                            .mode(),
                    }),
                    Seen::Upstream(UpstreamFact::Connected(channel(6))),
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

    let mut world = World::with_groups::<G>(
        mint,
        3,
        StaSecurity::Personal {
            password: oer_protocols_ieee80211_core_security_rsn::sae::SaePassword::new(b"password")
                .unwrap(),
            pmk: Pmk::from_bytes(PMK),
        },
    );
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
    let ptk = Pmk::from_bytes(PMK).derive_ptk(
        Akm::Psk,
        PtkContext {
            authenticator_address: Eui48::new(BSSID),
            supplicant_address: Eui48::new(LOCAL),
            authenticator_nonce: ANONCE,
            supplicant_nonce: SNONCE,
        },
    );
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
    .authenticate(&ptk, &mut SoftwareAes128)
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

        let mut world = World::with_groups::<1>(
            mint,
            3,
            StaSecurity::Personal {
                password: oer_protocols_ieee80211_core_security_rsn::sae::SaePassword::new(
                    b"password",
                )
                .unwrap(),
                pmk: Pmk::from_bytes(PMK),
            },
        );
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
        assert!(!seen.contains(&Seen::Notify(StaNotice::Disconnected(
            StaDisconnectReason::Encode
        ))));
    });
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
        .authenticate(&ptk, &mut SoftwareAes128)
        .unwrap();
        world.switches.on(Switch::UnsendNext);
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
        // changed from 1 to 0 (IEEE 802.11-2020, 12.7.2). The unmodified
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
        .authenticate(&ptk, &mut SoftwareAes128)
        .unwrap();
        world.receive(at(33), &eapol_frame(message3.as_bytes()));
        assert!(world.station.is_connected());
        assert!(world.take().contains(&Seen::InstallGroup(0)));
        assert_eq!(world.station.keys.free_group_places(), 0);
        world.command(at(34), 2, StaCommand::Disconnect).unwrap();
        world.run(at(34));
        assert_eq!(world.station.keys.pairwise, PairwiseKey::None);
        assert_eq!(world.station.keys.free_group_places(), 1);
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
    .authenticate(ptk, &mut SoftwareAes128)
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
        assert!(
            world
                .station
                .keys
                .groups
                .same_material(GroupKeyId::new(1).unwrap(), &[0x99; 16])
        );
        assert_eq!(world.station.keys.free_group_places(), 0);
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
        assert_eq!(peer.response, meta());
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

/// The TID and sequence number of a QoS Data frame.
fn tid_and_sequence(frame: &[u8]) -> (u8, u16) {
    (
        frame[24] & 0x0f,
        u16::from_le_bytes([frame[22], frame[23]]) >> 4,
    )
}

#[test]
fn eapol_and_data_on_tid_7_share_one_counter_and_tid_0_runs_on_across_a_rekey() {
    installed(|mint| {
        use oer_protocols_ieee80211_contracts_port::{
            DataPlanePort, HEADROOM, PortPools, RadioPort, StartPoll,
        };
        use oer_protocols_ieee80211_core_datapath::plane::{
            DataLink, DataPlane, Intake, OutboundMsdu,
        };
        use oer_protocols_ieee80211_testing_model::{
            MODEL_CHAIN_SLOTS, ModelCaps, ModelLink, ModelMemories, ModelMsdu, ModelPort,
            StationModel, model_memory,
        };
        use oer_protocols_ieee80211_wire::qos::WmmUserPriority;

        // A QoS BSS: the beacon advertises WMM.
        let mut beacon = wpa2_beacon().to_vec();
        beacon.extend_from_slice(&[0xdd, 7, 0x00, 0x50, 0xf2, 0x02, 0x00, 0x01, 0x00]);
        let (mut world, ptk) = wpa2_connected_by::<2>(mint, &beacon);
        // The frames' protection plays no part in their numbering.
        let header = oer_protocols_ieee80211_wire::station::StaDataHeaderTemplate::new(
            oer_protocols_ieee80211_wire::address::OwnAddress::new(
                oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(LOCAL)).unwrap(),
            ),
            oer_protocols_ieee80211_wire::address::Bssid::new(
                oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(BSSID)).unwrap(),
            )
            .unwrap(),
            oer_protocols_ieee80211_wire::data::PeerQos::Qos,
            oer_protocols_ieee80211_wire::security::LinkProtection::Open,
        )
        .unwrap();
        let model = core::pin::pin!(branded(
            async |mint: Mint<'_, PortPools<StationModel>>, grant| {
                let install = mint.into_pools();
                let (radio, _station) = install.data;
                let ModelMemories {
                    mut network, up, ..
                } = model_memory(grant);
                let mut port =
                    ModelPort::<'_, StationModel>::new(install.key, channel::<ModelCaps>(1), up);
                // The radio runs: its opening lends the queues' idle rights.
                let mut cx = core::task::Context::from_waker(core::task::Waker::noop());
                let starting = port.start(install.stopped, channel::<ModelCaps>(1), Instant::EPOCH);
                let Ok(StartPoll::Running(_running, opened)) =
                    port.poll_start(starting, &mut cx, Instant::EPOCH)
                else {
                    panic!("the model starts at once");
                };
                let idle = port.lend(opened);
                let (mut plane, closed) = DataPlane::<
                    '_,
                    ModelPort<'_, StationModel>,
                    MODEL_CHAIN_SLOTS,
                >::new(radio.chains, radio.queues);
                plane.open(closed, idle);
                plane.link(DataLink {
                    header,
                    admission: AcAdmission::default(),
                    retry: None,
                    ht: None,
                    windows: [None; 8],
                    protection: Default::default(),
                });
                let mut tag = 0;
                let mut send = |world: &mut World<'_>, priority: u8| -> (u8, u16) {
                    // The link's holder numbers the data from the link's
                    // spaces, as it numbers the station's own frames.
                    let link = world.link.as_mut().expect("the link is up");
                    let mut front = [0xab; HEADROOM];
                    let ethernet = &mut front[HEADROOM - 14..];
                    ethernet[..6].copy_from_slice(&BSSID);
                    ethernet[12..14].copy_from_slice(&0x0800u16.to_be_bytes());
                    tag += 1;
                    let msdu = OutboundMsdu {
                        memory: network
                            .memory(tag, ModelMsdu { len: 20, front })
                            .expect("the buffer is free"),
                        length: 14 + 20,
                        priority: WmmUserPriority::new(priority).unwrap(),
                    };
                    let (numbers, key) = link.numbers_and_key();
                    let taken = plane.intake(
                        &mut port,
                        &ModelLink { protected: false },
                        msdu,
                        numbers,
                        key,
                        Instant::from_micros(0),
                    );
                    assert!(matches!(taken, Intake::Taken(_)));
                    // The MPDU's front went into the headroom; withdrawn, its
                    // memory names it.
                    let before = network.came_up().len();
                    plane.withdraw_unpublished(&mut port, &mut ());
                    let id = *network.came_up()[before..]
                        .first()
                        .expect("the arena held the MPDU");
                    tid_and_sequence(port.front(id).expect("its front was written"))
                };
                assert_eq!(send(&mut world, 7), (7, 0));
                assert_eq!(send(&mut world, 0), (0, 0));
                // A rekey: Group Message 2 is QoS Data on TID 7, numbered in its space.
                let before = world.frames.len();
                world.receive_verified(at(50), &group_message1(&ptk, 3, 2));
                let group_message2 = world.frames[before..]
                    .iter()
                    .find(|frame| frame[0] & 0xfc == 0x88)
                    .expect("Group Message 2 went as QoS Data");
                assert_eq!(tid_and_sequence(group_message2), (7, 1));
                // TID 7 goes on after the EAPOL's number; TID 0 never lost one.
                assert_eq!(send(&mut world, 7), (7, 2));
                assert_eq!(send(&mut world, 0), (0, 1));
            }
        ));
        let mut cx = core::task::Context::from_waker(core::task::Waker::noop());
        assert!(core::future::Future::poll(model, &mut cx).is_ready());
    });
}

#[test]
fn a_single_group_slot_is_replaced_without_a_separate_removal() {
    installed(|mint| {
        let (mut world, ptk) = wpa2_connected::<1>(mint);
        world.receive_verified(at(50), &group_message1(&ptk, 3, 2));
        assert_eq!(
            world.take(),
            [
                Seen::ReplaceGroup(2),
                Seen::Transmit {
                    subtype: 0x0008,
                    on: 6
                },
            ]
        );
        assert!(world.station.is_connected());
        assert_eq!(world.station.keys.free_group_places(), 0);
        world.command(at(51), 2, StaCommand::Disconnect).unwrap();
        world.run(at(51));
        assert!(world.station.keys.clear());
    });
}

#[test]
fn identical_gtk_material_keeps_its_installation_and_replay_frontier() {
    installed(|mint| {
        let (mut world, ptk) = wpa2_connected::<2>(mint);
        world.receive_verified(at(50), &group_message1(&ptk, 3, 2));
        let replay = world.link.as_mut().unwrap().replay_mut().unwrap();
        let header = oer_protocols_ieee80211_wire::ccmp::CcmpHeader::new(
            oer_protocols_ieee80211_wire::ccmp::CcmpPacketNumber::new(900).unwrap(),
            GroupKeyId::new(2).unwrap().key_id(),
        );
        replay
            .check(
                oer_protocols_ieee80211_core_upper_mac::ccmp::CcmpRxProtection::Group,
                None,
                header,
            )
            .unwrap();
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
        assert!(!world.seen.iter().any(|event| matches!(
            event,
            Seen::InstallGroup(_) | Seen::ReplaceGroup(_) | Seen::RemoveKey
        )));
        let replay = world.link.as_mut().unwrap().replay_mut().unwrap();
        assert!(
            replay
                .check(
                    oer_protocols_ieee80211_core_upper_mac::ccmp::CcmpRxProtection::Group,
                    None,
                    header
                )
                .is_err()
        );
        assert_eq!(world.station.keys.free_group_places(), 0);
    });
}

#[test]
fn old_rx_between_replacement_and_its_terminal_cannot_advance_the_successor_epoch() {
    installed(|mint| {
        let (mut world, ptk) = wpa2_connected::<1>(mint);
        world.switches.on(Switch::HoldKeyInstalls);
        world.receive_verified(at(50), &group_message1(&ptk, 3, 1));
        assert_eq!(world.pending_installs.len(), 1);
        let replay = world.link.as_mut().unwrap().replay_mut().unwrap();
        let header = |pn| {
            oer_protocols_ieee80211_wire::ccmp::CcmpHeader::new(
                oer_protocols_ieee80211_wire::ccmp::CcmpPacketNumber::new(pn).unwrap(),
                GroupKeyId::new(1).unwrap().key_id(),
            )
        };
        replay
            .check(
                oer_protocols_ieee80211_core_upper_mac::ccmp::CcmpRxProtection::Group,
                None,
                header(900),
            )
            .unwrap();
        let terminal = world.pending_installs.pop().unwrap();
        world.input(at(51), terminal);
        world.run(at(51));
        let replay = world.link.as_mut().unwrap().replay_mut().unwrap();
        replay
            .check(
                oer_protocols_ieee80211_core_upper_mac::ccmp::CcmpRxProtection::Group,
                None,
                header(1),
            )
            .unwrap();
        assert!(
            replay
                .check(
                    oer_protocols_ieee80211_core_upper_mac::ccmp::CcmpRxProtection::Group,
                    None,
                    header(1)
                )
                .is_err()
        );
        assert_eq!(world.station.keys.free_group_places(), 0);
        assert!(!world.seen.contains(&Seen::RemoveKey));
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
        .authenticate(&ptk, &mut SoftwareAes128)
        .unwrap();
        world.receive(at(33), &eapol_frame(message3.as_bytes()));
        assert_eq!(world.deauthentications, [ReasonCode::UNSPECIFIED]);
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
                    assert!(matches!(
                        world.station.state,
                        State::Handshake(_) | State::Connected(_)
                    ));
                    assert_eq!(world.station.is_connected(), connected);
                    assert!(world.take().is_empty());
                }
                world.receive(at(50), &base[..25]);
                assert!(world.take().is_empty());
                assert!(matches!(
                    world.station.state,
                    State::Handshake(_) | State::Connected(_)
                ));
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
                    assert!(world.station.keys.clear());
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

#[test]
fn stale_handshake_installations_return_the_association_only_after_all_keys() {
    use oer_protocols_ieee80211_core_security_rsn::frames::RsnTxFrame;
    use oer_protocols_ieee80211_wire::security::rsn::Akm;

    for group_pending in [false, true] {
        installed(|mint| {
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
            .authenticate(&ptk, &mut SoftwareAes128)
            .unwrap();
            world.switches.on(Switch::HoldKeyInstalls);
            world.receive(at(33), &eapol_frame(message3.as_bytes()));
            assert_eq!(world.pending_installs.len(), 1);
            if group_pending {
                let pairwise = world.pending_installs.pop().unwrap();
                world.input(at(33), pairwise);
                world.run(at(33));
                assert_eq!(world.pending_installs.len(), 1);
            }
            world.command(at(34), 2, StaCommand::Disconnect).unwrap();
            world.run(at(34));
            assert!(current_epoch(&world.station.state, world.station.epoch).is_none());
            assert!(matches!(world.station.state, State::Leave(_)));
            // The original connect retains its credit while keys return.
            assert!(world.command_credits.connect.is_none());
            assert!(current_epoch(&world.station.state, world.station.epoch).is_none());
            let returned = core::mem::take(&mut world.pending_installs);
            for input in returned {
                world.input(at(35), input);
                world.run(at(35));
                assert_eq!(
                    world
                        .seen
                        .iter()
                        .filter(|event| **event == Seen::RemoveKey)
                        .count(),
                    if group_pending { 2 } else { 1 }
                );
                assert!(!world.station.is_connected());
            }
            assert!(world.station.keys.clear());
            assert!(matches!(world.station.state, State::Idle));
            assert!(
                !world
                    .seen
                    .iter()
                    .any(|event| matches!(event, Seen::Notify(StaNotice::Connected { .. })))
            );
            // M2 was the only EAPOL: the stale installations did not cause M4.
            assert_eq!(world.eapol.len(), 1);
            world.command(at(36), 1, StaCommand::Connect).unwrap();
            assert!(current_epoch(&world.station.state, world.station.epoch).is_some());
        });
    }
}

#[test]
fn a_rekey_installed_after_disconnect_is_removed_without_group_message_2() {
    installed(|mint| {
        let (mut world, ptk) = wpa2_connected::<2>(mint);
        world.switches.on(Switch::HoldKeyInstalls);
        let eapol = world.eapol.len();
        world.receive_verified(at(50), &group_message1(&ptk, 3, 2));
        assert_eq!(world.pending_installs.len(), 1);
        world.command(at(51), 2, StaCommand::Disconnect).unwrap();
        world.run(at(51));
        assert!(matches!(world.station.state, State::Leave(_)));
        let installed = world.pending_installs.pop().unwrap();
        world.input(at(52), installed);
        world.run(at(52));
        assert!(world.station.keys.clear());
        assert_eq!(world.eapol.len(), eapol);
        assert_eq!(
            world
                .seen
                .iter()
                .filter(|event| **event == Seen::RemoveKey)
                .count(),
            3
        );
        assert!(matches!(world.station.state, State::Idle));
    });
}

#[test]
fn a_replacement_terminal_after_disconnect_returns_its_slot_through_removal() {
    installed(|mint| {
        let (mut world, ptk) = wpa2_connected::<1>(mint);
        world.switches.on(Switch::HoldKeyInstalls);
        world.receive_verified(at(50), &group_message1(&ptk, 3, 2));
        assert_eq!(world.pending_installs.len(), 1);
        let responses = world.eapol.len();
        world.command(at(51), 2, StaCommand::Disconnect).unwrap();
        world.run(at(51));
        assert!(!world.station.keys.clear());
        let terminal = world.pending_installs.pop().unwrap();
        world.input(at(52), terminal);
        world.run(at(52));
        assert!(world.station.keys.clear());
        assert_eq!(world.eapol.len(), responses);
        assert_eq!(
            world
                .seen
                .iter()
                .filter(|event| **event == Seen::RemoveKey)
                .count(),
            2
        );
    });
}

#[test]
fn one_group_removal_runs_at_a_time_and_the_table_clears_after_each_ends() {
    let mut keys = Keys::new(2);
    for id in [1, 2] {
        let place = keys.groups.reserve().unwrap();
        keys.groups.install(
            InstalledGroup {
                place,
                key_id: GroupKeyId::new(id).unwrap(),
                material: Ccmp128Key::new(&[id; 16]),
                replay: GroupReplay::Retained(
                    oer_protocols_ieee80211_core_upper_mac::ccmp::CcmpRxReplayState::from_receive_sequence(
                        [0; 8],
                    )
                    .unwrap(),
                ),
            },
            group_keys::GroupRole::Current,
        );
    }
    let remove = |keys: &mut Keys| {
        let entry = keys.take_group_key().unwrap();
        keys.group = GroupOperation::Remove(PendingGroupRemoval {
            place: entry.place,
            key_id: entry.key_id,
            _material: entry.material,
            replay: entry.replay,
        });
        entry.place
    };
    let ended = |keys: &mut Keys, place| {
        assert_eq!(keys.group.place(), Some(place));
        keys.group = GroupOperation::Idle;
        keys.groups.release(place, &mut ());
    };
    let place = remove(&mut keys);
    // The second removal waits for the first one's end.
    assert!(keys.take_group_key().is_none());
    assert!(!keys.clear());
    ended(&mut keys, place);
    let place = remove(&mut keys);
    assert!(!keys.clear());
    ended(&mut keys, place);
    assert!(keys.clear());
}

#[test]
fn old_configuration_response_frees_the_configuration_without_completing_leave() {
    installed(|mint| {
        let mut world = World::new(mint, 2);
        world.switches.on(Switch::HoldConfigured);
        world.command(at(0), 1, StaCommand::Connect).unwrap();
        world.run(at(0));
        // The scan's rules are being set.
        assert!(world.switches.take(Switch::Configuring));
        world.command(at(1), 2, StaCommand::Disconnect).unwrap();
        world.run(at(1));
        assert!(!world.switches.has(Switch::Configuring));
        assert!(!world.seen.contains(&Seen::Configure("off")));
        world.input(at(2), StaInput::Configured);
        world.run(at(2));
        assert!(world.seen.contains(&Seen::Configure("off")));
        assert!(matches!(world.station.state, State::Leave(_)));
        assert!(world.switches.take(Switch::Configuring));
        world.input(at(3), StaInput::Configured);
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
        let Some(StaAction::Configure(StaReceive::Off)) = poll!(world, at(0)) else {
            panic!("disconnect first disables reception");
        };
        world.input(at(0), StaInput::Configured);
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

#[test]
fn deauthentication_goes_while_a_frame_of_another_purpose_is_out() {
    installed(|mint| {
        let mut world = connect_open_world(World::with_groups::<1>(mint, 3, StaSecurity::Open));
        let null = world
            .station
            .transition()
            .0
            .encode_null(
                oer_protocols_ieee80211_wire::address::Bssid::new(
                    oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(BSSID)).unwrap(),
                )
                .unwrap(),
                StaPowerManagement::Active,
            )
            .unwrap();
        world.command(at(50), 2, StaCommand::Disconnect).unwrap();
        let Some(StaAction::Transmit(transmit)) = poll!(world, at(50)) else {
            panic!("a Deauthentication has its own place beside the Null's");
        };
        assert!(matches!(transmit.tag.purpose, TxPurpose::Deauthentication));
        transmitted(record!(world), transmit, Sealing::Open);
        world.submitted.push(null.tag);
        world.run(at(51));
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
        assert_eq!(world.arbiter.channel().unwrap().channel().number(), 1);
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
                StaSecurity::Personal {
                    password: oer_protocols_ieee80211_core_security_rsn::sae::SaePassword::new(
                        b"password",
                    )
                    .unwrap(),
                    pmk: Pmk::from_bytes(PMK),
                }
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
            // Then the interface takes the association's EDCA set.
            assert!(matches!(poll!(world, at(31)), Some(StaAction::SetEdca(_))));
            if protected {
                assert!(poll!(world, at(31)).is_none());
                assert!(matches!(
                    world.station.state,
                    State::Handshake(Handshake {
                        step: HandshakeStep::Await,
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
        // An authentication frame is still out.
        world
            .station
            .out
            .take(TxPurpose::Authentication { attempt: 0 });
        world.input(now, StaInput::Configured);
        let before = world.station.sequence;
        let mut after_one_attempt = before;
        after_one_attempt.take();
        assert!(poll!(world, now).is_none());
        assert!(matches!(world.station.state, State::Join(_)));
        assert_eq!(world.station.sequence, before);
        assert!(poll!(world, now).is_none());
        assert_eq!(world.station.sequence, before);
        let mut probe = beacon();
        probe[0] = 0x50;
        let mut foreign_auth = crate::join::test_support::authentication_response(0);
        foreign_auth[4..10].copy_from_slice(&[2, 0, 0, 0, 0, 0x7a]);
        for input in [&beacon()[..], &probe[..], &foreign_auth[..]] {
            world.deliver(now, input, meta()).unwrap();
            assert!(matches!(
                world.station.state,
                State::Join(Join {
                    step: JoinStep::Authenticate(Authenticate::NeedSend(_, _)),
                    ..
                })
            ));
            assert!(poll!(world, now).is_none());
            assert_eq!(world.station.sequence, before);
        }
        world
            .station
            .out
            .release(TxPurpose::Authentication { attempt: 0 });
        let Some(StaAction::Transmit(transmit)) = poll!(world, now) else {
            panic!("the frame's end must continue the unsent authentication attempt");
        };
        transmitted(record!(world), transmit, Sealing::Open);
        assert_eq!(world.station.sequence, after_one_attempt);
        world.end_transmissions(now);
    });
}

#[test]
fn association_waits_for_its_frame_without_consuming_a_request_and_still_expires() {
    installed(|mint| {
        let mut world = connected_world(mint);
        // An association request is still out.
        world.station.out.take(TxPurpose::Association);
        let observation = *world.station.scan.observations().next().unwrap();
        let access_point = observation.record;
        let join = || Join {
            rsn: select_association_rsn(&access_point, world.station.policy().unwrap()).unwrap(),
            access_point,
            erp: observation.erp,
            channel: world.station.config.channels[0].channel,
            phy: NegotiatedPhy::NonHt,
            he_set: true,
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
                    at(100),
                )
                .unwrap(),
                AssociationKey::Open,
            ),
        };
        world.station.state = State::Join(join());
        let before = world.station.sequence;
        assert!(poll!(world, at(100)).is_none());
        assert_eq!(world.station.sequence, before);
        assert_eq!(world.station.poll_deadline(), Some(at(1100)));
        world.station.out.release(TxPurpose::Association);
        let Some(StaAction::Transmit(transmit)) = poll!(world, at(100)) else {
            panic!("the frame's end resumes the first association request");
        };
        let transmit = transmit.tag;
        // This request holds the association's place while the next retry
        // becomes due. The association's absolute deadline must remain armed.
        let after_first = world.station.sequence;
        let mut after_one_attempt = before;
        after_one_attempt.take();
        assert_eq!(after_first, after_one_attempt);
        assert!(poll!(world, at(300)).is_none());
        assert_eq!(world.station.sequence, after_first);
        assert_eq!(world.station.poll_deadline(), Some(at(1100)));
        world.input(at(1100), StaInput::Tick);
        let Some(StaAction::Configure(StaReceive::Off)) = poll!(world, at(1100)) else {
            panic!("association must leave at its absolute deadline")
        };
        world.input(at(1100), StaInput::Configured);
        world.input(
            at(1100),
            StaInput::FrameEnded {
                tag: transmit,
                end: StaFrameEnd::Sent(TxOutcome::Withdrawn(
                    oer_protocols_ieee80211_contracts_port::WithdrawCause::GateClosed,
                )),
            },
        );
        world.run(at(1100));
        world.input(at(1101), StaInput::Tick);
        world.run(at(1101));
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
    for point in 0..9 {
        installed(|mint| {
            let mut world = World::with_security(
                mint,
                3,
                StaSecurity::Personal {
                    password: oer_protocols_ieee80211_core_security_rsn::sae::SaePassword::new(
                        b"password",
                    )
                    .unwrap(),
                    pmk: Pmk::from_bytes(PMK),
                },
            );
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
                let Some(StaAction::Transmit(tx)) = poll!(world, at(32)) else {
                    panic!("M2")
                };
                transmitted(record!(world), tx, Sealing::Open);
            }
            if point >= 2 {
                world.end_transmissions(at(32));
            }
            if point >= 3 {
                let ptk = Pmk::from_bytes(PMK).derive_ptk(
                    Akm::Psk,
                    PtkContext {
                        authenticator_address: Eui48::new(BSSID),
                        supplicant_address: Eui48::new(LOCAL),
                        authenticator_nonce: ANONCE,
                        supplicant_nonce: SNONCE,
                    },
                );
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
                .authenticate(&ptk, &mut SoftwareAes128)
                .unwrap();
                let _ = world.deliver(at(33), &eapol_frame(message3.as_bytes()), meta());
            }
            // Message 3's key data was unwrapped in its receive.
            if point >= 4 {
                assert_eq!(world.unwraps(), 1);
            }
            if point >= 5 {
                let Some(StaAction::InstallPairwiseKey { .. }) = poll!(world, at(33)) else {
                    panic!("PTK")
                };
                world.pairwise = Some(engine_key());
                world
                    .pending_installs
                    .push(StaInput::PairwiseKeyEnded(StaKeyOutcome::Done));
            }
            if point >= 6 {
                let pairwise = world.pending_installs.pop().unwrap();
                world.input(at(33), pairwise);
                let Some(StaAction::InstallGroupKey { place, .. }) = poll!(world, at(33)) else {
                    panic!("GTK")
                };
                world.pending_installs.push(StaInput::GroupKeyEnded {
                    place,
                    outcome: StaKeyOutcome::Done,
                });
            }
            if point >= 7 {
                for installed in core::mem::take(&mut world.pending_installs) {
                    world.input(at(33), installed);
                }
            }
            if point >= 8 {
                let Some(StaAction::Transmit(tx)) = poll!(world, at(33)) else {
                    panic!("M4")
                };
                transmitted(record!(world), tx, Sealing::Open);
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
            for installed in core::mem::take(&mut world.pending_installs) {
                world.input(at(6032), installed);
            }
            world.run(at(6032));
            world.input(at(6033), StaInput::Tick);
            world.run(at(6033));
            assert!(world.station.keys.clear());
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

#[test]
fn every_control_encoder_takes_its_place_before_consuming_its_sequence() {
    {
        for encoding in 0..7 {
            installed(|mint| {
                let mut world = connected_world(mint);
                // The station numbers its own frames while it holds its link.
                world.return_link();
                // The frame of the encoder's purpose is still out.
                let purpose = match encoding {
                    0 => TxPurpose::HandshakeResponse,
                    1 => TxPurpose::Connected(Sending::Wake),
                    2 | 3 => TxPurpose::Connected(Sending::GroupResponse),
                    4 => TxPurpose::Probe,
                    _ => TxPurpose::Deauthentication,
                };
                world.station.out.take(purpose);
                let mut qos = [SequenceCounter::new(SequenceNumber::ZERO); 8];
                fn encode<'id>(
                    station: &mut Station<'id, Types<'id>, Caps, Callbacks>,
                    qos: &mut [SequenceCounter; 8],
                    encoding: u8,
                ) -> Option<Encoded<Caps>> {
                    match encoding {
                        0 => station
                            .transition()
                            .0
                            .encode_eapol(
                                oer_protocols_ieee80211_wire::address::Bssid::new(
                                    oer_protocols_ieee802_wire::IndividualAddress::new(
                                        Eui48::new(BSSID),
                                    )
                                    .unwrap(),
                                )
                                .unwrap(),
                                oer_protocols_ieee80211_core_upper_mac::qos::AcAdmission::OPEN,
                                &[],
                                TxPurpose::HandshakeResponse,
                            )
                            .ok(),
                        1 => station
                            .transition()
                            .0
                            .encode_null(
                                oer_protocols_ieee80211_wire::address::Bssid::new(
                                    oer_protocols_ieee802_wire::IndividualAddress::new(
                                        Eui48::new(BSSID),
                                    )
                                    .unwrap(),
                                )
                                .unwrap(),
                                StaPowerManagement::Active,
                            )
                            .ok(),
                        2 => station
                            .transition()
                            .0
                            .encode_protected_eapol(
                                oer_protocols_ieee80211_wire::address::Bssid::new(
                                    oer_protocols_ieee802_wire::IndividualAddress::new(
                                        Eui48::new(BSSID),
                                    )
                                    .unwrap(),
                                )
                                .unwrap(),
                                None,
                                oer_protocols_ieee80211_core_upper_mac::qos::AcAdmission::OPEN,
                                &[],
                                TxPurpose::Connected(Sending::GroupResponse),
                            )
                            .ok(),
                        3 => station
                            .transition()
                            .0
                            .encode_protected_eapol(
                                oer_protocols_ieee80211_wire::address::Bssid::new(
                                    oer_protocols_ieee802_wire::IndividualAddress::new(
                                        Eui48::new(BSSID),
                                    )
                                    .unwrap(),
                                )
                                .unwrap(),
                                Some(qos),
                                oer_protocols_ieee80211_core_upper_mac::qos::AcAdmission::OPEN,
                                &[],
                                TxPurpose::Connected(Sending::GroupResponse),
                            )
                            .ok(),
                        4 => station.transition().0.encode_probe(TxPurpose::Probe).ok(),
                        5 | 6 => station
                            .transition()
                            .0
                            .encode_management(
                                StaManagementSubtype::Deauthentication,
                                oer_protocols_ieee80211_wire::address::Bssid::new(
                                    oer_protocols_ieee802_wire::IndividualAddress::new(
                                        Eui48::new(BSSID),
                                    )
                                    .unwrap(),
                                )
                                .unwrap(),
                                &ReasonCodeField::of(ReasonCode::UNSPECIFIED).to_bytes(),
                                TxPurpose::Deauthentication,
                                if encoding == 6 {
                                    oer_protocols_ieee80211_wire::frame::FrameProtection::Protected
                                } else {
                                    oer_protocols_ieee80211_wire::frame::FrameProtection::Unprotected
                                },
                            )
                            .ok(),
                        _ => unreachable!(),
                    }
                }
                let before = world.station.sequence;
                let qos_before = qos;
                for _ in 0..2 {
                    assert!(encode(&mut world.station, &mut qos, encoding).is_none());
                    assert_eq!(world.station.sequence, before, "encoding {encoding}");
                    assert_eq!(qos, qos_before, "encoding {encoding}");
                }
                world.station.out.release(purpose);
                let transmit = encode(&mut world.station, &mut qos, encoding).unwrap();
                let mut expected = before;
                let mut expected_qos = qos_before;
                if encoding == 3 {
                    expected_qos[7].take();
                } else {
                    expected.take();
                }
                assert_eq!(world.station.sequence, expected);
                assert_eq!(qos, expected_qos);
                assert!(world.station.out.holds(purpose));
                world.submitted.push(transmit.tag);
                world.end_transmissions(at(50));
                assert!(!world.station.out.holds(purpose));
            });
        }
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
fn refused_scan_disables_reception_before_reporting() {
    installed(|mint| {
        let mut world = World::new(mint, 3);
        world.command(at(0), 1, StaCommand::Connect).unwrap();
        let Some(StaAction::RequestChannel(_, place)) = poll!(world, at(0)) else {
            panic!("the scan requests its first channel");
        };
        world.input(
            at(0),
            StaInput::Answer(Answer::Refused(Refusal::Unservable, place)),
        );
        let Some(StaAction::Configure(StaReceive::Off)) = poll!(world, at(0)) else {
            panic!("a refused scan still disables reception before reporting");
        };
        assert!(poll!(world, at(0)).is_none());
        world.input(at(0), StaInput::Configured);
        let Some(StaAction::CommandCompleted(terminal)) = poll!(world, at(0)) else {
            panic!()
        };
        assert_eq!(
            terminal.outcome,
            StaCommandOutcome::ConnectFailed(StaDisconnectReason::Refused(Refusal::Unservable))
        );
        assert!(matches!(
            poll!(world, at(0)),
            Some(StaAction::Notify(StaNotice::Disconnected(
                StaDisconnectReason::Refused(Refusal::Unservable)
            )))
        ));
        assert!(poll!(world, at(0)).is_none());
    });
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
            let (mut context, state) = world.station.transition();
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
            assert!(world.station.keys.clear());
        });
    }
}

/// The terminal kinds the station's tests return.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum End {
    Delivered,
    AckTimeout,
    ContentionLimit,
}

/// A terminal on the tests' port, whose ACK evidence is empty.
type Outcome = oer_protocols_ieee80211_contracts_port::SingleOutcome<(), ()>;

fn ended(status: End) -> Outcome {
    let air = oer_protocols_ieee80211_contracts_port::Air {
        transmissions: NonZeroU16::MIN,
        rate: PhyRate::Legacy(LegacyRate::Ofdm6M),
    };
    TxOutcome::Ended(match status {
        End::Delivered => SingleEnd::Delivered {
            air,
            response: oer_protocols_ieee80211_contracts_port::SingleResponse::Ack(()),
        },
        End::AckTimeout => SingleEnd::AckTimeout(air),
        End::ContentionLimit => SingleEnd::ContentionLimit(Some(air)),
    })
}

fn retry_message3(
    ptk: &oer_protocols_ieee80211_core_security_rsn::Ptk,
    counter: u64,
    material: u8,
) -> Vec<u8> {
    use oer_protocols_ieee80211_core_security_rsn::frames::RsnTxFrame;
    use oer_protocols_ieee80211_wire::security::rsn::Akm;
    let mut plain = Vec::from(RSN);
    plain.extend_from_slice(&[0xdd, 22, 0x00, 0x0f, 0xac, 0x01, 0x01, 0x00]);
    plain.extend_from_slice(&[material; 16]);
    plain.extend_from_slice(&[0xdd, 0]);
    let wrapped = software_wrap(ptk.kek(), &plain).unwrap();
    let message = RsnTxFrame::<512>::message3(
        Akm::Psk,
        Eui48::new(LOCAL),
        oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(counter),
        ANONCE,
        [0; 8],
        wrapped.as_bytes(),
    )
    .unwrap()
    .authenticate(ptk, &mut SoftwareAes128)
    .unwrap();
    eapol_frame(message.as_bytes())
}

#[test]
fn connected_duplicate_m3_answers_without_reinstalling_or_resetting_replay() {
    use {
        oer_protocols_ieee80211_core_upper_mac::ccmp::CcmpRxProtection,
        oer_protocols_ieee80211_wire::ccmp::{CcmpHeader, CcmpPacketNumber},
    };
    installed(|mint| {
        let (mut world, ptk) = wpa2_connected::<2>(mint);
        let header = CcmpHeader::new(
            CcmpPacketNumber::new(900).unwrap(),
            GroupKeyId::new(1).unwrap().key_id(),
        );
        // The connected station lent its replay check to its link.
        assert!(world.station.is_connected());
        world
            .link
            .as_mut()
            .unwrap()
            .replay_mut()
            .unwrap()
            .check(CcmpRxProtection::Group, None, header)
            .unwrap();
        let before = world.frames.len();
        world.receive(at(50), &retry_message3(&ptk, 2, 0x99));
        assert!(world.station.is_connected());
        assert_eq!(world.frames.len(), before + 1);
        assert_eq!(world.eapol.last(), Some(&(false, false)));
        assert!(!world.take().iter().any(|event| matches!(
            event,
            Seen::InstallPairwise(_)
                | Seen::InstallGroup(_)
                | Seen::ReplaceGroup(_)
                | Seen::RemoveKey
        )));
        let State::Connected(connected) = &mut world.station.state else {
            panic!()
        };
        let rsn = connected.rsn.as_mut().unwrap();
        assert_eq!(rsn.supplicant.replay_counter().get(), 2);
        assert!(
            world
                .link
                .as_mut()
                .unwrap()
                .replay_mut()
                .unwrap()
                .check(CcmpRxProtection::Group, None, header)
                .is_err()
        );
    });
}

#[test]
fn duplicate_m3_waits_for_the_connected_frame_out_and_coalesces_across_group_key_installation() {
    installed(|mint| {
        let (mut world, ptk) = wpa2_connected::<2>(mint);
        world.switches.on(Switch::HoldKeyInstalls);
        world.receive_verified(at(50), &group_message1(&ptk, 3, 2));
        // A frame of the connected station is still out.
        world.station.out.take(CONNECTED_PLACE);
        let before = world.frames.len();
        for _ in 0..3 {
            world.receive(at(51), &retry_message3(&ptk, 2, 0x99));
        }
        assert_eq!(world.frames.len(), before);
        let input = world.pending_installs.pop().unwrap();
        world.input(at(52), input);
        world.station.out.release(CONNECTED_PLACE);
        let Some(StaAction::Transmit(transmit)) = poll!(world, at(52)) else {
            panic!()
        };
        assert_eq!(
            transmit.tag.purpose,
            TxPurpose::Connected(Sending::DuplicateMessage4)
        );
        transmitted(record!(world), transmit, Sealing::Open);
        // The same authenticated request while its response is in flight
        // cannot displace the group response or grow a queue.
        world
            .deliver(at(52), &retry_message3(&ptk, 2, 0x99), meta())
            .unwrap();
        assert!(poll!(world, at(52)).is_none());
        world.end_transmissions(at(53));
        let Some(StaAction::Transmit(transmit)) = poll!(world, at(53)) else {
            panic!()
        };
        assert_eq!(
            transmit.tag.purpose,
            TxPurpose::Connected(Sending::GroupResponse)
        );
        transmitted(record!(world), transmit, Sealing::Pairwise);
        world.run(at(53));
        assert_eq!(world.frames.len(), before + 2);
        assert!(world.station.is_connected());
    });
}

#[test]
fn duplicate_m3_survives_an_in_flight_group_response() {
    installed(|mint| {
        let (mut world, ptk) = wpa2_connected::<2>(mint);
        world.switches.on(Switch::HoldKeyInstalls);
        world.receive_verified(at(50), &group_message1(&ptk, 3, 2));
        let input = world.pending_installs.pop().unwrap();
        world.input(at(51), input);
        let Some(StaAction::Transmit(transmit)) = poll!(world, at(51)) else {
            panic!()
        };
        assert_eq!(
            transmit.tag.purpose,
            TxPurpose::Connected(Sending::GroupResponse)
        );
        transmitted(record!(world), transmit, Sealing::Pairwise);
        let before = world.frames.len();
        world
            .deliver(at(51), &retry_message3(&ptk, 2, 0x99), meta())
            .unwrap();
        assert!(poll!(world, at(51)).is_none());
        world.end_transmissions(at(52));
        let Some(StaAction::Transmit(transmit)) = poll!(world, at(52)) else {
            panic!()
        };
        assert_eq!(
            transmit.tag.purpose,
            TxPurpose::Connected(Sending::DuplicateMessage4)
        );
        transmitted(record!(world), transmit, Sealing::Open);
        world.run(at(52));
        assert_eq!(world.frames.len(), before + 1);
        assert!(world.station.is_connected());
    });
}

#[test]
fn connected_eapol_rejects_changed_m3_and_unprotected_group_message1() {
    installed(|mint| {
        let (mut world, ptk) = wpa2_connected::<2>(mint);
        let before = world.frames.len();
        let mut forged = retry_message3(&ptk, 2, 0x99);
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
                RsnConnectedSupplicantError::RetainedMessage3Mismatch,
            ),
            (
                unprotected_group,
                RsnConnectedSupplicantError::UnsupportedMessage,
            ),
        ] {
            assert_eq!(
                world.deliver(at(50), &frame, meta()),
                Err(StaRxError::Security(RsnConnectedProcessError::Supplicant(
                    reason
                )))
            );
            world.run(at(50));
            assert!(world.station.is_connected());
            assert!(world.take().is_empty());
        }
        assert_eq!(world.frames.len(), before);
    });
}

#[test]
fn a_frame_withdrawn_for_a_key_of_an_earlier_installation_ends_the_link_without_a_deauthentication()
{
    use oer_protocols_ieee80211_contracts_port::WithdrawCause;
    installed(|mint| {
        let (mut world, ptk) = wpa2_associated::<2>(mint);
        world
            .outcomes
            .push_back((TxOutcome::Withdrawn(WithdrawCause::StalePermission), false));
        world.receive(at(33), &retry_message3(&ptk, 2, 0x99));
        // The ticket and buffer came back with the terminal.
        assert!(!world.station.is_connected());
        // It leaves for that reason, its keys asked off, and sends no
        // Deauthentication (Frame Control 0x00c0) under the refused key.
        assert!(world.seen.iter().any(|seen| matches!(
            seen,
            Seen::Notify(StaNotice::Disconnected(
                StaDisconnectReason::TransmitRefused(TxRefusal::StaleKey)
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
    use oer_protocols_ieee80211_contracts_port::{IndeterminateCause, WithdrawCause};
    for (outcome, published) in [
        (ended(End::Delivered), true),
        (ended(End::AckTimeout), true),
        (ended(End::ContentionLimit), true),
        (TxOutcome::Withdrawn(WithdrawCause::GateClosed), false),
        (TxOutcome::Withdrawn(WithdrawCause::GateClosed), true),
        (
            TxOutcome::Indeterminate(IndeterminateCause::HardwareTimeout),
            true,
        ),
        (TxOutcome::Withdrawn(WithdrawCause::Disabled), false),
    ] {
        installed(|mint| {
            let (mut world, ptk) = wpa2_associated::<2>(mint);
            let deadline = world.station.poll_deadline().unwrap();
            world.outcomes.push_back((outcome, published));
            world.receive(at(33), &retry_message3(&ptk, 2, 0x99));
            if outcome == ended(End::Delivered) {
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
            if outcome == TxOutcome::Withdrawn(WithdrawCause::Disabled) {
                assert!(matches!(
                    world.station.state,
                    State::Leave(ref leave) if leave.step == LeaveStep::Disabled
                ));
                assert!(poll!(world, at(34)).is_none());
                // The service takes the link back before the station finishes.
                world.return_link();
                let _places = world.station.finish(StaDisconnectReason::Requested);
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
            if matches!(outcome, TxOutcome::Indeterminate(_)) {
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
                assert!(world.station.keys.clear());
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
                    Seen::InstallPairwise(_)
                        | Seen::InstallGroup(_)
                        | Seen::ReplaceGroup(_)
                        | Seen::RemoveKey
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
            world.outcomes.push_back((ended(End::AckTimeout), true));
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
            if G == 1 {
                assert_eq!(
                    seen.iter()
                        .filter(|s| matches!(s, Seen::ReplaceGroup(1)))
                        .count(),
                    1
                );
                assert!(!seen.contains(&Seen::RemoveKey));
            } else {
                assert!(seen.iter().any(|s| matches!(s, Seen::InstallGroup(1))));
                assert!(!seen.contains(&Seen::RemoveKey));
                assert!(
                    world
                        .station
                        .keys
                        .groups
                        .same_material(GroupKeyId::new(1).unwrap(), &[0x99; 16])
                );
            }
            world.command(at(35), 2, StaCommand::Disconnect).unwrap();
            world.run(at(35));
            assert!(world.station.keys.clear());
        });
    }
    exercise::<1>();
    exercise::<2>();
}

#[test]
fn probe_encoding_failure_leaves_and_missing_epoch_reports_link_change() {
    installed(|mint| {
        let mut world = World::new(mint, 3);
        world.command(at(0), 1, StaCommand::Connect).unwrap();
        let State::Scan(scan) = &mut world.station.state else {
            panic!("scan");
        };
        scan.step = ScanStep::NeedProbe { until: at(1_000) };
        // No frame fits the station's buffer now.
        world.station.frame.limit = 0;
        assert!(matches!(
            poll!(world, at(0)),
            Some(StaAction::Configure(StaReceive::Off))
        ));
        world.station.epoch = None;
        assert!(matches!(
            world.station.transition().0.encode_probe(TxPurpose::Probe),
            Err(Unsent::NoConnection)
        ));
        let state = &world.station.state;
        let State::Leave(leave) = state else {
            panic!("permanent encoding failure leaves");
        };
        assert_eq!(leave.reason, StaDisconnectReason::Encode);
    });
}

#[test]
fn pending_group_material_is_redacted_and_moves_into_the_installed_record() {
    let mut keys = Keys::new(1);
    let mut epochs = LinkEpochs::for_test(0);
    let id = GroupKeyId::new(1).unwrap();
    let material = Ccmp128Key::new(&[173; 16]);
    let pending = PendingGroupKey {
        epoch: epochs.begin(),
        key_id: id,
        material: Ccmp128Key::new(material.as_bytes()),
        place: keys.groups.reserve().unwrap(),
        replay: PendingLane::Station(GroupReplay::Retained(
            oer_protocols_ieee80211_core_upper_mac::ccmp::CcmpRxReplayState::from_receive_sequence(
                [0; 8],
            )
            .unwrap(),
        )),
    };
    let printed = std::format!("{pending:?}");
    assert!(printed.contains("Ccmp128Key(..)"));
    assert!(!printed.contains("173"));
    keys.group_installed(
        pending,
        group_keys::GroupRole::Current,
        None,
        group_keys::GroupArrival::Installed,
    );
    assert!(keys.groups.same_material(id, material.as_bytes()));
    let entry = keys.take_group_key().unwrap();
    assert!(!keys.groups.same_material(id, material.as_bytes()));
    keys.groups.release(entry.place, &mut ());
    assert!(keys.clear());
}

#[test]
fn repeated_m3_selects_retained_material_and_restores_each_live_replay_frontier() {
    use {
        oer_protocols_ieee80211_core_upper_mac::ccmp::CcmpRxProtection,
        oer_protocols_ieee80211_wire::ccmp::{CcmpHeader, CcmpPacketNumber},
    };
    installed(|mint| {
        let (mut world, ptk) = wpa2_associated::<2>(mint);
        let id = GroupKeyId::new(1).unwrap();
        let header = |pn| CcmpHeader::new(CcmpPacketNumber::new(pn).unwrap(), id.key_id());
        let lanes = core::iter::once(None)
            .chain((0..16).map(Tid::new))
            .collect::<Vec<_>>();
        world.outcomes.push_back((ended(End::AckTimeout), true));
        world.receive(at(33), &retry_message3(&ptk, 2, 0x99));
        for &tid in &lanes {
            world
                .replay()
                .check(CcmpRxProtection::Group, tid, header(500))
                .unwrap();
        }
        world.switches.on(Switch::HoldKeyInstalls);
        world.outcomes.push_back((ended(End::AckTimeout), true));
        world.receive(at(34), &retry_message3(&ptk, 3, 0x55));
        assert_eq!(world.pending_installs.len(), 1);
        assert!(world.station.keys.groups.current_material(id, &[0x99; 16]));
        // RX A after install(B) was admitted but before its terminal.
        for &tid in &lanes {
            world
                .replay()
                .check(CcmpRxProtection::Group, tid, header(700))
                .unwrap();
        }
        let input = world.pending_installs.pop().unwrap();
        world.input(at(35), input);
        world.run(at(35));
        assert!(!world.station.is_connected());
        assert!(world.station.keys.groups.current_material(id, &[0x55; 16]));
        for &tid in &lanes {
            world
                .replay()
                .check(CcmpRxProtection::Group, tid, header(1))
                .unwrap();
        }
        world.take();
        world.receive(at(36), &retry_message3(&ptk, 4, 0x99));
        assert_eq!(world.pending_installs.len(), 1);
        assert_eq!(
            world
                .seen
                .iter()
                .filter(|seen| **seen == Seen::SelectGroup)
                .count(),
            1
        );
        assert!(!world.seen.iter().any(|seen| matches!(
            seen,
            Seen::InstallGroup(_) | Seen::ReplaceGroup(_) | Seen::InstallPairwise(_)
        )));
        assert!(world.station.keys.groups.current_material(id, &[0x55; 16]));
        // RX B still advances B while select(A) waits. A must retain 700.
        for &tid in &lanes {
            world
                .replay()
                .check(CcmpRxProtection::Group, tid, header(900))
                .unwrap();
        }
        let input = world.pending_installs.pop().unwrap();
        world.input(at(37), input);
        world.run(at(37));
        assert!(world.station.is_connected());
        assert!(world.station.keys.groups.current_material(id, &[0x99; 16]));
        assert!(world.station.keys.groups.same_material(id, &[0x55; 16]));
        for &tid in &lanes {
            let replay = world.replay();
            assert!(
                replay
                    .check(CcmpRxProtection::Group, tid, header(700))
                    .is_err()
            );
            replay
                .check(CcmpRxProtection::Group, tid, header(701))
                .unwrap();
        }
        assert!(matches!(world.station.keys.group, GroupOperation::Idle));
    });
}

/// The service's stop and the next run: the link back, the arbiter and the
/// station finished, the places through the stopped arbiter, and the
/// station restarted in place with its outputs taken.
fn restarted<'id, const G: usize>(mut world: World<'id, G>) -> World<'id, G> {
    use oer_protocols_ieee80211_core_arbiter::{ArbiterEnd, ArbiterNotice, RetiredArbiter};
    world.return_link();
    let mut arbiter = world.arbiter.finish(ArbiterEnd::Stopped);
    let mut places = world.station.finish(StaDisconnectReason::Requested);
    while let Some(notice) = arbiter.poll_notice() {
        if let ArbiterNotice::Station(notice) = notice {
            places.returned(notice);
        }
    }
    while let Some(output) = world.station.poll_output() {
        if let StaFinalOutput::CommandCompleted(terminal) = output {
            world
                .command_credits
                .restore(terminal.request.into_parts().1);
        }
    }
    let RetiredArbiter::Stopped(stopped) = arbiter else {
        panic!("the arbiter stopped")
    };
    let (arbiter, places) = stopped
        .restart(channel(6), places)
        .ok()
        .expect("the station's places came back")
        .into_parts();
    drop(world.station.restart(places));
    world.arbiter = arbiter;
    world
}

#[test]
fn the_pairwise_key_is_removed_only_after_the_link_came_back() {
    installed(|mint| {
        let (mut world, _) = wpa2_connected::<2>(mint);
        world.switches.on(Switch::HoldLinkReturn);
        world.command(at(50), 2, StaCommand::Disconnect).unwrap();
        world.run(at(50));
        assert!(
            world.switches.has(Switch::ReturnOwed),
            "the station asks for its link back"
        );
        assert!(
            world.station.keys.keyed(),
            "the pairwise key stays while the link is out"
        );
        world.switches.off(Switch::HoldLinkReturn);
        world.return_link();
        world.run(at(51));
        assert!(!world.station.keys.keyed());
        assert!(world.station.keys.clear());
        assert!(matches!(world.station.state, State::Idle));
    });
}

#[test]
fn a_group_installation_that_expired_switches_no_lane_in_the_link() {
    installed(|mint| {
        let (mut world, ptk) = wpa2_connected::<2>(mint);
        world.switches.on(Switch::HoldLinkReturn);
        world.install_outcome = StaKeyOutcome::Expired;
        world.receive_verified(at(50), &group_message1(&ptk, 3, 2));
        world.run(at(50));
        assert!(!world.station.is_connected());
        let replay = world.link.as_mut().unwrap().replay_mut().unwrap();
        let header = |id, pn| {
            oer_protocols_ieee80211_wire::ccmp::CcmpHeader::new(
                oer_protocols_ieee80211_wire::ccmp::CcmpPacketNumber::new(pn).unwrap(),
                GroupKeyId::new(id).unwrap().key_id(),
            )
        };
        // Key 2 never took: the link has no lane for it.
        assert!(
            replay
                .check(
                    oer_protocols_ieee80211_core_upper_mac::ccmp::CcmpRxProtection::Group,
                    None,
                    header(2, 1),
                )
                .is_err()
        );
    });
}

#[test]
fn a_pairwise_installation_that_expired_ends_the_attempt_as_a_failed_handshake() {
    installed(|mint| {
        let (mut world, ptk) = wpa2_associated::<2>(mint);
        world.install_outcome = StaKeyOutcome::Expired;
        world.receive(at(33), &retry_message3(&ptk, 2, 0x99));
        world.run(at(33));
        assert!(!world.station.is_connected());
        assert!(world.seen.contains(&Seen::Notify(StaNotice::Disconnected(
            StaDisconnectReason::HandshakeFailed
        ))));
        assert!(world.completed.iter().any(|terminal| matches!(
            terminal.outcome,
            StaCommandOutcome::ConnectFailed(StaDisconnectReason::HandshakeFailed)
        )));
        // Message 2 was the only EAPOL: no Message 4.
        assert_eq!(world.eapol.len(), 1);
        // The station holds no key to remove.
        assert!(!world.seen.contains(&Seen::RemoveKey));
        assert!(world.station.keys.clear());
        assert!(matches!(world.station.state, State::Idle));
    });
}

#[test]
fn a_group_installation_that_expired_ends_the_connection_as_a_failed_handshake() {
    installed(|mint| {
        let (mut world, ptk) = wpa2_connected::<2>(mint);
        let eapol = world.eapol.len();
        world.take();
        world.install_outcome = StaKeyOutcome::Expired;
        world.receive_verified(at(50), &group_message1(&ptk, 3, 2));
        world.run(at(50));
        assert!(!world.station.is_connected());
        let seen = world.take();
        assert!(seen.contains(&Seen::Notify(StaNotice::Disconnected(
            StaDisconnectReason::HandshakeFailed
        ))));
        assert_eq!(world.eapol.len(), eapol, "no group Message 2");
        // The old group key and the pairwise key go; the new one never was.
        assert_eq!(
            seen.iter().filter(|seen| **seen == Seen::RemoveKey).count(),
            2
        );
        assert!(world.station.keys.clear());
        assert!(matches!(world.station.state, State::Idle));
    });
}

#[test]
fn removals_that_expired_end_the_leave_as_done_ones_do() {
    installed(|mint| {
        let (mut world, _) = wpa2_connected::<2>(mint);
        world.take();
        world.removal_outcome = StaKeyOutcome::Expired;
        world.command(at(50), 2, StaCommand::Disconnect).unwrap();
        world.run(at(50));
        let seen = world.take();
        assert_eq!(
            seen.iter().filter(|seen| **seen == Seen::RemoveKey).count(),
            2
        );
        assert!(world.station.keys.clear());
        assert!(matches!(world.station.state, State::Idle));
        assert!(world.completed.iter().any(|terminal| matches!(
            terminal.outcome,
            StaCommandOutcome::Disconnected(StaDisconnectReason::Requested)
        )));
    });
}

#[test]
fn the_pairwise_key_is_removed_only_after_every_group_key() {
    installed(|mint| {
        let (mut world, _) = wpa2_connected::<2>(mint);
        world.switches.on(Switch::HoldGroupRemovals);
        world.command(at(50), 2, StaCommand::Disconnect).unwrap();
        world.run(at(50));
        while let Some(removal) = world.pending_removals.pop() {
            assert!(
                world.station.keys.keyed(),
                "the pairwise key stays while a group key is out"
            );
            world.input(at(51), removal);
            world.run(at(51));
        }
        assert!(!world.station.keys.keyed());
        assert!(world.station.keys.clear());
    });
}

#[test]
fn delivered_m4_retains_all_installed_groups_until_leave() {
    /// Whether the station leaves at the case's end.
    #[derive(Clone, Copy, PartialEq)]
    enum Finish {
        Stay,
        Leave,
    }
    fn exercise<const G: usize>(finish: Finish) {
        use oer_protocols_ieee80211_core_security_rsn::{PtkContext, frames::RsnTxFrame};
        use oer_protocols_ieee80211_wire::security::rsn::Akm;
        installed(|mint| {
            let mut world = World::with_groups::<G>(
                mint,
                3,
                StaSecurity::Personal {
                    password: oer_protocols_ieee80211_core_security_rsn::sae::SaePassword::new(
                        b"password",
                    )
                    .unwrap(),
                    pmk: Pmk::from_bytes(PMK),
                },
            );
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
            world.receive(at(32), &eapol_frame(message1.as_bytes()));
            let ptk = Pmk::from_bytes(PMK).derive_ptk(
                Akm::Psk,
                PtkContext {
                    authenticator_address: Eui48::new(BSSID),
                    supplicant_address: Eui48::new(LOCAL),
                    authenticator_nonce: ANONCE,
                    supplicant_nonce: SNONCE,
                },
            );
            world.take();
            world.switches.on(Switch::HoldGroupRemovals);
            for index in 0..G {
                if index + 1 < G {
                    world.outcomes.push_back((ended(End::AckTimeout), true));
                }
                world.receive(
                    at(33),
                    &retry_message3(
                        &ptk,
                        u64::try_from(index + 2).unwrap(),
                        u8::try_from(index + 1).unwrap(),
                    ),
                );
                assert_eq!(world.station.is_connected(), index + 1 == G);
            }
            assert!(world.pending_removals.is_empty());
            assert!(matches!(world.station.keys.group, GroupOperation::Idle));
            assert_eq!(world.station.keys.free_group_places(), 0);
            assert_eq!(world.station.keys.groups.len(), G);
            if finish == Finish::Leave {
                world.command(at(34), 2, StaCommand::Disconnect).unwrap();
                world.run(at(34));
                for completed in 1..=G {
                    assert_eq!(world.pending_removals.len(), 1);
                    let terminal = world.pending_removals.pop().unwrap();
                    world.input(at(35), terminal);
                    world.run(at(35));
                    assert_eq!(world.station.keys.free_group_places(), completed);
                }
            }
            assert!(world.pending_removals.is_empty());
            assert!(matches!(world.station.keys.group, GroupOperation::Idle));
            if finish == Finish::Leave {
                assert!(world.station.keys.clear());
                assert!(matches!(world.station.state, State::Idle));
            } else {
                assert!(world.station.keys.groups.current_material(
                    GroupKeyId::new(1).unwrap(),
                    &[u8::try_from(G).unwrap(); 16]
                ));
                assert!(matches!(
                    world.station.state,
                    State::Connected(ref connected) if matches!(connected.rsn.as_ref().unwrap().rekey, Rekey::None)
                ));
            }
        });
    }
    for finish in [Finish::Stay, Finish::Leave] {
        exercise::<3>(finish);
        exercise::<4>(finish);
    }
}

#[test]
fn a_retry_waits_for_the_previous_attempts_end_which_cannot_finish_it() {
    use oer_protocols_ieee80211_contracts_port::{IndeterminateCause, WithdrawCause};
    for outcome in [
        Some(ended(End::Delivered)),
        Some(ended(End::AckTimeout)),
        Some(TxOutcome::Withdrawn(WithdrawCause::GateClosed)),
        Some(TxOutcome::Indeterminate(
            IndeterminateCause::HardwareTimeout,
        )),
        None, // A delayed refusal before admission also belongs to attempt 1.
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
            world.input(now, StaInput::Configured);
            let Some(StaAction::Transmit(first_auth)) = poll!(world, now) else {
                panic!("first authentication");
            };
            let first = first_auth.tag;
            let mut peer_reset = [0; 26];
            peer_reset[..2].copy_from_slice(&0x00c0_u16.to_le_bytes());
            peer_reset[4..10].copy_from_slice(&LOCAL);
            peer_reset[10..16].copy_from_slice(&BSSID);
            peer_reset[16..22].copy_from_slice(&BSSID);
            peer_reset[24..26].copy_from_slice(&7_u16.to_le_bytes());
            world.deliver(now, &peer_reset, meta()).unwrap();
            // The retry waits for the first attempt's frame to end.
            assert!(poll!(world, now).is_none());
            let end = match outcome {
                Some(completion) => StaFrameEnd::Sent(completion),
                None => StaFrameEnd::Refused(TxRefusal::NoRate),
            };
            world.input(now, StaInput::FrameEnded { tag: first, end });
            let Some(StaAction::Transmit(second_auth)) = poll!(world, now) else {
                panic!("retry authentication");
            };
            transmitted(record!(world), second_auth, Sealing::Open);
            assert!(
                matches!(
                    &world.station.state,
                    State::Join(Join {
                        step: JoinStep::Authenticate(Authenticate::Exchange {
                            stage: AuthStage::AwaitSent { .. },
                            ..
                        }),
                        ..
                    })
                ),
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
            State::Handshake(handshake) => assert!(
                handshake
                    .supplicant
                    .as_ref()
                    .unwrap()
                    .group_management()
                    .is_some()
            ),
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
        .authenticate(&ptk, &mut SoftwareAes128)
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
fn the_pairwise_installation_names_the_associations_spp() {
    use oer_protocols_ieee80211_core_security_rsn::frames::RsnTxFrame;
    use oer_protocols_ieee80211_wire::security::{
        Spp,
        rsn::{Akm, RsnCapabilities},
    };
    for (capabilities, expected) in [
        (RsnCapabilities::NONE, Spp::NotNegotiated),
        (
            RsnCapabilities::NONE.with_spp_capable(true),
            Spp::Negotiated,
        ),
        (
            RsnCapabilities::NONE
                .with_spp_capable(true)
                .with_spp_required(true),
            Spp::Negotiated,
        ),
    ] {
        installed(|mint| {
            let mut rsn = RSN;
            rsn[20..22].copy_from_slice(&capabilities.to_bytes());
            let mut beacon = wpa2_beacon();
            beacon[55..].copy_from_slice(&rsn);
            let (mut world, ptk) = wpa2_associated_by::<2>(mint, &beacon);
            let mut plain = rsn.to_vec();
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
            .authenticate(&ptk, &mut SoftwareAes128)
            .unwrap();
            world.switches.on(Switch::HoldKeyInstalls);
            world.receive(at(33), &eapol_frame(message3.as_bytes()));
            assert_eq!(world.pending_installs.len(), 1, "GTK waits for the PTK");
            let installed = world.pending_installs.pop().unwrap();
            assert!(matches!(
                installed,
                StaInput::PairwiseKeyEnded(StaKeyOutcome::Done)
            ));
            assert_eq!(world.pairwise_spp, Some(expected));
            world.switches.off(Switch::HoldKeyInstalls);
            world.input(at(33), installed);
            world.run(at(33));
            assert!(world.station.is_connected());
            world.command(at(34), 2, StaCommand::Disconnect).unwrap();
            world.run(at(34));
            assert!(
                world.station.keys.clear(),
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

#[test]
fn received_data_is_admitted_by_the_link_without_the_station() {
    installed(|mint| {
        let mut world = connected_world(mint);
        let frame = downlink_amsdu(&[(LOCAL, 0x0800, b"data")]);
        let mut delivered = 0;
        // The station is not asked: the link's holder admits and delivers.
        let link = world
            .link
            .as_mut()
            .expect("the connected station lent its link");
        assert_eq!(
            link.receive(
                oer_protocols_ieee80211_wire::frame::DecodedHeader::decode(&frame),
                &meta(),
                |delivery| {
                    // The payload range indexes the MPDU it came in.
                    assert_eq!(&frame[delivery.payload.clone()], b"data");
                    assert_eq!(delivery.parts.payload, b"data");
                    delivered += 1
                },
                |_, _| -> Result<StaEapol, StaRxError<core::convert::Infallible>> {
                    panic!("data is not the station's")
                },
            ),
            crate::link::LinkRx::Taken(Ok(StaReceived::Data))
        );
        assert_eq!(delivered, 1);
        // A held link gives no data.
        world
            .link
            .as_mut()
            .unwrap()
            .carry(crate::link::Carriage::Held);
        assert_eq!(
            world.deliver_with(at(41), &frame, meta(), |_| delivered += 1),
            Err(oer_protocols_ieee80211_core_upper_mac::receive::RxDropReason::NotConnected.into())
        );
        assert_eq!(delivered, 1);
        world
            .link
            .as_mut()
            .unwrap()
            .carry(crate::link::Carriage::Carries);
        world
            .deliver_with(at(42), &frame, meta(), |_| delivered += 1)
            .unwrap();
        assert_eq!(delivered, 2);
        // Without its link the station delivers no data.
        let link = world.link.take().unwrap();
        world.station.link_returned(link.into_return().0);
        assert_eq!(
            world.deliver_with(at(43), &frame, meta(), |_| delivered += 1),
            Err(oer_protocols_ieee80211_core_upper_mac::receive::RxDropReason::NotConnected.into())
        );
        assert_eq!(delivered, 2);
    });
}

#[test]
fn a_data_frame_changes_nothing_the_station_owes_and_a_management_frame_is_an_input() {
    installed(|mint| {
        let mut world = connected_world(mint);
        assert!(poll!(world, at(40)).is_none());
        let deadline = world.station.poll_deadline();
        let frame = downlink_amsdu(&[(LOCAL, 0x0800, b"one"), (LOCAL, 0x0800, b"two")]);
        let mut delivered = 0;
        assert_eq!(
            world.deliver_with(at(41), &frame, meta(), |_| delivered += 1),
            Ok(StaReceived::Data)
        );
        assert_eq!(delivered, 2);
        // Data moves no deadline earlier and owes no action.
        assert_eq!(world.station.poll_deadline(), deadline);
        assert!(poll!(world, at(41)).is_none());
        assert_eq!(
            world.deliver(at(42), &beacon(), meta()),
            Ok(StaReceived::Input)
        );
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
        assert_eq!(
            world.deliver(at(32), &frame, meta()),
            Ok(StaReceived::Input)
        );
    });
}

#[test]
fn confirming_returns_a_refused_absence_place_without_opening_the_link() {
    installed(|mint| {
        let (mut world, ptk) = wpa2_associated::<2>(mint);
        world.switches.on(Switch::HoldTransmissions);
        world.receive(at(33), &retry_message3(&ptk, 2, 0x99));
        assert!(!world.station.is_connected());
        assert!(!world.submitted.is_empty());
        let place = world
            .station
            .absence_place
            .take()
            .expect("station holds its absence place");
        world.input(
            at(34),
            StaInput::AbsenceAnswer(AbsenceAnswer::Refused(
                oer_protocols_ieee80211_core_arbiter::AbsenceRefusal::NotConnected,
                place,
            )),
        );
        assert!(world.station.absence_place.is_some());
        assert!(!world.station.is_connected());
        world.switches.off(Switch::HoldTransmissions);
        world.end_transmissions(at(35));
        world.run(at(35));
        assert!(world.station.is_connected());
    });
}

#[test]
fn a_missing_handshake_supplicant_leaves_the_handshake() {
    installed(|mint| {
        let (mut world, _) = wpa2_associated::<2>(mint);
        let State::Handshake(handshake) = &mut world.station.state else {
            panic!("expected handshake");
        };
        handshake.supplicant = None;
        assert!(handshake.supplicant().is_none());
        world.receive(at(40), &beacon());
        assert!(!matches!(world.station.state, State::Handshake(_)));
    });
}

#[test]
fn eapol_under_a_closed_voice_category_contends_as_video_in_tid_five() {
    use oer_protocols_ieee80211_core_upper_mac::qos::AcAdmission;
    use oer_protocols_ieee80211_wire::extensions::wmm::{WmmAcParameters, WmmParameterSet};
    fn closed(restricted: &[WmmAccessCategory]) -> AcAdmission {
        let defaults = WmmParameterSet::STANDARD_DEFAULT;
        AcAdmission::from_edca(WmmParameterSet::new(
            1,
            oer_protocols_ieee80211_wire::extensions::wmm::Uapsd::NotSupported,
            WmmAccessCategory::ALL.map(|category| WmmAcParameters {
                admission_control_mandatory: restricted.contains(&category),
                ..defaults.access_category(category)
            }),
        ))
    }
    installed(|mint| {
        let mut world = connected_world(mint);
        // The station numbers its own frames while it holds its link.
        world.return_link();
        let bssid = oer_protocols_ieee80211_wire::address::Bssid::new(
            oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(BSSID)).unwrap(),
        )
        .unwrap();
        let voice = closed(&[WmmAccessCategory::Voice]);
        let mut qos = [SequenceCounter::new(SequenceNumber::ZERO); 8];
        let transmit = world
            .station
            .transition()
            .0
            .encode_protected_eapol(
                bssid,
                Some(&mut qos),
                voice,
                &[],
                TxPurpose::Connected(Sending::GroupResponse),
            )
            .ok()
            .unwrap();
        assert_eq!(transmit.access_category, WmmAccessCategory::Video);
        // TID 5 took the number; TID 7 kept its own.
        let mut expected = [SequenceCounter::new(SequenceNumber::ZERO); 8];
        expected[5].take();
        assert_eq!(qos, expected);
        world.submitted.push(transmit.tag);
        world.end_transmissions(at(50));

        let open = world
            .station
            .transition()
            .0
            .encode_eapol(bssid, voice, &[], TxPurpose::HandshakeResponse)
            .ok()
            .unwrap();
        assert_eq!(open.access_category, WmmAccessCategory::Video);
        world.submitted.push(open.tag);
        world.end_transmissions(at(60));

        // A BSS that closes every category leaves EAPOL none, and no place
        // or number is taken.
        let before = world.station.sequence;
        assert!(matches!(
            world.station.transition().0.encode_eapol(
                bssid,
                closed(&WmmAccessCategory::ALL),
                &[],
                TxPurpose::HandshakeResponse,
            ),
            Err(EapolUnsent::NoAdmittedAccessCategory)
        ));
        assert_eq!(
            EapolUnsent::NoAdmittedAccessCategory.disconnect_reason(),
            Some(StaDisconnectReason::NoAdmittedAccessCategory)
        );
        assert_eq!(
            EapolUnsent::Unsent(Unsent::Encode).disconnect_reason(),
            Some(StaDisconnectReason::Encode)
        );
        assert_eq!(EapolUnsent::Unsent(Unsent::Out).disconnect_reason(), None);
        assert_eq!(world.station.sequence, before);
    });
}

/// A 2.4 GHz backend that also tunes 40 MHz.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct WideCaps;

impl Ieee80211Capabilities for WideCaps {
    type SppScope = oer_protocols_ieee80211_wire::security::spp::Association;
    const CAPS: LowerMacCapabilities = LowerMacCapabilities {
        formats: oer_protocols_ieee80211_contracts_port::FormatWidths {
            non_ht: Width::Mhz20.set(),
            ht: Width::Mhz20.set().union(Width::Mhz40.set()),
            he: Width::Mhz20.set(),
        },
        ..Caps::CAPS
    };
}

fn wide(number: u8, width: ChannelWidth) -> SupportedChannel<WideCaps> {
    SupportedChannel::new(
        oer_protocols_radio_regulatory::TEST_DOMAIN
            .permit(
                oer_protocols_ieee80211_contracts_port::RegulatedChannel::from(
                    Channel::ghz2_4(number, width).unwrap(),
                ),
            )
            .unwrap(),
    )
    .unwrap()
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
    );
    if let Some(width) = operation_width {
        let channel = Channel::ghz2_4(13, width).unwrap();
        let local = HtLocalCapabilities::new(
            oer_protocols_ieee80211_wire::ht::HtCapabilityInfo::from_bytes([0x00, 0x00]),
            0,
            0xff,
            1,
        );
        let wide = Channel::ghz2_4(13, ChannelWidth::Mhz40Below).unwrap();
        record.set_ht_capability_ie(Some(ht_capability_ie(local, wide)));
        record.set_ht_operation_ie(Some(ht_operation_ie(channel, Default::default())));
    }
    record
}

#[test]
fn a_40_mhz_join_tunes_the_secondary_the_access_point_names() {
    let scanned = wide(13, ChannelWidth::Mhz20);
    let below = wide(13, ChannelWidth::Mhz40Below);
    let offered = ht_access_point(Some(ChannelWidth::Mhz40Below));
    let ht40 = request::<WideCaps>(PHY_NON_HT_AND_HT, Width::Mhz40);
    let ht = |width| NegotiatedPhy::Ht { width };
    assert_eq!(
        negotiate(&ht40, test_he_power(), &offered, &[below], scanned),
        Some((below, ht(Width::Mhz40)))
    );
    // Without the permitted 40 MHz channel of that secondary, or with an
    // access point at 20 MHz, the join stays on the scanned channel at HT20.
    let above = wide(9, ChannelWidth::Mhz40Above);
    assert_eq!(
        negotiate(&ht40, test_he_power(), &offered, &[above], scanned),
        Some((scanned, ht(Width::Mhz20)))
    );
    let narrow = ht_access_point(Some(ChannelWidth::Mhz20));
    assert_eq!(
        negotiate(&ht40, test_he_power(), &narrow, &[below], scanned),
        Some((scanned, ht(Width::Mhz20)))
    );
    // An access point without HT is non-HT.
    assert_eq!(
        negotiate(
            &ht40,
            test_he_power(),
            &ht_access_point(None),
            &[below],
            scanned
        ),
        Some((scanned, NegotiatedPhy::NonHt))
    );
    // A request of 20 MHz keeps the scanned channel.
    assert_eq!(
        negotiate(
            &request(PHY_NON_HT_AND_HT, Width::Mhz20),
            test_he_power(),
            &offered,
            &[below],
            scanned
        ),
        Some((scanned, ht(Width::Mhz20)))
    );
}

const PHY_NONE: oer_portable_bounded::Set<PhyFormat> =
    oer_portable_bounded::Set::<PhyFormat>::EMPTY;
const PHY_NON_HT: oer_portable_bounded::Set<PhyFormat> =
    oer_protocols_ieee80211_contracts_port::PhyFormat::NonHt.set();
const PHY_HT: oer_portable_bounded::Set<PhyFormat> =
    oer_protocols_ieee80211_contracts_port::PhyFormat::Ht.set();
const PHY_HE: oer_portable_bounded::Set<PhyFormat> =
    oer_protocols_ieee80211_contracts_port::PhyFormat::He.set();
const PHY_NON_HT_AND_HT: oer_portable_bounded::Set<PhyFormat> = PHY_NON_HT.union(PHY_HT);

/// A request of `formats` up to `widest`, checked against `K`.
fn request<K: Ieee80211Capabilities>(
    formats: oer_portable_bounded::Set<PhyFormat>,
    widest: Width,
) -> StaPhyRequest<K> {
    StaPhyRequest::new(formats, widest).unwrap()
}

/// The scanned channel `number`, with the tests' power elements.
fn scan(number: u8) -> ScanChannel<Caps> {
    ScanChannel {
        channel: channel(number),
        he_power: test_he_power(),
    }
}

/// The station's power elements in the tests.
fn test_he_power() -> crate::association::StaHePower {
    use oer_protocols_ieee80211_wire::station::{HeUlMuPowerCapability, StaPowerCapability};
    crate::association::StaHePower {
        power_capability: StaPowerCapability::new(
            oer_protocols_ieee80211_wire::power::Dbm::new(-11),
            oer_protocols_ieee80211_wire::power::Dbm::new(20),
        )
        .unwrap(),
        ul_mu_power: HeUlMuPowerCapability::from_rate_power_indices([
            20, 20, 20, 20, 19, 19, 18, 18, 16, 15,
        ])
        .unwrap(),
    }
}

mod block_ack;
mod deadlines;
mod he_join;
mod key_unwrap;
mod link;
mod management;
mod profile;
mod repeated_message3;
mod restart;
mod sae;
mod transmit;

/// A Block Ack agreement needs a QoS association of an HT or HE format:
/// neither alone admits one.
#[test]
fn block_ack_agreements_need_both_qos_and_an_ht_format() {
    use oer_protocols_ieee80211_contracts_port::Width;
    use oer_protocols_ieee80211_core_upper_mac::phy_mode::NegotiatedPhy;
    installed(|mint| {
        let mut world = connected_world(mint);
        let State::Connected(connected) = &mut world.station.state else {
            panic!("connected")
        };
        let ht = NegotiatedPhy::Ht {
            width: Width::Mhz20,
        }
        .mode();
        for (qos, phy, expected) in [
            (true, ht, BlockAckAdmission::Admitted),
            (false, ht, BlockAckAdmission::Refused),
            (
                true,
                NegotiatedPhy::NonHt.mode(),
                BlockAckAdmission::Refused,
            ),
            (
                false,
                NegotiatedPhy::NonHt.mode(),
                BlockAckAdmission::Refused,
            ),
        ] {
            connected.qos = qos;
            connected.peer.associated.phy = phy;
            assert_eq!(super::block_ack_admission(connected), expected);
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
) -> Result<KeyBytes, oer_portable_crypto::rfc3394::KeyWrapError<core::convert::Infallible>> {
    let mut buffer = oer_protocols_ieee80211_core_security_cipher::key_data::RsnKeyData::new();
    let buffer = buffer.plaintext(plaintext).unwrap();
    oer_portable_crypto::rfc3394::wrap(
        &mut oer_portable_aes_software::SoftwareAes128,
        &oer_portable_crypto::Aes128Key::copy_from(kek.as_bytes()),
        buffer,
    )?;
    Ok(KeyBytes(buffer.to_vec()))
}
