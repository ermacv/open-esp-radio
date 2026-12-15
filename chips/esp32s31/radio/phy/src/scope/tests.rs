//! The scope's order and outcomes, over a level that journals.

use super::{Level, within};
use crate::fault::PhyFault;
use crate::journal_runs::Ends;
use std::{vec, vec::Vec};

/// What a test's levels did, in order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Step {
    /// A set-up's write, by the level's name and its ordinal.
    Up(char, u8),
    /// A take-down's write.
    Down(char, u8),
    Body,
}

/// A level of two set-up writes and two take-down writes, which can fail
/// after its first set-up write and after its first take-down write: the
/// rest of the take-down still runs.
struct Journaled<'a> {
    name: char,
    steps: &'a mut Vec<Step>,
    set_up: Ends,
    take_down: Ends,
}

impl Level for Journaled<'_> {
    type SetUpFault = crate::fault::PhyFault;
    type TakeDownFault = crate::fault::PhyFault;

    fn set_up(&mut self) -> Result<(), Self::SetUpFault> {
        self.steps.push(Step::Up(self.name, 1));
        if self.set_up == Ends::Fails {
            return Err(PhyFault::FrequencyReady);
        }
        self.steps.push(Step::Up(self.name, 2));
        Ok(())
    }

    fn take_down(&mut self) -> Result<(), Self::TakeDownFault> {
        self.steps.push(Step::Down(self.name, 1));
        let answer = match self.take_down {
            Ends::Fails => Err(PhyFault::Pbus),
            Ends::Well => Ok(()),
        };
        self.steps.push(Step::Down(self.name, 2));
        answer
    }
}

fn level<'a>(name: char, steps: &'a mut Vec<Step>, set_up: Ends, take_down: Ends) -> Journaled<'a> {
    Journaled {
        name,
        steps,
        set_up,
        take_down,
    }
}

/// One scope: whether its set-up, its body and its take-down end well.
fn run(set_up: Ends, body: Ends, take_down: Ends) -> (Result<u8, PhyFault>, Vec<Step>) {
    let mut steps = Vec::new();
    let answer = within(level('a', &mut steps, set_up, take_down), |level| {
        level.steps.push(Step::Body);
        if body == Ends::Well {
            Ok(7)
        } else {
            Err(PhyFault::EstimatorReady)
        }
    });
    (answer, steps)
}

#[test]
fn the_answer_is_the_set_up_s_fault_then_the_body_s_then_the_take_down_s() {
    let whole = vec![
        Step::Up('a', 1),
        Step::Up('a', 2),
        Step::Body,
        Step::Down('a', 1),
        Step::Down('a', 2),
    ];
    assert_eq!(
        run(Ends::Well, Ends::Well, Ends::Well),
        (Ok(7), whole.clone())
    );
    assert_eq!(
        run(Ends::Well, Ends::Well, Ends::Fails),
        (Err(PhyFault::Pbus), whole.clone()),
        "the take-down's fault on the success arm"
    );
    assert_eq!(
        run(Ends::Well, Ends::Fails, Ends::Fails),
        (Err(PhyFault::EstimatorReady), whole.clone()),
        "the body's fault before the take-down's"
    );
    assert_eq!(
        run(Ends::Well, Ends::Fails, Ends::Well),
        (Err(PhyFault::EstimatorReady), whole)
    );
    let failed_set_up = vec![Step::Up('a', 1), Step::Down('a', 1), Step::Down('a', 2)];
    assert_eq!(
        run(Ends::Fails, Ends::Well, Ends::Fails),
        (Err(PhyFault::FrequencyReady), failed_set_up.clone()),
        "the set-up's fault before the take-down's"
    );
    assert_eq!(
        run(Ends::Fails, Ends::Well, Ends::Well),
        (Err(PhyFault::FrequencyReady), failed_set_up)
    );
}

#[test]
fn a_set_up_that_fails_in_its_middle_is_taken_down_once_and_its_body_never_runs() {
    let (answer, steps) = run(Ends::Fails, Ends::Well, Ends::Well);
    assert_eq!(answer, Err(PhyFault::FrequencyReady));
    assert!(!steps.contains(&Step::Body));
    let downs = steps
        .iter()
        .filter(|step| matches!(step, Step::Down('a', 1)))
        .count();
    assert_eq!(downs, 1);
}

#[test]
fn the_take_down_s_writes_after_its_failed_wait_still_run() {
    let (_, steps) = run(Ends::Well, Ends::Well, Ends::Fails);
    assert_eq!(steps.last(), Some(&Step::Down('a', 2)));
}

#[test]
fn nested_scopes_are_taken_down_in_the_reverse_of_their_set_up() {
    let mut outer_steps = Vec::new();
    let answer = within(
        level('o', &mut outer_steps, Ends::Well, Ends::Well),
        |outer| {
            within(level('i', outer.steps, Ends::Well, Ends::Well), |inner| {
                inner.steps.push(Step::Body);
                Err::<(), _>(PhyFault::EstimatorReady)
            })
        },
    );
    assert_eq!(answer, Err(PhyFault::EstimatorReady));
    assert_eq!(
        outer_steps,
        vec![
            Step::Up('o', 1),
            Step::Up('o', 2),
            Step::Up('i', 1),
            Step::Up('i', 2),
            Step::Body,
            Step::Down('i', 1),
            Step::Down('i', 2),
            Step::Down('o', 1),
            Step::Down('o', 2),
        ]
    );
}

