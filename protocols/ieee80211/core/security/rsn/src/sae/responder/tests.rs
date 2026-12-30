//! The exchanges through their public inputs, against SAE with whole points
//! (`super::super::whole`), which computes with whole points
//! inside one step.

use std::string::{String, ToString};
use std::vec::Vec;
use std::{format, vec};

use oer_protocols_ieee80211_wire::sae::{
    SAE_COMMIT_LEN, SaeOfferedCommit, anti_clogging_token, element_coordinates,
};

use super::super::SaePassword;
use super::super::token::tests::{Curve, derive};
use super::super::whole::{
    SaeCommit, SaeCommitSecret, SaePasswordElement, SaePasswordToken, engine_scalar,
};
use super::*;
use crate::test_engine::{HashRuns, Refusing, Unstopped, refusing, software};
use oer_portable_crypto_contracts_engine::engines::Pair;
use oer_portable_crypto_contracts_engine::random::RandomRefused;

const SSID: &[u8] = b"byteme";
const PASSWORD: &[u8] = b"mekmitasdigoat";
const AP: [u8; 6] = [2, 0, 0, 0, 0, 0xa0];
const PLACES: usize = 2;
const POLICY: SaePolicy = SaePolicy {
    open: 2,
    kept: NonZeroDuration::constant::<15_000_000>(),
    token_period: SaeTokenPeriod::new(NonZeroDuration::constant::<60_000_000>()),
};
const METHODS: [SaePwe; 2] = [SaePwe::HashToElement, SaePwe::HuntingAndPecking];

const HEARD: SequenceControl = SequenceControl::from_bytes([0x30, 1]);

const fn address(octets: [u8; 6]) -> IndividualAddress {
    IndividualAddress::new(Eui48::new(octets)).unwrap()
}

const fn at(micros: u64) -> Instant {
    Instant::from_micros(micros)
}

/// Draws of one octet each, another one every time; or a spent source.
#[derive(Clone, Copy)]
enum Random {
    Next(u8),
    Spent,
}

impl RandomSource for Random {
    fn fill(&mut self, octets: &mut [u8]) -> Result<(), RandomRefused> {
        let Self::Next(next) = self else {
            return Err(RandomRefused);
        };
        *next = next.wrapping_add(1).max(1);
        octets.fill(*next);
        Ok(())
    }
}

/// What the operations of one exchange are.
fn sequence(method: SaePwe) -> Vec<&'static str> {
    let mut sequence = vec!["check"];
    match method {
        SaePwe::HashToElement => sequence.push("multiply"),
        SaePwe::HuntingAndPecking => {
            sequence.extend([const { "decompress" }; 40]);
        }
    }
    sequence.extend(["multiply", "multiply", "add", "multiply"]);
    sequence
}

/// The sequence of a repeated Commit, for which ours serves again.
const REPEATED: [&str; 4] = ["check", "multiply", "add", "multiply"];

struct Bench {
    responder: SaeResponder<'static, PLACES>,
    credential: SaeCredential,
    tokens: SaeTokenKey,
    curve: Curve,
    /// What hashes: a test says after how many runs it stops.
    engines: Pair<Refusing, HashRuns>,
    random: Random,
    now: u64,
}

impl Bench {
    fn new(password: &[u8]) -> Self {
        Self {
            responder: SaeResponder::new(
                std::boxed::Box::leak(std::boxed::Box::new(SaeRoom::EMPTY)),
                address(AP),
                POLICY,
            ),
            credential: SaeCredential {
                password: SaePassword::new(password).unwrap(),
                token: derive(SSID, password, None, &mut Curve::new(None)).unwrap(),
            },
            tokens: SaeTokenKey::draw(&mut Random::Next(0x10)).unwrap(),
            curve: Curve::new(None),
            engines: refusing(usize::MAX),
            random: Random::Next(0x20),
            now: 0,
        }
    }

    fn receive(
        &mut self,
        peer: [u8; 6],
        transaction: AuthenticationTransaction,
        status: StatusCode,
        body: &[u8],
    ) -> SaeReceived<'_> {
        self.responder.receive(
            at(self.now),
            SaeFrame {
                peer: address(peer),
                heard: HEARD,
                transaction,
                status,
                body,
            },
            &self.tokens,
            &mut self.engines,
        )
    }

    /// Hear the Commit of `station`, in words.
    fn commit(&mut self, station: &Station) -> String {
        self.commit_with(station, None)
    }

    fn commit_with(&mut self, station: &Station, token: Option<&[u8]>) -> String {
        let mut body = [0; SAE_COMMIT_LEN + 64];
        let length = station
            .commit
            .values()
            .encode(
                oer_protocols_ieee80211_wire::sae::SaeCommitBeside::nameless(station.method, token),
                &mut body,
            )
            .unwrap()
            .len();
        self.commit_body(station, &body[..length])
    }

    fn commit_body(&mut self, station: &Station, body: &[u8]) -> String {
        let received = self.receive(
            station.address,
            AuthenticationTransaction::SAE_COMMIT,
            method_status(station.method),
            body,
        );
        words(received)
    }

    /// Hear a Confirm of `station`, which has a place when it verifies.
    fn confirm_word(&mut self, station: &Station, body: &[u8]) -> String {
        words(self.confirm(station, body))
    }

    fn confirm(&mut self, station: &Station, body: &[u8]) -> SaeReceived<'_> {
        self.receive(
            station.address,
            AuthenticationTransaction::SAE_CONFIRM,
            StatusCode::SUCCESS,
            body,
        )
    }

    /// Start the next operation and hand its completion in: whether there
    /// was one.
    fn step(&mut self) -> bool {
        let Some(operation) = self.responder.operation(&self.credential) else {
            return false;
        };
        let completion = self.curve.run(operation);
        self.complete(completion);
        true
    }

    fn complete(&mut self, completion: Completion<ResponderAsker>) {
        self.responder.completed(
            completion,
            at(self.now),
            SaeLent {
                credential: &self.credential,
                engines: &mut self.engines,
                random: &mut self.random,
            },
        );
    }

    /// Compute until nothing is owed.
    fn compute(&mut self) {
        for _ in 0..1_000 {
            if !self.step() {
                return;
            }
        }
        panic!("the responder computes for ever");
    }

    /// Every reply that is owed, in words, and the last one.
    fn replies(&mut self) -> String {
        let mut said = Vec::new();
        while let Some(reply) = self.responder.reply() {
            said.push(format!(
                "{}: {} {}",
                reply.peer.get().octets()[5],
                if reply.transaction == AuthenticationTransaction::SAE_COMMIT {
                    "commit"
                } else {
                    "confirm"
                },
                reply.status.value()
            ));
        }
        said.join(", ")
    }

    /// The places, in words.
    fn places(&self) -> [&'static str; PLACES] {
        self.responder
            .exchanges
            .each_ref()
            .map(|place| match place {
                Exchange::Free => "free",
                Exchange::Checking(_, Turn::Since(_)) => "waiting",
                Exchange::Checking(_, Turn::Out) => "computing",
                Exchange::Computing(..) => "computing",
                Exchange::Committed { .. } => "committed",
                Exchange::Accepted { .. } => "accepted",
                Exchange::Refused(..) => "refused",
            })
    }

    /// Take `station` through a whole exchange; both sides have one PMK.
    fn authenticate(&mut self, station: &Station) {
        assert_eq!(self.commit(station), "taken");
        self.compute();
        let ours = self.responder.reply().expect("our Commit is owed");
        assert_eq!(ours.status, method_status(station.method));
        let keys = station.keys(ours.body.as_bytes());
        let SaeReceived::Proven(proven) =
            self.confirm(station, &keys.own_confirm(1, &mut software()).done())
        else {
            panic!("the station's Confirm verifies");
        };
        assert_eq!(proven.peer(), address(station.address));
        let accepted = proven.admitted();
        assert_eq!(accepted.peer, address(station.address));
        assert_eq!(accepted.method, station.method);
        assert_eq!(accepted.pmk.as_bytes(), keys.pmk().as_bytes());
        assert_eq!(accepted.pmkid, keys.pmkid());
        let ours = self.responder.reply().expect("our Confirm is owed");
        assert_eq!(ours.transaction, AuthenticationTransaction::SAE_CONFIRM);
        assert_eq!(
            keys.verify_peer_confirm(ours.body.as_bytes(), &mut software()),
            Ok(1)
        );
        assert!(self.responder.reply().is_none());
    }
}

