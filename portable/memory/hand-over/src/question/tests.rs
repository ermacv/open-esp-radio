extern crate std;

use super::*;
use std::{
    boxed::Box,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
};

fn question() -> (Asker<3>, Answerer<3>, Ask) {
    Box::leak(Box::new(Question::new())).split()
}

#[test]
fn nothing_is_asked_before_the_question_and_the_answer_gives_the_permit_back() {
    let (mut asker, mut answerer, ask) = question();
    assert!(answerer.question().is_none(), "no question out");
    let asked = asker.ask(ask);
    let Err(asked) = asker.answer(asked) else {
        panic!("not answered yet");
    };
    answerer.question().expect("the question").answer([1, 2, 3]);
    assert!(answerer.question().is_none(), "answered once");
    let (words, ask) = asker.answer(asked).ok().expect("the answer");
    assert_eq!(words, [1, 2, 3]);
    // The permit back: a second question, and its own answer.
    let asked = asker.ask(ask);
    answerer
        .question()
        .expect("the second question")
        .answer([4, 5, 6]);
    assert_eq!(
        asker.answer(asked).ok().map(|(words, _)| words),
        Some([4, 5, 6])
    );
}

#[test]
fn a_reply_let_go_leaves_the_question_out_for_the_next_look() {
    let (mut asker, mut answerer, ask) = question();
    let asked = asker.ask(ask);
    let reply = answerer.question();
    assert!(reply.is_some(), "the question is out");
    let _ = reply;
    let Err(asked) = asker.answer(asked) else {
        panic!("no answer was given");
    };
    answerer.question().expect("still out").answer([7, 8, 9]);
    assert_eq!(
        asker.answer(asked).ok().map(|(words, _)| words),
        Some([7, 8, 9])
    );
}

#[test]
fn an_answerer_on_another_thread_gives_each_answer_whole() {
    let (mut asker, mut answerer, mut ask) = question();
    // How often the answerer has looked: what the asker's wait is bounded by. A look of its own says
    // nothing of a thread that the machine does not run.
    let looked = Arc::new(AtomicU32::new(0));
    const LOOKS: u32 = 100_000;
    let looks = Arc::clone(&looked);
    let mut answering = Some(std::thread::spawn(move || {
        let mut answered = 0_u32;
        // An asker that failed let its half go.
        while answered < 2_000 && Arc::strong_count(&looks) > 1 {
            if let Some(reply) = answerer.question() {
                answered += 1;
                reply.answer([answered, answered * 2, answered * 3]);
            }
            // ORDERING: a count alone, read to end a wait. A stronger one would order the question's
            // own words, which the test is of.
            looks.fetch_add(1, Ordering::Relaxed);
        }
        answered
    }));
    let mut ended = None;
    for round in 1..=2_000_u32 {
        let mut asked = asker.ask(ask);
        // ORDERING: as above.
        let from = looked.load(Ordering::Relaxed);
        let words = loop {
            // Joined before the answer is looked for: what the answerer wrote is seen from then on.
            // That a thread is finished says nothing of its writes.
            if let Some(over) = answering.take_if(|answering| answering.is_finished()) {
                ended = Some(over.join().expect("the answerer ends"));
            }
            // ORDERING: as above.
            let over =
                ended.is_some() || looked.load(Ordering::Relaxed).wrapping_sub(from) >= LOOKS;
            match asker.answer(asked) {
                Ok((words, back)) => {
                    ask = back;
                    break words;
                }
                Err(out) => asked = out,
            }
            assert!(!over, "round {round}: no answer");
        };
        assert_eq!(words, [round, round * 2, round * 3]);
    }
    if let Some(answering) = answering {
        ended = Some(answering.join().expect("the answerer ends"));
    }
    assert_eq!(ended, Some(2_000));
}
