use core::convert::Infallible;
use hmac::Mac;
use oer_protocols_ieee80211_wire::security::transition::PersonalTransition;

use super::*;
use crate::frames::RsnTxFrame;
use crate::test_engine::{Packet, Unstopped, refusing, software};
use crate::{
    frames::{RsnGtk, RsnPlainKeyData},
    keys::RsnKeyKind,
};
use oer_protocols_ieee80211_core_security_cipher::key_data::RSN_KEY_DATA_CAPACITY;
use oer_protocols_ieee80211_wire::ccmp::CcmpPacketNumber;

const LOCAL: [u8; 6] = [1; 6];
const AP: [u8; 6] = [2; 6];
/// 26 octets that are drawn, and those by which a station says that it reads the overriding elements.
const fn snonce(drawn: u8) -> Nonce {
    let d = drawn;
    Nonce::new([
        d, d, d, d, d, d, d, d, d, d, d, d, d, d, d, d, d, d, d, d, d, d, d, d, d, d, 0x50, 0x6f,
        0x9a, 0, 0, 0x29,
    ])
}
const SNONCE: Nonce = snonce(3);

/// `nonce`, as a station draws it.
fn drawn(nonce: Nonce) -> SupplicantNonce {
    struct Fills(u8);
    impl oer_portable_crypto_contracts_engine::random::RandomSource for Fills {
        fn fill(
            &mut self,
            octets: &mut [u8],
        ) -> Result<(), oer_portable_crypto_contracts_engine::random::RandomRefused> {
            octets.fill(self.0);
            Ok(())
        }
    }
    let drawn = SupplicantNonce::draw(&mut Fills(nonce.octets()[0])).unwrap();
    assert_eq!(drawn.get(), nonce);
    drawn
}
const ANONCE: oer_protocols_ieee80211_wire::eapol::Nonce =
    oer_protocols_ieee80211_wire::eapol::Nonce::new([4; 32]);
const RSN: [u8; 22] = [
    0x30, 20, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 2, 0, 0,
];

/// A handshake with the association that it is of.
struct Handshaking {
    association: RsnSupplicantAssociation,
    handshake: RsnStaHandshake,
}

impl Handshaking {
    fn new(
        association: RsnStaAssociation<'_>,
        supplicant_nonce: SupplicantNonce,
    ) -> Result<Self, RsnFrameError> {
        Ok(Self {
            association: RsnSupplicantAssociation::of(association)?,
            handshake: RsnStaHandshake::new(supplicant_nonce),
        })
    }

    fn on_eapol<E: Engines>(
        &mut self,
        key: EapolKeyFrame<'_>,
        (pmk, name): (&Pmk, &[u8]),
        engines: &mut E,
    ) -> Result<RsnStaEapol<E::Stop>, RsnStaError<E::Stop>> {
        let of = (&self.association, pmk, name);
        self.handshake.on_eapol(key, of, engines)
    }

    fn owed(&mut self) -> Option<RsnOwedMessage2<'_>> {
        self.handshake.owed(&self.association)
    }

    /// The station that `supplicant` made of it.
    fn connected(self, supplicant: RsnConnectedSupplicant) -> Connected {
        Connected {
            association: self.association,
            supplicant,
        }
    }
}

/// A connected station with the association that it is of.
struct Connected {
    association: RsnSupplicantAssociation,
    supplicant: RsnConnectedSupplicant,
}

impl core::ops::Deref for Connected {
    type Target = RsnConnectedSupplicant;
    fn deref(&self) -> &RsnConnectedSupplicant {
        &self.supplicant
    }
}

impl Connected {
    fn on_message1<E: Engines>(
        &mut self,
        key: EapolKeyFrame<'_>,
        pmk: &Pmk,
        nonce: SupplicantNonce,
        engines: &mut E,
    ) -> Result<(), RsnConnectedSupplicantError<E::Stop>> {
        let of = (&self.association, pmk);
        self.supplicant.on_message1(key, of, nonce, engines)
    }

    fn message2(&self) -> Option<RsnSigned<'_>> {
        self.supplicant.message2(&self.association)
    }

    fn on_message3<E: Engines>(
        &mut self,
        key: EapolKeyFrame<'_>,
        name: &[u8],
        engines: &mut E,
    ) -> Result<RsnConnectedMessage3, RsnConnectedSupplicantError<E::Stop>> {
        let of = (&self.association, name);
        self.supplicant.on_message3(key, of, engines)
    }

    fn on_group_message1<E: Engines>(
        &mut self,
        key: EapolKeyFrame<'_>,
        engines: &mut E,
    ) -> Result<RsnGroupKeyInstallRequest, RsnConnectedSupplicantError<E::Stop>> {
        self.supplicant
            .on_group_message1(key, &self.association, engines)
    }
}

/// Take one frame, unwrapping its key data in software.
fn process(
    handshake: &mut Handshaking,
    frame: Packet,
    pmk: &Pmk,
) -> Result<RsnStaEapol<Infallible>, RsnStaError<Infallible>> {
    handshake.on_eapol(frame.key_frame(), (pmk, b"ssid"), &mut software())
}

fn test_pmk() -> Pmk {
    crate::test_engine::password_key(b"password", b"ssid")
}

fn handshake() -> Handshaking {
    Handshaking::new(association(), drawn(SNONCE)).unwrap()
}

fn association() -> RsnStaAssociation<'static> {
    RsnStaAssociation {
        local: Eui48::new(LOCAL),
        authenticator: Eui48::new(AP),
        akm: crate::Akm::Psk,
        group_management: None,
        own_elements: &RSN,
        announced: AnnouncedParameters::Plain {
            rsn_ie: &RSN,
            rsnxe: &[],
        },
    }
}

/// The key data Message 3 carries in these tests: the access point's RSN
/// element and a GTK (key 2, bytes 0x5a).
fn message3_plain() -> RsnPlainKeyData<64> {
    let gtk = RsnGtk::new(
        oer_protocols_ieee80211_wire::ccmp::GroupKeyId::new(2).unwrap(),
        &[0x5a; 16],
    );
    RsnPlainKeyData::<64>::build([&RSN[..], &[], &[]], &gtk, None, PersonalTransition::Unsaid)
        .unwrap()
}

const REFUSED: oer_portable_crypto_modes::rfc3394::KeyUnwrapError<
    oer_portable_crypto_contracts_engine::block::EngineStopped,
> = oer_portable_crypto_modes::rfc3394::KeyUnwrapError::Engine(
    oer_portable_crypto_contracts_engine::block::EngineStopped,
);

fn owned(frame: &RsnTxFrame<512>) -> Packet {
    Packet::of(frame.as_bytes())
}