fn method_status(method: SaePwe) -> StatusCode {
    match method {
        SaePwe::HashToElement => StatusCode::SAE_HASH_TO_ELEMENT,
        SaePwe::HuntingAndPecking => StatusCode::SUCCESS,
    }
}

fn words(received: SaeReceived<'_>) -> String {
    match received {
        SaeReceived::Taken => "taken".to_string(),
        SaeReceived::Proven(proven) => {
            proven.admitted();
            "accepted".to_string()
        }
        SaeReceived::Dropped(drop) => format!("{drop:?}"),
    }
}

/// A station with its own Commit.
struct Station {
    address: [u8; 6],
    method: SaePwe,
    commit: SaeCommit,
}

impl Station {
    fn new(last: u8, method: SaePwe, password: &[u8]) -> Self {
        let address = [2, 0, 0, 0, 0, last];
        Self {
            address,
            method,
            commit: Self::with_secrets(address, last, method, password),
        }
    }

    /// The Commit of the station `address` with random numbers of `seed`.
    fn with_secrets(address: [u8; 6], seed: u8, method: SaePwe, password: &[u8]) -> SaeCommit {
        let (local, peer) = (Eui48::new(address), Eui48::new(AP));
        let pwe = match method {
            SaePwe::HashToElement => SaePasswordToken::derive(SSID, password, None)
                .unwrap()
                .password_element(local, peer),
            SaePwe::HuntingAndPecking => {
                SaePasswordElement::hunting_and_pecking(password, local, peer).unwrap()
            }
        };
        let secret = |octet: u8| SaeCommitSecret::new([octet; 32]);
        SaeCommit::new(&pwe, &secret(seed | 0x40), &secret(seed | 0x60)).unwrap()
    }

    fn keys(&self, body: &[u8]) -> SaeKeys {
        self.commit
            .process(SaeOfferedCommit::parse(body, self.method).unwrap().values)
            .unwrap()
    }
}

#[test]
fn an_exchange_authenticates_a_station_of_either_method_and_asks_the_same_of_every_password() {
    for method in METHODS {
        for (last, password) in [
            (1, PASSWORD),
            (2, b"another password"),
            (3, b"1"),
            (4, &[0xff; 63]),
        ] {
            let mut bench = Bench::new(password);
            bench.authenticate(&Station::new(last, method, password));
            assert_eq!(bench.curve.asked, sequence(method), "{method:?}");
            assert_eq!(bench.places(), ["accepted", "free"]);
            assert_eq!(bench.responder.counts(), SaeCounts::default());
        }
    }
}

/// The published exchange, whose random numbers and Commits are given.
///
/// SOURCE: IEEE Std 802.11-2024, Annex J.10, as hostap's `sae_tests` carries
/// it.
#[test]
fn the_annex_s_exchange_gives_its_commit_and_its_keys() {
    use super::super::tests::{
        ADDR1, ADDR2, KCK, LOCAL_COMMIT, LOCAL_MASK, LOCAL_RAND, PEER_COMMIT, PMK, PMKID, hex,
    };
    struct Given(Vec<[u8; 32]>);
    impl RandomSource for Given {
        fn fill(&mut self, octets: &mut [u8]) -> Result<(), RandomRefused> {
            octets.copy_from_slice(&self.0.pop().ok_or(RandomRefused)?);
            Ok(())
        }
    }
    // The annex's addresses are not all individual ones, so the exchange is
    // begun below the frames' own check of them.
    let mut random = Given(vec![hex(LOCAL_MASK), hex(LOCAL_RAND)]);
    let credential = Bench::new(PASSWORD).credential;
    let (local, peer) = (Eui48::new(ADDR1), Eui48::new(ADDR2));
    let mut curve = Curve::new(None);
    let asker = ResponderAsker(());
    let method = SaePwe::HuntingAndPecking;
    let mut part = OwnPart::Element(
        ElementPart::new(method, &credential, local, peer, &mut software()).unwrap(),
    );
    let own = loop {
        let completion = curve.run(part.operation(&asker, &credential));
        match part
            .completed(
                completion,
                &credential,
                (local, peer),
                (&mut software(), &mut random),
            )
            .unwrap()
        {
            Progress::Next(next) => part = next,
            Progress::Done(own) => break own,
        }
    };
    assert_eq!(
        SaeBody::commit(&own.values).as_bytes(),
        hex::<SAE_COMMIT_LEN>(LOCAL_COMMIT)
    );
    let commit = hex::<SAE_COMMIT_LEN>(PEER_COMMIT);
    let claimed = Claimed::new(
        SaeOfferedCommit::parse(&commit, method).unwrap().values,
        &[],
        &mut software(),
    )
    .unwrap();
    let completion = curve.run(claimed.operation(&asker));
    let commit = claimed.completed(completion).unwrap();
    let mut part = KeysPart::new();
    let commits = Commits {
        own: &own,
        peer: &commit,
    };
    let keys = loop {
        let completion = curve.run(part.operation(&asker, commits));
        match part
            .completed(completion, commits, &mut software())
            .unwrap()
        {
            Progress::Next(next) => part = next,
            Progress::Done(keys) => break keys,
        }
    };
    assert_eq!(keys.kck(), &hex(KCK));
    assert_eq!(keys.pmk().as_bytes(), &hex(PMK));
    assert_eq!(keys.pmkid().octets(), &hex(PMKID));
}

