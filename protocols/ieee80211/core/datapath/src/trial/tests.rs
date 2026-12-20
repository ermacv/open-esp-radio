//! The book over a model of one queue's port: what was sent, as what, and
//! what came back.

use super::*;
use std::vec::Vec;

const CAP: usize = 8;
type R = Record<CAP>;

/// A frame's buffer in the model: which MSDU, and whether its Retry bit
/// was set.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Body {
    msdu: u16,
    retry: bool,
}

const fn body(msdu: u16) -> Body {
    Body { msdu, retry: false }
}

/// What a send gave the port.
#[derive(Debug, Eq, PartialEq)]
enum Sent {
    Single(Body),
    Aggregate(Vec<Body>),
}

enum ModelAir {
    Free,
    OnAir(Vec<(Body, R)>),
    Ended(Vec<(Body, R)>),
}

/// The port's model: its air, the sends it saw, whether its hardware ends
/// the chain on the next look and whether it holds it at a settlement.
struct Model {
    air: ModelAir,
    sent: Vec<Sent>,
    ending: Ending,
    detach: Detach,
}

/// Whether the hardware ends the chain on the next look.
#[derive(Clone, Copy)]
enum Ending {
    Now,
    Later,
}

/// Whether the hardware lets the ended chain go at a settlement.
#[derive(Clone, Copy)]
enum Detach {
    Lets,
    Holds,
}

impl Model {
    const fn new() -> Self {
        Self {
            air: ModelAir::Free,
            sent: Vec::new(),
            ending: Ending::Now,
            detach: Detach::Lets,
        }
    }

    /// The records the port holds now, in the chain's order.
    fn holding(&self) -> Vec<u16> {
        match &self.air {
            ModelAir::Free => Vec::new(),
            ModelAir::OnAir(chain) | ModelAir::Ended(chain) => {
                chain.iter().map(|(_, r)| r.msdu).collect()
            }
        }
    }
}

struct Access;
struct Free<'p>(&'p mut Model);
struct OnAir<'p>(&'p mut Model);
struct Ended<'p>(&'p mut Model);

impl OneQueuePort<R> for Model {
    type Frame = Body;
    type Access<'p> = Access;
    type Free<'p> = Free<'p>;
    type OnAir<'p> = OnAir<'p>;
    type Ended<'p> = Ended<'p>;

    fn queue(&mut self) -> (Access, AirNow<Free<'_>, OnAir<'_>, Ended<'_>>) {
        let air = match self.air {
            ModelAir::Free => AirNow::Free(Free(self)),
            ModelAir::OnAir(_) => AirNow::OnAir(OnAir(self)),
            ModelAir::Ended(_) => AirNow::Ended(Ended(self)),
        };
        (Access, air)
    }
}

impl FrameAccess<Body> for Access {
    fn mark_retry(&self, frame: &mut Body) {
        frame.retry = true;
    }
}

impl<'p> FreeAir<R> for Free<'p> {
    type Frame = Body;
    type OnAir = OnAir<'p>;

    fn send_single(self, first: (Body, R)) -> OnAir<'p> {
        self.0.sent.push(Sent::Single(first.0));
        self.0.air = ModelAir::OnAir(std::vec![first]);
        OnAir(self.0)
    }

    fn send_aggregate(self, first: (Body, R), rest: impl Iterator<Item = (Body, R)>) -> OnAir<'p> {
        let mut chain = std::vec![first];
        chain.extend(rest);
        self.0
            .sent
            .push(Sent::Aggregate(chain.iter().map(|(b, _)| *b).collect()));
        self.0.air = ModelAir::OnAir(chain);
        OnAir(self.0)
    }
}

/// The record of a chain's first frame.
fn first_of(air: &ModelAir) -> R {
    match air {
        ModelAir::OnAir(chain) | ModelAir::Ended(chain) => match chain.first() {
            Some((_, record)) => *record,
            None => panic!("a chain has a first frame"),
        },
        ModelAir::Free => panic!("a chain's view over the free air"),
    }
}

