//! The secret of a network, made of its password by the task that has the radio's controller.
//!
//! **One question, one answer.** An application asks for the secret of a network by a password
//! ([`Network`]) and is answered with it as a profile takes it ([`Secret`]): the pre-shared key, SAE's
//! password with its token, or both. It sees neither a hash nor the curve: the hashes are of the engines
//! that the task is lent, and what the token asks of the curve's owner is asked here.
//!
//! **It needs no radio.** What is in work lies in a place of the task's ([`Making`]) and not in an
//! installation's: it goes on while the controller waits for one, and over a stop
//! ([`Making::beside`]).
//!
//! **A turn is short.** A pre-shared key is 8 192 rounds, of which a turn takes as many as the composition
//! says ([`RoundsATurn`]). Between two of them the controller has its turn, and the others of its level.
//!
//! **A question that is let go is over.** Whoever drops the future of [`Asker::secret`] says so, and the
//! task erases the question and all that was made of it. The one thing that outlives it is an operation of
//! the curve's that is on its way, which its owner ends and erases; what comes of it is dropped.

use core::future::poll_fn;
use core::task::{Context, Poll};

use oer_portable_crypto_contracts_engine::curve::{Completion, Question as Computes};
use oer_portable_crypto_contracts_engine::engines::Engines;
use oer_portable_memory_hand_over::exchange::{Answering, Asked, Asking, Exchange, LetGo};
use oer_portable_memory_placement::pinned;
use oer_protocols_ieee80211_contracts_lower_mac::Signal;
use oer_protocols_ieee80211_core_roles_ap::profile::{ApSecurity, Shown};
use oer_protocols_ieee80211_core_roles_sta::machine::StaSecurity;
use oer_protocols_ieee80211_core_security_rsn::sae::computation::{
    SaeCredential, SaeFailure, SaeStationCredential, StoppedEngine,
};
use oer_protocols_ieee80211_core_security_rsn::sae::token::{
    SaeNetworkToken, SaeTokenDerivation, SaeTokenProgress, TokenAsker,
};
use oer_protocols_ieee80211_core_security_rsn::sae::{SaePassword, SaePasswordIdentifier};
use oer_protocols_ieee80211_core_security_rsn::{
    NetworkName, Passphrase, Pmk, PmkDerivation, PmkProgress, RoundsATurn,
};

use crate::turns::give_way;

/// A network whose secret is wanted. It erases itself.
pub struct Network {
    pub name: NetworkName,
    pub password: Password,
}

/// Its password, and what the secret is to serve. A password that serves WPA2 has WPA2's length, by its
/// type.
pub enum Password {
    Wpa2(Passphrase),
    /// With the identifier of the password, if the network has several.
    Wpa3(SaePassword, Option<SaePasswordIdentifier>),
    Wpa2AndWpa3(Passphrase, Option<SaePasswordIdentifier>),
}

impl Password {
    /// What a token is derived of.
    const fn of_sae(&self) -> (&SaePassword, Option<&SaePasswordIdentifier>) {
        match self {
            Self::Wpa2(passphrase) => (passphrase.password(), None),
            Self::Wpa3(password, identifier) => (password, identifier.as_ref()),
            Self::Wpa2AndWpa3(passphrase, identifier) => {
                (passphrase.password(), identifier.as_ref())
            }
        }
    }
}

/// The secret of a network, as a profile takes it. Whoever keeps it names the network the next time
/// without a password.
pub enum Secret {
    Wpa2 {
        pmk: Pmk,
    },
    /// With the identifier of the password, if it has one: a station says it to the network. An access point of ours has a
    /// place for the credential alone, and none for a password with an identifier.
    Wpa3 {
        credential: SaeStationCredential,
    },
    Wpa2AndWpa3 {
        credential: SaeStationCredential,
        pmk: Pmk,
    },
}

impl Secret {
    /// A second owner of the same secret, which erases itself too: one for the profile, one to keep.
    pub fn duplicate(&self) -> Self {
        match self {
            Self::Wpa2 { pmk } => Self::Wpa2 {
                pmk: pmk.duplicate(),
            },
            Self::Wpa3 { credential } => Self::Wpa3 {
                credential: credential.duplicate(),
            },
            Self::Wpa2AndWpa3 { credential, pmk } => Self::Wpa2AndWpa3 {
                credential: credential.duplicate(),
                pmk: pmk.duplicate(),
            },
        }
    }
}

/// A station's: it joins by what the secret serves.
impl From<Secret> for StaSecurity {
    fn from(secret: Secret) -> Self {
        match secret {
            Secret::Wpa2 { pmk } => Self::Wpa2 { pmk },
            Secret::Wpa3 { credential } => Self::Wpa3 { credential },
            Secret::Wpa2AndWpa3 { credential, pmk } => Self::Wpa2AndWpa3 { credential, pmk },
        }
    }
}