/// An engine that stops at each operation in turn: status 1, the place is
/// free, the stop alone is counted, and the station's next Commit goes
/// through.
#[test]
fn a_stop_at_any_operation_ends_the_exchange_with_status_1_and_the_next_one_succeeds() {
    for method in METHODS {
        let station = Station::new(1, method, PASSWORD);
        let operations = sequence(method);
        for stop in 0..operations.len() {
            let mut bench = Bench::new(PASSWORD);
            bench.curve.stop = Some(stop);
            assert_eq!(bench.commit(&station), "taken");
            // The replies are taken as they come.
            let mut said = String::new();
            while bench.step() {
                said += &bench.replies();
            }
            // Our Commit goes when the keys are there, so none went.
            assert_eq!(said, "1: commit 1", "{method:?} at {stop}");
            assert_eq!(bench.places(), ["free", "free"]);
            assert_eq!(
                bench.curve.asked,
                operations[..=stop],
                "nothing is asked again"
            );
            assert_eq!(
                bench.responder.counts(),
                SaeCounts {
                    engine_stops: 1,
                    ..SaeCounts::default()
                }
            );
            bench.curve = Curve::new(None);
            bench.authenticate(&station);
        }
    }
}

/// The hash engine that stops behind each of its runs in turn, from the station's Commit to our keys:
/// the exchange ends as at a stop of the curve's, is counted, and the station's next Commit goes through.
#[test]
fn a_stop_of_the_hash_engine_ends_an_exchange_and_the_next_one_succeeds() {
    for (method, hashed) in [(SaePwe::HashToElement, 3), (SaePwe::HuntingAndPecking, 82)] {
        let station = Station::new(1, method, PASSWORD);
        for runs in 0..hashed {
            let mut bench = Bench::new(PASSWORD);
            bench.engines.hash = HashRuns(runs);
            assert_eq!(bench.commit(&station), "taken");
            bench.compute();
            assert_eq!(bench.replies(), "1: commit 1", "{method:?} behind {runs}");
            assert_eq!(bench.places(), ["free", "free"]);
            assert_eq!(bench.responder.counts().engine_stops, 1);
            bench.engines.hash = HashRuns(usize::MAX);
            bench.authenticate(&station);
        }
        let mut bench = Bench::new(PASSWORD);
        bench.engines.hash = HashRuns(hashed);
        assert_eq!(bench.commit(&station), "taken");
        bench.compute();
        assert_eq!(bench.places(), ["committed", "free"], "all its hashes");
    }
}

/// A Confirm that was not read, or whose answer was not made, is dropped: nothing is answered or counted
/// against the station, whose next one is accepted.
#[test]
fn a_stop_at_a_confirm_drops_it_alone() {
    let station = Station::new(1, SaePwe::HashToElement, PASSWORD);
    let mut bench = Bench::new(PASSWORD);
    bench.commit(&station);
    bench.compute();
    let ours = bench.responder.reply().unwrap();
    let confirm = station
        .keys(ours.body.as_bytes())
        .own_confirm(1, &mut software())
        .done();
    for runs in [0, 1] {
        bench.engines.hash = HashRuns(runs);
        assert_eq!(bench.confirm_word(&station, &confirm), "Engine");
        assert_eq!(bench.replies(), "");
        assert_eq!(bench.places(), ["committed", "free"]);
        assert_eq!(bench.responder.counts(), SaeCounts::default());
    }
    bench.engines.hash = HashRuns(usize::MAX);
    assert_eq!(bench.confirm_word(&station, &confirm), "accepted");
}

/// Without an engine no token is made and none is proven: the Commit is dropped, and no place is
/// taken.
#[test]
fn a_stop_at_a_token_drops_the_commit() {
    let mut bench = Bench::new(PASSWORD);
    for last in 1..=PLACES as u8 {
        bench.commit(&Station::new(last, SaePwe::HashToElement, PASSWORD));
    }
    let places = bench.places();
    let newcomer = Station::new(9, SaePwe::HashToElement, PASSWORD);
    let token = bench
        .tokens
        .issue(
            Eui48::new(newcomer.address),
            at(bench.now),
            bench.responder.policy.token_period,
            &mut software(),
        )
        .done();
    bench.engines.hash = HashRuns(0);
    assert_eq!(bench.commit(&newcomer), "Engine", "none is issued");
    assert_eq!(bench.commit_with(&newcomer, Some(&token)), "Engine");
    assert_eq!((bench.places(), bench.replies()), (places, String::new()));
}

/// A station that did not hear our Commit repeats its own: ours goes again
/// and nothing is computed, so its Confirm to the first one finds the keys.
#[test]
fn a_repeated_commit_is_answered_by_the_same_one_and_nothing_is_computed() {
    for method in METHODS {
        let station = Station::new(1, method, PASSWORD);
        let mut bench = Bench::new(PASSWORD);
        bench.commit(&station);
        bench.compute();
        let ours = bench.responder.reply().unwrap();
        let until = bench.responder.deadline();
        bench.curve = Curve::new(None);
        bench.now += 1;
        assert_eq!(bench.commit(&station), "taken");
        assert_eq!(bench.places(), ["committed", "free"]);
        assert_eq!(bench.responder.deadline(), until, "nor does it wait longer");
        bench.compute();
        assert!(bench.curve.asked.is_empty());
        let keys = station.keys(ours.body.as_bytes());
        let received = bench.confirm_word(&station, &keys.own_confirm(1, &mut software()).done());
        assert_eq!(received, "accepted");
        // Our Confirm goes; the Commit is owed to nobody any more.
        assert_eq!(bench.replies(), "1: confirm 0");
    }
}

/// A station that begins anew has another Commit: ours serves again, and only
/// the keys are computed.
#[test]
fn another_commit_of_a_station_is_answered_by_the_same_one() {
    for method in METHODS {
        let first = Station::new(1, method, PASSWORD);
        let mut station = Station::new(9, method, PASSWORD);
        // Its other random numbers, from the same address.
        station.address = first.address;
        station.commit = Station::with_secrets(first.address, 0x29, method, PASSWORD);
        for stop in [None, Some(0), Some(1), Some(2), Some(3)] {
            let mut bench = Bench::new(PASSWORD);
            bench.commit(&first);
            bench.compute();
            let ours = bench.responder.reply().unwrap();
            bench.curve = Curve::new(stop);
            assert_eq!(bench.commit(&station), "taken");
            assert_eq!(bench.places(), ["waiting", "free"]);
            bench.compute();
            match stop {
                None => {
                    assert_eq!(bench.curve.asked, REPEATED);
                    assert_eq!(bench.responder.reply(), Some(ours));
                    let keys = station.keys(ours.body.as_bytes());
                    let received =
                        bench.confirm_word(&station, &keys.own_confirm(1, &mut software()).done());
                    assert_eq!(received, "accepted");
                }
                Some(stop) => {
                    assert_eq!(bench.curve.asked, REPEATED[..=stop]);
                    assert_eq!(bench.replies(), "1: commit 1");
                    assert_eq!(bench.places(), ["free", "free"]);
                }
            }
        }
    }
}

