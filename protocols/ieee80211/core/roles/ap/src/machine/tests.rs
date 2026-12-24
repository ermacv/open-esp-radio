//! The machine through its public inputs and actions. A [`Bench`] writes
//! each step down as words; a [`Client`] is the other side, with its own
//! frames and its own keys.

use std::string::{String, ToString};
use std::vec::Vec;
use std::{format, vec};

use oer_portable_crypto_contracts_engine::block::EngineStopped;
use oer_portable_crypto_contracts_engine::random::RandomRefused;
use oer_portable_crypto_software_aes::SoftwareAes128;
use oer_portable_time_values::Duration;
use oer_protocols_ieee80211_core_security_rsn::{
    OwnedEapolFrame, Pmk, Ptk, PtkContext,
    frames::{OwnedAssociationSecurityIes, OwnedRsnIe},
    sa_query::SaQueryNumbers,
    sae::{
        SaeKeys, SaePassword,
        anti_clogging::SaeTokenPeriod,
        computation::{Progress, SaeCredential},
        responder::SaePolicy,
        station::{SaeCommitted, SaeCommitting},
        token::{SaeTokenDerivation, SaeTokenProgress},
    },
};
use oer_protocols_ieee80211_wire::ccmp::{CcmpHeader, CcmpKeyId};
use oer_protocols_ieee80211_wire::eapol::Nonce;
use oer_protocols_ieee80211_wire::sae::SaeCommitValues;
use oer_protocols_ieee80211_wire::security::rsn::Akm;
use oer_protocols_ieee80211_wire::tsf::TimeUnits;

use super::*;
use crate::client::Exchanging;
use crate::profile::ApClientLimit;
use oer_protocols_ieee80211_core_security_rsn::frames::RsnTxFrame;
use oer_protocols_ieee80211_wire::{
    ap::profile::{LegacyRates, WmmParameters},
    extensions::wmm::WmmAcParameters,
    ht::HtLocalCapabilities,
};

mod beacons;
mod golden;
mod life;
mod table;
mod wpa3;

/// An advertisement of one-stream HT with the ordinary legacy rates.
const ADVERTISEMENT: Advertisement = match Advertisement::new(
    LegacyRates::new(
        [0x8b, 0x96, 0x82, 0x84, 0x0c, 0x18, 0x30, 0x60],
        [0x6c, 0x12, 0x24, 0x48],
    ),
    HtLocalCapabilities::new(
        oer_protocols_ieee80211_wire::ht::HtCapabilityInfo::from_bytes([0x0c, 0x10]),
        0x03,
        0xff,
        0x01,
    ),
    match WmmParameters::new(
        4,
        oer_protocols_ieee80211_wire::extensions::wmm::Uapsd::NotSupported,
        [WmmAcParameters {
            admission_control_mandatory: false,
            aifsn: oer_portable_values_bounded::bits::U8::constant::<3>(),
            ecw_min: oer_portable_values_bounded::bits::U8::constant::<4>(),
            ecw_max: oer_portable_values_bounded::bits::U8::constant::<10>(),
            txop_limit: oer_protocols_ieee80211_wire::extensions::wmm::TxopLimit::new(0),
        }; 4],
    ) {
        Some(value) => value,
        None => panic!("the WMM parameters fit their fields"),
    },
    oer_protocols_ieee80211_wire::management::CapabilityInformation::from_bytes([0x21, 0x04]),
) {
    Some(value) => value,
    None => panic!("the advertisement leaves Privacy to the security mode"),
};

const AP: [u8; 6] = [0x02, 0, 0, 0, 0, 0xa0];
const SSID: &[u8] = b"test-ap";
const PMK: [u8; 32] = [0x33; 32];
/// The supplicant's RSN element: PSK, CCMP, CCMP.
const RSN: [u8; 22] = [
    0x30, 20, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 2, 0, 0,
];
const CLIENTS: usize = 3;
const EXCHANGES: usize = 4;
/// The same of a WPA3 client: SAE, able to protect its management frames.
const RSN3: [u8; 28] = [
    0x30, 26, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 8, 0x80, 0, 0,
    0, 0, 0x0f, 0xac, 6,
];
/// Its RSNXE: hash to element.
const RSNXE3: [u8; 3] = [244, 1, 0x20];
const PASSWORD: &[u8] = b"mekmitasdigoat";

