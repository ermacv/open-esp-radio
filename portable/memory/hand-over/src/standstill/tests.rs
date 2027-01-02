use oer_portable_time_values::Instant;

use super::*;

type Place = Standstill<oer_portable_time_values::Monotonic>;

const SOON: Option<Instant> = Some(Instant::from_micros(0x1_2345_6789));

#[test]
fn a_side_that_does_not_rest_is_not_asked() {
    let mut place = Place::new();
    let (mut rester, mut holder) = place.split();
    assert!(holder.ask().is_none());
    drop(rester.rest(SOON));
    assert!(holder.ask().is_none());
}

#[test]
fn work_that_came_meanwhile_is_a_no() {
    let mut place = Place::new();
    let (mut rester, mut holder) = place.split();
    let rests = rester.rest(SOON);
    assert_eq!(rests.wish(), Wish::None);
    let Some(question) = holder.ask() else {
        panic!("it rests");
    };
    assert_eq!(rests.wish(), Wish::Still);
    let Answer::Waits(question) = question.answer() else {
        panic!("nobody answered");
    };
    drop(rests);
    assert!(matches!(question.answer(), Answer::No));
}

/// It rested anew before the holder looked: that is no answer to the question.
#[test]
fn a_rest_said_anew_answers_no_question() {
    let mut place = Place::new();
    let (mut rester, mut holder) = place.split();
    let rests = rester.rest(SOON);
    let Some(question) = holder.ask() else {
        panic!("it rests");
    };
    drop(rests);
    let rests = rester.rest(None);
    assert!(question.take_back().is_none());
    assert_eq!(rests.wish(), Wish::None);
}

#[test]
fn a_side_that_is_held_says_until_when_and_goes_on_at_the_end() {
    for until in [SOON, None] {
        let mut place = Place::new();
        let (mut rester, mut holder) = place.split();
        let rests = rester.rest(until);
        let mut question = holder.ask();
        let mut held = None;
        // The rester's turns: the holder finds the answer in the first, and lets go in the third.
        let mut turns = 0;
        rests.hold(|| {
            turns += 1;
            if let Some(question) = question.take()
                && let Answer::Held(still) = question.answer()
            {
                assert_eq!(still.until(), until);
                held = Some(still);
            }
            if turns == 3 {
                held = None;
            }
        });
        assert_eq!(turns, 3);
    }
}

#[test]
fn an_answer_behind_a_question_taken_back_holds_nobody() {
    let mut place = Place::new();
    let (mut rester, mut holder) = place.split();
    let rests = rester.rest(SOON);
    let Some(question) = holder.ask() else {
        panic!("it rests");
    };
    assert_eq!(rests.wish(), Wish::Still);
    assert!(question.take_back().is_none());
    assert_eq!(rests.wish(), Wish::TakenBack);
    rests.hold(|| panic!("nobody asks"));
}

/// The holder gave up, and the answer had come: it is the answer, and its end lets go. A question that is let go does the same.
#[test]
fn an_answer_before_the_question_is_taken_back_is_the_answer() {
    for look in [true, false] {
        let mut place = Place::new();
        let (mut rester, mut holder) = place.split();
        let rests = rester.rest(SOON);
        let mut question = holder.ask();
        let mut turns = 0;
        rests.hold(|| {
            turns += 1;
            let question = question.take();
            if look {
                let held = question.and_then(Question::take_back);
                assert!(held.is_some_and(|held| held.until() == SOON));
            }
        });
        assert_eq!(turns, 1);
    }
}
