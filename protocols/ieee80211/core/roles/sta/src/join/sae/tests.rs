use super::peer::{AccessPoint, Curve, Draws, Eager, credential, named_credential};
use super::*;
use oer_portable_crypto_contracts_engine::engines::Pair;
use oer_portable_time_values::Duration;
use oer_protocols_ieee80211_core_security_rsn::sae::computation::StoppedEngine;
use oer_protocols_ieee80211_testing_model::engines::{
    HashRuns, Refusing, Unstopped, refusing, software,
};

const POLICY: StaSaePolicy = crate::policy::tests::VALUES.sae;
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use std::vec::Vec;

const LOCAL: [u8; 6] = [0x02, 0x11, 0x22, 0x33, 0x44, 0x55];
const BSSID: [u8; 6] = [0x02, 0xaa, 0xbb, 0xcc, 0xdd, 0xee];
const SSID: &[u8] = b"network";
const PASSWORD: &[u8] = b"correct horse";
const METHODS: [SaePwe; 2] = [SaePwe::HuntingAndPecking, SaePwe::HashToElement];

/// By `pwe`, with a password that has no identifier.
fn method(pwe: SaePwe) -> StaSaeMethod {
    match pwe {
        SaePwe::HuntingAndPecking => StaSaeMethod::HuntingAndPecking,
        SaePwe::HashToElement => StaSaeMethod::HashToElement(None),
    }
}

/// The station with its credential and its curve engine.
struct Station {
    credential: SaeCredential,
    exchange: StaSaeAuthentication,
    curve: Curve,
    engines: Pair<Refusing, HashRuns>,
}

impl Station {
    fn new(pwe: SaePwe) -> Self {
        Self::with(credential(SSID, PASSWORD), method(pwe))
    }

    fn with(credential: SaeCredential, method: StaSaeMethod) -> Self {
        let mut station = Self::unbegun_with(credential, method);
        assert!(matches!(
            station.exchange.begin(&mut station.engines),
            StaSaeEvent::Going
        ));
        station
    }

    /// Whose exchange computes nothing yet.
    fn unbegun(pwe: SaePwe) -> Self {
        Self::unbegun_with(credential(SSID, PASSWORD), method(pwe))
    }

    fn unbegun_with(credential: SaeCredential, method: StaSaeMethod) -> Self {
        let address = |octets| IndividualAddress::new(Eui48::new(octets)).unwrap();
        let station = Self {
            exchange: StaSaeAuthentication::new(
                OwnAddress::new(address(LOCAL)),
                Bssid::new(address(BSSID)).unwrap(),
                &credential,
                method,
            ),
            credential,
            curve: Curve::default(),
            engines: refusing(usize::MAX),
        };
        assert!(
            station.exchange.computing().is_none(),
            "nothing is computed yet"
        );
        station
    }

    /// Compute until nothing is owed, with one operation out at a time.
    fn compute(&mut self) -> StaSaeEvent {
        while let Some(operation) = self.exchange.operation() {
            let completion = self.curve.run(operation);
            assert_eq!(self.exchange.computing(), Some(SaeComputing::Out));
            assert!(self.exchange.operation().is_none());
            let event = self
                .exchange
                .completed(completion, (&mut self.engines, &mut Draws(0x20)));
            if !matches!(event, StaSaeEvent::Going) {
                return event;
            }
        }
        StaSaeEvent::Going
    }

    /// Its frame, handed out at `now`.
    fn sent(&mut self, now: Instant) -> StaSaeTransmission {
        assert!(self.exchange.owes_frame());
        let sent = self
            .exchange
            .transmission(now, &POLICY, &mut self.engines)
            .unwrap()
            .unwrap();
        assert!(!self.exchange.owes_frame());
        sent
    }

    fn hear(&mut self, frame: &[u8], now: Instant) -> StaSaeEvent {
        self.exchange
            .observe_management_frame(frame, now, &mut self.engines)
    }
}

/// A station whose Commit went at `now`, and that Commit.
fn start(pwe: SaePwe, now: Instant) -> (Station, StaSaeTransmission) {
    let mut station = Station::new(pwe);
    assert!(matches!(station.compute(), StaSaeEvent::Going));
    let sent = station.sent(now);
    (station, sent)
}