/// `message`, written and signed.
fn written(message: &crate::frames::RsnSigned<'_>) -> RsnTxFrame<512> {
    RsnTxFrame::written(Eui48::new(AP), message, &mut software()).unwrap()
}

fn context() -> PtkContext {
    PtkContext {
        authenticator_address: Eui48::new(AP),
        supplicant_address: Eui48::new(LOCAL),
        authenticator_nonce: ANONCE,
        supplicant_nonce: SNONCE,
    }
}

fn encrypted_message3(ptk: &Ptk, key_rsc: [u8; 8], plain_key_data: &[u8]) -> Packet {
    let wrapped = software_wrap(ptk.kek().as_bytes(), plain_key_data).unwrap();
    let frame = RsnTxFrame::<512>::message3(
        crate::Akm::Psk,
        Eui48::new(LOCAL),
        oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(2),
        ANONCE,
        key_rsc,
        wrapped.as_bytes(),
    )
    .unwrap()
    .authenticate(ptk, &mut software())
    .unwrap();
    owned(&frame)
}

/// The key data of the tests' Group Message 1: one GTK KDE (key 1, bytes
/// 0x6a) wrapped under `ptk`'s KEK.
fn group_key_data(ptk: &Ptk) -> KeyBytes {
    software_wrap(ptk.kek().as_bytes(), &group_kde(1, 0x6a)).unwrap()
}

/// Process one Group Message 1, unwrapping its key data in software.
fn group_message1(
    connected: &mut Connected,
    frame: Packet,
) -> Result<RsnGroupKeyInstallRequest, RsnConnectedSupplicantError<Infallible>> {
    connected.on_group_message1(frame.key_frame(), &mut software())
}

fn connected(ptk: Ptk) -> Connected {
    let message3 = RsnTxFrame::<512>::message3(
        crate::Akm::Psk,
        Eui48::new(LOCAL),
        oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(2),
        ANONCE,
        [0; 8],
        &[0x55; 24],
    )
    .unwrap()
    .authenticate(&ptk, &mut software())
    .unwrap();
    let completed_message3 = RsnCompletedMessage3::capture(message3.key_frame().unwrap());
    let (key_confirmation, key_encryption) = ptk.connected_keys();
    let association = RsnSupplicantAssociation {
        akm: crate::Akm::Psk,
        local: Eui48::new(LOCAL),
        authenticator: Eui48::new(AP),
        association_security_ies: OwnedAssociationSecurityIes::try_copy_bytes(&RSN).unwrap(),
        announced: OwnedParameters::of(association().announced).unwrap(),
        group_management: None,
    };
    let supplicant = RsnConnectedSupplicant {
        key_confirmation,
        key_encryption,
        completed_message3,
        frontier: oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(2),
        renewal: Renewal::None,
    };
    Connected {
        association,
        supplicant,
    }
}

/// Whether a changed test frame carries a MIC over its changed bytes.
#[derive(Clone, Copy)]
enum Mic {
    Resigned,
    Stale,
}

fn resign_eapol_key_variant(
    original: &Packet,
    ptk: &Ptk,
    mic: Mic,
    mutate: impl FnOnce(&mut [u8]),
) -> Packet {
    let mut bytes = [0; 512];
    let len = original.as_bytes().len();
    bytes[..len].copy_from_slice(original.as_bytes());
    mutate(&mut bytes[..len]);
    if let Mic::Resigned = mic {
        bytes[81..97].fill(0);
        let mut mac = hmac::Hmac::<sha1::Sha1>::new_from_slice(ptk.kck().as_bytes()).unwrap();
        mac.update(&bytes[..len]);
        let digest = mac.finalize().into_bytes();
        bytes[81..97].copy_from_slice(&digest[..16]);
    }
    Packet::of(&bytes[..len])
}

fn completed_connected() -> (Connected, Packet, Ptk) {
    let (mut handshake, message3, pmk, expected_ptk) = awaiting_encrypted_message3();
    let duplicate = message3.clone();
    let RsnStaEapol::Connected(connected) = process(&mut handshake, message3, &pmk).unwrap() else {
        panic!("Message 3 must produce one key transaction")
    };
    let connected = handshake.connected(connected.supplicant);
    (connected, duplicate, expected_ptk)
}

fn group_kde(key_id: u8, key: u8) -> [u8; 24] {
    let mut kde = [0; 24];
    kde[..8].copy_from_slice(&[0xdd, 22, 0, 0x0f, 0xac, 1, key_id, 0]);
    kde[8..].fill(key);
    kde
}

#[test]
fn resolves_m1_through_typed_install_and_authenticated_m4() {
    let pmk = test_pmk();
    let expected_ptk = pmk
        .derive_ptk(crate::Akm::Psk, context(), &mut software())
        .done();
    let mut handshake = handshake();

    let message1 = RsnTxFrame::<512>::message1(
        crate::Akm::Psk,
        Eui48::new(LOCAL),
        oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(1),
        ANONCE,
    )
    .unwrap();
    assert!(handshake.owed().is_none());
    let RsnStaEapol::Answer = process(&mut handshake, owned(&message1), &pmk).unwrap() else {
        panic!("Message 1 must produce Message 2")
    };
    let message2 = written(&handshake.owed().unwrap().message());
    let key = message2.key_frame().unwrap();
    assert_eq!(key.replay_counter().get(), 1);
    assert_eq!(key.key_data(), &RSN);
    assert!(key.check_mic(&expected_ptk, &mut software()).is_ok());

    let plain = message3_plain();
    let rsc = [7, 6, 5, 4, 3, 2, 0, 0];
    let message3 = encrypted_message3(&expected_ptk, rsc, plain.as_bytes());
    let RsnStaEapol::Connected(connected) = process(&mut handshake, message3, &pmk).unwrap() else {
        panic!("Message 3 must produce one key transaction")
    };
    assert_eq!(connected.keys.group.replay_counter().get(), 2);
    assert_eq!(connected.keys.pairwise.peer(), Eui48::new(AP));
    assert_eq!(
        connected.keys.pairwise.key().as_bytes(),
        expected_ptk.temporal_key().as_bytes()
    );
    assert_eq!(
        connected.keys.group.group().kind(),
        RsnKeyKind::Group(oer_protocols_ieee80211_wire::ccmp::GroupKeyId::new(2).unwrap())
    );
    assert_eq!(
        connected.keys.group.group().received(),
        CcmpPacketNumber::from_receive_sequence(rsc)
    );
    assert_eq!(connected.keys.group.group().key().as_bytes(), &[0x5a; 16]);

    let message4 = written(&connected.supplicant.answer(connected.keys.group.response()));
    assert_eq!(
        message4.key_frame().unwrap().message(),
        crate::EapolKeyMessage::PairwiseMessage4
    );
    assert_eq!(message4.key_frame().unwrap().replay_counter().get(), 2);
    assert!(
        message4
            .key_frame()
            .unwrap()
            .check_mic(&expected_ptk, &mut software())
            .is_ok()
    );
    assert_eq!(connected.supplicant.replay_counter().get(), 2);
}