/// The password of a secret has a name: an access point of ours has one password, and none for it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NamedPassword;

impl Secret {
    /// The security of an access point's network of this secret, with an owner of its own of what it takes.
    ///
    /// # Errors
    ///
    /// [`NamedPassword`].
    pub fn serves(&self, shown: Shown) -> Result<ApSecurity, NamedPassword> {
        let Shown {
            transition,
            overriding,
        } = shown;
        let credential = |of: &SaeStationCredential| match of.identifier {
            None => Ok(of.credential.duplicate()),
            Some(_) => Err(NamedPassword),
        };
        Ok(match self {
            Self::Wpa2 { pmk } => ApSecurity::Wpa2 {
                pmk: pmk.duplicate(),
            },
            Self::Wpa3 { credential: of } => ApSecurity::Wpa3 {
                credential: credential(of)?,
                transition,
            },
            Self::Wpa2AndWpa3 {
                credential: of,
                pmk,
            } => ApSecurity::Wpa2AndWpa3 {
                pmk: pmk.duplicate(),
                credential: credential(of)?,
                transition,
                overriding,
            },
        })
    }
}

/// Why there is no secret. Whether it is asked for again is the application's.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NoSecret {
    /// The derivation ended without one: an engine stopped, or the password names no point.
    Failed(SaeFailure),
    /// The task that makes secrets is gone.
    Unserved,
}

type Answer = Result<Secret, NoSecret>;

/// The place of an application's question and of its answer. One of another asker is another place.
pub struct Desk {
    network: Exchange<Network, Answer>,
    let_go: Exchange<(), ()>,
}

impl Desk {
    /// The place, empty.
    pub const fn new() -> Self {
        Self {
            network: Exchange::new(),
            let_go: Exchange::new(),
        }
    }

    /// The application's end and that of the task that answers.
    pub fn split(&mut self) -> (Asker<'_>, Answers<'_>) {
        let (network, answer_network) = self.network.split();
        let (let_go, answer_let_go) = self.let_go.split();
        (
            Asker {
                network: End::Here(network),
                let_go: End::Here(let_go),
            },
            Answers {
                network: answer_network,
                let_go: answer_let_go,
            },
        )
    }
}

impl Default for Desk {
    fn default() -> Self {
        Self::new()
    }
}

/// An asking end in its owner's place.
enum End<'e, Q, A> {
    Here(Asking<'e, Q, A>),
    Out(Asked<'e, Q, A>),
    /// It is on its way from one to the other, inside a call.
    Passes,
}

/// What came of a question, and the end that asked it.
type Answered<'e, Q, A> = (Result<A, LetGo<Q>>, Asking<'e, Q, A>);

impl<'e, Q, A> End<'e, Q, A> {
    const fn is_here(&self) -> bool {
        matches!(self, Self::Here(_))
    }

    /// Whether no question is in work. What came of one is dropped.
    fn rests(&mut self, cx: &mut Context<'_>) -> bool {
        self.came(cx).is_some() || self.is_here()
    }

    /// Ask `question`, if none is in work; else it is dropped.
    fn ask(&mut self, question: Q) {
        *self = match core::mem::replace(self, Self::Passes) {
            Self::Here(end) => Self::Out(end.ask(question)),
            other @ (Self::Out(_) | Self::Passes) => other,
        };
    }

    /// What came of the question in work, whose end is here then; else `cx` is woken by it.
    fn came(&mut self, cx: &mut Context<'_>) -> Option<Result<A, LetGo<Q>>> {
        self.after(|asked| asked.poll(cx))
    }

    /// The same as `looks` finds it.
    fn after(
        &mut self,
        looks: impl FnOnce(Asked<'e, Q, A>) -> Result<Answered<'e, Q, A>, Asked<'e, Q, A>>,
    ) -> Option<Result<A, LetGo<Q>>> {
        let (end, came) = match core::mem::replace(self, Self::Passes) {
            Self::Out(asked) => match looks(asked) {
                Ok((came, end)) => (Self::Here(end), Some(came)),
                Err(asked) => (Self::Out(asked), None),
            },
            other @ (Self::Here(_) | Self::Passes) => (other, None),
        };
        *self = end;
        came
    }
}

/// The application's end: it asks for one secret at a time.
pub struct Asker<'d> {
    network: End<'d, Network, Answer>,
    let_go: End<'d, (), ()>,
}