fn access_point(password: &[u8]) -> AccessPoint {
    AccessPoint::new(BSSID, LOCAL, credential(SSID, password))
}

/// One Authentication frame from the access point.
fn from_access_point(transaction: u16, status: u16, body: &[u8]) -> Vec<u8> {
    let mut frame = std::vec![0_u8; 30];
    frame[0] = 0xb0;
    frame[4..10].copy_from_slice(&LOCAL);
    frame[10..16].copy_from_slice(&BSSID);
    frame[16..22].copy_from_slice(&BSSID);
    frame[24..26].copy_from_slice(&3_u16.to_le_bytes());
    frame[26..28].copy_from_slice(&transaction.to_le_bytes());
    frame[28..30].copy_from_slice(&status.to_le_bytes());
    frame.extend_from_slice(body);
    frame
}

/// The access point's Commit to `sent`, as a frame.
fn answer(access_point: &mut AccessPoint, sent: &StaSaeTransmission) -> Vec<u8> {
    let reply = access_point.commit(sent.status_code, sent.body());
    from_access_point(1, reply.status.value(), reply.body.as_bytes())
}

#[test]
fn a_full_exchange_yields_the_access_point_pmk() {
    for (pwe, status) in [
        (SaePwe::HuntingAndPecking, StatusCode::SUCCESS),
        (SaePwe::HashToElement, StatusCode::SAE_HASH_TO_ELEMENT),
    ] {
        let mut access_point = access_point(PASSWORD);
        let (mut station, sent) = start(pwe, Instant::EPOCH);
        assert_eq!(
            (sent.transaction, sent.status_code),
            (AuthenticationTransaction::SAE_COMMIT, status)
        );
        let theirs = answer(&mut access_point, &sent);
        assert!(matches!(
            station.hear(&theirs, Instant::EPOCH),
            StaSaeEvent::Going
        ));
        assert!(matches!(station.compute(), StaSaeEvent::Going));
        let confirm = station.sent(Instant::EPOCH);
        assert_eq!(
            (confirm.transaction, confirm.status_code),
            (AuthenticationTransaction::SAE_CONFIRM, StatusCode::SUCCESS)
        );
        let (accepted, theirs) = access_point.confirm(confirm.body());
        let StaSaeEvent::Authenticated(keys) =
            station.hear(&from_access_point(2, 0, &theirs), Instant::EPOCH)
        else {
            panic!("authenticated");
        };
        assert_eq!(keys.pmkid, accepted.pmkid);
        // Both sides have one PMK: what one commits to, the other finds in an RSN element.
        const RSN: [u8; 4] = [0x30, 2, 1, 0];
        assert!(
            keys.pmk
                .bind_association_security_ies(&RSN, &mut software())
                .done()
                .matches(&accepted.pmk, &RSN, &mut software())
                .done()
        );
        over(&mut station);
    }
}

/// The exchange is over: it owes nothing, awaits nothing and takes nothing.
fn over(station: &mut Station) {
    assert_eq!(station.exchange.computing(), None);
    assert!(!station.exchange.owes_frame());
    assert!(
        station
            .exchange
            .transmission(Instant::EPOCH, &POLICY, &mut software())
            .is_none()
    );
    assert!(station.exchange.operation().is_none());
    assert_eq!(station.exchange.next_deadline(), None);
    assert!(matches!(station.exchange.phase, Phase::Over));
    assert!(matches!(
        station.hear(&from_access_point(2, 0, &[0; 34]), Instant::EPOCH),
        StaSaeEvent::Going
    ));
}

#[test]
fn an_anti_clogging_refusal_repeats_the_commit_with_the_token() {
    let (mut station, first) = start(SaePwe::HuntingAndPecking, Instant::EPOCH);
    let deadline = station.exchange.next_deadline();
    let asked = station.curve.asked;
    assert!(matches!(
        station.hear(&from_access_point(1, 76, &[19, 0, 7, 8, 9]), Instant::EPOCH),
        StaSaeEvent::Going
    ));
    let again = station.sent(Instant::from_micros(1_000));
    assert_eq!(&again.body()[2..5], &[7, 8, 9]);
    assert_eq!(&again.body()[5..], &first.body()[2..]);
    assert_eq!(
        station.exchange.next_deadline(),
        deadline,
        "repeated tokens cannot extend the bound"
    );
    assert_eq!(station.curve.asked, asked, "nothing is computed again");
}