#[test]
fn invalid_message3_mic_is_refused_and_valid_retry_can_install() {
    let (mut handshake, message3, pmk, expected_ptk) = awaiting_encrypted_message3();
    let mut bytes = [0; 512];
    let len = message3.as_bytes().len();
    bytes[..len].copy_from_slice(message3.as_bytes());
    bytes[81] ^= 1;
    let changed = Packet::of(&bytes[..len]);
    assert!(matches!(
        process(&mut handshake, changed, &pmk),
        Err(RsnStaError::Rejected(RsnStateError::InvalidMic))
    ));
    // The forged frame stored nothing: the real one installs.
    let valid_retry = encrypted_message3(&expected_ptk, [0; 8], message3_plain().as_bytes());
    let RsnStaEapol::Connected(connected) = process(&mut handshake, valid_retry, &pmk).unwrap()
    else {
        panic!("valid M3 retry must retain the original join")
    };
    assert_eq!(connected.keys.group.replay_counter().get(), 2);
}

/// A Message 3 that was taken is dropped as it comes again, whatever it holds and before its MIC
/// is computed: a recorded one draws no answer. The authenticator that did not hear Message 4
/// counts on, and is answered.
#[test]
fn a_message3_under_a_counter_that_was_used_is_dropped() {
    let (mut connected, duplicate, ptk) = completed_connected();
    let bad_mic = resign_eapol_key_variant(&duplicate, &ptk, Mic::Stale, |bytes| {
        bytes[81] ^= 1;
    });
    let changed = resign_eapol_key_variant(&duplicate, &ptk, Mic::Resigned, |bytes| {
        bytes[65] ^= 1;
    });
    let older = resign_eapol_key_variant(&duplicate, &ptk, Mic::Resigned, |bytes| {
        bytes[9..17].copy_from_slice(&1_u64.to_be_bytes());
    });
    for used in [duplicate.clone(), bad_mic, changed, older] {
        // The engine that refuses shows that no MIC is computed.
        let refused = connected.on_message3(used.key_frame(), b"ssid", &mut refusing(usize::MAX));
        assert!(matches!(
            refused,
            Err(RsnConnectedSupplicantError::StaleReplayCounter)
        ));
    }
    let counted = resign_eapol_key_variant(&duplicate, &ptk, Mic::Resigned, |bytes| {
        bytes[9..17].copy_from_slice(&3_u64.to_be_bytes());
    });
    let Ok(RsnConnectedMessage3::Again(request)) =
        connected.on_message3(counted.key_frame(), b"ssid", &mut software())
    else {
        panic!("the authenticator says it again")
    };
    let message4 = written(&connected.answer(request.response()));
    let key = message4.key_frame().unwrap();
    assert_eq!(key.message(), crate::EapolKeyMessage::PairwiseMessage4);
    assert_eq!(key.replay_counter().get(), 3);
    assert!(key.check_mic(&ptk, &mut software()).is_ok());
}

#[test]
fn connected_duplicate_message3_rejects_changed_protocol_fields() {
    let (mut connected, duplicate, ptk) = completed_connected();

    let wrong_protocol = resign_eapol_key_variant(&duplicate, &ptk, Mic::Resigned, |bytes| {
        bytes[0] ^= 1;
    });
    assert!(matches!(
        connected.on_message3(wrong_protocol.key_frame(), b"ssid", &mut software()),
        Err(RsnConnectedSupplicantError::ProtocolVersionMismatch)
    ));

    let wrong_descriptor = resign_eapol_key_variant(&duplicate, &ptk, Mic::Resigned, |bytes| {
        let key_info = u16::from_be_bytes([bytes[5], bytes[6]]);
        bytes[5..7].copy_from_slice(&((key_info & !0x0007) | 1).to_be_bytes());
    });
    assert!(matches!(
        connected.on_message3(wrong_descriptor.key_frame(), b"ssid", &mut software()),
        Err(RsnConnectedSupplicantError::UnsupportedDescriptorVersion)
    ));

    let wrong_flags = resign_eapol_key_variant(&duplicate, &ptk, Mic::Resigned, |bytes| {
        let key_info = u16::from_be_bytes([bytes[5], bytes[6]]) ^ (1 << 9);
        bytes[5..7].copy_from_slice(&key_info.to_be_bytes());
    });
    assert!(matches!(
        connected.on_message3(wrong_flags.key_frame(), b"ssid", &mut software()),
        Err(RsnConnectedSupplicantError::UnsupportedMessage)
    ));

    let wrong_replay = resign_eapol_key_variant(&duplicate, &ptk, Mic::Resigned, |bytes| {
        bytes[9..17].copy_from_slice(&1_u64.to_be_bytes());
    });
    assert!(matches!(
        connected.on_message3(wrong_replay.key_frame(), b"ssid", &mut software()),
        Err(RsnConnectedSupplicantError::StaleReplayCounter)
    ));

    let wrong_anonce = resign_eapol_key_variant(&duplicate, &ptk, Mic::Resigned, |bytes| {
        bytes[17] ^= 1;
    });
    assert!(matches!(
        connected.on_message3(wrong_anonce.key_frame(), b"ssid", &mut software()),
        Err(RsnConnectedSupplicantError::AuthenticatorNonceMismatch)
    ));
}

#[test]
fn an_older_request_answered_late_does_not_move_the_frontier_back() {
    let pmk = { crate::test_engine::password_key(b"password", b"ssid") };
    let ptk = pmk
        .derive_ptk(crate::Akm::Psk, context(), &mut software())
        .done();
    let mut connected = connected(
        pmk.derive_ptk(crate::Akm::Psk, context(), &mut software())
            .done(),
    );
    let frame = |counter| {
        RsnTxFrame::<512>::group_message1(
            crate::Akm::Psk,
            Eui48::new(LOCAL),
            oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(counter),
            [9; 8],
            group_key_data(&ptk).as_bytes(),
        )
        .unwrap()
        .authenticate(&ptk, &mut software())
        .unwrap()
    };
    let older = group_message1(&mut connected, owned(&frame(3))).unwrap();
    let newer = group_message1(&mut connected, owned(&frame(4))).unwrap();
    for (request, counter) in [(newer, 4), (older, 3)] {
        let response = written(&connected.answer(request.response()));
        assert_eq!(
            response.key_frame().unwrap().replay_counter().get(),
            counter
        );
    }
    assert_eq!(connected.replay_counter().get(), 4);
    assert!(matches!(
        group_message1(&mut connected, owned(&frame(3))),
        Err(RsnConnectedSupplicantError::StaleReplayCounter)
    ));
}