/// A bench whose station has our Commit and begins anew: the new Commit, and the keys that it makes of the first copy
/// of ours.
fn begun_anew(method: SaePwe) -> (Bench, Station, SaeKeys) {
    let first = Station::new(1, method, PASSWORD);
    let mut bench = Bench::new(PASSWORD);
    bench.commit(&first);
    bench.compute();
    let ours = bench.responder.reply().unwrap();
    let station = Station {
        commit: Station::with_secrets(first.address, 0x29, method, PASSWORD),
        ..first
    };
    assert_eq!(bench.commit(&station), "taken");
    let keys = station.keys(ours.body.as_bytes());
    (bench, station, keys)
}

/// Compute to the end, and hear `confirm` before the operation of this number, or while it is out.
fn hears_at(bench: &mut Bench, station: &Station, confirms: &[(usize, bool, &[u8])]) {
    for (operation, _) in REPEATED.iter().enumerate() {
        for (at, out, confirm) in confirms {
            if (*at, *out) == (operation, false) {
                assert_eq!(bench.confirm_word(station, confirm), "taken");
            }
        }
        let asked = bench.responder.operation(&bench.credential).unwrap();
        let completion = bench.curve.run(asked);
        for (at, out, confirm) in confirms {
            if (*at, *out) == (operation, true) {
                assert_eq!(bench.confirm_word(station, confirm), "taken");
            }
        }
        bench.complete(completion);
    }
}

/// A station that begins anew may answer the first copy of our Commit before we have the keys. Its Confirm is kept, in
/// every place of the computation, and accepts it as the keys are there, with no frame of its more.
#[test]
fn a_confirm_that_comes_before_the_keys_is_read_with_them() {
    for method in METHODS {
        for operation in 0..REPEATED.len() {
            for out in [false, true] {
                let (mut bench, station, keys) = begun_anew(method);
                let confirm = keys.own_confirm(1, &mut software()).done();
                assert!(bench.responder.read_early(at(0), &mut software()).is_none());
                hears_at(&mut bench, &station, &[(operation, out, &confirm)]);
                let proven = bench
                    .responder
                    .read_early(at(0), &mut software())
                    .expect("it verifies");
                assert_eq!(proven.heard(), HEARD);
                let accepted = proven.admitted();
                assert_eq!(accepted.pmk.as_bytes(), keys.pmk().as_bytes());
                // Our Confirm is all that the station waits for.
                let ours = bench.responder.reply().unwrap();
                assert_eq!(ours.transaction, AuthenticationTransaction::SAE_CONFIRM);
                assert_eq!(
                    keys.verify_peer_confirm(ours.body.as_bytes(), &mut software()),
                    Ok(1)
                );
                assert!(bench.responder.reply().is_none());
                assert!(
                    bench.responder.read_early(at(0), &mut software()).is_none(),
                    "once"
                );
            }
        }
    }
}

/// Anybody can send a Confirm, and the last that came has the place. A stranger's that took it from the station's own
/// ends the attempt as a lost one does: nobody is told anything, our Commit goes again, and the exchange waits for its
/// time. The station's own that comes last, or behind the keys, still accepts it.
#[test]
fn a_strangers_confirm_in_the_place_of_the_stations_ends_nothing() {
    let nothing = [0; SAE_CONFIRM_LEN];
    for method in METHODS {
        let (mut bench, station, keys) = begun_anew(method);
        let own = keys.own_confirm(1, &mut software()).done();
        hears_at(
            &mut bench,
            &station,
            &[(1, false, &own), (2, true, &nothing)],
        );
        assert!(bench.responder.read_early(at(0), &mut software()).is_none());
        assert_eq!(bench.responder.counts().wrong_confirms, 1);
        let commit = format!("1: commit {}", method_status(method).value());
        assert_eq!(bench.replies(), commit);
        assert_eq!(bench.places(), ["committed", "free"]);
        assert_eq!(bench.confirm_word(&station, &own), "accepted");

        let (mut bench, station, _) = begun_anew(method);
        hears_at(
            &mut bench,
            &station,
            &[(1, false, &own), (2, true, &nothing)],
        );
        assert!(bench.responder.read_early(at(0), &mut software()).is_none());
        bench.now = POLICY.kept.get().as_micros();
        bench.responder.settle(at(bench.now));
        assert_eq!(bench.places(), ["free", "free"]);

        let (mut bench, station, keys) = begun_anew(method);
        let own = keys.own_confirm(1, &mut software()).done();
        hears_at(
            &mut bench,
            &station,
            &[(1, false, &nothing), (2, true, &own)],
        );
        assert!(bench.responder.read_early(at(0), &mut software()).is_some());
    }
}

/// A Confirm to the pair before the last Commit is of no use for the next one, and what is no Confirm is not kept.
#[test]
fn a_kept_confirm_is_of_its_pair_alone() {
    let (mut bench, station, keys) = begun_anew(SaePwe::HashToElement);
    let confirm = keys.own_confirm(1, &mut software()).done();
    assert_eq!(bench.confirm_word(&station, &confirm[..9]), "State");
    assert_eq!(bench.confirm_word(&station, &confirm), "taken");
    let again = Station {
        commit: Station::with_secrets(station.address, 0x31, station.method, PASSWORD),
        ..station
    };
    assert_eq!(bench.commit(&again), "taken");
    bench.compute();
    assert!(bench.responder.read_early(at(0), &mut software()).is_none());
    assert_eq!(bench.responder.counts().wrong_confirms, 0);
}

/// Our Commit goes when the keys are there, by both methods: before that
/// nothing is said, a Confirm answers nothing, and one that comes in the same
/// moment as our Commit goes is taken.
#[test]
fn our_commit_waits_for_the_keys_and_a_confirm_at_any_point_harms_nothing() {
    for method in METHODS {
        let station = Station::new(1, method, PASSWORD);
        let operations = sequence(method).len();
        let mut bench = Bench::new(PASSWORD);
        bench.commit(&station);
        for operation in 0..operations {
            assert!(bench.responder.reply().is_none(), "{operation}");
            assert_eq!(bench.confirm_word(&station, &[7; SAE_CONFIRM_LEN]), "State");
            // While the operation is out too.
            let asked = bench.responder.operation(&bench.credential).unwrap();
            let completion = bench.curve.run(asked);
            assert_eq!(bench.confirm_word(&station, &[7; SAE_CONFIRM_LEN]), "State");
            assert!(bench.responder.reply().is_none(), "{operation}");
            bench.complete(completion);
        }
        assert_eq!(bench.places(), ["committed", "free"]);
        // The station computes in no time: nothing of ours comes between.
        let ours = bench.responder.reply().expect("our Commit goes now");
        let keys = station.keys(ours.body.as_bytes());
        assert_eq!(
            bench.confirm_word(&station, &keys.own_confirm(1, &mut software()).done()),
            "accepted"
        );
        // Another one takes nearly all the time an exchange is kept.
        let mut bench = Bench::new(PASSWORD);
        bench.commit(&station);
        bench.compute();
        let ours = bench.responder.reply().unwrap();
        bench.now += POLICY.kept.get().as_micros() - 1;
        bench.responder.settle(at(bench.now));
        let keys = station.keys(ours.body.as_bytes());
        assert_eq!(
            bench.confirm_word(&station, &keys.own_confirm(1, &mut software()).done()),
            "accepted"
        );
    }
}