type Ap = AccessPoint<CLIENTS, EXCHANGES>;

const POLICY: ApPolicyValues = ApPolicyValues {
    association: Duration::from_secs(15),
    handshake_first: Duration::from_millis(100),
    handshake_later: Duration::from_secs(1),
    handshake_repeats: Index::constant::<3>(),
    inactivity: Duration::from_secs(300),
    sae: SaePolicy {
        open: 2,
        kept: Duration::from_secs(15),
        token_period: SaeTokenPeriod::new(Duration::from_secs(60)).unwrap(),
    },
    sa_query: SaQueryNumbers {
        retry: Duration::from_millis(200),
        timeout: Duration::from_millis(1_024),
        requests: core::num::NonZeroU8::new(10).unwrap(),
    },
};

const fn at(micros: u64) -> Instant {
    Instant::from_micros(micros)
}

/// A random source of distinct draws, or a spent one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Random {
    Next(u8),
    Spent,
}

impl RandomSource for Random {
    fn fill(&mut self, octets: &mut [u8]) -> Result<(), RandomRefused> {
        let Self::Next(next) = self else {
            return Err(RandomRefused);
        };
        *next += 1;
        octets.fill(*next);
        Ok(())
    }
}

/// An engine that stops at its first key.
struct Stopped;

impl oer_portable_crypto_contracts_engine::block::BlockEngine for Stopped {
    type Stop = EngineStopped;
    fn encrypt(&mut self, _: &mut [u8; 16]) -> Result<(), EngineStopped> {
        Err(EngineStopped)
    }
    fn decrypt(&mut self, _: &mut [u8; 16]) -> Result<(), EngineStopped> {
        Err(EngineStopped)
    }
}

impl Aes128Engine for Stopped {
    type Stop = EngineStopped;
    type Keyed<'a> = Self;
    fn load(
        &mut self,
        _: &oer_portable_crypto_contracts_engine::Aes128Key,
    ) -> Result<Self, EngineStopped> {
        Err(EngineStopped)
    }
}

/// The access point, its surroundings and what it did, in words.
struct Bench<'p> {
    ap: Occupied<'p, Ap>,
    random: Random,
    now: u64,
    /// The last packet number of the group key.
    group_number: u64,
    /// The clients an MSDU waits for, and whether the group's does.
    waiting: Vec<usize>,
    /// The clients that sleep, as the holder of their data hears it.
    asleep: Vec<usize>,
    group: GroupTraffic,
    /// When a client was last heard.
    heard: u64,
    /// And by a frame that its key verified.
    verified: u64,
    did: Vec<String>,
    /// The last frame handed out and its number's writer.
    frame: Vec<u8>,
    number: ApFrameNumber,
    curve: CurveEngine,
    /// What the last link was made of.
    made: Option<ClientFacts>,
}

/// The curve engine beside the machine.
enum CurveEngine {
    /// Each operation ends at once.
    Runs,
    /// Each ends when the test hands its completion in.
    Holds(Vec<Completion<ResponderAsker>>),
}

const fn config() -> ApConfig {
    ApConfig {
        address: match IndividualAddress::new(Eui48::new(AP)) {
            Some(address) => address,
            None => panic!("an individual address"),
        },
        advertisement: ADVERTISEMENT,
        policy: match ApPolicy::new(POLICY) {
            Ok(policy) => policy,
            Err(_) => panic!("a policy"),
        },
    }
}

fn profile(security: ApSecurity, limit: usize) -> ApProfile<CLIENTS> {
    ApProfile {
        ssid: Ssid::new(SSID).unwrap(),
        security,
        channel: oer_protocols_ieee80211_wire::channel::Channel::ghz2_4(6, ChannelWidth::Mhz20)
            .unwrap(),
        beacon_interval: BeaconInterval::new(TimeUnits::new(100)).unwrap(),
        dtim_period: DtimPeriod::new(2).unwrap(),
        limit: ApClientLimit::new(limit).unwrap(),
    }
}

/// The password and the token of the network's name.
fn credential() -> SaeCredential {
    let password = SaePassword::new(PASSWORD).unwrap();
    let mut derivation = SaeTokenDerivation::new(SSID, &password, None);
    loop {
        let operation = derivation.operation().unwrap();
        let completion = oer_portable_crypto_software_curve::run(operation);
        if let SaeTokenProgress::Derived(token) = derivation.completed(completion).unwrap() {
            return SaeCredential { password, token };
        }
    }
}

