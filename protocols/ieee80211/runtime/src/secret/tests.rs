extern crate std;

use super::*;

use core::num::NonZeroU16;
use core::pin::{Pin, pin};
use core::sync::atomic::{AtomicUsize, Ordering};
use core::task::Waker;
use std::boxed::Box;
use std::sync::Arc;
use std::task::Wake;
use std::vec::Vec;

use oer_portable_crypto_contracts_engine::curve::Operation;
use oer_protocols_ieee80211_core_roles_ap::security_policy::RsnOverriding;
use oer_protocols_ieee80211_core_security_rsn::sae::station::SaeCommitting;
use oer_protocols_ieee80211_testing_model::engines::{HashRuns, Unstopped, refusing, software};
use oer_protocols_ieee80211_wire::security::SaePwe;
use oer_protocols_ieee80211_wire::security::transition::PersonalTransition;

type CurveAnswers<'a> = Answering<'a, Computes<TokenAsker>, Completion<TokenAsker>>;

/// IEEE Std 802.11-2024, J.4.2: the pre-shared key of this password for this network.
const PASSWORD: &[u8] = b"password";
const NAME: &[u8] = b"IEEE";
const PMK: [u8; 32] = [
    0xf4, 0x2c, 0x6f, 0xc5, 0x2d, 0xf0, 0xeb, 0xef, 0x9e, 0xbb, 0x4b, 0x90, 0xb3, 0x8a, 0x5f, 0x90,
    0x2e, 0x83, 0xfe, 0x1b, 0x13, 0x5a, 0x70, 0xe2, 0x3a, 0xed, 0x76, 0x2e, 0x97, 0x10, 0xa1, 0x2e,
];

/// A turn's rounds here: a key takes 32 turns of them.
const ROUNDS: u16 = 256;
const KEY_TURNS: usize = 32;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum For {
    Wpa2,
    Wpa3,
    Both,
}
const EACH: [For; 3] = [For::Wpa2, For::Wpa3, For::Both];

fn network(serves: For, identifier: Option<&[u8]>) -> Network {
    let passphrase = || Passphrase::new(PASSWORD).unwrap();
    let identifier = identifier.map(|octets| SaePasswordIdentifier::new(octets).unwrap());
    Network {
        name: NetworkName::new(NAME).unwrap(),
        password: match serves {
            For::Wpa2 => Password::Wpa2(passphrase()),
            For::Wpa3 => Password::Wpa3(SaePassword::new(PASSWORD).unwrap(), identifier),
            For::Both => Password::Wpa2AndWpa3(passphrase(), identifier),
        },
    }
}

#[derive(Default)]
struct Woken(AtomicUsize);
impl Wake for Woken {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

fn polled<F: Future>(future: Pin<&mut F>) -> Poll<F::Output> {
    future.poll(&mut Context::from_waker(Waker::noop()))
}

/// The places of an asker, of a maker and of the curve's owner.
struct Places {
    desk: Desk,
    curve: Exchange<Computes<TokenAsker>, Completion<TokenAsker>>,
}

impl Places {
    fn new() -> Self {
        Self {
            desk: Desk::new(),
            curve: Exchange::new(),
        }
    }