#[test]
fn an_inner_take_down_s_fault_is_the_outer_body_s_and_holds_over_the_outer_one() {
    let mut steps = Vec::new();
    let answer = within(level('o', &mut steps, Ends::Well, Ends::Fails), |outer| {
        within(level('i', outer.steps, Ends::Well, Ends::Well), |_| {
            Ok::<_, PhyFault>(())
        })?;
        within(level('j', outer.steps, Ends::Well, Ends::Fails), |_| Ok(()))
    });
    // The inner `j`'s take-down fault is the outer body's; the outer
    // take-down's fault comes after it.
    assert_eq!(answer, Err(PhyFault::Pbus));
    assert_eq!(steps.last(), Some(&Step::Down('o', 2)));
}

/// Poll `future` to its end; none of these futures waits.
fn ready<F: core::future::Future>(future: F) -> F::Output {
    let mut future = core::pin::pin!(future);
    let mut context = core::task::Context::from_waker(core::task::Waker::noop());
    match future.as_mut().poll(&mut context) {
        core::task::Poll::Ready(output) => output,
        core::task::Poll::Pending => panic!("a test's body does not wait"),
    }
}

/// A future that waits once: pending at its first poll, ready after.
struct Once(bool);

impl core::future::Future for Once {
    type Output = ();

    fn poll(
        mut self: core::pin::Pin<&mut Self>,
        _: &mut core::task::Context<'_>,
    ) -> core::task::Poll<()> {
        if self.0 {
            core::task::Poll::Ready(())
        } else {
            self.0 = true;
            core::task::Poll::Pending
        }
    }
}

#[test]
fn the_waiting_scope_answers_and_takes_down_as_the_plain_one() {
    use super::within_waiting;
    for (set_up, body, take_down) in [
        (Ends::Well, Ends::Well, Ends::Well),
        (Ends::Well, Ends::Well, Ends::Fails),
        (Ends::Well, Ends::Fails, Ends::Fails),
        (Ends::Well, Ends::Fails, Ends::Well),
        (Ends::Fails, Ends::Well, Ends::Fails),
        (Ends::Fails, Ends::Well, Ends::Well),
    ] {
        let mut steps = Vec::new();
        let answer = ready(within_waiting(
            level('a', &mut steps, set_up, take_down),
            async |level: &mut Journaled<'_>| {
                level.steps.push(Step::Body);
                if body == Ends::Well {
                    Ok(7)
                } else {
                    Err(PhyFault::EstimatorReady)
                }
            },
        ));
        assert_eq!(
            (answer, steps),
            run(set_up, body, take_down),
            "{set_up:?} {body:?} {take_down:?}"
        );
    }
}

#[test]
fn nested_waiting_scopes_are_taken_down_in_the_reverse_of_their_set_up() {
    use super::within_waiting;
    let mut steps = Vec::new();
    let answer = ready(within_waiting(
        level('o', &mut steps, Ends::Well, Ends::Well),
        async |outer: &mut Journaled<'_>| {
            within_waiting(
                level('i', outer.steps, Ends::Well, Ends::Well),
                async |inner: &mut Journaled<'_>| {
                    inner.steps.push(Step::Body);
                    Err::<(), _>(PhyFault::EstimatorReady)
                },
            )
            .await
        },
    ));
    assert_eq!(answer, Err(PhyFault::EstimatorReady));
    assert_eq!(
        steps,
        vec![
            Step::Up('o', 1),
            Step::Up('o', 2),
            Step::Up('i', 1),
            Step::Up('i', 2),
            Step::Body,
            Step::Down('i', 1),
            Step::Down('i', 2),
            Step::Down('o', 1),
            Step::Down('o', 2),
        ]
    );
}

/// A future let go while its body waits takes its level down once, as
/// the body's end would.
#[test]
fn a_waiting_scope_let_go_in_its_wait_is_taken_down_once() {
    use super::within_waiting;
    let mut steps = Vec::new();
    {
        let mut future = core::pin::pin!(within_waiting(
            level('a', &mut steps, Ends::Well, Ends::Well),
            async |level: &mut Journaled<'_>| {
                level.steps.push(Step::Body);
                Once(false).await;
                Ok::<(), PhyFault>(())
            },
        ));
        let mut context = core::task::Context::from_waker(core::task::Waker::noop());
        assert!(future.as_mut().poll(&mut context).is_pending());
    }
    assert_eq!(
        steps,
        vec![
            Step::Up('a', 1),
            Step::Up('a', 2),
            Step::Body,
            Step::Down('a', 1),
            Step::Down('a', 2),
        ]
    );
}