impl<'p> OnAirChain<R> for OnAir<'p> {
    type Ended = Ended<'p>;

    fn first(&self) -> R {
        first_of(&self.0.air)
    }

    fn ended(self) -> Result<Ended<'p>, Self> {
        if let Ending::Later = self.0.ending {
            return Err(self);
        }
        let ModelAir::OnAir(chain) = &mut self.0.air else {
            return Err(self);
        };
        let chain = core::mem::take(chain);
        self.0.air = ModelAir::Ended(chain);
        Ok(Ended(self.0))
    }
}

impl<'p> EndedChain<R> for Ended<'p> {
    type Frame = Body;
    type Free = Free<'p>;

    fn first(&self) -> R {
        first_of(&self.0.air)
    }

    fn settle(self, mut each: impl FnMut(Body, R)) -> Result<Free<'p>, Self> {
        if let Detach::Holds = self.0.detach {
            return Err(self);
        }
        let ModelAir::Ended(chain) = &mut self.0.air else {
            return Err(self);
        };
        let chain = core::mem::take(chain);
        self.0.air = ModelAir::Free;
        for (frame, record) in chain {
            each(frame, record);
        }
        Ok(Free(self.0))
    }
}

/// A book with `msdus` waiting, in order, filled on `model`'s air.
fn filled(model: &mut Model, msdus: impl IntoIterator<Item = u16>) -> Book<Body, CAP> {
    let mut book = Book::new();
    for msdu in msdus {
        assert!(matches!(
            book.fill(model, msdu, msdu, body(msdu)),
            Filled::Waits(_)
        ));
    }
    book
}

fn waiting(book: &Book<Body, CAP>) -> Vec<u16> {
    book.waiting().map(|r| r.msdu).collect()
}

/// What a settlement ended and sent home.
#[derive(Default)]
struct Ends {
    done: Vec<(u16, Outcome)>,
    home: Vec<Body>,
}

fn settle_with(
    model: &mut Model,
    book: &mut Book<Body, CAP>,
    delivered: impl Fn(u16) -> bool,
) -> (Settled, Ends) {
    let mut ends = Ends::default();
    let settled = settle(
        model,
        book,
        |r| delivered(r.msdu),
        |r, outcome| ends.done.push((r.msdu, outcome)),
        |frame| ends.home.push(frame),
    );
    (settled, ends)
}

#[test]
fn a_fill_takes_the_next_slot_and_a_full_book_gives_the_handle_back() {
    let mut model = Model::new();
    let mut book = filled(&mut model, 0..8);
    assert_eq!(book.fill(&mut model, 8, 8, body(8)), Filled::Full(body(8)));
    assert_eq!(waiting(&book), (0..8).collect::<Vec<_>>());
}

#[test]
fn an_aggregate_and_a_single_go_from_one_set_of_waiting_frames() {
    let mut model = Model::new();
    let mut book = filled(&mut model, 0..5);
    let published = publish_aggregate(&mut model, &mut book, |r| {
        if r.msdu < 3 { Joins::Yes } else { Joins::No }
    });
    assert_eq!(published, Published::Aggregate(3));
    assert_eq!(model.holding(), [0, 1, 2]);
    assert_eq!(waiting(&book), [3, 4]);

    let (settled, ends) = settle_with(&mut model, &mut book, |_| true);
    assert_eq!(settled, Settled::Ended);
    assert_eq!(ends.home, [body(0), body(1), body(2)]);

    assert_eq!(publish_single(&mut model, &mut book), Published::Single);
    assert_eq!(waiting(&book), [4]);
    assert_eq!(
        model.sent,
        [
            Sent::Aggregate(std::vec![body(0), body(1), body(2)]),
            Sent::Single(body(3)),
        ]
    );
}