/// A WPA3 network.
fn wpa3() -> ApSecurity {
    ApSecurity::Wpa3Personal {
        credential: credential(),
    }
}

const fn wpa2() -> ApSecurity {
    ApSecurity::Wpa2Personal {
        pmk: Pmk::from_bytes(PMK),
    }
}

/// How `client` is, `asleep` the clients that sleep.
fn power(asleep: &[usize], client: Index<CLIENTS>) -> StaPowerManagement {
    if asleep.contains(&client.get()) {
        StaPowerManagement::PowerSave
    } else {
        StaPowerManagement::Active
    }
}

impl<'p> Bench<'p> {
    /// The client at `index` sleeps, which the machine is not told.
    fn sleeps(&mut self, index: usize) {
        self.asleep.push(index);
    }

    /// It listens again.
    fn wakes(&mut self, index: usize) {
        self.asleep.retain(|asleep| *asleep != index);
        self.ap.woke(place(index));
    }

    /// An idle access point without a network.
    fn idle(place: &'p mut MaybeUninit<Ap>) -> Self {
        Self {
            ap: AccessPoint::build(place, config()),
            random: Random::Next(0),
            now: 0,
            group_number: 0,
            waiting: Vec::new(),
            asleep: Vec::new(),
            group: GroupTraffic::Nothing,
            heard: 0,
            verified: 0,
            did: Vec::new(),
            frame: Vec::new(),
            made: None,
            number: ApFrameNumber::Written,
            curve: CurveEngine::Runs,
        }
    }

    /// An access point that serves `security` to at most `limit` clients.
    fn serving(place: &'p mut MaybeUninit<Ap>, security: ApSecurity, limit: usize) -> Self {
        let mut bench = Self::idle(place);
        let open = matches!(security, ApSecurity::Open);
        bench.ap.set_profile(&profile(security, limit)).unwrap();
        bench.ap.start(&mut bench.random).unwrap();
        if open {
            assert_eq!(bench.steps(), "started");
        } else {
            assert_eq!(bench.steps(), "install group key");
            bench.ap.group_key_ended();
            assert_eq!(bench.steps(), "started");
        }
        bench
    }

    /// Carry out every step the machine owes now: what it did, in words.
    fn steps(&mut self) -> String {
        self.steps_on(&mut SoftwareAes128)
    }

    fn steps_on<E: Aes128Engine>(&mut self, aes: &mut E) -> String {
        for _ in 0..200 {
            let now = at(self.now);
            let action = match self.ap.poll_action(now) {
                None => return core::mem::take(&mut self.did).join(", "),
                Some(ApStep::Act(action)) => Some(action),
                Some(ApStep::Ask(ApAsk::GroupNumber(ask))) => {
                    ask.answer(CcmpPacketNumber::new(self.group_number).unwrap(), aes)
                }
                Some(ApStep::Ask(ApAsk::Waiting(ask))) => Some(ask.answer(
                    |client| {
                        let data = if self.waiting.contains(&client.get()) {
                            BufferedTraffic::Buffered
                        } else {
                            BufferedTraffic::Clear
                        };
                        (power(&self.asleep, client), data)
                    },
                    self.group,
                )),
                Some(ApStep::Ask(ApAsk::Sleeps(ask))) => {
                    let power = power(&self.asleep, ask.client());
                    ask.answer(power)
                }
                Some(ApStep::Ask(ApAsk::LastHeard(ask))) => {
                    ask.answer(ApLastHeard {
                        frame: at(self.heard),
                        verified: at(self.verified),
                    });
                    None
                }
            };
            let Some(action) = action else { continue };
            if let ApAction::Compute(operation) = action {
                let completion = oer_portable_crypto_software_curve::run(operation);
                match &mut self.curve {
                    CurveEngine::Runs => {
                        self.ap.computed(completion, now, &mut self.random);
                    }
                    CurveEngine::Holds(held) => {
                        held.push(completion);
                        self.did.push("compute".to_string());
                    }
                }
                continue;
            }
            let word = match action {
                ApAction::Transmit(transmit) => {
                    self.frame = transmit.bytes.to_vec();
                    self.number = transmit.number;
                    words(&transmit)
                }
                ApAction::Link { client, link } => match link {
                    ApLink::Make {
                        protection, facts, ..
                    } => {
                        self.made = Some(facts);
                        format!("{}: link made {protection:?}", client.get())
                    }
                    ApLink::Carry => format!("{}: link carries", client.get()),
                    ApLink::End => format!("{}: link ended", client.get()),
                },
                ApAction::InstallPairwiseKey { client, .. } => {
                    format!("{}: install key", client.get())
                }
                ApAction::RemovePairwiseKey { client } => format!("{}: remove key", client.get()),
                ApAction::InstallGroupKey { .. } => "install group key".to_string(),
                ApAction::RemoveGroupKey => "remove group key".to_string(),
                ApAction::Compute(_) => unreachable!("computed above"),
                ApAction::GroupAfterBeacon => "group after beacon".to_string(),
                ApAction::Notify(notice) => match notice {
                    ApNotice::Started => "started".to_string(),
                    ApNotice::Stopped => "stopped".to_string(),
                    ApNotice::Joined { client, .. } => format!("{}: joined", client.get()),
                    ApNotice::Left { client, cause, .. } => {
                        format!("{}: left {cause:?}", client.get())
                    }
                },
            };
            self.did.push(word);
        }
        panic!("the machine owes for ever: {:?}", self.did);
    }

