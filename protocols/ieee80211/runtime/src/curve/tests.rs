extern crate std;

use super::*;
use oer_protocols_ieee80211_testing_model::engines::software;

use core::cell::{Cell, RefCell};
use core::pin::pin;
use core::task::Waker;

use oer_portable_crypto_contracts_engine::block::EngineStopped;
use oer_portable_crypto_contracts_engine::curve::{Map, Operation, Request, Step};
use oer_portable_memory_hand_over::exchange::Exchange;
use std::vec::Vec;

struct Station;
struct Responder;

/// A step that maps the value of its number.
struct Of([u8; 48]);

impl Of {
    fn new(number: u8) -> Self {
        Self([number; 48])
    }
}

impl Step for Of {
    type Kind = Map;
    type Lent<'a> = ();

    fn ask<'a, A>(&'a self, (): (), by: &A) -> Request<'a, A, Map> {
        Request::map(by, &self.0)
    }
}

/// What the software engine makes of `step`, a map's point by its coordinates.
fn expected(step: &Of) -> [[u8; 32]; 2] {
    let ended = oer_portable_crypto_software_curve::run(step.ask((), &Station).into_operation());
    coordinates(ended, step).unwrap()
}

fn coordinates<A>(ended: Completion<A>, step: &Of) -> Result<[[u8; 32]; 2], EngineStopped> {
    let point = ended.answer(step)?;
    Ok([*point.x().octets(), *point.y().octets()])
}

/// The software engine, whose operation takes a poll, or as many as it is held for.
#[derive(Default)]
struct Slow {
    held: Cell<bool>,
    /// The first octet of each map's value, as it began.
    began: RefCell<Vec<u8>>,
    others: Cell<usize>,
}

impl<'s> Engine for &'s Slow {
    fn start<'e, A>(
        &'e mut self,
        operation: Operation<'_, A>,
    ) -> impl Future<Output = Completion<A>> + use<'e, 's, A> {
        match &operation {
            Operation::Map { value, .. } => self.began.borrow_mut().push(value[0]),
            _ => self.others.set(self.others.get() + 1),
        }
        let mut ended = Some(oer_portable_crypto_software_curve::run(operation));
        let slow: &Slow = self;
        poll_fn(move |_| match slow.held.get() {
            true => Poll::Pending,
            false => Poll::Ready(ended.take().expect("it is polled to its end")),
        })
    }
}

type Between<A> = Exchange<Question<A>, Completion<A>>;

fn poll<F: Future>(future: core::pin::Pin<&mut F>) -> Poll<F::Output> {
    future.poll(&mut Context::from_waker(Waker::noop()))
}

/// Whoever stands first in the list is served first, and nobody breaks an operation off.
#[test]
fn a_handshake_goes_before_a_token_and_waits_for_one_operation_at_the_most() {
    let slow = Slow::default();
    let (mut station, mut responder, mut token) = (
        Between::<Station>::new(),
        Between::<Responder>::new(),
        Between::<TokenAsker>::new(),
    );
    let (station, station_ends) = station.split();
    let (responder, responder_ends) = responder.split();
    let (token, token_ends) = token.split();
    let mut askers = (station_ends, (responder_ends, (token_ends, ())));
    let mut engine = &slow;
    let mut owner = pin!(serve(&mut engine, &mut askers));
    let password = SaePassword::new(b"a made-up password").unwrap();
    let mut engines = software();
    let mut token = pin!(derive(token, b"ssid", (&password, None), &mut engines));
    slow.held.set(true);
    assert!(poll(token.as_mut()).is_pending());
    assert!(poll(owner.as_mut()).is_pending());
    assert_eq!(slow.began.borrow().len(), 1, "the token's first");
    // Two peers begin while it runs, the access point's before the station's.
    let (first, second) = (Of::new(1), Of::new(2));
    let ours = responder.ask(Question::of(second.ask((), &Responder).into_operation()));
    let own = station.ask(Question::of(first.ask((), &Station).into_operation()));
    assert!(poll(owner.as_mut()).is_pending());
    assert_eq!(slow.began.borrow().len(), 1, "it is not broken off");
    assert!(poll(token.as_mut()).is_pending());
    slow.held.set(false);
    assert!(poll(owner.as_mut()).is_pending());
    assert_eq!(slow.began.borrow()[1..], [1, 2]);
    let Ok((Ok(own), _)) = own.try_answered() else {
        panic!("the station is answered");
    };
    assert_eq!(coordinates(own, &first).unwrap(), expected(&first));
    let Ok((Ok(ours), _)) = ours.try_answered() else {
        panic!("the access point is answered");
    };
    assert_eq!(coordinates(ours, &second).unwrap(), expected(&second));
    // The token's next operation comes behind them, and it ends.
    for _ in 0..4 {
        if let Poll::Ready((token, _asks)) = poll(token.as_mut()) {
            assert!(token.is_ok());
            assert_eq!(slow.began.borrow().len(), 4, "two maps of the token");
            assert_eq!(slow.others.get(), 1, "and their sum");
            return;
        }
        assert!(poll(owner.as_mut()).is_pending());
    }
    panic!("the token has no end");
}

/// An owner that is let go in the middle of an operation gives the question back, and its asker hears of an
/// engine that stopped; the owner that comes behind it serves the next question.
#[test]
fn an_owner_that_is_let_go_loses_no_question() {
    let slow = Slow::default();
    let mut station = Between::<Station>::new();
    let (station, ends) = station.split();
    let mut askers = (ends, ());
    let step = Of::new(1);
    let ask = || Question::of(step.ask((), &Station).into_operation());
    let asked = station.ask(ask());
    slow.held.set(true);
    {
        let mut engine = &slow;
        let mut owner = pin!(serve(&mut engine, &mut askers));
        assert!(poll(owner.as_mut()).is_pending());
        assert_eq!(slow.began.borrow().len(), 1);
    }
    let Ok((Err(LetGo(question)), station)) = asked.try_answered() else {
        panic!("the question is the asker's again");
    };
    assert_eq!(coordinates(question.stopped(), &step), Err(EngineStopped));
    let asked = station.ask(ask());
    slow.held.set(false);
    let mut engine = &slow;
    let mut owner = pin!(serve(&mut engine, &mut askers));
    assert!(poll(owner.as_mut()).is_pending());
    let Ok((Ok(answer), _)) = asked.try_answered() else {
        panic!("the next one is answered");
    };
    assert_eq!(coordinates(answer, &step).unwrap(), expected(&step));
}

/// A token whose engine's owner is gone for good ends without one, and its end comes back.
#[test]
fn a_token_without_an_engine_ends() {
    let mut between = Between::<TokenAsker>::new();
    let (asks, ends) = between.split();
    drop(ends);
    let password = SaePassword::new(b"a made-up password").unwrap();
    let mut engines = software();
    let mut token = pin!(derive(asks, b"ssid", (&password, None), &mut engines));
    let Poll::Ready((token, _asks)) = poll(token.as_mut()) else {
        panic!("nobody waits for ever");
    };
    assert_eq!(
        token.unwrap_err(),
        SaeFailure::EngineStopped(StoppedEngine::Curve)
    );
}