#[test]
fn a_decision_that_refuses_the_oldest_sends_nothing_and_takes_nothing() {
    let mut model = Model::new();
    let mut book = filled(&mut model, 0..3);
    let published = publish_aggregate(&mut model, &mut book, |_| Joins::No);
    assert_eq!(published, Published::Nothing);
    assert_eq!(waiting(&book), [0, 1, 2]);
    assert!(model.sent.is_empty());
}

#[test]
fn a_publication_on_a_busy_air_or_of_an_empty_book_sends_nothing() {
    let mut model = Model::new();
    let mut book = filled(&mut model, 0..2);
    assert_eq!(publish_single(&mut model, &mut book), Published::Single);
    assert_eq!(publish_single(&mut model, &mut book), Published::Busy);
    let (_, _) = settle_with(&mut model, &mut book, |_| true);
    assert_eq!(publish_single(&mut model, &mut book), Published::Single);
    let (_, _) = settle_with(&mut model, &mut book, |_| true);
    assert_eq!(publish_single(&mut model, &mut book), Published::Nothing);
}

#[test]
fn the_kept_frames_go_back_before_the_waiting_ones_with_their_retry_set() {
    let mut model = Model::new();
    let mut book = filled(&mut model, 0..4);
    let published = publish_aggregate(&mut model, &mut book, |r| {
        if r.msdu < 3 { Joins::Yes } else { Joins::No }
    });
    assert_eq!(published, Published::Aggregate(3));
    // Younger frames come while the chain is on the air.
    assert!(matches!(
        book.fill(&mut model, 4, 4, body(4)),
        Filled::Waits(_)
    ));
    assert!(matches!(
        book.fill(&mut model, 5, 5, body(5)),
        Filled::Waits(_)
    ));

    let (settled, ends) = settle_with(&mut model, &mut book, |msdu| msdu == 1);
    assert_eq!(settled, Settled::Ended);
    assert_eq!(ends.done, [(1, Outcome::Delivered)]);
    assert_eq!(ends.home, [body(1)]);
    assert_eq!(waiting(&book), [0, 2, 3, 4, 5]);

    let published = publish_aggregate(&mut model, &mut book, |_| Joins::Yes);
    assert_eq!(published, Published::Aggregate(5));
    let retried = Body {
        retry: true,
        ..body(0)
    };
    let Some(Sent::Aggregate(last)) = model.sent.last() else {
        panic!("an aggregate went");
    };
    assert_eq!(
        last,
        &[
            retried,
            Body {
                retry: true,
                ..body(2)
            },
            body(3),
            body(4),
            body(5)
        ]
    );
}

#[test]
fn a_stuck_detach_gives_nothing_back_and_loses_no_record() {
    let mut model = Model::new();
    let mut book = filled(&mut model, 0..3);
    let _ = publish_aggregate(&mut model, &mut book, |_| Joins::Yes);
    model.detach = Detach::Holds;
    let (settled, ends) = settle_with(&mut model, &mut book, |_| true);
    assert_eq!(settled, Settled::Held);
    assert!(ends.done.is_empty() && ends.home.is_empty());
    assert_eq!(model.holding(), [0, 1, 2]);
    assert!(waiting(&book).is_empty());

    // The port's stop gives the chain back; here the hardware lets it go.
    model.detach = Detach::Lets;
    let (settled, ends) = settle_with(&mut model, &mut book, |_| true);
    assert_eq!(settled, Settled::Ended);
    assert_eq!(ends.home, [body(0), body(1), body(2)]);
}

#[test]
fn a_chain_still_on_the_air_is_left_there() {
    let mut model = Model::new();
    let mut book = filled(&mut model, 0..1);
    let _ = publish_single(&mut model, &mut book);
    model.ending = Ending::Later;
    let (settled, ends) = settle_with(&mut model, &mut book, |_| true);
    assert_eq!(settled, Settled::OnAir);
    assert!(ends.home.is_empty());
    assert_eq!(model.holding(), [0]);
}