    /// Take `frame` with `integrity`.
    fn take(&mut self, frame: &[u8], integrity: Integrity) -> ApReceived {
        self.ap.receive(
            at(self.now),
            frame,
            integrity,
            ApLent {
                aes: &mut SoftwareAes128,
                random: &mut self.random,
            },
        )
    }

    /// Take an open `frame`: what the machine did.
    fn hear(&mut self, frame: &[u8]) -> String {
        // The port gives no protected management frame that it did not verify.
        let protected = frame[0] & 0x0c == 0 && frame[1] & 0x40 != 0;
        let integrity = if protected {
            Integrity::DecryptedAndVerified
        } else {
            Integrity::Unverified
        };
        self.take(frame, integrity);
        self.steps()
    }

    /// The frame of place 0 ended.
    fn ended(&mut self, end: ApFrameEnd) -> String {
        self.end_of(0, end)
    }

    fn end_of(&mut self, client: usize, end: ApFrameEnd) -> String {
        self.ap
            .frame_ended(ApTxTag::Client(place(client)), end, at(self.now));
        self.steps()
    }

    fn reply_ended(&mut self) {
        self.ap
            .frame_ended(ApTxTag::Reply, ApFrameEnd::Acknowledged, at(self.now));
    }

    fn sae_ended(&mut self) {
        self.ap
            .frame_ended(ApTxTag::Sae, ApFrameEnd::Acknowledged, at(self.now));
    }

    fn key_ended(&mut self, client: usize) -> String {
        self.ap.pairwise_key_ended(place(client));
        self.steps()
    }

    /// Bring `client` to an authorized one of place `at_place`.
    fn admit(&mut self, client: &mut Client, at_place: usize) {
        use ApFrameEnd::Acknowledged;
        if client.akm == Akm::Sae {
            client.prove(self);
        } else {
            self.hear(&client.authentication());
            self.end_of(at_place, Acknowledged);
        }
        self.hear(&client.association());
        self.end_of(at_place, Acknowledged);
        client.learn(&self.frame);
        self.end_of(at_place, Acknowledged);
        self.hear(&client.message2());
        self.key_ended(at_place);
        self.end_of(at_place, Acknowledged);
        assert_eq!(
            self.hear(&client.message4()),
            format!("{at_place}: link carries, {at_place}: joined")
        );
    }

    /// The state of place `client`, as the tests' tables name it.
    fn state(&self, client: usize) -> &'static str {
        match &self.ap.places[client].client {
            super::Client::Free => "free",
            super::Client::Authenticated(_) => "authenticated",
            super::Client::Associating(_) => "associating",
            super::Client::Handshaking(client) => match (client.handshake.ptk(), client.step) {
                (None, _) => "m1",
                (Some(_), Exchanging::Begin | Exchanging::KeyOut) => "keying",
                (Some(_), _) => "m3",
            },
            super::Client::Authorized(_) => "authorized",
            super::Client::Leaving(_) | super::Client::Left(..) => "leaving",
        }
    }
}

fn place(client: usize) -> Index<CLIENTS> {
    Index::new(client).unwrap()
}