impl Asker<'_> {
    /// The secret of `network`. **Dropped, it lets the question go**: what was made is erased, and the next
    /// call waits for that first.
    ///
    /// # Errors
    ///
    /// There is none, and why.
    pub fn secret(&mut self, network: Network) -> impl Future<Output = Answer> {
        // Apart from the call, which keeps nothing of its own: the password lies in the future once.
        let asker = self;
        async move {
            // What an earlier call let go is erased by the task, or here if it was answered meanwhile.
            poll_fn(|cx| {
                // Both are looked at, for each wakes this task.
                match [asker.network.rests(cx), asker.let_go.rests(cx)] {
                    [true, true] => Poll::Ready(()),
                    [true | false, true | false] => Poll::Pending,
                }
            })
            .await;
            asker.network.ask(network);
            let waits = Waits(asker);
            poll_fn(|cx| match waits.0.network.came(cx) {
                Some(came) => Poll::Ready(came.unwrap_or(Err(NoSecret::Unserved))),
                None => Poll::Pending,
            })
            .await
        }
    }
}

/// A question that is waited for: let go with it.
struct Waits<'a, 'd>(&'a mut Asker<'d>);

impl Drop for Waits<'_, '_> {
    fn drop(&mut self) {
        let Asker { network, let_go } = &mut *self.0;
        // An answer that lies there is taken, and erases itself.
        let answered = network.after(Asked::try_answered).is_some();
        if !answered && !network.is_here() {
            let_go.ask(());
        }
    }
}

/// The end of the task that answers.
pub struct Answers<'d> {
    network: Answering<'d, Network, Answer>,
    let_go: Answering<'d, (), ()>,
}

/// The right to ask the curve's engine for a token's points.
pub type Curve<'p> = Asking<'p, Computes<TokenAsker>, Completion<TokenAsker>>;

/// What is made of the question that lies there.
enum Work {
    Nothing,
    /// Its pre-shared key.
    Key(PmkDerivation),
    /// Its token, behind the key if both are wanted.
    Token(SaeTokenDerivation, Option<Pmk>),
}

/// What a step of the work came to.
enum Step {
    /// Another turn is wanted at once.
    Going,
    /// The curve's owner has its operation.
    Waits,
    Made(Made),
}

/// What there is at the end of the work, or behind the key.
enum Made {
    Key(Pmk),
    /// Of [`Work::Token`], whose key lies there still.
    Token(SaeNetworkToken),
    Nothing(SaeFailure),
}

/// The maker of secrets, in its task's place for good.
pub struct Making<'d> {
    answers: Answers<'d>,
    curve: End<'d, Computes<TokenAsker>, Completion<TokenAsker>>,
    rounds: RoundsATurn,
    work: Work,
}

impl<'d> Making<'d> {
    /// Over the questions of `answers`, by the curve's owner behind `curve`, `rounds` of a key a turn.
    pub const fn new(answers: Answers<'d>, curve: Curve<'d>, rounds: RoundsATurn) -> Self {
        Self {
            answers,
            curve: End::Here(curve),
            rounds,
            work: Work::Nothing,
        }
    }

    /// One turn: raised if another is wanted at once, and else `cx` is woken by what brings one.
    ///
    /// Longest run: the rounds of a turn, or the hashes of a token's two values, whichever is longer.
    pub fn turn<E: Engines>(&mut self, engines: &mut E, cx: &mut Context<'_>) -> Signal {
        // Of a question that was let go it meets a work that awaits none, which it does not change.
        let came = self
            .curve
            .came(cx)
            .map(|came| came.unwrap_or_else(|LetGo(question)| question.stopped()));
        if self.answers.let_go.poll_arrived(cx).is_ready() {
            self.work = Work::Nothing;
            answer(&mut self.answers.network, |_| Err(NoSecret::Unserved));
            if let Some(reply) = self.answers.let_go.try_next() {
                reply.give(());
            }
        }
        let step = match &mut self.work {
            Work::Nothing => {
                if self.answers.network.poll_arrived(cx).is_pending() {
                    return Signal::Quiet;
                }
                match self.answers.network.look(|network| begun(network, engines)) {
                    Some(Ok(work)) => {
                        self.work = work;
                        Step::Going
                    }
                    Some(Err(why)) => Step::Made(Made::Nothing(why)),
                    None => return Signal::Quiet,
                }
            }
            Work::Key(derivation) => match derivation.step(self.rounds, engines) {
                Ok(PmkProgress::Going) => Step::Going,
                Ok(PmkProgress::Derived(pmk)) => Step::Made(Made::Key(pmk)),
                Ok(PmkProgress::Over) | Err(_) => Step::Made(Made::Nothing(HASHES_STOPPED)),
            },
            Work::Token(derivation, _) => match came.map(|came| derivation.completed(came)) {
                Some(Ok(SaeTokenProgress::Derived(token))) => Step::Made(Made::Token(token)),
                Some(Err(why)) => Step::Made(Made::Nothing(why)),
                Some(Ok(SaeTokenProgress::Going)) | None => {
                    // The right first: an operation that is taken goes out.
                    match self.curve.is_here().then(|| derivation.operation()) {
                        Some(Some(operation)) => {
                            self.curve.ask(Computes::of(operation));
                            // The next turn waits for it.
                            Step::Going
                        }
                        Some(None) | None => Step::Waits,
                    }
                }
            },
        };
        match step {
            Step::Going => Signal::Raised,
            Step::Waits => Signal::Quiet,
            Step::Made(made) => {
                self.made(made, engines);
                // The next question, or the token behind the key.
                Signal::Raised
            }
        }
    }