#[test]
fn a_group_message1_installs_once_and_a_copy_of_it_draws_no_answer() {
    let pmk = { crate::test_engine::password_key(b"password", b"ssid") };
    let ptk = pmk
        .derive_ptk(crate::Akm::Psk, context(), &mut software())
        .done();
    let frame = RsnTxFrame::<512>::group_message1(
        crate::Akm::Psk,
        Eui48::new(LOCAL),
        oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(3),
        [9; 8],
        group_key_data(&ptk).as_bytes(),
    )
    .unwrap()
    .authenticate(&ptk, &mut software())
    .unwrap();
    let mut connected = connected(
        pmk.derive_ptk(crate::Akm::Psk, context(), &mut software())
            .done(),
    );
    let request = group_message1(&mut connected, owned(&frame)).unwrap();
    assert_eq!(request.replay_counter().get(), 3);
    assert_eq!(
        request.group().kind(),
        RsnKeyKind::Group(oer_protocols_ieee80211_wire::ccmp::GroupKeyId::new(1).unwrap())
    );
    assert_eq!(request.group().key().as_bytes(), &[0x6a; 16]);
    let response = written(&connected.answer(request.response()));
    assert_eq!(
        response.key_frame().unwrap().message(),
        crate::EapolKeyMessage::GroupMessage2
    );
    assert!(
        response
            .key_frame()
            .unwrap()
            .check_mic(&ptk, &mut software())
            .is_ok()
    );
    assert_eq!(connected.replay_counter().get(), 3);

    // A copy of it, forged or not, installs nothing and draws no answer.
    let forged = resign_eapol_key_variant(&owned(&frame), &ptk, Mic::Stale, |bytes| {
        bytes[81] ^= 1;
    });
    for used in [owned(&frame), forged] {
        assert!(matches!(
            group_message1(&mut connected, used),
            Err(RsnConnectedSupplicantError::StaleReplayCounter)
        ));
    }
}

#[test]
fn connected_group_rekey_rejects_bad_mic_and_stale_replay() {
    let pmk = { crate::test_engine::password_key(b"password", b"ssid") };
    let ptk = pmk
        .derive_ptk(crate::Akm::Psk, context(), &mut software())
        .done();
    let valid = RsnTxFrame::<512>::group_message1(
        crate::Akm::Psk,
        Eui48::new(LOCAL),
        oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(3),
        [0; 8],
        group_key_data(&ptk).as_bytes(),
    )
    .unwrap()
    .authenticate(&ptk, &mut software())
    .unwrap();
    let mut bytes = [0; 512];
    bytes[..valid.as_bytes().len()].copy_from_slice(valid.as_bytes());
    bytes[81] ^= 1;
    let invalid = Packet::of(&bytes[..valid.as_bytes().len()]);
    let mut connected = connected(
        pmk.derive_ptk(crate::Akm::Psk, context(), &mut software())
            .done(),
    );
    assert!(matches!(
        group_message1(&mut connected, invalid),
        Err(RsnConnectedSupplicantError::InvalidMic)
    ));

    let stale = RsnTxFrame::<512>::group_message1(
        crate::Akm::Psk,
        Eui48::new(LOCAL),
        oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(1),
        [0; 8],
        group_key_data(&ptk).as_bytes(),
    )
    .unwrap()
    .authenticate(&ptk, &mut software())
    .unwrap();
    assert!(matches!(
        group_message1(&mut connected, owned(&stale)),
        Err(RsnConnectedSupplicantError::StaleReplayCounter)
    ));
}

#[test]
fn response_deadlines_expire_exactly_at_their_total_wait() {
    use oer_portable_time_values::{Duration, Instant};

    let started = Instant::from_micros(500);
    for (wait, timeout) in [
        (RsnStaResponseWait::Message1, Duration::from_secs(3)),
        (RsnStaResponseWait::Message3, Duration::from_secs(6)),
    ] {
        let deadline = RsnStaResponseDeadline::start(wait, timeout, started);
        let expiry = started.checked_add(timeout).unwrap();
        assert_eq!(deadline.deadline(), expiry);
        assert_eq!(
            deadline.poll(expiry.checked_sub(Duration::from_micros(1)).unwrap()),
            RsnStaDeadlineEvent::Pending
        );
        assert_eq!(
            deadline.poll(expiry),
            RsnStaDeadlineEvent::Expired {
                wait,
                elapsed: timeout,
            }
        );
    }
}

/// A handshake past Message 1 and the encrypted Message 3 it now awaits.
fn awaiting_encrypted_message3() -> (Handshaking, Packet, Pmk, Ptk) {
    let pmk = test_pmk();
    let ptk = pmk
        .derive_ptk(crate::Akm::Psk, context(), &mut software())
        .done();
    let mut handshake = handshake();
    let message1 = RsnTxFrame::<512>::message1(
        crate::Akm::Psk,
        Eui48::new(LOCAL),
        oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(1),
        ANONCE,
    )
    .unwrap();
    assert!(matches!(
        process(&mut handshake, owned(&message1), &pmk).unwrap(),
        RsnStaEapol::Answer
    ));
    let message3 = encrypted_message3(&ptk, [0; 8], message3_plain().as_bytes());
    (handshake, message3, pmk, ptk)
}

/// **A pairwise key is installed once.** The handshake that a Message 3 ended keeps no key and takes no message: the
/// recorded one gives nothing, as it was and under other counters, nor does it behind a Message 1 that anybody
/// can send, though the handshake's SNonce would verify it.
#[test]
fn a_recorded_message3_installs_nothing_behind_the_first() {
    let (mut handshake, message3, pmk, ptk) = awaiting_encrypted_message3();
    let Ok(RsnStaEapol::Connected(connected)) = process(&mut handshake, message3.clone(), &pmk)
    else {
        panic!("the first one connects")
    };
    let key = connected.keys.pairwise.key().as_bytes();
    assert_eq!(key, ptk.temporal_key().as_bytes());
    assert_eq!(connected.keys.group.replay_counter().get(), 2);
    assert_eq!(connected.keys.group.group().key().as_bytes(), &[0x5a; 16]);
    let refused = |handshake: &mut Handshaking, packet: Packet| {
        // The engine that refuses shows that no MIC is computed.
        let refused = handshake.on_eapol(
            packet.key_frame(),
            (&pmk, b"ssid"),
            &mut refusing(usize::MAX),
        );
        assert!(matches!(
            refused,
            Err(RsnStaError::Rejected(RsnStateError::UnexpectedMessage))
        ));
        assert!(handshake.owed().is_none());
    };
    let at = |counter: u64| {
        resign_eapol_key_variant(&message3, &ptk, Mic::Resigned, |bytes| {
            bytes[9..17].copy_from_slice(&counter.to_be_bytes());
        })
    };
    let other = Nonce::new([9; 32]);
    for packet in [
        message3.clone(),
        at(1),
        at(3),
        unsigned_message1(1, ANONCE),
        message3.clone(),
        unsigned_message1(5, other),
        message3.clone(),
    ] {
        refused(&mut handshake, packet);
    }
}