#[test]
fn by_the_other_method_our_commit_is_computed_anew() {
    // By the other method it is another exchange: ours is computed anew.
    let mut bench = Bench::new(PASSWORD);
    bench.commit(&Station::new(1, SaePwe::HashToElement, PASSWORD));
    bench.compute();
    let other = Station::new(1, SaePwe::HuntingAndPecking, PASSWORD);
    bench.replies();
    bench.curve = Curve::new(None);
    bench.authenticate(&other);
    assert_eq!(bench.curve.asked, sequence(SaePwe::HuntingAndPecking));
    // The same numbers by the other method are another exchange as well, and
    // no repeat of this one.
    let station = Station::new(1, SaePwe::HashToElement, PASSWORD);
    let mut bench = Bench::new(PASSWORD);
    bench.commit(&station);
    bench.compute();
    bench.replies();
    let received = bench.receive(
        station.address,
        AuthenticationTransaction::SAE_COMMIT,
        method_status(SaePwe::HuntingAndPecking),
        SaeBody::commit(&station.commit.values()).as_bytes(),
    );
    assert_eq!(words(received), "taken");
    assert_eq!(bench.places(), ["waiting", "free"]);
}

/// Given up at each operation in turn: its place is free at once, and the completion says nothing to the
/// exchanges that began since. None of them has an operation out, for whoever asks has no right to yet.
#[test]
fn an_exchange_given_up_is_gone_and_its_completion_says_nothing() {
    for method in METHODS {
        let station = Station::new(1, method, PASSWORD);
        let others = [2, 3].map(|of| Station::new(of, SaePwe::HashToElement, PASSWORD));
        for given_up in 0..sequence(method).len() {
            let mut bench = Bench::new(PASSWORD);
            bench.commit(&station);
            for _ in 0..given_up {
                assert!(bench.step());
            }
            bench.replies();
            let operation = bench.responder.operation(&bench.credential).unwrap();
            let completion = bench.curve.run(operation);
            assert!(bench.responder.computing());
            // Its client's association gives nothing of it up.
            bench.responder.associated(address(station.address));
            assert_eq!(bench.places(), ["computing", "free"]);
            bench.responder.stop();
            assert_eq!(bench.places(), ["free", "free"]);
            assert!(!bench.responder.computing());
            for other in &others {
                assert_eq!(bench.commit(other), "taken");
            }
            bench.complete(completion);
            assert_eq!(bench.places(), ["waiting", "waiting"]);
            assert_eq!(bench.replies(), "");
            assert_eq!(bench.responder.counts(), SaeCounts::default());
            bench.compute();
            assert_eq!(bench.places(), ["committed", "committed"]);
        }
    }
}

#[test]
fn a_stop_frees_every_exchange_that_has_nothing_on_its_way() {
    let mut bench = Bench::new(PASSWORD);
    let first = Station::new(1, SaePwe::HashToElement, PASSWORD);
    bench.commit(&first);
    bench.compute();
    bench.commit(&Station::new(2, SaePwe::HashToElement, PASSWORD));
    assert_eq!(bench.places(), ["committed", "waiting"]);
    bench.responder.stop();
    assert_eq!(bench.places(), ["free", "free"]);
    assert!(!bench.responder.computing());
    assert_eq!(bench.replies(), "");
    // An operation that is owed and not handed out is nobody's either.
    bench.commit(&first);
    assert!(bench.step());
    assert_eq!(bench.places(), ["computing", "free"]);
    bench.responder.stop();
    assert_eq!(bench.places(), ["free", "free"]);
}

/// The station's data decides, before anything else is computed.
#[test]
fn a_bad_commit_costs_a_comparison_or_one_check_and_is_told_why() {
    let station = Station::new(1, SaePwe::HashToElement, PASSWORD);
    let good = SaeBody::commit(&station.commit.values());
    let good = good.as_bytes();
    let changed = |change: &dyn Fn(&mut Vec<u8>)| {
        let mut body = good.to_vec();
        change(&mut body);
        body
    };
    let scalar = |last: u8| {
        changed(&|body| {
            body[2..34].fill(0);
            body[33] = last;
        })
    };
    // (the body, the status told, the operations asked, bad points).
    for (body, status, asked, bad) in [
        (changed(&|body| body[0] = 20), 77, 0, 0),
        (changed(&|body| body.truncate(97)), 1, 0, 0),
        (Vec::new(), 1, 0, 0),
        // It names a password, and ours has no name: nothing is computed, by either method.
        (
            changed(&|body| body.extend(b"\xff\x06\x21guest")),
            123,
            0,
            0,
        ),
        (scalar(0), 1, 0, 0),
        (scalar(1), 1, 0, 0),
        (changed(&|body| body[2..34].fill(0xff)), 1, 0, 0),
        // A coordinate from p on, and a point off the curve.
        (changed(&|body| body[34..66].fill(0xff)), 1, 0, 0),
        (changed(&|body| body[97] ^= 1), 1, 1, 1),
    ] {
        let mut bench = Bench::new(PASSWORD);
        assert_eq!(bench.commit_body(&station, &body), "taken");
        bench.compute();
        assert_eq!(bench.curve.asked.len(), asked, "{status}");
        if status == 77 {
            // The refusal names the group it is about.
            let reply = bench.responder.reply().unwrap();
            assert_eq!(reply.status, StatusCode::UNSUPPORTED_FINITE_CYCLIC_GROUP);
            assert_eq!(reply.body.as_bytes(), [20, 0]);
            assert_eq!(bench.commit_body(&station, &body), "taken");
        }
        assert_eq!(bench.replies(), format!("1: commit {status}"));
        assert_eq!(bench.places(), ["free", "free"]);
        assert_eq!(
            bench.responder.counts(),
            SaeCounts {
                bad_points: bad,
                ..SaeCounts::default()
            }
        );
    }
}

