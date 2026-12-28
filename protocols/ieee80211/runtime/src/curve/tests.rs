extern crate std;

use super::*;

use core::cell::{Cell, RefCell};
use core::pin::pin;
use core::task::Waker;

use oer_portable_crypto_contracts_engine::block::EngineStopped;
use oer_portable_crypto_contracts_engine::curve::{Map, Operation, Request, Step};
use oer_portable_memory_hand_over::exchange::{Exchange, LetGo};
use std::vec::Vec;

struct Station;
struct Responder;
struct Token;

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
}

impl<'s> Engine for &'s Slow {
    fn start<'e, A>(
        &'e mut self,
        operation: Operation<'_, A>,
    ) -> impl Future<Output = Completion<A>> + use<'e, 's, A> {
        let Operation::Map { value, .. } = &operation else {
            panic!("the test asks for maps");
        };
        self.began.borrow_mut().push(value[0]);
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
        Between::<Token>::new(),
    );
    let (station, station_ends) = station.split();
    let (responder, responder_ends) = responder.split();
    let (token, token_ends) = token.split();
    let mut askers = (station_ends, (responder_ends, (token_ends, ())));
    let mut engine = &slow;
    let mut owner = pin!(serve(&mut engine, &mut askers));
    let of_token = Of::new(3);
    let asks_token = || Question::of(of_token.ask((), &Token).into_operation());
    let token = token.ask(asks_token());
    slow.held.set(true);
    assert!(poll(owner.as_mut()).is_pending());
    assert_eq!(slow.began.borrow().len(), 1, "the token's first");
    // Two peers begin while it runs, the access point's before the station's.
    let (first, second) = (Of::new(1), Of::new(2));
    let ours = responder.ask(Question::of(second.ask((), &Responder).into_operation()));
    let own = station.ask(Question::of(first.ask((), &Station).into_operation()));
    assert!(poll(owner.as_mut()).is_pending());
    assert_eq!(slow.began.borrow().len(), 1, "it is not broken off");
    slow.held.set(false);
    assert!(poll(owner.as_mut()).is_pending());
    assert_eq!(*slow.began.borrow(), [3, 1, 2]);
    let Ok((Ok(own), _)) = own.try_answered() else {
        panic!("the station is answered");
    };
    assert_eq!(coordinates(own, &first).unwrap(), expected(&first));
    let Ok((Ok(ours), _)) = ours.try_answered() else {
        panic!("the access point is answered");
    };
    assert_eq!(coordinates(ours, &second).unwrap(), expected(&second));
    // The token's was the first to begin, and its next one comes behind them.
    let Ok((Ok(ended), token)) = token.try_answered() else {
        panic!("the token is answered");
    };
    assert_eq!(coordinates(ended, &of_token).unwrap(), expected(&of_token));
    let token = token.ask(asks_token());
    assert!(poll(owner.as_mut()).is_pending());
    assert_eq!(*slow.began.borrow(), [3, 1, 2, 3]);
    assert!(token.try_answered().is_ok());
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