/// The two waits for the access point are bounded; the station's own
/// computation is not, however late it ends.
#[test]
fn the_timer_is_four_seconds_for_a_commit_then_two_for_a_confirm() {
    let now = Instant::from_micros(1000);
    let mut station = Station::new(SaePwe::HashToElement);
    assert_eq!(station.exchange.next_deadline(), None, "ours is computed");
    let _going = station.compute();
    assert_eq!(station.exchange.next_deadline(), None, "ours is to go");
    let sent = station.sent(now);
    let deadline = now.checked_add(POLICY.commit.get()).unwrap();
    assert_eq!(station.exchange.next_deadline(), Some(deadline));
    let last = deadline.checked_sub(Duration::from_micros(1)).unwrap();
    assert!(matches!(
        station.exchange.on_deadline(last),
        StaSaeEvent::Going
    ));
    let theirs = answer(&mut access_point(PASSWORD), &sent);
    assert!(matches!(station.hear(&theirs, last), StaSaeEvent::Going));
    // The access point answered: what follows is the station's own time.
    let late = deadline.checked_add(Duration::from_secs(60)).unwrap();
    assert_eq!(station.exchange.next_deadline(), None);
    assert!(matches!(
        station.exchange.on_deadline(late),
        StaSaeEvent::Going
    ));
    assert!(matches!(station.compute(), StaSaeEvent::Going));
    assert_eq!(station.exchange.next_deadline(), None);
    let _confirm = station.sent(late);
    let deadline = late.checked_add(POLICY.confirm.get()).unwrap();
    assert_eq!(station.exchange.next_deadline(), Some(deadline));
    assert!(matches!(
        station
            .exchange
            .on_deadline(deadline.checked_sub(Duration::from_micros(1)).unwrap()),
        StaSaeEvent::Going
    ));
    assert!(matches!(
        station.exchange.on_deadline(deadline),
        StaSaeEvent::Failed(StaSaeFailure::Timeout)
    ));
    over(&mut station);
}

#[test]
fn a_commit_that_comes_at_the_deadline_is_too_late() {
    let (mut station, sent) = start(SaePwe::HashToElement, Instant::EPOCH);
    let theirs = answer(&mut access_point(PASSWORD), &sent);
    let deadline = station.exchange.next_deadline().unwrap();
    assert!(matches!(
        station.hear(&theirs, deadline),
        StaSaeEvent::Failed(StaSaeFailure::Timeout)
    ));
}

/// Another password ends at the access point's Confirm.
#[test]
fn a_wrong_password_or_a_refusal_fails() {
    let (mut station, sent) = start(SaePwe::HashToElement, Instant::EPOCH);
    let theirs = answer(&mut access_point(b"wrong"), &sent);
    let _going = station.hear(&theirs, Instant::EPOCH);
    assert!(matches!(station.compute(), StaSaeEvent::Going));
    let _confirm = station.sent(Instant::EPOCH);
    assert!(matches!(
        station.hear(&from_access_point(2, 0, &[1; 34]), Instant::EPOCH),
        StaSaeEvent::Failed(StaSaeFailure::Protocol(SaeError::ConfirmMismatch))
    ));
    over(&mut station);
    let (mut station, _) = start(SaePwe::HuntingAndPecking, Instant::EPOCH);
    assert!(matches!(
        station.hear(&from_access_point(1, 77, &[20, 0]), Instant::EPOCH),
        StaSaeEvent::Failed(StaSaeFailure::Rejected {
            status_code: StatusCode::UNSUPPORTED_FINITE_CYCLIC_GROUP
        })
    ));
    over(&mut station);
    let (mut station, _) = start(SaePwe::HuntingAndPecking, Instant::EPOCH);
    assert!(matches!(
        station.hear(&from_access_point(1, 126, &[]), Instant::EPOCH),
        StaSaeEvent::Failed(StaSaeFailure::Protocol(SaeError::Malformed))
    ));
    over(&mut station);
}