    fn split(&mut self) -> (Asker<'_>, Making<'_>, CurveAnswers<'_>) {
        let (asker, answers) = self.desk.split();
        let (ask_curve, curve) = self.curve.split();
        let rounds = RoundsATurn::new(NonZeroU16::new(ROUNDS).unwrap());
        (asker, Making::new(answers, ask_curve, rounds), curve)
    }
}

/// Take turns until `making` rests: how many it took.
fn turns<E: Engines>(making: &mut Making<'_>, engines: &mut E) -> usize {
    let mut cx = Context::from_waker(Waker::noop());
    (1..)
        .find(|_| making.turn(engines, &mut cx) == Signal::Quiet)
        .unwrap()
}

/// Compute what the curve is asked, if it is.
fn computes(curve: &mut CurveAnswers<'_>) -> bool {
    let Some(reply) = curve.try_next() else {
        return false;
    };
    reply.answer(|question| {
        let ended = oer_portable_crypto_software_curve::run(question.operation());
        (question.answered(ended), ())
    });
    true
}

/// Make until nothing moves any more.
fn makes<E: Engines>(making: &mut Making<'_>, curve: &mut CurveAnswers<'_>, engines: &mut E) {
    loop {
        turns(making, engines);
        if !computes(curve) {
            return;
        }
    }
}

/// The secret of `wanted`, asked and made.
fn made<E: Engines>(
    (asker, making, curve): (&mut Asker<'_>, &mut Making<'_>, &mut CurveAnswers<'_>),
    engines: &mut E,
    wanted: Network,
) -> Answer {
    let mut asked = pin!(asker.secret(wanted));
    assert!(polled(asked.as_mut()).is_pending());
    makes(making, curve, engines);
    match polled(asked) {
        Poll::Ready(answer) => answer,
        Poll::Pending => panic!("nobody waits for ever"),
    }
}

fn is_the_key(pmk: &Pmk) -> bool {
    const RSN: [u8; 4] = [0x30, 2, 1, 0];
    let bound = pmk
        .bind_association_security_ies(&RSN, &mut software())
        .done();
    bound
        .matches(&Pmk::from_bytes(PMK), &RSN, &mut software())
        .done()
}

/// What a station asks first by `credential`: a multiple of its token's point.
fn token_of(credential: &SaeCredential) -> [[u8; 32]; 2] {
    let between = [2, 3].map(|last| oer_protocols_ieee802_wire::Eui48::new([2, 0, 0, 0, 0, last]));
    let mut commit = SaeCommitting::new(
        credential,
        SaePwe::HashToElement,
        between.into(),
        &mut software(),
    )
    .unwrap();
    let Some(Operation::Multiply { point, .. }) = commit.operation(credential) else {
        panic!("it begins with its token");
    };
    [*point.x().octets(), *point.y().octets()]
}

/// The token of the password, derived without the maker.
fn derived(identifier: Option<&[u8]>) -> SaeCredential {
    let password = SaePassword::new(PASSWORD).unwrap();
    let mut derivation =
        SaeTokenDerivation::new(NAME, &password, identifier, &mut software()).unwrap();
    loop {
        let ended = oer_portable_crypto_software_curve::run(derivation.operation().unwrap());
        if let SaeTokenProgress::Derived(token) = derivation.completed(ended).unwrap() {
            return SaeCredential { password, token };
        }
    }
}

/// The parts of a secret, checked: whether it has WPA2's and WPA3's.
fn checked(secret: &Secret, identifier: Option<&[u8]>) -> For {
    let (pmk, credential, is) = match secret {
        Secret::Wpa2 { pmk } => (Some(pmk), None, For::Wpa2),
        Secret::Wpa3 { credential } => (None, Some(credential), For::Wpa3),
        Secret::Wpa2AndWpa3 { credential, pmk } => (Some(pmk), Some(credential), For::Both),
    };
    assert!(pmk.is_none_or(is_the_key));
    if let Some(credential) = credential {
        assert_eq!(credential.credential.password.as_bytes(), PASSWORD);
        assert_eq!(
            token_of(&credential.credential),
            token_of(&derived(identifier))
        );
        let named = credential.identifier.as_ref();
        assert_eq!(named.map(SaePasswordIdentifier::as_bytes), identifier);
    }
    is
}

/// The answer has what was asked for and nothing else, with the identifier of the password in it, and a
/// copy that is kept is the same.
#[test]
fn a_question_is_answered_with_the_secret_that_it_wants() {
    let mut places = Places::new();
    let (mut asker, mut making, mut curve) = places.split();
    for serves in EACH {
        for identifier in [None, Some(&b"guests"[..])] {
            let secret = made(
                (&mut asker, &mut making, &mut curve),
                &mut software(),
                network(serves, identifier),
            );
            let secret = secret.unwrap();
            assert_eq!(checked(&secret, identifier), serves);
            assert_eq!(checked(&secret.duplicate(), identifier), serves);
        }
    }
    assert_ne!(
        token_of(&derived(None)),
        token_of(&derived(Some(b"guests")))
    );
}

/// A turn takes the rounds it was told and no more, so a key is as many turns.
#[test]
fn a_key_is_as_many_turns_as_its_rounds_ask_for() {
    let mut places = Places::new();
    let (mut asker, mut making, _curve) = places.split();
    let mut asked = pin!(asker.secret(network(For::Wpa2, None)));
    assert!(polled(asked.as_mut()).is_pending());
    // One begins it, and one finds nothing behind it.
    assert_eq!(turns(&mut making, &mut software()), 1 + KEY_TURNS + 1);
    assert!(matches!(
        polled(asked),
        Poll::Ready(Ok(Secret::Wpa2 { .. }))
    ));
}

/// A question may be let go behind any turn of its work, an operation of the curve's on its way among them:
/// nothing of it is left, and the next one is answered.
#[test]
fn a_question_that_is_let_go_leaves_nothing() {
    for serves in EACH {
        for behind in 0.. {
            let mut places = Places::new();
            let (mut asker, mut making, mut curve) = places.split();
            let mut asked = Box::pin(asker.secret(network(serves, None)));
            assert!(polled(asked.as_mut()).is_pending());
            let mut cx = Context::from_waker(Waker::noop());
            for _ in 0..behind {
                if making.turn(&mut software(), &mut cx) == Signal::Quiet && !computes(&mut curve) {
                    break;
                }
            }
            let ends = polled(asked.as_mut()).is_ready();
            drop(asked);
            assert_eq!(asker.network.is_free(), ends);
            assert!(asker.network.is_free() || !asker.let_go.is_free());
            // One turn and it is gone, whatever the curve's owner does meanwhile.
            making.turn(&mut software(), &mut cx);
            assert!(matches!(making.work, Work::Nothing));
            assert!(making.answers.network.look(|_| ()).is_none());
            let next = made(
                (&mut asker, &mut making, &mut curve),
                &mut software(),
                network(For::Both, None),
            );
            assert_eq!(checked(&next.unwrap(), None), For::Both);
            if ends {
                break;
            }
        }
    }
}

/// An answer that lies there as its question is let go goes with it.
#[test]
fn an_answer_that_nobody_took_is_erased() {
    let mut places = Places::new();
    let (mut asker, mut making, mut curve) = places.split();
    let mut asked = Box::pin(asker.secret(network(For::Wpa2, None)));
    assert!(polled(asked.as_mut()).is_pending());
    makes(&mut making, &mut curve, &mut software());
    drop(asked);
    assert!(asker.network.is_free() && asker.let_go.is_free());
}

/// An engine that stops behind any of its runs, and a curve's owner that is gone, end the work by their
/// name, and the next question is answered.
#[test]
fn a_stop_ends_the_work_and_says_which_engine_it_was() {
    let stopped = |engine| Err(NoSecret::Failed(SaeFailure::EngineStopped(engine)));
    for (serves, runs) in [
        (For::Wpa2, 1 + KEY_TURNS),
        (For::Wpa3, 1),
        (For::Both, 2 + KEY_TURNS),
    ] {
        let mut places = Places::new();
        let (mut asker, mut making, mut curve) = places.split();
        let mut engines = refusing(0);
        for taken in 0..runs {
            engines.hash = HashRuns(taken);
            let ends = (&mut asker, &mut making, &mut curve);
            let answer = made(ends, &mut engines, network(serves, None));
            assert_eq!(answer.map(|_| ()), stopped(StoppedEngine::Hash));
            assert!(matches!(making.work, Work::Nothing));
        }
        engines.hash = HashRuns(runs);
        let ends = (&mut asker, &mut making, &mut curve);
        let answer = made(ends, &mut engines, network(serves, None));
        assert_eq!(checked(&answer.unwrap(), None), serves);
    }
    let mut places = Places::new();
    let (mut asker, mut making, curve) = places.split();
    drop(curve);
    let mut nobody = Exchange::new();
    let (_, mut nobody) = nobody.split();
    for _ in 0..2 {
        let ends = (&mut asker, &mut making, &mut nobody);
        let answer = made(ends, &mut software(), network(For::Wpa3, None));
        assert_eq!(answer.map(|_| ()), stopped(StoppedEngine::Curve));
    }
}

/// Without the task nobody waits.
#[test]
fn a_question_that_nobody_serves_is_answered_so() {
    let mut desk = Desk::new();
    let (mut asker, answers) = desk.split();
    drop(answers);
    for _ in 0..2 {
        let asked = pin!(asker.secret(network(For::Wpa2, None)));
        let Poll::Ready(answer) = polled(asked) else {
            panic!("nobody waits for ever");
        };
        assert_eq!(answer.map(|_| ()), Err(NoSecret::Unserved));
    }
}

/// Beside a wait the work goes on, one turn a poll, and each poll leaves the task woken while there is more;
/// then it rests, until the question comes or the wait ends.
#[test]
fn a_wait_has_a_turn_of_the_work_beside_it_and_ends_as_it_would() {
    let mut places = Places::new();
    let (mut asker, mut making, _curve) = places.split();
    let mut engines = software();
    let woken = Arc::new(Woken::default());
    let waker = Waker::from(Arc::clone(&woken));
    let mut cx = Context::from_waker(&waker);
    let ends = core::cell::Cell::new(false);
    let mut wait = pin!(making.beside(
        &mut engines,
        poll_fn(|_| match ends.get() {
            true => Poll::Ready(7),
            false => Poll::Pending,
        }),
    ));
    assert!(wait.as_mut().poll(&mut cx).is_pending());
    assert_eq!(woken.0.load(Ordering::SeqCst), 0, "it rests");
    let mut asked = pin!(asker.secret(network(For::Wpa2, None)));
    assert!(polled(asked.as_mut()).is_pending());
    assert_eq!(woken.0.load(Ordering::SeqCst), 1, "the question wakes it");
    let mut polls = Vec::new();
    while polls.last() != Some(&0) {
        assert!(wait.as_mut().poll(&mut cx).is_pending());
        polls.push(woken.0.swap(0, Ordering::SeqCst));
    }
    assert_eq!(polls.len(), 1 + KEY_TURNS + 1);
    assert!(polled(asked).is_ready());
    ends.set(true);
    assert_eq!(wait.poll(&mut cx), Poll::Ready(7));
}

/// A secret is what an access point's network goes by: of what it was made for and nothing else, shown as the application
/// says. One whose password has a name serves none, for an access point has no name for its password.
#[test]
fn a_secret_serves_the_network_of_an_access_point() {
    let mut places = Places::new();
    let (mut asker, mut making, mut curve) = places.split();
    let shown = Shown {
        transition: PersonalTransition::Over,
        overriding: RsnOverriding::With,
    };
    for serves in EACH {
        for identifier in [None, Some(&b"guests"[..])] {
            let secret = made(
                (&mut asker, &mut making, &mut curve),
                &mut software(),
                network(serves, identifier),
            );
            let secret = secret.unwrap();
            let refused = identifier.is_some() && serves != For::Wpa2;
            match secret.serves(shown) {
                Err(NamedPassword) => assert!(refused, "{serves:?}"),
                Ok(ApSecurity::Wpa2 { pmk }) => {
                    assert_eq!(serves, For::Wpa2);
                    assert!(is_the_key(&pmk));
                }
                Ok(ApSecurity::Wpa3 {
                    credential,
                    transition: PersonalTransition::Over,
                }) => {
                    assert!(!refused && serves == For::Wpa3);
                    assert_eq!(token_of(&credential), token_of(&derived(None)));
                }
                Ok(ApSecurity::Wpa2AndWpa3 {
                    pmk,
                    credential,
                    transition: PersonalTransition::Over,
                    overriding: RsnOverriding::With,
                }) => {
                    assert!(!refused && serves == For::Both);
                    assert!(is_the_key(&pmk));
                    assert_eq!(token_of(&credential), token_of(&derived(None)));
                }
                Ok(other) => panic!("{serves:?}: {:?}", other.policy()),
            }
        }
    }
}