/// A station that knows the password can send the element opposite to our
/// product: the shared secret would be infinity.
#[test]
fn an_element_that_makes_the_secret_infinity_is_a_bad_point() {
    use oer_portable_crypto_contracts_engine::curve::{
        FieldElement, Multiply, Point, Request, Scalar, Step,
    };
    struct Times<'s>(&'s Scalar, &'s Point);
    impl Step for Times<'_> {
        type Kind = Multiply;
        type Lent<'a>
            = ()
        where
            Self: 'a;
        fn ask<'a, A>(&'a self, (): (), by: &A) -> Request<'a, A, Multiply> {
            Request::multiply(by, self.0, self.1)
        }
    }
    let mut bench = Bench::new(PASSWORD);
    let station = Station::new(1, SaePwe::HashToElement, PASSWORD);
    // The element -(scalar * PWE), by the engine itself.
    let asker = ResponderAsker(());
    let multiplier = super::super::numbers::token_multiplier(
        Eui48::new(AP),
        Eui48::new(station.address),
        &mut software(),
    )
    .done();
    let product = |scalar: &Scalar, point: &Point| {
        let times = Times(scalar, point);
        oer_portable_crypto_software_curve::run(times.ask((), &asker).into_operation())
            .answer(&times)
            .unwrap()
    };
    let pwe = product(&multiplier, bench.credential.token.point());
    let mut values = station.commit.values();
    let opposite = product(&Scalar::new(&values.scalar).unwrap(), &pwe).negated();
    values.element[..32].copy_from_slice(opposite.x().octets());
    values.element[32..].copy_from_slice(opposite.y().octets());
    let (x, _) = element_coordinates(&values.element).unwrap();
    assert!(FieldElement::new(x).is_some());
    assert_eq!(
        bench.commit_body(&station, SaeBody::commit(&values).as_bytes()),
        "taken"
    );
    bench.compute();
    assert_eq!(
        bench.curve.asked,
        ["check", "multiply", "multiply", "multiply", "add"]
    );
    assert_eq!(bench.replies(), "1: commit 1");
    assert_eq!(bench.responder.counts().bad_points, 1);
}

/// A station that offered other groups first names them, and the keyseed's
/// salt is their list, whatever its length.
#[test]
fn the_groups_a_station_was_refused_before_are_the_keyseed_s_salt() {
    use p256::elliptic_curve::point::AffineCoordinates;
    for groups in [&[20_u8, 0][..], &[21, 0, 20, 0], &[7; 100]] {
        let mut bench = Bench::new(PASSWORD);
        let station = Station::new(1, SaePwe::HashToElement, PASSWORD);
        let mut body = SaeBody::commit(&station.commit.values())
            .as_bytes()
            .to_vec();
        body.extend([255, u8::try_from(groups.len()).unwrap() + 1, 92]);
        body.extend(groups);
        assert_eq!(bench.commit_body(&station, &body), "taken");
        bench.compute();
        let ours = bench.responder.reply().unwrap();
        // The station's side, written out: its secret, and HKDF-Extract under
        // the groups.
        let theirs = SaeOfferedCommit::parse(ours.body.as_bytes(), SaePwe::HashToElement)
            .unwrap()
            .values;
        let scalar = super::super::whole::scalar_from(&theirs.scalar).unwrap();
        let element = super::super::whole::peer_element(&theirs.element).unwrap();
        let secret = ((station.commit.pwe.0 * scalar) + element) * station.commit.rand;
        let mut salt = [0; 64];
        if groups.len() > 64 {
            use sha2::Digest;
            salt[..32].copy_from_slice(&sha2::Sha256::digest(groups));
        } else {
            salt[..groups.len()].copy_from_slice(groups);
        }
        let k: [u8; 32] = secret.to_affine().x().into();
        let keys = SaeKeys::derive(
            &super::super::KeyseedSalt(salt),
            &k,
            (
                &engine_scalar(station.commit.own_scalar),
                &engine_scalar(scalar),
            ),
            (station.commit.values(), theirs),
            &mut software(),
        )
        .done();
        let received = bench.confirm_word(&station, &keys.own_confirm(1, &mut software()).done());
        assert_eq!(received, "accepted", "{groups:?}");
        // Under zeros it would be another key.
        let other = station.keys(ours.body.as_bytes());
        assert_ne!(other.pmk().as_bytes(), keys.pmk().as_bytes());
    }
}

#[test]
fn a_confirm_counts_only_for_the_keys_that_are_there() {
    let mut bench = Bench::new(PASSWORD);
    let station = Station::new(1, SaePwe::HashToElement, PASSWORD);
    let nothing = [0; SAE_CONFIRM_LEN];
    assert_eq!(bench.confirm_word(&station, &nothing), "State");
    bench.commit(&station);
    assert_eq!(bench.confirm_word(&station, &nothing), "State");
    bench.step();
    assert_eq!(bench.confirm_word(&station, &nothing), "State");
    bench.compute();
    let ours = bench.responder.reply().unwrap();
    // A wrong one and a cut one change nothing.
    assert_eq!(bench.confirm_word(&station, &nothing), "taken");
    assert_eq!(bench.replies(), "1: confirm 15");
    assert_eq!(bench.confirm_word(&station, &nothing[..9]), "taken");
    assert_eq!(bench.replies(), "1: confirm 1");
    assert_eq!(bench.responder.counts().wrong_confirms, 1);
    assert_eq!(bench.places(), ["committed", "free"]);
    let keys = station.keys(ours.body.as_bytes());
    assert_eq!(
        bench.confirm_word(&station, &keys.own_confirm(7, &mut software()).done()),
        "accepted"
    );
    let first = bench.responder.reply().unwrap();
    // Ours answers any later one, unchecked, and accepts nobody again.
    for later in [keys.own_confirm(8, &mut software()).done(), nothing] {
        assert_eq!(bench.confirm_word(&station, &later), "taken");
        assert_eq!(bench.responder.reply(), Some(first));
    }
    assert_eq!(bench.responder.counts().wrong_confirms, 1);
}

/// Another password ends at the Confirm, and as nobody's stop.
#[test]
fn a_station_with_another_password_fails_at_its_confirm() {
    for method in METHODS {
        let mut bench = Bench::new(PASSWORD);
        let station = Station::new(1, method, b"another password");
        bench.commit(&station);
        bench.compute();
        let ours = bench.responder.reply().unwrap();
        let keys = station.keys(ours.body.as_bytes());
        assert_eq!(
            bench.confirm_word(&station, &keys.own_confirm(1, &mut software()).done()),
            "taken"
        );
        assert_eq!(bench.replies(), "1: confirm 15");
        assert_eq!(
            bench.responder.counts(),
            SaeCounts {
                wrong_confirms: 1,
                ..SaeCounts::default()
            }
        );
    }
}

#[test]
fn a_reflected_commit_and_a_repeated_accepted_scalar_begin_nothing() {
    let mut bench = Bench::new(PASSWORD);
    let station = Station::new(1, SaePwe::HashToElement, PASSWORD);
    bench.commit(&station);
    // While it computes nothing of ours is said, and nothing begins.
    bench.step();
    assert_eq!(bench.commit(&station), "State", "it is computed");
    bench.compute();
    let ours = bench.responder.reply().unwrap();
    assert_eq!(
        bench.commit_body(&station, ours.body.as_bytes()),
        "Reflected"
    );
    let keys = station.keys(ours.body.as_bytes());
    bench.confirm_word(&station, &keys.own_confirm(1, &mut software()).done());
    bench.replies();
    assert_eq!(bench.commit(&station), "taken");
    assert_eq!(bench.replies(), "1: commit 1");
    assert_eq!(bench.places(), ["accepted", "free"]);
    // A refusal of the station's proposes nothing.
    let refused = bench.receive(
        station.address,
        AuthenticationTransaction::SAE_COMMIT,
        StatusCode::UNSPECIFIED_FAILURE,
        &[],
    );
    assert_eq!(words(refused), "NotServed");
}

