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

/// The right to ask the engine of the asker `A`, which its controller has.
pub type Right<A> = Asking<'static, Question<A>, Completion<A>>;

/// What becomes of the engine's owner.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Owner {
    /// It answers each operation.
    Lives,
    /// Its task is let go with the operation of this number, the first 0, and is run anew.
    LetGoWith(usize),
    /// Its task is let go with that one, and is never run again.
    GoneFrom(usize),
    /// It answers that one as the script says ([`Do::Answers`](crate::stand::Do::Answers)).
    AnswersLate(usize),
    /// It is gone with that one as the script says, and is never run again.
    GoesLate(usize),
}

/// The engine of the asker `A`: its owner's task, and the operation in work.
pub(crate) struct Curve<A: 'static> {
    work: Option<exchange::Asked<'static, Question<A>, Completion<A>>>,
    /// The operation in work waits for the script.
    waits: bool,
    /// The owner's end; none: it is gone.
    owner: Option<Answering<'static, Question<A>, Completion<A>>>,
    fate: Owner,
    asked: usize,
}

impl<A: 'static> Curve<A> {
    /// The engine, and the right to ask it.
    pub fn new(fate: Owner) -> (Self, Right<A>) {
        let (asking, answering) = Box::leak(Box::new(Exchange::new())).split();
        let engine = Self {
            work: None,
            waits: false,
            owner: Some(answering),
            fate,
            asked: 0,
        };
        (engine, asking)
    }

    /// `operation` is asked by the `right`, and its owner's task has its turn: whether an answer is there.
    pub fn compute(&mut self, (operation, right): (Operation<'_, A>, Right<A>)) -> bool {
        let before = self.work.replace(right.ask(Question::of(operation)));
        assert!(before.is_none(), "there is one right");
        let number = self.asked;
        self.asked += 1;
        self.waits =
            matches!(self.fate, Owner::AnswersLate(of) | Owner::GoesLate(of) if of == number);
        if !self.waits {
            self.serves(number);
        }
        !self.waits
    }

    /// The script lets the owner answer, or go.
    pub fn goes_on(&mut self) {
        if core::mem::take(&mut self.waits) {
            self.serves(self.asked - 1);
        }
    }

    fn serves(&mut self, number: usize) {
        let Some(owner) = &mut self.owner else {
            return;
        };
        let reply = owner.try_next().expect("it was asked");
        match self.fate {
            Owner::LetGoWith(which) if which == number => drop(reply),
            Owner::GoneFrom(which) | Owner::GoesLate(which) if which == number => {
                drop(reply);
                self.owner = None;
            }
            Owner::Lives
            | Owner::LetGoWith(_)
            | Owner::GoneFrom(_)
            | Owner::AnswersLate(_)
            | Owner::GoesLate(_) => {
                reply.answer(|question| {
                    let ended = run(question.operation());
                    (question.answered(ended), ())
                });
            }
        }
    }

    /// What came of the operation in work, if one is, with the right.
    pub fn completion(&mut self) -> Option<(Completion<A>, Right<A>)> {
        if self.waits {
            return None;
        }
        let Ok((came, right)) = self.work.take()?.try_answered() else {
            panic!("its owner had its turn: the operation is answered or let go");
        };
        let completion = came.unwrap_or_else(|LetGo(question)| question.stopped());
        Some((completion, right))
    }
}