    /// Answer with `made`, or go on to the token behind it.
    fn made<E: Engines>(&mut self, made: Made, engines: &mut E) {
        // The key that the token was made behind goes out with it.
        let behind = match &self.work {
            Work::Token(_, Some(pmk)) => Some(pmk.duplicate()),
            Work::Token(_, None) | Work::Key(_) | Work::Nothing => None,
        };
        // What it was made of is erased before anything else, where it lies.
        self.work = Work::Nothing;
        let made = match made {
            Made::Key(pmk) => {
                let token = self.answers.network.look(|network| match network.password {
                    Password::Wpa2(_) => None,
                    Password::Wpa3(..) | Password::Wpa2AndWpa3(..) => Some(token(network, engines)),
                });
                match token.flatten() {
                    None => Ok(Secret::Wpa2 { pmk }),
                    Some(Ok(derivation)) => {
                        self.work = Work::Token(derivation, Some(pmk));
                        return;
                    }
                    Some(Err(why)) => Err(why),
                }
            }
            Made::Token(token) => {
                answer(&mut self.answers.network, |network| {
                    let (password, identifier) = network.password.of_sae();
                    let credential = SaeStationCredential {
                        credential: SaeCredential {
                            password: password.duplicate(),
                            token,
                        },
                        identifier: identifier.map(SaePasswordIdentifier::duplicate),
                    };
                    Ok(match behind {
                        Some(pmk) => Secret::Wpa2AndWpa3 { credential, pmk },
                        None => Secret::Wpa3 { credential },
                    })
                });
                return;
            }
            Made::Nothing(why) => Err(why),
        };
        answer(&mut self.answers.network, |_| {
            made.map_err(NoSecret::Failed)
        });
    }

    /// Await `wait`, and make beside it what is asked for.
    pub async fn beside<E: Engines, T>(
        &mut self,
        engines: &mut E,
        wait: impl Future<Output = T>,
    ) -> T {
        pinned!(mut wait = wait);
        loop {
            let turned = poll_fn(|cx| match wait.as_mut().poll(cx) {
                Poll::Ready(ended) => Poll::Ready(Some(ended)),
                Poll::Pending => match self.turn(engines, cx) {
                    Signal::Raised => Poll::Ready(None),
                    Signal::Quiet => Poll::Pending,
                },
            })
            .await;
            match turned {
                Some(ended) => return ended,
                None => give_way().await,
            }
        }
    }
}

const HASHES_STOPPED: SaeFailure = SaeFailure::EngineStopped(StoppedEngine::Hash);

/// The first work for `network`.
fn begun<E: Engines>(network: &Network, engines: &mut E) -> Result<Work, SaeFailure> {
    match &network.password {
        Password::Wpa2(passphrase) | Password::Wpa2AndWpa3(passphrase, _) => {
            PmkDerivation::new(passphrase, &network.name, engines)
                .map(Work::Key)
                .map_err(|_| HASHES_STOPPED)
        }
        Password::Wpa3(..) => token(network, engines).map(|token| Work::Token(token, None)),
    }
}

fn token<E: Engines>(network: &Network, engines: &mut E) -> Result<SaeTokenDerivation, SaeFailure> {
    let (password, identifier) = network.password.of_sae();
    let identifier = identifier.map(SaePasswordIdentifier::as_bytes);
    SaeTokenDerivation::new(network.name.as_bytes(), password, identifier, engines)
}

/// Answer the question that lies there, which is erased with its place.
fn answer(end: &mut Answering<'_, Network, Answer>, answer: impl FnOnce(&Network) -> Answer) {
    if let Some(reply) = end.try_next() {
        reply.answer(|network| (answer(&network), ()));
    }
}

#[cfg(test)]
mod tests;