/// A frame the machine sends, in words.
fn words(transmit: &ApTransmit<'_, CLIENTS>) -> String {
    let bytes = &*transmit.bytes;
    let word = |at: usize| u16::from_le_bytes([bytes[at], bytes[at + 1]]);
    let to = match transmit.tag {
        ApTxTag::Client(client) => format!("{}: ", client.get()),
        ApTxTag::Reply => "reply: ".to_string(),
        ApTxTag::Sae => "sae: ".to_string(),
        ApTxTag::Beacon | ApTxTag::ProbeResponse => String::new(),
    };
    assert_eq!(bytes[4..10], transmit.receiver.octets());
    let protected = bytes[1] & 0x40 != 0;
    assert_eq!(
        protected,
        transmit.number == ApFrameNumber::Link(FrameProtection::Protected)
    );
    if protected {
        // Room for the CCMP header, which the link's holder fills.
        assert_eq!(bytes[24..32], [0; 8]);
        let what = match (bytes[0], &bytes[32..]) {
            (0xa0, [reason, 0]) => format!("disassociation {reason}"),
            (0xc0, [reason, 0]) => format!("deauthentication {reason}"),
            (0xd0, [8, 0, first, second]) => {
                format!("query {}", u16::from_le_bytes([*first, *second]))
            }
            (0xd0, [8, 1, first, second]) => {
                format!("answer {}", u16::from_le_bytes([*first, *second]))
            }
            other => panic!("an unexpected protected frame {other:?}"),
        };
        return format!("{to}protected {what}");
    }
    let what = match bytes[0] {
        0xb0 if word(24) == 3 => format!(
            "{} {}",
            if word(26) == 1 { "commit" } else { "confirm" },
            word(28)
        ),
        0x80 => "beacon".to_string(),
        0x50 => "probe response".to_string(),
        0xb0 => format!("authentication {}", word(28)),
        0x10 => format!("association {}", word(26)),
        0x30 => format!("reassociation {}", word(26)),
        0xa0 => format!("disassociation {}", word(24)),
        0xc0 => format!("deauthentication {}", word(24)),
        0x08 => {
            let key = message(bytes);
            let key = key.key_frame().unwrap();
            let name = if key.key_info().mic() { "m3" } else { "m1" };
            format!("{name} #{}", key.replay_counter().get())
        }
        other => panic!("an unexpected frame {other:#x}"),
    };
    format!("{to}{what}")
}

/// The EAPOL packet of a data frame the access point sent.
fn message(bytes: &[u8]) -> OwnedEapolFrame<512> {
    assert_eq!(bytes[1] & 0x43, 0x02, "an open From-DS frame");
    assert_eq!(bytes[30..32], EtherType::EAPOL.octets());
    OwnedEapolFrame::try_copy(RsnInterface::Station, Eui48::new(AP), &bytes[32..]).unwrap()
}

/// The other side: one station with its own numbers and keys.
struct Client {
    address: [u8; 6],
    sequence: u16,
    /// Its SNonce, another for each station.
    nonce: [u8; 32],
    anonce: Option<Nonce>,
    /// The counter of the message it answers.
    replay: u64,
    pmk: Pmk,
    rsn: Vec<u8>,
    rsnxe: Vec<u8>,
    akm: Akm,
    /// Its SAE exchanges until now, each with other random numbers.
    exchanges: u8,
    method: SaePwe,
    /// The PMKID of its last SAE exchange.
    pmkid: [u8; 16],
    /// The packet number of its last protected management frame.
    packet: u64,
}

impl Client {
    fn new(last: u8) -> Self {
        Self {
            address: [0x02, 0, 0, 0, 0, last],
            sequence: 0,
            nonce: [last; 32],
            anonce: None,
            replay: 0,
            pmk: Pmk::from_bytes(PMK),
            rsn: RSN.to_vec(),
            rsnxe: Vec::new(),
            akm: Akm::Psk,
            exchanges: 0,
            method: SaePwe::HashToElement,
            pmkid: [0; 16],
            packet: 0,
        }
    }

    /// A client of a WPA3 network.
    fn wpa3(last: u8) -> Self {
        Self {
            pmk: Pmk::from_bytes([0; 32]),
            rsn: RSN3.to_vec(),
            rsnxe: RSNXE3.to_vec(),
            akm: Akm::Sae,
            ..Self::new(last)
        }
    }

