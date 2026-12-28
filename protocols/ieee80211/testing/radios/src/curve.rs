//! The curve engine of a radio, whose owner is another task: an operation crosses to it over an exchange,
//! with its operands copied, and its completion crosses back.
//!
//! The owner may be let go with an operation in work ([`Owner`]). The operation comes back then, with the
//! one maker of its completion, and whoever asked spends that as the engine's stop: the machine that waits
//! hears what it hears of any engine that stopped.

use std::boxed::Box;

use oer_portable_crypto_contracts_engine::curve::{Completion, Operation, Question};
use oer_portable_crypto_software_curve::run;
use oer_portable_memory_hand_over::exchange::{self, Answering, Asking, Exchange, LetGo};

/// What becomes of the engine's owner.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Owner {
    /// It answers each operation.
    Lives,
    /// Its task is let go with the operation of this number, the first 0, and is run anew.
    LetGoWith(usize),
    /// Its task is let go with that one, and is never run again.
    GoneFrom(usize),
}

/// The asking end, in the state it is in.
enum End<A: 'static> {
    Free(Asking<'static, Question<A>, Completion<A>>),
    InWork(exchange::Asked<'static, Question<A>, Completion<A>>),
}

/// The engine of the asker `A`: the asker's end, and its owner's task.
pub(crate) struct Curve<A: 'static> {
    /// Absent only inside a call, which gives the end away and puts it back.
    end: Option<End<A>>,
    /// The owner's end; none: it is gone.
    owner: Option<Answering<'static, Question<A>, Completion<A>>>,
    fate: Owner,
    asked: usize,
}

impl<A: 'static> Curve<A> {
    pub fn new(fate: Owner) -> Self {
        let (asking, answering) = Box::leak(Box::new(Exchange::new())).split();
        Self {
            end: Some(End::Free(asking)),
            owner: Some(answering),
            fate,
            asked: 0,
        }
    }

    /// `operation` is asked, and its owner's task has its turn.
    pub fn compute(&mut self, operation: Operation<'_, A>) {
        let Some(End::Free(end)) = self.end.take() else {
            panic!("an asker has one operation out at a time");
        };
        self.end = Some(End::InWork(end.ask(Question::of(operation))));
        let number = self.asked;
        self.asked += 1;
        let Some(owner) = &mut self.owner else {
            return;
        };
        let reply = owner.try_next().expect("it was asked");
        match self.fate {
            Owner::LetGoWith(which) if which == number => drop(reply),
            Owner::GoneFrom(which) if which == number => {
                drop(reply);
                self.owner = None;
            }
            Owner::Lives | Owner::LetGoWith(_) | Owner::GoneFrom(_) => {
                reply.answer(|question| {
                    let ended = run(question.operation());
                    (question.answered(ended), ())
                });
            }
        }
    }

    /// What came of the operation in work, if one is.
    pub fn completion(&mut self) -> Option<Completion<A>> {
        let asked = match self.end.take()? {
            End::InWork(asked) => asked,
            free @ End::Free(_) => {
                self.end = Some(free);
                return None;
            }
        };
        let Ok((came, end)) = asked.try_answered() else {
            panic!("its owner had its turn: the operation is answered or let go");
        };
        self.end = Some(End::Free(end));
        Some(came.unwrap_or_else(|LetGo(question)| question.stopped()))
    }
}