#[test]
fn a_withdrawal_of_one_from_the_middle_and_of_all_needs_no_port() {
    let mut model = Model::new();
    let mut book = Book::<Body, CAP>::new();
    let mut slots = Vec::new();
    for msdu in 0..5 {
        let Filled::Waits(at) = book.fill(&mut model, msdu, msdu, body(msdu)) else {
            panic!("room for five");
        };
        slots.push(at);
    }
    let (record, frame) = book.withdraw(slots[2]).expect("a frame waits there");
    assert_eq!((record.msdu, frame), (2, body(2)));
    assert_eq!(book.withdraw(slots[2]), None);
    assert_eq!(waiting(&book), [0, 1, 3, 4]);

    let mut all = Vec::new();
    book.withdraw_all(|record, frame| all.push((record.msdu, frame)));
    assert_eq!(
        all,
        [(0, body(0)), (1, body(1)), (3, body(3)), (4, body(4))]
    );
    assert!(waiting(&book).is_empty());
    assert!(matches!(
        book.fill(&mut model, 5, 5, body(5)),
        Filled::Waits(_)
    ));
}

#[test]
fn a_fill_that_would_take_the_slot_of_the_oldest_frame_on_the_air_is_refused() {
    let mut model = Model::new();
    let mut book = filled(&mut model, 0..8);
    let _ = publish_aggregate(&mut model, &mut book, |r| {
        if r.msdu < 2 { Joins::Yes } else { Joins::No }
    });
    // The book wrapped: the next slot is the own slot of frame 0, on the
    // air.
    assert_eq!(book.fill(&mut model, 8, 8, body(8)), Filled::OnAir(body(8)));
    let (settled, ends) = settle_with(&mut model, &mut book, |_| false);
    assert_eq!(settled, Settled::Ended);
    assert!(ends.done.is_empty() && ends.home.is_empty());
    assert_eq!(waiting(&book), (0..8).collect::<Vec<_>>());
    // Settled and kept, frame 0 waits in its slot: the book is full.
    assert_eq!(book.fill(&mut model, 8, 8, body(8)), Filled::Full(body(8)));
}

/// One step of a sequence of the book's operations.
#[derive(Clone, Copy, Debug)]
enum Step {
    Fill,
    Single,
    Aggregate,
    SettleDelivered,
    SettleKept,
    WithdrawOldest,
    Hold,
}

const STEPS: [Step; 7] = [
    Step::Fill,
    Step::Single,
    Step::Aggregate,
    Step::SettleDelivered,
    Step::SettleKept,
    Step::WithdrawOldest,
    Step::Hold,
];

