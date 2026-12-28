//! An operation with operands of its own, which crosses to the engine's owner in another task.

use core::marker::PhantomData;

use zeroize::Zeroizing;

use super::{
    Add, Asked, Check, Completion, Decompress, LEN, MAP_LEN, Map, Multiply, Operation, Parity,
    Point, Scalar,
};
use crate::block::EngineStopped;

/// An operation of the asker `A` whose operands are its own copies, erased with it: for an engine that
/// is another task's, where nothing can be lent.
///
/// Whoever has the engine computes [`Self::operation`], which borrows the operands for the start alone,
/// and makes the asker's completion of its end ([`Self::answered`]). So the question stays whole until its
/// answer: if its engine's task ends first, whoever has the question answers it by [`Self::stopped`].
///
/// ```compile_fail,E0382
/// use oer_portable_crypto_contracts_engine::curve::Question;
/// fn twice<A>(question: Question<A>) {
///     let _first = question.stopped();
///     let _second = question.stopped();
/// }
/// ```
///
/// The end of one asker's operation is no other's:
///
/// ```compile_fail,E0308
/// use oer_portable_crypto_contracts_engine::curve::{Completion, Question, Relayed};
/// fn mixed<A, B>(question: Question<A>, ended: Completion<Relayed<B>>) -> Completion<A> {
///     question.answered(ended)
/// }
/// ```
#[must_use = "answer the question, or its asker waits for ever"]
pub struct Question<A>(Operands<A>);

/// What the operation computes with, and the one maker of its completion.
enum Operands<A> {
    Multiply(Scalar, Point, Asked<A, Multiply>),
    /// The coordinates lie in what makes the completion.
    Check(Asked<A, Check>),
    Add(Point, Point, Asked<A, Add>),
    Map(Zeroizing<[u8; MAP_LEN]>, Asked<A, Map>),
    Decompress(Zeroizing<[u8; LEN]>, Parity, Asked<A, Decompress>),
}

/// The asker of a [`Question`]'s operation on behalf of its asker `A`. Nobody else has one.
pub struct Relayed<A>(PhantomData<fn() -> A>);

impl<A> Question<A> {
    /// `operation`, with copies of its operands.
    pub fn of(operation: Operation<'_, A>) -> Self {
        Self(match operation {
            Operation::Multiply {
                scalar,
                point,
                asked,
            } => Operands::Multiply(Scalar(scalar.0), point.duplicate(), asked),
            Operation::Check { asked, .. } => Operands::Check(asked),
            Operation::Add {
                first,
                second,
                asked,
            } => Operands::Add(first.duplicate(), second.duplicate(), asked),
            Operation::Map { value, asked } => Operands::Map(Zeroizing::new(*value), asked),
            Operation::Decompress { x, y, asked } => {
                Operands::Decompress(Zeroizing::new(*x), Parity(y.0), asked)
            }
        })
    }

    /// The operation, for the engine.
    pub fn operation(&self) -> Operation<'_, Relayed<A>> {
        match &self.0 {
            Operands::Multiply(scalar, point, _) => Operation::Multiply {
                scalar,
                point,
                asked: Asked::of(Multiply(())),
            },
            Operands::Check(asked) => {
                let Check { x, y } = &asked.of;
                Operation::Check {
                    x,
                    y,
                    asked: Asked::of(Check {
                        x: x.duplicate(),
                        y: y.duplicate(),
                    }),
                }
            }
            Operands::Add(first, second, _) => Operation::Add {
                first,
                second,
                asked: Asked::of(Add(())),
            },
            Operands::Map(value, _) => Operation::Map {
                value,
                asked: Asked::of(Map(())),
            },
            Operands::Decompress(x, y, _) => Operation::Decompress {
                x,
                y,
                asked: Asked::of(Decompress(())),
            },
        }
    }

    /// Its answer, of the end of [`Self::operation`].
    pub fn answered(self, ended: Completion<Relayed<A>>) -> Completion<A> {
        Completion::of(ended.end)
    }

    /// No engine computes it.
    pub fn stopped(self) -> Completion<A> {
        Completion::of(Err(EngineStopped))
    }
}