/// Our Commit sent back is not the access point's; one with a number out of
/// its range or a point off the curve ends the exchange.
#[test]
fn a_reflected_commit_answers_nothing_and_a_bad_one_ends_the_exchange() {
    let bad = |change: &dyn Fn(&mut [u8])| {
        let (mut station, sent) = start(SaePwe::HashToElement, Instant::EPOCH);
        let deadline = station.exchange.next_deadline();
        let mirrored = from_access_point(1, 126, sent.body());
        assert!(matches!(
            station.hear(&mirrored, Instant::EPOCH),
            StaSaeEvent::Going
        ));
        assert_eq!(station.exchange.next_deadline(), deadline);
        assert_eq!(station.exchange.computing(), None);
        let mut theirs = answer(&mut access_point(PASSWORD), &sent);
        change(&mut theirs[30..]);
        let event = match station.hear(&theirs, Instant::EPOCH) {
            StaSaeEvent::Going => station.compute(),
            event => event,
        };
        let StaSaeEvent::Failed(reason) = event else {
            panic!("a bad Commit");
        };
        over(&mut station);
        reason
    };
    assert_eq!(
        bad(&|body| body[2..34].fill(0)),
        StaSaeFailure::Protocol(SaeError::InvalidScalar)
    );
    assert_eq!(
        bad(&|body| body[34..66].fill(0xff)),
        StaSaeFailure::Protocol(SaeError::InvalidElement)
    );
    assert_eq!(
        bad(&|body| body[97] ^= 1),
        StaSaeFailure::Protocol(SaeError::InvalidElement)
    );
}

/// An engine that stops at each operation in turn, by both methods: the
/// exchange ends by the station's own fault and asks for nothing more.
#[test]
fn a_stop_at_each_operation_ends_the_exchange_and_is_no_wrong_password() {
    for (pwe, own) in METHODS.into_iter().zip([41, 2]) {
        for stop in 0..own + 4 {
            let mut station = Station::new(pwe);
            station.curve.stop = Some(stop);
            let mut event = station.compute();
            if matches!(event, StaSaeEvent::Going) {
                assert_eq!(station.curve.asked, own);
                let sent = station.sent(Instant::EPOCH);
                let theirs = answer(&mut access_point(PASSWORD), &sent);
                let _going = station.hear(&theirs, Instant::EPOCH);
                event = station.compute();
            }
            assert!(matches!(
                event,
                StaSaeEvent::Failed(StaSaeFailure::EngineStopped(StoppedEngine::Curve))
            ));
            assert_eq!(station.curve.asked, stop + 1);
            over(&mut station);
        }
    }
}

/// The hash engine that stops behind each of its runs in turn, the first round's among them: the
/// exchange ends by the station's own fault, and says which engine it was.
#[test]
fn a_stop_of_the_hash_engine_ends_the_exchange_wherever_it_is() {
    for pwe in METHODS {
        for runs in 0.. {
            let mut station = Station::unbegun(pwe);
            station.engines.hash = HashRuns(runs);
            if authenticates(&mut station) {
                // The Commit's hashes, the keys' two and both Confirms.
                assert_eq!(
                    runs,
                    match pwe {
                        SaePwe::HashToElement => 5,
                        SaePwe::HuntingAndPecking => 84,
                    }
                );
                break;
            }
            over(&mut station);
        }
    }
}