/// A Message 2 is owed until it is said, and the last Message 1 is the one that it answers.
#[test]
fn a_message2_is_owed_until_it_is_said() {
    let pmk = test_pmk();
    let mut handshake = handshake();
    let hears = |handshake: &mut Handshaking, counter| {
        let answer = process(handshake, unsigned_message1(counter, ANONCE), &pmk);
        assert!(matches!(answer, Ok(RsnStaEapol::Answer)));
    };
    let counter = |handshake: &mut Handshaking| {
        let owed = handshake.owed().unwrap();
        let message2 = written(&owed.message());
        message2.key_frame().unwrap().replay_counter().get()
    };
    hears(&mut handshake, 1);
    hears(&mut handshake, 2);
    assert_eq!([(); 2].map(|()| counter(&mut handshake)), [2, 2]);
    handshake.owed().unwrap().said();
    assert!(handshake.owed().is_none());
    hears(&mut handshake, 2);
    assert_eq!(counter(&mut handshake), 2);
}

#[test]
fn failed_message3_key_data_unwrap_ends_the_handshake_with_the_engine_error() {
    let (mut handshake, message3, pmk, _) = awaiting_encrypted_message3();
    // Under PSK the MIC is HMAC-SHA1 and takes no engine: only the unwrap
    // meets the refusal.
    assert!(matches!(
        handshake.on_eapol(
            message3.key_frame(),
            (&pmk, b"ssid"),
            &mut refusing(usize::MAX)
        ),
        Ok(RsnStaEapol::End(RsnStaEnd::KeyUnwrap(REFUSED)))
    ));
}

#[test]
fn message3_key_data_beyond_the_bound_ends_the_handshake() {
    let (mut handshake, _, pmk, ptk) = awaiting_encrypted_message3();
    let long = [0x11; RSN_KEY_DATA_CAPACITY + 8];
    let message3 = RsnTxFrame::<1024>::message3(
        crate::Akm::Psk,
        Eui48::new(LOCAL),
        oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(2),
        ANONCE,
        [0; 8],
        &long,
    )
    .unwrap()
    .authenticate(&ptk, &mut software())
    .unwrap();
    let message3 = Packet::of(message3.as_bytes());
    assert!(matches!(
        handshake.on_eapol(message3.key_frame(), (&pmk, b"ssid"), &mut software()),
        Ok(RsnStaEapol::End(RsnStaEnd::KeyDataTooLong))
    ));
}

#[test]
fn message3_key_data_that_does_not_parse_ends_the_handshake() {
    let (mut handshake, _, pmk, ptk) = awaiting_encrypted_message3();
    let message3 = encrypted_message3(&ptk, [0; 8], &[0; 24]);
    assert!(matches!(
        process(&mut handshake, message3, &pmk),
        Ok(RsnStaEapol::End(RsnStaEnd::KeyData(_)))
    ));
}

/// The RSNXE of an access point that has the name in Message 3, and of a station that asks for it.
const NAMED: [u8; 5] = [244, 3, 0x02, 0, 0x20];

/// A Message 3's key data: the RSN element, `rsnxe`, a group key and `behind` it.
fn plain_with(rsnxe: &[u8], behind: &[&[u8]]) -> std::vec::Vec<u8> {
    let kde = group_kde(2, 0x5a);
    let mut plain = [&RSN[..], rsnxe, &kde, &behind.concat()].concat();
    // Padded as the key wrap asks (12.7.2).
    if plain.len() % 8 != 0 {
        plain.push(0xdd);
        plain.resize(plain.len().next_multiple_of(8), 0);
    }
    plain
}

/// Where both sides said that Message 3 has the network's name, it has the one that was asked for, once: else no key
/// is taken (IEEE Std 802.11-2024, 12.7.6.6). Where they did not, a name there is passed over.
#[test]
fn a_message3_names_the_network_that_was_asked_for() {
    const OURS: &[u8] = b"\0\x04ssid";
    let named = [&RSN[..], &NAMED].concat();
    let ends = |own: &[u8], announced: &[u8], said: &[u8], behind: &[&[u8]]| {
        let pmk = test_pmk();
        let ptk = pmk
            .derive_ptk(crate::Akm::Psk, context(), &mut software())
            .done();
        let association = RsnStaAssociation {
            own_elements: own,
            announced: AnnouncedParameters::Plain {
                rsn_ie: &RSN,
                rsnxe: announced,
            },
            ..association()
        };
        let mut handshake = Handshaking::new(association, drawn(SNONCE)).unwrap();
        assert!(matches!(
            process(&mut handshake, unsigned_message1(1, ANONCE), &pmk),
            Ok(RsnStaEapol::Answer)
        ));
        let message3 = encrypted_message3(&ptk, [0; 8], &plain_with(said, behind));
        match process(&mut handshake, message3, &pmk) {
            Ok(RsnStaEapol::Connected(_)) => None,
            Ok(RsnStaEapol::End(RsnStaEnd::KeyData(why))) => Some(why),
            _ => panic!("a Message 3 connects, or ends the handshake"),
        }
    };
    let agreed = |behind: &[&[u8]]| ends(&named, &NAMED, &NAMED, behind);
    assert_eq!(agreed(&[OURS]), None);
    assert_eq!(agreed(&[]), Some(RsnFrameError::MissingName));
    assert_eq!(agreed(&[OURS, OURS]), Some(RsnFrameError::DuplicateName));
    for other in [&b"\0\x04SSID"[..], b"\0\x03ssi", b"\0\x05ssidx", b"\0\0"] {
        assert_eq!(
            agreed(&[other]),
            Some(RsnFrameError::NameMismatch),
            "{other:?}"
        );
    }
    // An access point without it: what a Message 3 says all the same is passed over.
    assert_eq!(ends(&RSN, &[], &[], &[b"\0\x04SSID"]), None);
    // Somebody took the bit out of the beacon, so the station asked for no name.
    assert_eq!(
        ends(&RSN, &[], &NAMED, &[b"\0\x04SSID"]),
        Some(RsnFrameError::UnexpectedRsnxe)
    );
    assert_eq!(
        ends(&RSN, &[244, 1, 0], &NAMED, &[b"\0\x04SSID"]),
        Some(RsnFrameError::RsnxeMismatch)
    );
}