/// Every sequence of `depth` steps over a book of three: the refusal of a
/// kept frame's slot is never reached, and every frame filled is in one
/// place: waiting, on the air, or ended (home or withdrawn).
#[test]
fn over_every_order_of_operations_no_kept_frame_finds_its_slot_taken() {
    const SMALL: usize = 3;
    type Small = Record<SMALL>;

    /// Where the small model's chain is.
    #[derive(Clone, Copy)]
    enum Stage {
        OnAir,
        Ended,
    }
    struct SmallModel {
        air: Vec<(Body, Small)>,
        stage: Stage,
        detach: Detach,
    }
    struct SmallFree<'p>(&'p mut SmallModel);
    struct SmallOnAir<'p>(&'p mut SmallModel);
    struct SmallEnded<'p>(&'p mut SmallModel);
    impl OneQueuePort<Small> for SmallModel {
        type Frame = Body;
        type Access<'p> = Access;
        type Free<'p> = SmallFree<'p>;
        type OnAir<'p> = SmallOnAir<'p>;
        type Ended<'p> = SmallEnded<'p>;
        fn queue(
            &mut self,
        ) -> (
            Access,
            AirNow<SmallFree<'_>, SmallOnAir<'_>, SmallEnded<'_>>,
        ) {
            let air = if self.air.is_empty() {
                AirNow::Free(SmallFree(self))
            } else {
                match self.stage {
                    Stage::Ended => AirNow::Ended(SmallEnded(self)),
                    Stage::OnAir => AirNow::OnAir(SmallOnAir(self)),
                }
            };
            (Access, air)
        }
    }
    impl<'p> FreeAir<Small> for SmallFree<'p> {
        type Frame = Body;
        type OnAir = SmallOnAir<'p>;
        fn send_single(self, first: (Body, Small)) -> SmallOnAir<'p> {
            self.0.air = std::vec![first];
            SmallOnAir(self.0)
        }
        fn send_aggregate(
            self,
            first: (Body, Small),
            rest: impl Iterator<Item = (Body, Small)>,
        ) -> SmallOnAir<'p> {
            self.0.air = std::vec![first];
            self.0.air.extend(rest);
            SmallOnAir(self.0)
        }
    }
    impl<'p> OnAirChain<Small> for SmallOnAir<'p> {
        type Ended = SmallEnded<'p>;
        fn first(&self) -> Small {
            self.0.air[0].1
        }
        fn ended(self) -> Result<SmallEnded<'p>, Self> {
            self.0.stage = Stage::Ended;
            Ok(SmallEnded(self.0))
        }
    }
    impl<'p> EndedChain<Small> for SmallEnded<'p> {
        type Frame = Body;
        type Free = SmallFree<'p>;
        fn first(&self) -> Small {
            self.0.air[0].1
        }
        fn settle(self, mut each: impl FnMut(Body, Small)) -> Result<SmallFree<'p>, Self> {
            if let Detach::Holds = self.0.detach {
                return Err(self);
            }
            self.0.stage = Stage::OnAir;
            for (frame, record) in core::mem::take(&mut self.0.air) {
                each(frame, record);
            }
            Ok(SmallFree(self.0))
        }
    }

    fn run(steps: &[Step]) {
        let mut model = SmallModel {
            air: Vec::new(),
            stage: Stage::OnAir,
            detach: Detach::Lets,
        };
        let mut book = Book::<Body, SMALL>::new();
        let mut filled = 0_u16;
        let mut gone = 0_usize;
        for step in steps {
            match step {
                Step::Fill => {
                    if let Filled::Waits(_) = book.fill(&mut model, filled, filled, body(filled)) {
                        filled += 1;
                    }
                }
                Step::Single => {
                    let _ = publish_single(&mut model, &mut book);
                }
                Step::Aggregate => {
                    let _ = publish_aggregate(&mut model, &mut book, |_| Joins::Yes);
                }
                Step::SettleDelivered | Step::SettleKept => {
                    model.detach = Detach::Lets;
                    let kept = matches!(step, Step::SettleKept);
                    let mut outcomes = Vec::new();
                    let mut home = 0_usize;
                    let _ = settle(
                        &mut model,
                        &mut book,
                        |_| !kept,
                        |_, outcome| outcomes.push(outcome),
                        |_| home += 1,
                    );
                    assert!(
                        !outcomes.contains(&Outcome::NoRoom),
                        "a kept frame found its slot taken: {steps:?}"
                    );
                    gone += home;
                }
                Step::WithdrawOldest => {
                    let oldest = book.waiting().next();
                    if let Some(oldest) = oldest {
                        let _ = book.withdraw(oldest.slot);
                        gone += 1;
                    }
                }
                Step::Hold => model.detach = Detach::Holds,
            }
            let waiting = book.waiting().count();
            assert_eq!(
                waiting + model.air.len() + gone,
                usize::from(filled),
                "a frame lost or doubled: {steps:?}"
            );
        }
    }

    let depth = 7;
    let mut steps = std::vec![Step::Fill; depth];
    let mut counter = std::vec![0_usize; depth];
    loop {
        for (step, at) in steps.iter_mut().zip(&counter) {
            *step = STEPS[*at];
        }
        run(&steps);
        let mut digit = 0;
        loop {
            if digit == depth {
                return;
            }
            counter[digit] += 1;
            if counter[digit] < STEPS.len() {
                break;
            }
            counter[digit] = 0;
            digit += 1;
        }
    }
}