    /// An SAE Authentication frame.
    fn sae(&mut self, transaction: u8, status: u8, body: &[u8]) -> Vec<u8> {
        let mut frame = vec![3, 0, transaction, 0, status, 0];
        frame.extend_from_slice(body);
        self.management(11, &frame)
    }

    /// Its Commit frame, of random numbers it has not used.
    fn commit(&mut self) -> (SaeCommitted, Vec<u8>) {
        self.exchanges += 1;
        let (local, peer) = (Eui48::new(self.address), Eui48::new(AP));
        let credential = credential();
        let mut random = Random::Next(self.address[5] ^ self.exchanges << 5);
        let mut committing = SaeCommitting::new(&credential, self.method, local, peer);
        let commit = loop {
            let completion =
                oer_portable_crypto_software_curve::run(committing.operation(&credential).unwrap());
            match committing
                .completed(completion, &credential, &mut random)
                .unwrap()
            {
                Progress::Next(next) => committing = next,
                Progress::Done(commit) => break commit,
            }
        };
        let mut body = [0; 98];
        let length = commit
            .values()
            .encode(None, self.method, &mut body)
            .unwrap()
            .len();
        let status = match self.method {
            SaePwe::HashToElement => 126,
            SaePwe::HuntingAndPecking => 0,
        };
        let frame = self.sae(1, status, &body[..length]);
        (commit, frame)
    }

    /// The keys of `commit` and the access point's Commit `frame`.
    fn keys(&self, commit: SaeCommitted, frame: &[u8]) -> SaeKeys {
        let theirs = SaeCommitValues::parse(&frame[30..], self.method).unwrap();
        let claim = commit.offered(theirs).unwrap();
        let mut keying = commit.keying(claim);
        loop {
            let completion = oer_portable_crypto_software_curve::run(keying.operation().unwrap());
            match keying.completed(completion).unwrap() {
                Progress::Next(next) => keying = next,
                Progress::Done(keys) => return keys,
            }
        }
    }

    /// Prove itself by SAE: what the machine did, the access point's Confirm
    /// the last.
    fn prove(&mut self, bench: &mut Bench<'_>) -> String {
        let (commit, frame) = self.commit();
        let mut did = bench.hear(&frame);
        let keys = self.keys(commit, &bench.frame);
        bench.sae_ended();
        let confirm = self.sae(2, 0, &keys.own_confirm(1));
        did = format!("{did}, {}", bench.hear(&confirm));
        if did.ends_with("confirm 0") {
            assert_eq!(keys.verify_peer_confirm(&bench.frame[30..]), Ok(1));
            self.pmk = keys.pmk().duplicate();
            self.pmkid = *keys.pmkid().octets();
        }
        bench.sae_ended();
        did
    }

    /// A management frame of `subtype` under its pairwise key and the next
    /// packet number, as the port gives it: opened, its CCMP header before it.
    fn protected(&mut self, subtype: u8, body: &[u8]) -> Vec<u8> {
        self.packet += 1;
        let number = CcmpPacketNumber::new(self.packet).unwrap();
        let mut inner = CcmpHeader::new(number, CcmpKeyId::PAIRWISE)
            .encode()
            .to_vec();
        inner.extend_from_slice(body);
        let mut frame = self.management(subtype, &inner);
        frame[1] |= 0x40;
        frame
    }

    /// Its SA Query Request, or its Response to `identifier`.
    fn sa_query(&mut self, action: u8, identifier: u16) -> Vec<u8> {
        let [first, second] = identifier.to_le_bytes();
        self.protected(13, &[8, action, first, second])
    }

    fn individual(&self) -> IndividualAddress {
        IndividualAddress::new(Eui48::new(self.address)).unwrap()
    }

    /// Learn the ANonce and the counter of the message `bytes`.
    fn learn(&mut self, bytes: &[u8]) {
        let message = message(bytes);
        let key = message.key_frame().unwrap();
        self.anonce = Some(key.nonce());
        self.replay = key.replay_counter().get();
    }

    fn ptk(&self) -> Ptk {
        self.pmk.derive_ptk(
            self.akm,
            PtkContext {
                authenticator_address: Eui48::new(AP),
                supplicant_address: Eui48::new(self.address),
                authenticator_nonce: self.anonce.unwrap(),
                supplicant_nonce: Nonce::new(self.nonce),
            },
        )
    }

