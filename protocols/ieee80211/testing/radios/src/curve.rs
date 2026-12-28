//! The curve engine of a radio, whose owner is another task: an operation crosses to it over an exchange,
//! with its operands copied, and its completion crosses back.
//!
//! The owner may be let go with an operation in work ([`Owner`]). The operation comes back then, with the
//! one maker of its completion, and whoever asked spends that as the engine's stop: the machine that waits
//! hears what it hears of any engine that stopped.

use std::boxed::Box;

use oer_portable_crypto_contracts_engine::block::EngineStopped;
use oer_portable_crypto_contracts_engine::curve::procedure::{Decompression, Turn};
use oer_portable_crypto_contracts_engine::curve::{
    Add, Asked, Check, Completion, Decompress, FieldElement, MAP_LEN, Map, Multiply, Operation,
    Point, Scalar,
};
use oer_portable_crypto_software_curve::{Field, run};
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

/// An operation with operands of its own.
enum Crosses<A> {
    Multiply(Scalar, Point, Asked<A, Multiply>),
    Check(FieldElement, FieldElement, Asked<A, Check>),
    Add(Point, Point, Asked<A, Add>),
    Map([u8; MAP_LEN], Asked<A, Map>),
    Decompress(Decompression, Asked<A, Decompress>),
}

impl<A> Crosses<A> {
    fn of(operation: Operation<'_, A>) -> Self {
        let element = |of: &FieldElement| FieldElement::new(of.octets()).expect("it is one");
        match operation {
            Operation::Multiply {
                scalar,
                point,
                asked,
            } => {
                let scalar = Scalar::new(scalar.octets()).expect("it is one");
                Self::Multiply(scalar, point.duplicate(), asked)
            }
            Operation::Check { x, y, asked } => Self::Check(element(x), element(y), asked),
            Operation::Add {
                first,
                second,
                asked,
            } => Self::Add(first.duplicate(), second.duplicate(), asked),
            Operation::Map { value, asked } => Self::Map(*value, asked),
            Operation::Decompress { x, y, asked } => {
                Self::Decompress(Decompression::new(x, y), asked)
            }
        }
    }

    /// The engine computes it.
    fn run(self) -> Completion<A> {
        match self {
            Self::Multiply(scalar, point, asked) => run(Operation::Multiply {
                scalar: &scalar,
                point: &point,
                asked,
            }),
            Self::Check(x, y, asked) => run(Operation::Check {
                x: &x,
                y: &y,
                asked,
            }),
            Self::Add(first, second, asked) => run(Operation::Add {
                first: &first,
                second: &second,
                asked,
            }),
            Self::Map(value, asked) => run(Operation::Map {
                value: &value,
                asked,
            }),
            Self::Decompress(mut search, asked) => loop {
                match search.turn(&mut Field) {
                    Ok(Turn::Ended(candidate)) => break asked.decompressed(candidate),
                    Ok(_) => {}
                    Err(stopped) => break asked.stopped(stopped),
                }
            },
        }
    }

    /// Nobody computes it.
    fn stopped(self) -> Completion<A> {
        match self {
            Self::Multiply(_, _, asked) => asked.stopped(EngineStopped),
            Self::Check(_, _, asked) => asked.stopped(EngineStopped),
            Self::Add(_, _, asked) => asked.stopped(EngineStopped),
            Self::Map(_, asked) => asked.stopped(EngineStopped),
            Self::Decompress(_, asked) => asked.stopped(EngineStopped),
        }
    }
}

/// The asking end, in the state it is in.
enum End<A: 'static> {
    Free(Asking<'static, Crosses<A>, Completion<A>>),
    InWork(exchange::Asked<'static, Crosses<A>, Completion<A>>),
}

/// The engine of the asker `A`: the asker's end, and its owner's task.
pub(crate) struct Curve<A: 'static> {
    /// Absent only inside a call, which gives the end away and puts it back.
    end: Option<End<A>>,
    /// The owner's end; none: it is gone.
    owner: Option<Answering<'static, Crosses<A>, Completion<A>>>,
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
        self.end = Some(End::InWork(end.ask(Crosses::of(operation))));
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
                reply.answer(|operation| (operation.run(), ()));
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
        Some(came.unwrap_or_else(|LetGo(operation)| operation.stopped()))
    }
}