/// A Group Message 1 whose MIC verifies and whose key data is no key gives nothing to install and nothing to answer,
/// and its counter is used by it (IEEE Std 802.11-2024, 12.7.2, field d)): the same one, whole, is refused behind
/// it, and the next one is taken.
#[test]
fn key_data_that_is_none_uses_its_counter() {
    let pmk = test_pmk();
    let ptk = pmk
        .derive_ptk(crate::Akm::Psk, context(), &mut software())
        .done();
    let frame = |counter, key_data: &[u8]| {
        let frame = RsnTxFrame::<1024>::group_message1(
            crate::Akm::Psk,
            Eui48::new(LOCAL),
            ReplayCounter::new(counter),
            [9; 8],
            key_data,
        );
        let frame = frame.unwrap().authenticate(&ptk, &mut software());
        Packet::of(frame.unwrap().as_bytes())
    };
    let whole = group_key_data(&ptk);
    let unparsed = software_wrap(ptk.kek().as_bytes(), &[0; 24]).unwrap();
    type Refused = fn(&RsnConnectedSupplicantError<Infallible>) -> bool;
    let cases: [(&[u8], Refused); 4] = [
        (&[0x55; 24], |why| {
            matches!(why, RsnConnectedSupplicantError::KeyUnwrap(_))
        }),
        (unparsed.as_bytes(), |why| {
            matches!(why, RsnConnectedSupplicantError::Frame(_))
        }),
        (&[0x11; RSN_KEY_DATA_CAPACITY + 8], |why| {
            matches!(why, RsnConnectedSupplicantError::KeyDataTooLong)
        }),
        (&[], |why| {
            matches!(why, RsnConnectedSupplicantError::MissingEncryptedKeyData)
        }),
    ];
    for (key_data, is) in cases {
        let mut connected = connected(
            pmk.derive_ptk(crate::Akm::Psk, context(), &mut software())
                .done(),
        );
        let why = group_message1(&mut connected, frame(3, key_data)).err();
        assert!(why.as_ref().is_some_and(is), "{why:?}");
        assert_eq!(connected.replay_counter().get(), 3);
        assert_eq!(
            group_message1(&mut connected, frame(3, whole.as_bytes())).err(),
            Some(RsnConnectedSupplicantError::StaleReplayCounter)
        );
        let next = group_message1(&mut connected, frame(4, whole.as_bytes())).unwrap();
        assert_eq!(next.group().key().as_bytes(), &[0x6a; 16]);
        assert_eq!(connected.replay_counter().get(), 4);
    }
    // An engine that refuses the unwrap is no other case: under PSK the MIC takes no engine.
    let mut connected = connected(
        pmk.derive_ptk(crate::Akm::Psk, context(), &mut software())
            .done(),
    );
    let refused = connected.on_group_message1(
        frame(3, whole.as_bytes()).key_frame(),
        &mut refusing(usize::MAX),
    );
    assert!(matches!(
        refused,
        Err(RsnConnectedSupplicantError::KeyUnwrap(REFUSED))
    ));
    assert_eq!(connected.replay_counter().get(), 3);
}

/// A message whose MIC does not verify moves nothing, whatever its counter is.
#[test]
fn a_forged_key_message_moves_no_counter() {
    let (mut connected, message3, ptk) = completed_connected();
    let forged = resign_eapol_key_variant(&message3, &ptk, Mic::Stale, |bytes| {
        bytes[9..17].copy_from_slice(&u64::MAX.to_be_bytes());
    });
    assert!(matches!(
        connected.on_message3(forged.key_frame(), b"ssid", &mut software()),
        Err(RsnConnectedSupplicantError::InvalidMic)
    ));
    assert_eq!(connected.replay_counter().get(), 2);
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
    kek: &[u8; 16],
    plaintext: &[u8],
) -> Result<KeyBytes, oer_portable_crypto_modes::rfc3394::KeyWrapError<Infallible>> {
    let mut buffer = oer_protocols_ieee80211_core_security_cipher::key_data::RsnKeyData::new();
    let buffer = buffer.plaintext(plaintext).unwrap();
    oer_portable_crypto_modes::rfc3394::wrap(
        &mut software().aes,
        &oer_portable_crypto_contracts_engine::Aes128Key::copy_from(kek),
        buffer,
    )?;
    Ok(KeyBytes(buffer.to_vec()))
}

/// A Message 1 of `nonce` under `counter`, which anybody can send.
fn unsigned_message1(counter: u64, nonce: oer_protocols_ieee80211_wire::eapol::Nonce) -> Packet {
    owned(
        &RsnTxFrame::<512>::message1(
            crate::Akm::Psk,
            Eui48::new(LOCAL),
            oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(counter),
            nonce,
        )
        .unwrap(),
    )
}

/// A stranger's Message 1, before or after the access point's, under the highest counter and with
/// an ANonce of its own, keeps out neither the access point's Message 1 nor its Message 3.
#[test]
fn a_forged_message1_keeps_nothing_out() {
    let pmk = test_pmk();
    let ptk = pmk
        .derive_ptk(crate::Akm::Psk, context(), &mut software())
        .done();
    let stranger = oer_protocols_ieee80211_wire::eapol::Nonce::new([0x44; 32]);
    let forged = [(u64::MAX, stranger), (u64::MAX, ANONCE), (0, stranger)];
    for forged in forged {
        for order in [
            [Some(forged), None],
            [None, Some(forged)],
            [Some(forged); 2],
        ] {
            let mut handshake = handshake();
            let [before, after] = order;
            for (counter, nonce) in [before, Some((1, ANONCE)), after].into_iter().flatten() {
                assert!(matches!(
                    process(&mut handshake, unsigned_message1(counter, nonce), &pmk),
                    Ok(RsnStaEapol::Answer)
                ));
                let answered = written(&handshake.owed().unwrap().message());
                let counter = oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(counter);
                assert_eq!(answered.key_frame().unwrap().replay_counter(), counter);
            }
            let message3 = encrypted_message3(&ptk, [0; 8], message3_plain().as_bytes());
            let Ok(RsnStaEapol::Connected(connected)) = process(&mut handshake, message3, &pmk)
            else {
                panic!("the access point's Message 3 installs: {order:?}")
            };
            assert_eq!(
                connected.keys.pairwise.key().as_bytes(),
                ptk.temporal_key().as_bytes()
            );
            let message4 = written(&connected.supplicant.answer(connected.keys.group.response()));
            let message4 = message4.key_frame().unwrap();
            assert!(message4.check_mic(&ptk, &mut software()).is_ok());
            assert_eq!(connected.supplicant.replay_counter().get(), 2);
        }
    }
}