/// A Commit with one of our two values and another beside it fails the exchange: it is refused,
/// from the exchange's own place, also while another station's refusal is owed; then its place is
/// free.
#[test]
fn a_commit_with_one_of_our_two_values_fails_its_exchange() {
    for (ours_first, owed) in [(true, false), (false, false), (true, true), (false, true)] {
        let mut bench = Bench::new(PASSWORD);
        let station = Station::new(1, SaePwe::HashToElement, PASSWORD);
        bench.commit(&station);
        bench.compute();
        let ours = bench.responder.reply().unwrap().body.as_bytes().to_vec();
        let mut body = [0; SAE_COMMIT_LEN];
        let values = station.commit.values();
        let length = values
            .encode(
                oer_protocols_ieee80211_wire::sae::SaeCommitBeside::nameless(station.method, None),
                &mut body,
            )
            .unwrap()
            .len();
        let theirs = body[..length].to_vec();
        // The group, the scalar and the element.
        let (scalar, element) = (2..34, 34..98);
        let mut half = theirs.clone();
        let taken = if ours_first { scalar } else { element };
        half[taken.clone()].copy_from_slice(&ours[taken]);
        if owed {
            let another = Station::new(2, SaePwe::HuntingAndPecking, PASSWORD);
            let group: u16 = 20;
            let mut unserved = [0; SAE_COMMIT_LEN];
            unserved[..2].copy_from_slice(&group.to_le_bytes());
            assert_eq!(bench.commit_body(&another, &unserved), "taken");
        }
        assert_eq!(bench.commit_body(&station, &half), "taken");
        let replies = bench.replies();
        assert!(replies.contains("1: commit 1"), "{replies}");
        assert_eq!(replies.contains("2: commit 77"), owed, "{replies}");
        assert_eq!(bench.places(), ["free", "free"]);
    }
}

/// The token a station was given in the reply that is owed.
fn token(bench: &mut Bench, method: SaePwe) -> Vec<u8> {
    let reply = bench.responder.reply().unwrap();
    assert_eq!(reply.status, StatusCode::ANTI_CLOGGING_TOKEN_REQUIRED);
    anti_clogging_token(reply.body.as_bytes(), method)
        .unwrap()
        .to_vec()
}

/// From the policy's number of open exchanges on a Commit needs a token; one
/// with a token takes the place of the exchange that awaits its Confirm
/// longest, never of one that computes.
#[test]
fn a_flood_needs_tokens_and_takes_only_places_that_wait_for_a_confirm() {
    for method in METHODS {
        let mut bench = Bench::new(PASSWORD);
        let stations = [1, 2, 3, 4].map(|last| Station::new(last, method, PASSWORD));
        for station in &stations[..2] {
            bench.now += 1;
            assert_eq!(bench.commit(station), "taken");
        }
        assert_eq!(bench.places(), ["waiting", "waiting"]);
        assert_eq!(bench.commit(&stations[2]), "taken");
        let proof = token(&mut bench, method);
        // A forged one, and one of another station, are dropped.
        let mut forged = proof.clone();
        forged[31] ^= 1;
        assert_eq!(bench.commit_with(&stations[2], Some(&forged)), "Token");
        assert_eq!(bench.commit_with(&stations[3], Some(&proof)), "Token");
        // Nobody awaits a Confirm: no place, whatever the token.
        assert_eq!(bench.commit_with(&stations[2], Some(&proof)), "taken");
        assert_eq!(bench.replies(), "3: commit 17");
        // It is good again, in its period and the next one.
        let period = 60_000_000;
        for (now, expected) in [
            (0, "taken"),
            (2 * period - 1, "taken"),
            (2 * period, "Token"),
        ] {
            let before = core::mem::replace(&mut bench.now, now);
            assert_eq!(
                bench.commit_with(&stations[2], Some(&proof)),
                expected,
                "{now}"
            );
            bench.replies();
            bench.now = before;
        }
        // The present stations need none: a repeat takes its own place.
        assert_eq!(bench.commit(&stations[1]), "taken");
        bench.compute();
        assert_eq!(bench.places(), ["committed", "committed"]);
        let status = method_status(method).value();
        assert_eq!(
            bench.replies(),
            format!("1: commit {status}, 2: commit {status}")
        );
        assert_eq!(bench.commit(&stations[2]), "taken");
        let proof = token(&mut bench, method);
        assert_eq!(bench.commit_with(&stations[2], Some(&proof)), "taken");
        // The first one, whose Confirm is awaited longest, gave way.
        let place = |bench: &Bench, station: &Station| {
            bench.responder.place_of(address(station.address)).is_some()
        };
        assert!(!place(&bench, &stations[0]));
        assert!(place(&bench, &stations[1]));
        // Nothing of its exchange serves the one that took its place.
        bench.curve = Curve::new(None);
        bench.compute();
        assert_eq!(bench.curve.asked, sequence(method));
        let ours = bench.responder.reply().unwrap();
        let keys = stations[2].keys(ours.body.as_bytes());
        let received =
            bench.confirm_word(&stations[2], &keys.own_confirm(1, &mut software()).done());
        assert_eq!(received, "accepted");
    }
}

/// An exchange whose Confirm did not verify counts no longer among the open ones, and its own station
/// may still finish it: a forged Confirm ends nobody's exchange.
#[test]
fn a_wrong_confirm_leaves_the_exchange_and_the_open_ones_count_without_it() {
    let mut bench = Bench::new(PASSWORD);
    bench.responder.policy.open = 1;
    let [first, second] = [1, 2].map(|last| Station::new(last, SaePwe::HashToElement, PASSWORD));
    bench.commit(&first);
    bench.compute();
    let ours = bench.responder.reply().unwrap();
    // It is open: a newcomer is asked for a token.
    bench.commit(&second);
    assert_eq!(bench.replies(), "2: commit 76");
    // What is no Confirm changes nothing of that.
    bench.confirm_word(&first, &[0; 9]);
    assert_eq!(bench.replies(), "1: confirm 1");
    bench.commit(&second);
    assert_eq!(bench.replies(), "2: commit 76");
    bench.confirm_word(&first, &[0; SAE_CONFIRM_LEN]);
    assert_eq!(bench.replies(), "1: confirm 15");
    bench.commit(&second);
    assert_eq!(bench.replies(), "");
    assert_eq!(bench.places(), ["committed", "waiting"]);
    let confirm = first
        .keys(ours.body.as_bytes())
        .own_confirm(1, &mut software())
        .done();
    assert_eq!(bench.confirm_word(&first, &confirm), "accepted");
}

/// Below the policy's number of open exchanges and without a free place a
/// Commit needs a token too: an accepted exchange is not open, and it keeps
/// its place.
#[test]
fn without_a_free_place_a_commit_below_the_threshold_needs_a_token() {
    let mut bench = Bench::new(PASSWORD);
    let stations = [1, 2, 3].map(|last| Station::new(last, SaePwe::HashToElement, PASSWORD));
    bench.authenticate(&stations[0]);
    bench.commit(&stations[1]);
    bench.compute();
    bench.replies();
    assert_eq!(bench.places(), ["accepted", "committed"]);
    assert_eq!(bench.commit(&stations[2]), "taken");
    assert_eq!(bench.replies(), "3: commit 76");
    assert_eq!(bench.places(), ["accepted", "committed"]);
}

