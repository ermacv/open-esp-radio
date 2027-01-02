use core::cell::Cell;
use core::task::Context;

use oer_portable_memory_hand_over::{Answer, Standstill};

use super::*;

const SOON: Option<Count> = Some(Count::new(7));

/// How often the other hart was told.
struct Told(Cell<u32>);

impl QueueNotify for Told {
    fn register(&self, _: &mut Context<'_>) {}
    fn notify(&self) {
        self.0.set(self.0.get() + 1);
    }
}

#[test]
fn a_rest_is_told_and_ends_with_its_wait() {
    let mut place = Standstill::new();
    let (mut rester, mut holder) = place.split();
    let told = Told(Cell::new(0));
    let mut waited = false;
    rests(&mut rester, SOON, &told, || false, || waited = true);
    assert!(waited);
    assert_eq!(told.0.get(), 1);
    assert!(holder.ask().is_none(), "it works again");
}

/// The question comes while the hart waits, and a task is woken behind it: the task goes first.
#[test]
fn a_hart_with_work_is_not_held() {
    let mut place = Standstill::new();
    let (mut rester, mut holder) = place.split();
    let works = Cell::new(false);
    let mut question = None;
    let asking = &mut holder;
    let asks = || {
        question = { asking }.ask();
        works.set(true);
    };
    rests(&mut rester, SOON, &Told(Cell::new(0)), || works.get(), asks);
    let question = question.expect("it rested as it waited");
    assert!(matches!(question.answer(), Answer::No));
}

/// Work that came ahead of the word raised its interrupt ahead of it: nothing would end the wait.
#[test]
fn a_hart_whose_work_came_first_does_not_wait() {
    let mut place = Standstill::new();
    let (mut rester, _holder) = place.split();
    let told = Told(Cell::new(0));
    rests(&mut rester, SOON, &told, || true, || panic!("it waited"));
}