/// A repeat of the last Message 1 answers Message 2 again; another one
/// restarts with its ANonce and PTK, whatever its counter.
#[test]
fn a_repeated_message1_rebuilds_message2_and_another_one_restarts() {
    let pmk = test_pmk();
    let mut handshake = handshake();
    let message1 = |counter, nonce| {
        owned(
            &RsnTxFrame::<512>::message1(
                crate::Akm::Psk,
                Eui48::new(LOCAL),
                oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(counter),
                nonce,
            )
            .unwrap(),
        )
    };
    let answer = |handshake: &mut Handshaking, message1| {
        let RsnStaEapol::Answer = process(handshake, message1, &pmk).unwrap() else {
            panic!("a Message 1 is answered")
        };
        written(&handshake.owed().unwrap().message())
    };
    let first = answer(&mut handshake, message1(5, ANONCE));
    let again = answer(&mut handshake, message1(5, ANONCE));
    assert_eq!(again.as_bytes(), first.as_bytes());
    let lower = answer(&mut handshake, message1(4, ANONCE));
    assert_eq!(lower.key_frame().unwrap().replay_counter().get(), 4);
    let newer_nonce = oer_protocols_ieee80211_wire::eapol::Nonce::new([0x44; 32]);
    let restart = answer(&mut handshake, message1(6, newer_nonce));
    let newer_ptk = pmk
        .derive_ptk(
            crate::Akm::Psk,
            PtkContext {
                authenticator_nonce: newer_nonce,
                ..context()
            },
            &mut software(),
        )
        .done();
    assert!(
        restart
            .key_frame()
            .unwrap()
            .check_mic(&newer_ptk, &mut software())
            .is_ok()
    );
    // A Message 3 without the MIC of its own ANonce's key changes nothing.
    let forged = encrypted_message3(&newer_ptk, [0; 8], message3_plain().as_bytes());
    assert!(matches!(
        process(&mut handshake, forged, &pmk),
        Err(RsnStaError::Rejected(RsnStateError::InvalidMic))
    ));
    assert_eq!(
        written(&handshake.owed().unwrap().message()).as_bytes(),
        restart.as_bytes()
    );
}

/// Message 3 before any Message 1 is refused and changes nothing. Behind one it is taken by its
/// MIC, whatever the Message 1's counter was, and without a nonce it is none.
#[test]
fn message3_comes_behind_a_message1_and_is_taken_by_its_mic() {
    let pmk = test_pmk();
    let ptk = pmk
        .derive_ptk(crate::Akm::Psk, context(), &mut software())
        .done();
    let mut fresh = handshake();
    assert!(matches!(
        process(
            &mut fresh,
            encrypted_message3(&ptk, [0; 8], message3_plain().as_bytes()),
            &pmk
        ),
        Err(RsnStaError::Rejected(RsnStateError::UnexpectedMessage))
    ));
    let (mut handshake, message3, pmk, ptk) = awaiting_encrypted_message3();
    let at_message1 = resign_eapol_key_variant(&message3, &ptk, Mic::Resigned, |bytes| {
        bytes[9..17].copy_from_slice(&1_u64.to_be_bytes());
    });
    let without_nonce = resign_eapol_key_variant(&message3, &ptk, Mic::Resigned, |bytes| {
        bytes[17..49].fill(0);
    });
    assert!(matches!(
        process(&mut handshake, without_nonce, &pmk),
        Err(RsnStaError::Rejected(RsnStateError::ZeroNonce))
    ));
    assert!(matches!(
        process(&mut handshake, at_message1, &pmk),
        Ok(RsnStaEapol::Connected(_))
    ));
}

/// An engine that refuses Message 4's MIC ends the handshake with that
/// cause. PSK-SHA256 computes its MICs with AES-CMAC on the engine.
#[test]
fn a_refused_message4_mic_ends_the_handshake() {
    let mut rsn = RSN;
    rsn[19] = 6; // PSK-SHA256
    let pmk = test_pmk();
    let ptk = pmk
        .derive_ptk(crate::Akm::PskSha256, context(), &mut software())
        .done();
    let association = RsnStaAssociation {
        akm: crate::Akm::PskSha256,
        own_elements: &rsn,
        announced: AnnouncedParameters::Plain {
            rsn_ie: &rsn,
            rsnxe: &[],
        },
        ..association()
    };
    let mut handshake = Handshaking::new(association, drawn(SNONCE)).unwrap();
    let message1 = RsnTxFrame::<512>::message1(
        crate::Akm::PskSha256,
        Eui48::new(LOCAL),
        oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(1),
        ANONCE,
    )
    .unwrap();
    assert!(matches!(
        process(&mut handshake, owned(&message1), &pmk),
        Ok(RsnStaEapol::Answer)
    ));
    let gtk = RsnGtk::new(
        oer_protocols_ieee80211_wire::ccmp::GroupKeyId::new(2).unwrap(),
        &[0x5a; 16],
    );
    let plain =
        RsnPlainKeyData::<64>::build([&rsn[..], &[], &[]], &gtk, None, PersonalTransition::Unsaid)
            .unwrap();
    let wrapped = software_wrap(ptk.kek().as_bytes(), plain.as_bytes()).unwrap();
    let message3 = RsnTxFrame::<512>::message3(
        crate::Akm::PskSha256,
        Eui48::new(LOCAL),
        oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(2),
        ANONCE,
        [0; 8],
        wrapped.as_bytes(),
    )
    .unwrap()
    .authenticate(&ptk, &mut software())
    .unwrap();
    let RsnStaEapol::Connected(connected) =
        process(&mut handshake, owned(&message3), &pmk).unwrap()
    else {
        panic!("Message 3 installs")
    };
    let message4 = connected.supplicant.answer(connected.keys.group.response());
    assert_eq!(
        message4.write(&mut [0; 512], &mut refusing(usize::MAX)),
        Err(crate::frames::RsnUnwritten::Engine(
            oer_portable_crypto_contracts_engine::block::EngineStopped
        ))
    );
}