/// Whether the exchange of `station` ends well; any other end is a stop of the hash engine's.
fn authenticates(station: &mut Station) -> bool {
    let stopped = |failure| {
        assert_eq!(failure, StaSaeFailure::EngineStopped(StoppedEngine::Hash));
        false
    };
    if let StaSaeEvent::Failed(failure) = station.exchange.begin(&mut station.engines) {
        return stopped(failure);
    }
    if let StaSaeEvent::Failed(failure) = station.compute() {
        return stopped(failure);
    }
    let mut peer = access_point(PASSWORD);
    let sent = station.sent(Instant::EPOCH);
    let theirs = answer(&mut peer, &sent);
    assert!(matches!(
        station.hear(&theirs, Instant::EPOCH),
        StaSaeEvent::Going
    ));
    if let StaSaeEvent::Failed(failure) = station.compute() {
        return stopped(failure);
    }
    let sent = match station
        .exchange
        .transmission(Instant::EPOCH, &POLICY, &mut station.engines)
        .unwrap()
    {
        Ok(sent) => sent,
        Err(failure) => return stopped(failure),
    };
    let (_, theirs) = peer.confirm(sent.body());
    match station.hear(&from_access_point(2, 0, &theirs), Instant::EPOCH) {
        StaSaeEvent::Failed(failure) => stopped(failure),
        event => matches!(event, StaSaeEvent::Authenticated(_)),
    }
}

/// What comes before our Commit went is not of this exchange, a disconnect
/// among it; one that comes while the keys are computed ends it.
#[test]
fn an_access_point_ends_only_an_exchange_it_knows_of() {
    let mut disconnect = from_access_point(3, 0, &[]);
    disconnect[0] = 0xc0;
    let mut station = Station::new(SaePwe::HashToElement);
    for _ in 0..2 {
        assert!(matches!(
            station.hear(&disconnect, Instant::EPOCH),
            StaSaeEvent::Going
        ));
        let _going = station.compute();
    }
    let sent = station.sent(Instant::EPOCH);
    let theirs = answer(&mut access_point(PASSWORD), &sent);
    let _going = station.hear(&theirs, Instant::EPOCH);
    assert_eq!(station.exchange.computing(), Some(SaeComputing::Owed));
    assert!(matches!(
        station.hear(&disconnect, Instant::EPOCH),
        StaSaeEvent::Failed(StaSaeFailure::PeerDisconnect { .. })
    ));
    over(&mut station);
}

/// An exchange that ends with its operation on its way is over, and the
/// completion says nothing to it.
#[test]
fn an_exchange_that_ends_while_it_computes_is_over() {
    let mut disconnect = from_access_point(3, 0, &[]);
    disconnect[0] = 0xc0;
    let (mut station, sent) = start(SaePwe::HashToElement, Instant::EPOCH);
    let theirs = answer(&mut access_point(PASSWORD), &sent);
    let _going = station.hear(&theirs, Instant::EPOCH);
    let operation = station.exchange.operation().unwrap();
    let completion = station.curve.run(operation);
    assert!(matches!(
        station.hear(&disconnect, Instant::EPOCH),
        StaSaeEvent::Failed(StaSaeFailure::PeerDisconnect { .. })
    ));
    assert!(matches!(station.exchange.phase, Phase::Over));
    assert_eq!(station.exchange.computing(), None);
    assert!(station.exchange.operation().is_none());
    assert!(matches!(
        station
            .exchange
            .completed(completion, (&mut software(), &mut Draws(0))),
        StaSaeEvent::Going
    ));
    over(&mut station);
}

/// Where the access point's Confirm comes: before each of the keys' four
/// operations, while each is out, and when ours is to go.
const POINTS: usize = 9;

/// Take a station by `pwe` to its Confirm with `early` heard at each point
/// `at` names, and hand that Confirm out.
fn confirming(
    pwe: SaePwe,
    early: &dyn Fn(&Eager, usize) -> Option<Vec<u8>>,
) -> (Station, Result<(), StaSaeFailure>) {
    let (mut station, sent) = start(pwe, Instant::EPOCH);
    let eager = Eager::new(BSSID, LOCAL, &station.credential, pwe, sent.body());
    let theirs = from_access_point(1, sent.status_code.value(), &eager.commit);
    let _going = station.hear(&theirs, Instant::EPOCH);
    for point in 0..POINTS {
        let completion = if point % 2 == 1 {
            let operation = station.exchange.operation().unwrap();
            Some(station.curve.run(operation))
        } else {
            None
        };
        if let Some(body) = early(&eager, point) {
            let event = station.hear(&from_access_point(2, 0, &body), Instant::EPOCH);
            if let StaSaeEvent::Failed(reason) = event {
                return (station, Err(reason));
            }
        }
        // Nothing of it is read before ours went.
        assert!(matches!(
            station.exchange.read_early(&mut software()),
            StaSaeEvent::Going
        ));
        if let Some(completion) = completion {
            let event = station
                .exchange
                .completed(completion, (&mut software(), &mut Draws(0)));
            assert!(matches!(event, StaSaeEvent::Going));
        }
    }
    assert_eq!(station.exchange.computing(), None);
    let _confirm = station.sent(Instant::EPOCH);
    (station, Ok(()))
}