    /// A management frame of `subtype` under the next sequence number.
    fn management(&mut self, subtype: u8, body: &[u8]) -> Vec<u8> {
        self.sequence += 1;
        let mut frame = vec![subtype << 4, 0, 0, 0];
        for address in [AP, self.address, AP] {
            frame.extend_from_slice(&address);
        }
        frame.extend_from_slice(&(self.sequence << 4).to_le_bytes());
        frame.extend_from_slice(body);
        frame
    }

    fn authentication(&mut self) -> Vec<u8> {
        self.management(11, &[0, 0, 1, 0, 0, 0])
    }

    /// The elements of its association requests, `rsn` its RSN element.
    fn elements(rsn: &[u8]) -> Vec<u8> {
        let mut elements = vec![0, u8::try_from(SSID.len()).unwrap()];
        elements.extend_from_slice(SSID);
        elements.extend_from_slice(&[1, 8, 0x82, 0x84, 0x8b, 0x96, 0x0c, 0x12, 0x18, 0x24]);
        elements.extend_from_slice(&[50, 4, 0x30, 0x48, 0x60, 0x6c]);
        elements.extend_from_slice(rsn);
        elements
    }

    /// An Association Request with `elements`, its Privacy bit as they say.
    fn association_with(&mut self, elements: &[u8]) -> Vec<u8> {
        let privacy = if elements
            .windows(2)
            .any(|e| e == [0x30, 20] || e == [0x30, 26] || e == [0x30, 42])
        {
            0x10
        } else {
            0
        };
        let mut body = vec![0x21 | privacy, 0x04, 10, 0];
        body.extend_from_slice(elements);
        self.management(0, &body)
    }

    fn association(&mut self) -> Vec<u8> {
        self.association_with(&Self::elements(&[&self.rsn[..], &self.rsnxe].concat()))
    }

    fn reassociation(&mut self) -> Vec<u8> {
        let mut body = vec![0x31, 0x04, 10, 0];
        body.extend_from_slice(&AP);
        body.extend_from_slice(&Self::elements(&[&self.rsn[..], &self.rsnxe].concat()));
        self.management(2, &body)
    }

    /// A To-DS data frame of `ether_type`.
    fn data(&self, ether_type: EtherType, payload: &[u8]) -> Vec<u8> {
        let mut frame = vec![0x08, 0x01, 0, 0];
        for address in [AP, self.address, AP] {
            frame.extend_from_slice(&address);
        }
        frame.extend_from_slice(&[0x10, 0, 0xaa, 0xaa, 3, 0, 0, 0]);
        frame.extend_from_slice(&ether_type.octets());
        frame.extend_from_slice(payload);
        frame
    }

    fn eapol(&self, frame: RsnTxFrame<512>) -> Vec<u8> {
        let signed = frame
            .authenticate(&self.ptk(), &mut SoftwareAes128)
            .unwrap();
        self.data(EtherType::EAPOL, signed.as_bytes())
    }

    /// Message 2 naming `rsn` as its association's element.
    fn message2_naming(&self, rsn: &[u8]) -> Vec<u8> {
        let ies = OwnedAssociationSecurityIes::<128>::try_copy(
            &OwnedRsnIe::<64>::try_copy(rsn).unwrap(),
            &self.rsnxe,
        )
        .unwrap();
        self.eapol(
            RsnTxFrame::message2_with_security_ies(
                self.akm,
                Eui48::new(AP),
                oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(self.replay),
                Nonce::new(self.nonce),
                oer_protocols_ieee80211_core_security_rsn::frames::SecureBit::Clear,
                &ies,
            )
            .unwrap(),
        )
    }

    fn message2(&self) -> Vec<u8> {
        self.message2_naming(&self.rsn)
    }

    /// Message 4 to the message after Message 2's: the first Message 3.
    fn message4(&self) -> Vec<u8> {
        self.message4_to(self.replay + 1)
    }

    fn message4_to(&self, counter: u64) -> Vec<u8> {
        self.eapol(
            RsnTxFrame::message4(
                self.akm,
                Eui48::new(AP),
                oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(counter),
            )
            .unwrap(),
        )
    }
}

/// `frame` with its last octet changed: an EAPOL packet's MIC fails.
fn forged(mut frame: Vec<u8>) -> Vec<u8> {
    // The MIC lies at octet 81 of the EAPOL packet, which follows 32 octets.
    frame[32 + 81] ^= 1;
    frame
}