/// After a Group Message 1 is installed, a newer one is a new rekey, not a
/// repeat of the installed one.
#[test]
fn a_newer_group_message1_after_an_installed_one_installs() {
    let pmk = test_pmk();
    let ptk = pmk
        .derive_ptk(crate::Akm::Psk, context(), &mut software())
        .done();
    let frame = |counter, key| {
        RsnTxFrame::<512>::group_message1(
            crate::Akm::Psk,
            Eui48::new(LOCAL),
            oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(counter),
            [9; 8],
            software_wrap(ptk.kek().as_bytes(), &group_kde(1, key))
                .unwrap()
                .as_bytes(),
        )
        .unwrap()
        .authenticate(&ptk, &mut software())
        .unwrap()
    };
    let mut connected = connected(
        pmk.derive_ptk(crate::Akm::Psk, context(), &mut software())
            .done(),
    );
    let first = group_message1(&mut connected, owned(&frame(3, 0x6a))).unwrap();
    drop(first);
    let second = group_message1(&mut connected, owned(&frame(4, 0x6b))).unwrap();
    assert_eq!(second.replay_counter().get(), 4);
    assert_eq!(second.group().key().as_bytes(), &[0x6b; 16]);
    assert_eq!(connected.replay_counter().get(), 4);
}

/// A Message 1 under the accepted counter with another ANonce restarts:
/// only the same counter and ANonce together are a repeat.
#[test]
fn a_message1_with_another_anonce_under_the_same_counter_restarts() {
    let pmk = test_pmk();
    let mut handshake = handshake();
    let message1 = |nonce| {
        owned(
            &RsnTxFrame::<512>::message1(
                crate::Akm::Psk,
                Eui48::new(LOCAL),
                oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(5),
                nonce,
            )
            .unwrap(),
        )
    };
    assert!(matches!(
        process(&mut handshake, message1(ANONCE), &pmk),
        Ok(RsnStaEapol::Answer)
    ));
    let newer_nonce = oer_protocols_ieee80211_wire::eapol::Nonce::new([0x44; 32]);
    assert!(matches!(
        process(&mut handshake, message1(newer_nonce), &pmk),
        Ok(RsnStaEapol::Answer)
    ));
    let restart = written(&handshake.owed().unwrap().message());
    let newer_ptk = pmk
        .derive_ptk(
            crate::Akm::Psk,
            PtkContext {
                authenticator_nonce: newer_nonce,
                ..context()
            },
            &mut software(),
        )
        .done();
    assert!(
        restart
            .key_frame()
            .unwrap()
            .check_mic(&newer_ptk, &mut software())
            .is_ok()
    );
}

/// After a completed Message 3 and no Group Message 1, a Group Message 1
/// under Message 3's counter is stale: refused before its MIC is read.
#[test]
fn a_group_message1_at_the_message3_frontier_is_stale() {
    let pmk = test_pmk();
    let ptk = pmk
        .derive_ptk(crate::Akm::Psk, context(), &mut software())
        .done();
    let mut connected = connected(
        pmk.derive_ptk(crate::Akm::Psk, context(), &mut software())
            .done(),
    );
    assert_eq!(connected.replay_counter().get(), 2);
    let frame = RsnTxFrame::<512>::group_message1(
        crate::Akm::Psk,
        Eui48::new(LOCAL),
        oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(2),
        [9; 8],
        group_key_data(&ptk).as_bytes(),
    )
    .unwrap()
    .authenticate(&ptk, &mut software())
    .unwrap();
    assert_eq!(
        connected
            .on_group_message1(owned(&frame).key_frame(), &mut software())
            .err(),
        Some(RsnConnectedSupplicantError::StaleReplayCounter)
    );
    // Its MIC is not read: a frame with a broken one is refused the same.
    let mut broken = owned(&frame).as_bytes().to_vec();
    broken[81] ^= 1;
    let broken = Packet::of(&broken);
    assert_eq!(
        connected
            .on_group_message1(broken.key_frame(), &mut software())
            .err(),
        Some(RsnConnectedSupplicantError::StaleReplayCounter)
    );
    assert_eq!(connected.replay_counter().get(), 2);
}

/// An element that is not one makes no handshake.
#[test]
fn new_refuses_what_is_no_element() {
    let nonce = drawn(SNONCE);
    let refused = |association| Handshaking::new(association, nonce).err();
    assert_eq!(refused(association()), None);
    for (association, why) in [
        (
            RsnStaAssociation {
                own_elements: &[0xdd, 0],
                ..association()
            },
            RsnFrameError::InvalidRsnIe,
        ),
        (
            RsnStaAssociation {
                announced: AnnouncedParameters::Plain {
                    rsn_ie: &RSN[..21],
                    rsnxe: &[],
                },
                ..association()
            },
            RsnFrameError::InvalidRsnIe,
        ),
        (
            RsnStaAssociation {
                announced: AnnouncedParameters::Plain {
                    rsn_ie: &RSN,
                    rsnxe: &[0xdd, 0],
                },
                ..association()
            },
            RsnFrameError::InvalidRsnxe,
        ),
    ] {
        assert_eq!(refused(association), Some(why));
    }
}

mod renewal;

/// A Message 1 whose PTK was not computed changes nothing: no Message 2 is owed, and the same
/// message is taken when it comes again.
#[test]
fn a_stop_at_a_message1_leaves_the_handshake_as_it_was() {
    let pmk = test_pmk();
    let mut handshake = handshake();
    let message1 = unsigned_message1(1, ANONCE);
    assert!(matches!(
        handshake.on_eapol(message1.key_frame(), (&pmk, b"ssid"), &mut refusing(0)),
        Err(RsnStaError::Engine(_))
    ));
    assert!(handshake.owed().is_none());
    assert!(matches!(handshake.handshake.phase, Phase::AwaitingMessage1));
    assert!(matches!(
        process(&mut handshake, message1, &pmk),
        Ok(RsnStaEapol::Answer)
    ));
    assert!(handshake.owed().is_some());
}

/// Neither does a renewal begin by one.
#[test]
fn a_stop_at_a_renewal_s_message1_begins_none() {
    let (mut connected, _, _) = completed_connected();
    let message1 = unsigned_message1(3, ANONCE);
    let nonce = || drawn(SNONCE);
    assert!(matches!(
        connected.on_message1(message1.key_frame(), &test_pmk(), nonce(), &mut refusing(0)),
        Err(RsnConnectedSupplicantError::Engine(_))
    ));
    assert!(connected.message2().is_none());
    assert_eq!(connected.replay_counter().get(), 2);
    connected
        .on_message1(message1.key_frame(), &test_pmk(), nonce(), &mut software())
        .unwrap();
    assert!(connected.message2().is_some());
}