/// An access point that answers with its Commit and its Confirm together, at
/// whatever point of the computation the Confirm is heard.
#[test]
fn a_confirm_that_comes_before_ours_went_is_read_once_it_did() {
    for pwe in METHODS {
        for heard_at in 0..POINTS {
            let (mut station, went) = confirming(pwe, &|eager, point| {
                (point == heard_at).then(|| eager.confirm.clone())
            });
            assert_eq!(went, Ok(()));
            assert_eq!(station.exchange.next_deadline(), None, "it is here");
            assert!(
                matches!(
                    station.exchange.read_early(&mut software()),
                    StaSaeEvent::Authenticated(_)
                ),
                "{pwe:?} at {heard_at}"
            );
            over(&mut station);
        }
    }
}

/// The last one that came counts, and a wrong one ends the attempt when ours
/// went, as one that comes after it does.
#[test]
fn the_last_early_confirm_counts_and_a_wrong_one_ends_the_attempt() {
    let wrong = |eager: &Eager| {
        let mut body = eager.confirm.clone();
        body[2] ^= 1;
        body
    };
    let (mut station, _) = confirming(SaePwe::HashToElement, &|eager, point| match point {
        1 => Some(wrong(eager)),
        4 => Some(eager.confirm.clone()),
        _ => None,
    });
    assert!(matches!(
        station.exchange.read_early(&mut software()),
        StaSaeEvent::Authenticated(_)
    ));
    let (mut station, _) = confirming(SaePwe::HashToElement, &|eager, point| match point {
        1 => Some(eager.confirm.clone()),
        8 => Some(wrong(eager)),
        _ => None,
    });
    assert!(matches!(
        station.exchange.read_early(&mut software()),
        StaSaeEvent::Failed(StaSaeFailure::Protocol(SaeError::ConfirmMismatch))
    ));
    over(&mut station);
    // A body that is none ends it at once, whatever the keys will be.
    for point in [0, 8] {
        let (mut station, went) = confirming(SaePwe::HashToElement, &|eager, at| {
            (at == point).then(|| eager.confirm[..33].to_vec())
        });
        assert_eq!(went, Err(StaSaeFailure::Protocol(SaeError::Malformed)));
        over(&mut station);
    }
}

/// A refusal of a Confirm that did not go is nothing, and one that comes with
/// none early is awaited for its two seconds.
#[test]
fn an_early_refusal_is_ignored_and_a_slow_access_point_is_awaited() {
    let (mut station, sent) = start(SaePwe::HashToElement, Instant::EPOCH);
    let eager = Eager::new(
        BSSID,
        LOCAL,
        &station.credential,
        SaePwe::HashToElement,
        sent.body(),
    );
    let _going = station.hear(&from_access_point(1, 126, &eager.commit), Instant::EPOCH);
    assert!(matches!(
        station.hear(&from_access_point(2, 15, &[]), Instant::EPOCH),
        StaSaeEvent::Going
    ));
    assert!(matches!(station.compute(), StaSaeEvent::Going));
    let _confirm = station.sent(Instant::EPOCH);
    assert!(matches!(
        station.exchange.read_early(&mut software()),
        StaSaeEvent::Going
    ));
    let last = station
        .exchange
        .next_deadline()
        .unwrap()
        .checked_sub(Duration::from_micros(1))
        .unwrap();
    assert!(matches!(
        station.hear(&from_access_point(2, 0, &eager.confirm), last),
        StaSaeEvent::Authenticated(_)
    ));
}