/// The station knows the password, and the access point has no place for it:
/// its Confirm is refused, and its exchange is over.
#[test]
fn a_proven_station_without_a_place_is_told_so_and_one_let_go_asks_again() {
    let mut bench = Bench::new(PASSWORD);
    let station = Station::new(1, SaePwe::HashToElement, PASSWORD);
    bench.commit(&station);
    bench.compute();
    let ours = bench.responder.reply().unwrap();
    let confirm = station
        .keys(ours.body.as_bytes())
        .own_confirm(1, &mut software())
        .done();
    let SaeReceived::Proven(proven) = bench.confirm(&station, &confirm) else {
        panic!("the station's Confirm verifies");
    };
    drop(proven);
    assert_eq!(bench.replies(), "");
    assert_eq!(bench.places(), ["committed", "free"]);
    let SaeReceived::Proven(proven) = bench.confirm(&station, &confirm) else {
        panic!("the station's Confirm verifies again");
    };
    proven.no_place();
    assert_eq!(bench.replies(), "1: confirm 17");
    assert_eq!(bench.places(), ["free", "free"]);
}

#[test]
fn a_refusal_needs_its_place_and_our_commit_random_numbers() {
    let mut bench = Bench::new(PASSWORD);
    let stations = [1, 2, 3, 4].map(|last| Station::new(last, SaePwe::HashToElement, PASSWORD));
    bench.commit(&stations[0]);
    bench.commit(&stations[1]);
    assert_eq!(bench.commit(&stations[2]), "taken");
    assert_eq!(bench.commit(&stations[3]), "ReplyBusy");
    assert_eq!(bench.replies(), "3: commit 76");
    // Without random numbers our Commit is not made: status 1, no stop.
    bench.random = Random::Spent;
    bench.compute();
    assert_eq!(bench.replies(), "1: commit 1, 2: commit 1");
    assert_eq!(
        bench.responder.counts(),
        SaeCounts {
            no_random: 2,
            ..SaeCounts::default()
        }
    );
}

#[test]
fn an_exchange_that_does_not_go_on_ends_in_time() {
    let mut bench = Bench::new(PASSWORD);
    let station = Station::new(1, SaePwe::HashToElement, PASSWORD);
    assert_eq!(bench.responder.deadline(), None);
    bench.commit(&station);
    assert_eq!(bench.responder.deadline(), None, "a computation ends");
    bench.now = 1_000;
    bench.compute();
    let kept = POLICY.kept.get().as_micros();
    assert_eq!(bench.responder.deadline(), Some(at(1_000 + kept)));
    let ours = bench.responder.reply().unwrap();
    let keys = station.keys(ours.body.as_bytes());
    bench.now = 5_000;
    bench.confirm_word(&station, &keys.own_confirm(1, &mut software()).done());
    assert_eq!(bench.responder.deadline(), Some(at(5_000 + kept)));
    bench.responder.settle(at(4_999 + kept));
    assert_eq!(bench.places(), ["accepted", "free"]);
    bench.responder.settle(at(5_000 + kept));
    assert_eq!(bench.places(), ["free", "free"]);
}

/// The Commits that wait are computed in the order they came, each to its
/// end, with one operation out at a time.
#[test]
fn exchanges_are_computed_one_after_another_in_their_order() {
    let mut bench = Bench::new(PASSWORD);
    let first = Station::new(1, SaePwe::HashToElement, PASSWORD);
    let second = Station::new(2, SaePwe::HashToElement, PASSWORD);
    bench.now = 2;
    bench.commit(&first);
    // The second place's Commit came earlier.
    bench.now = 1;
    bench.commit(&second);
    let operations = sequence(SaePwe::HashToElement).len();
    for _ in 0..operations {
        assert_eq!(bench.places()[0], "waiting");
        assert!(bench.step());
    }
    assert_eq!(bench.places(), ["waiting", "committed"]);
    let operation = bench.responder.operation(&bench.credential).unwrap();
    let completion = bench.curve.run(operation);
    assert!(bench.responder.operation(&bench.credential).is_none());
    bench.complete(completion);
    bench.compute();
    assert_eq!(bench.places(), ["committed", "committed"]);
}

/// Received bytes in every place an exchange can be in.
fn never_panics(count: usize) {
    let station = Station::new(1, SaePwe::HashToElement, PASSWORD);
    let mut commit = [0; SAE_COMMIT_LEN + 35];
    let length = station
        .commit
        .values()
        .encode(
            oer_protocols_ieee80211_wire::sae::SaeCommitBeside::nameless(
                station.method,
                Some(&[7; 32]),
            ),
            &mut commit,
        )
        .unwrap()
        .len();
    let plain = SaeBody::commit(&station.commit.values());
    let mut bench = Bench::new(PASSWORD);
    bench.commit(&Station::new(2, SaePwe::HashToElement, PASSWORD));
    bench.compute();
    let mut last = 0_u8;
    oer_protocols_ieee80211_wire::fuzz::inputs(
        &[&commit[..length], plain.as_bytes(), &[1; SAE_CONFIRM_LEN]],
        count,
        160,
        |bytes| {
            last = last.wrapping_add(1);
            for (transaction, status) in [
                (AuthenticationTransaction::SAE_COMMIT, StatusCode::SUCCESS),
                (
                    AuthenticationTransaction::SAE_COMMIT,
                    StatusCode::SAE_HASH_TO_ELEMENT,
                ),
                (AuthenticationTransaction::SAE_CONFIRM, StatusCode::SUCCESS),
            ] {
                bench.receive([2, 0, 0, 0, 0, last % 4], transaction, status, bytes);
            }
            // One in sixteen is computed with, too.
            if last.is_multiple_of(16) {
                bench.compute();
            }
            bench.replies();
        },
    );
}

#[test]
fn received_sae_never_panics() {
    never_panics(oer_protocols_ieee80211_wire::fuzz::QUICK / 10);
}

#[test]
#[ignore = "the full run"]
fn received_sae_never_panics_full() {
    never_panics(oer_protocols_ieee80211_wire::fuzz::FULL / 10);
}

#[test]
fn the_sizes_of_an_exchange() {
    use core::mem::size_of;
    std::println!(
        "exchange {}, computing {}, committed keys {}, own commit {}, responder of 4 {}",
        size_of::<Exchange>(),
        size_of::<Computing>(),
        size_of::<SaeKeys>(),
        size_of::<OwnCommit>(),
        size_of::<SaeResponder<'_, 4>>() + size_of::<SaeRoom<4>>(),
    );
    // The Confirm that came before the keys lies beside them until it is read.
    let committed = size_of::<SaeKeys>() + size_of::<OwnCommit>() + size_of::<EarlyConfirm>();
    let largest = size_of::<Computing>().max(committed);
    assert!(size_of::<Exchange>() <= largest + 40);
}
