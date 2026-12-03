extern crate std;

use std::vec::Vec;

use super::*;

/// Every action of `transition` up to its completion.
fn actions<Pairs: Fn(usize) -> Option<usize>>(
    mut transition: ParallelTransition<Pairs>,
) -> Vec<ParallelAction<usize>> {
    let mut actions = Vec::new();
    loop {
        let action = transition.action();
        actions.push(action);
        if action == ParallelAction::Complete {
            return actions;
        }
        transition.advance().expect("a successor index");
    }
}

#[test]
fn a_parallel_pair_waits_for_host_0_then_host_1_before_the_next_pair() {
    assert_eq!(
        actions(ParallelTransition::new(
            |index: usize| (index < 2).then_some(index)
        )),
        [
            ParallelAction::SelectParallelMap,
            ParallelAction::StartPair(0),
            ParallelAction::AwaitIdle(Host::Host0),
            ParallelAction::AwaitIdle(Host::Host1),
            ParallelAction::StartPair(1),
            ParallelAction::AwaitIdle(Host::Host0),
            ParallelAction::AwaitIdle(Host::Host1),
            ParallelAction::RestoreMap,
            ParallelAction::Complete,
        ]
    );
}

#[test]
fn an_empty_parallel_sequence_still_selects_and_restores_the_map() {
    assert_eq!(
        actions(ParallelTransition::new(|_| None)),
        [
            ParallelAction::SelectParallelMap,
            ParallelAction::RestoreMap,
            ParallelAction::Complete,
        ]
    );
}

#[test]
fn the_pair_index_names_the_pair_published_or_awaited() {
    let mut transition = ParallelTransition::new(|index: usize| (index < 2).then_some(index));
    let mut indices = Vec::new();
    while transition.action::<usize>() != ParallelAction::Complete {
        indices.push(transition.pair_index());
        transition.advance::<usize>().expect("a successor index");
    }
    assert_eq!(
        indices,
        [
            None,
            Some(0),
            Some(0),
            Some(0),
            Some(1),
            Some(1),
            Some(1),
            Some(2),
        ]
    );
}

#[test]
fn parallel_index_exhaustion_changes_no_state() {
    let pairs = |_: usize| Some(7_u8);
    let mut transition = ParallelTransition::new(pairs);
    transition.phase = ParallelPhase::Await(usize::MAX, Host::Host1);
    let error = TransitionError::IndexExhausted { index: usize::MAX };
    assert_eq!(transition.advance(), Err(error));
    assert_eq!(transition.pair_index(), Some(usize::MAX));
    assert_eq!(transition.action(), ParallelAction::AwaitIdle(Host::Host1));
    assert_eq!(transition.advance(), Err(error));
}