/// The longest token that the station keeps goes in its Commit whole, in the form of either method.
#[test]
fn the_longest_token_goes_whole() {
    for pwe in [SaePwe::HuntingAndPecking, SaePwe::HashToElement] {
        let (mut station, first) = start(pwe, Instant::EPOCH);
        let token = [0xa5; STA_SAE_TOKEN_CAPACITY];
        let mut body = std::vec![19, 0];
        if pwe == SaePwe::HashToElement {
            body.extend_from_slice(&[255, u8::try_from(token.len() + 1).unwrap(), 93]);
        }
        body.extend_from_slice(&token);
        let event = station.hear(
            &from_access_point(1, 76, &body),
            Instant::from_micros(1_000),
        );
        assert!(matches!(event, StaSaeEvent::Going), "{event:?}");
        let again = station.sent(Instant::from_micros(1_000));
        assert!(again.body().windows(token.len()).any(|part| part == token));
        assert!(again.body().len() > first.body().len());
    }
}

/// A password with an identifier: each Commit of ours names it, one with a token too, and the access point's names the
/// same. One that names another, or none, ends the exchange, and so does one that names a password to a station whose
/// password has no name.
#[test]
fn an_identifier_is_in_each_commit_of_ours_and_has_to_be_in_theirs() {
    const ELEMENT: &[u8] = b"\xff\x06\x21guest";
    let started = || {
        let identifier = SaePasswordIdentifier::new(b"guest").unwrap();
        let credential = named_credential(SSID, PASSWORD, Some(b"guest"));
        let method = StaSaeMethod::HashToElement(Some(identifier));
        let mut station = Station::with(credential, method);
        assert!(matches!(station.compute(), StaSaeEvent::Going));
        let sent = station.sent(Instant::EPOCH);
        (station, sent)
    };
    // The access point's own refuses a name, so it is asked without, and says its Commit with one.
    let answered = |sent: &StaSaeTransmission, names: &[u8]| {
        let password = named_credential(SSID, PASSWORD, Some(b"guest"));
        let mut access_point = AccessPoint::new(BSSID, LOCAL, password);
        let reply = access_point.commit(sent.status_code, &sent.body()[..SAE_COMMIT_LEN]);
        let body = [reply.body.as_bytes(), names].concat();
        (
            access_point,
            from_access_point(1, reply.status.value(), &body),
        )
    };
    let (mut station, sent) = started();
    assert_eq!(&sent.body()[SAE_COMMIT_LEN..], ELEMENT);
    let asks = from_access_point(1, 76, &[19, 0, 255, 3, 93, 7, 8]);
    assert!(matches!(
        station.hear(&asks, Instant::EPOCH),
        StaSaeEvent::Going
    ));
    let again = station.sent(Instant::EPOCH);
    assert_eq!(
        &again.body()[SAE_COMMIT_LEN..],
        [ELEMENT, &[255, 3, 93, 7, 8]].concat()
    );
    let (mut access_point, theirs) = answered(&again, ELEMENT);
    assert!(matches!(
        station.hear(&theirs, Instant::EPOCH),
        StaSaeEvent::Going
    ));
    assert!(matches!(station.compute(), StaSaeEvent::Going));
    let confirm = station.sent(Instant::EPOCH);
    let (_, theirs) = access_point.confirm(confirm.body());
    assert!(matches!(
        station.hear(&from_access_point(2, 0, &theirs), Instant::EPOCH),
        StaSaeEvent::Authenticated(_)
    ));
    let another = |event| matches!(event, StaSaeEvent::Failed(StaSaeFailure::AnotherPassword));
    for names in [&b""[..], b"\xff\x06\x21other"] {
        let (mut station, sent) = started();
        let (_, theirs) = answered(&sent, names);
        assert!(another(station.hear(&theirs, Instant::EPOCH)), "{names:?}");
    }
    let (mut nameless, sent) = start(SaePwe::HashToElement, Instant::EPOCH);
    let (_, theirs) = answered(&sent, ELEMENT);
    assert!(another(nameless.hear(&theirs, Instant::EPOCH)));
}
