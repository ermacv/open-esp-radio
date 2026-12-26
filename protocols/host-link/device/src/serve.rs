//! A program's handlers, as the link calls them.
//!
//! A program gives the link two values, split once at its composition: what **observes** (its
//! synchronous handlers, answered in the step that heard the request) and what **commands** (its
//! asynchronous ones, awaited by the link's task beside its read of the stream). An observation
//! borrows its request from the frame it came in, and its answer from the observing value: the
//! octets of either go into their place and out of it, and nowhere between. A command's future
//! borrows the commanding value alone, so an observation is answered while a command works; one
//! command is in work at a time by that borrow, and a second is refused busy. Every answer is
//! serialized once, from where it lies, into its frame ([`Frame::write`]).

use core::convert::Infallible;
use core::future::Future;
use core::task::{Context, Poll};

use oer_protocols_host_link_wire::{
    Credit, Full, Head, Hello, Message, Opens, PLACE, Refusal, RejectReason, Request,
    RequestNumber, Sent, write_answer, write_event, write_sent,
};

use crate::service::{Either, NoRequests};

/// A trap on an illegal instruction after an answer's write: what only a
/// service set that declares it (the fault service) may ask for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Trap;

/// What a service set may ask after an answer's write: [`Trap`], or
/// `Infallible` for a set that never traps. Two sets together trap when
/// either does.
pub trait Traps: Sized {
    type Or<B: Traps>: Traps;
    /// This set's trap, as the trap of this set beside `B`.
    fn left<B: Traps>(self) -> Self::Or<B>;
    /// `B`'s trap, as the trap of this set beside `B`.
    fn right<B: Traps>(other: B) -> Self::Or<B>;
}

impl Traps for Infallible {
    type Or<B: Traps> = B;
    fn left<B: Traps>(self) -> B {
        match self {}
    }
    fn right<B: Traps>(other: B) -> B {
        other
    }
}

impl Traps for Trap {
    type Or<B: Traps> = Trap;
    fn left<B: Traps>(self) -> Trap {
        self
    }
    fn right<B: Traps>(_other: B) -> Trap {
        Trap
    }
}

/// What the link does once it wrote an answer whole.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum After<T> {
    Nothing,
    /// End the link's run with this trap.
    Trap(T),
}

impl<T: Traps> After<T> {
    fn left<B: Traps>(self) -> After<T::Or<B>> {
        match self {
            Self::Nothing => After::Nothing,
            Self::Trap(trap) => After::Trap(trap.left()),
        }
    }

    fn right<A: Traps>(self) -> After<A::Or<T>> {
        match self {
            Self::Nothing => After::Nothing,
            Self::Trap(trap) => After::Trap(A::right(trap)),
        }
    }
}

/// The place of the frames, and the number of the next one: a frame that could not be made has
/// used none.
pub(crate) struct Frames {
    pub(crate) place: [u8; PLACE],
    number: u16,
}

impl Frames {
    pub(crate) const fn new() -> Self {
        Self {
            place: [0; PLACE],
            number: 0,
        }
    }

    /// Go on behind `frames` that the start has sent.
    pub(crate) const fn follow(&mut self, frames: u16) {
        self.number = self.number.wrapping_add(frames);
    }

    /// The next frame, of the start `start`, that answers `request`.
    pub(crate) const fn answering(&mut self, start: u8, request: RequestNumber) -> Frame<'_> {
        Frame {
            frames: self,
            start,
            request,
        }
    }

    /// The place of the next frame, of the start `start`.
    pub(crate) const fn place(&mut self, start: u8) -> Place<'_> {
        Place {
            frames: self,
            start,
        }
    }

    /// The next frame, of the start `start`: who the program is.
    pub(crate) fn hello(&mut self, start: u8, hello: Hello) -> Written<'_> {
        self.saying(start, &Sent::Hello(hello))
    }

    /// The next frame, of the start `start`, that says `sent`.
    pub(crate) fn saying(&mut self, start: u8, sent: &Sent<'_>) -> Written<'_> {
        self.make(start, |place, head| write_sent(place, head, sent))
    }

    /// Make the next frame of the start `start` by `make`.
    pub(crate) fn make(
        &mut self,
        start: u8,
        make: impl FnOnce(&mut [u8], Head) -> Result<&[u8], Full>,
    ) -> Written<'_> {
        let head = Head {
            start,
            number: self.number,
        };
        let written = make(&mut self.place, head);
        if written.is_ok() {
            self.number = self.number.wrapping_add(1);
        }
        Written(written)
    }
}

/// Where one answer is written: the place of the link's frames, and the request it answers.
pub struct Frame<'f> {
    frames: &'f mut Frames,
    start: u8,
    request: RequestNumber,
}

impl<'f> Frame<'f> {
    /// Serializes `message` from where it lies as the answer, into the frame.
    pub fn write<M: Message>(self, message: &M) -> Written<'f> {
        let request = self.request;
        self.frames.make(self.start, |place, head| {
            write_answer(place, head, request, message)
        })
    }
}

impl<'f> Frame<'f> {
    /// The request is refused.
    pub(crate) fn refuse(self, reason: RejectReason) -> Written<'f> {
        let request = self.request;
        self.frames.make(self.start, |place, head| {
            write_sent(place, head, &Sent::Refusal(Refusal { request, reason }))
        })
    }

    /// The program is asked who it is.
    pub(crate) fn hello(self, hello: Hello) -> Written<'f> {
        self.frames.hello(self.start, hello)
    }
}

/// What opening a stream came to: the answer, and whether events follow it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Opened<A> {
    Stream(A),
    /// The stream stays closed, and one that was open is closed.
    Nothing(A),
}

/// A stream as its link knows it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Stream {
    #[default]
    Closed,
    Open {
        /// The request that opened it.
        request: RequestNumber,
        /// How many more of its events may go.
        credit: u16,
    },
}

impl Stream {
    /// `request` opened it, or not, as `opened` says. The answer. The credit of the opening
    /// before is gone.
    #[doc(hidden)]
    pub fn opened<A>(&mut self, request: RequestNumber, opened: Opened<A>) -> A {
        match opened {
            Opened::Stream(answer) => {
                *self = Self::Open { request, credit: 0 };
                answer
            }
            Opened::Nothing(answer) => {
                *self = Self::Closed;
                answer
            }
        }
    }

    /// The host gave `more`. One for an opening before this is for nothing.
    #[doc(hidden)]
    pub fn credit(&mut self, more: Credit) {
        if let Self::Open { request, credit } = self
            && *request == more.request
        {
            *credit = credit.saturating_add(more.events);
        }
    }

    /// Whether an event of it may go.
    #[doc(hidden)]
    pub const fn may_say(&self) -> bool {
        matches!(self, Self::Open { credit: 1.., .. })
    }

    /// Say the event that `next` gives, if one may go and there is one.
    #[doc(hidden)]
    pub fn say<'f, E: Opens, M: Message>(
        &mut self,
        place: Place<'f>,
        next: impl FnOnce() -> Option<M>,
    ) -> Result<Written<'f>, Place<'f>> {
        const {
            if M::KEY.to_u64() != <E::Event<'static> as Message>::KEY.to_u64() {
                panic!("a stream's event is the message that its opening names");
            }
        }
        let Self::Open {
            request,
            credit: credit @ 1..,
        } = self
        else {
            return Err(place);
        };
        let Some(event) = next() else {
            return Err(place);
        };
        let written = place.write(*request, &event);
        if written.0.is_ok() {
            *credit = credit.saturating_sub(1);
        } else {
            // It fits no frame, and would fit none again.
            *self = Self::Closed;
        }
        Ok(written)
    }
}

/// The place of the link's next frame, for an event of whichever stream has one.
pub struct Place<'f> {
    frames: &'f mut Frames,
    start: u8,
}

impl<'f> Place<'f> {
    /// Serializes `event`, of the stream that `request` opened, from where it lies.
    fn write<M: Message>(self, request: RequestNumber, event: &M) -> Written<'f> {
        self.frames.make(self.start, |place, head| {
            write_event(place, head, request, event)
        })
    }
}

/// An answer's frame, or that it could not be made.
pub struct Written<'f>(pub(crate) Result<&'f [u8], Full>);

/// What a request of the program became in the link's step.
pub enum Served<'f, C> {
    /// An observation, answered: its frame.
    Observed(Written<'f>),
    /// A command, to run on the commanding value.
    Command(C),
    /// The payload is none of its key's; the frame is there to refuse it in.
    Undecoded(Frame<'f>),
    /// The set has no such request; the frame is another set's to answer in.
    Unserved(Frame<'f>),
}

/// A command's answer, written from where it lies.
pub trait Answer {
    fn write<'f>(&self, frame: Frame<'f>) -> Written<'f>;
}

impl Answer for Infallible {
    fn write<'f>(&self, _frame: Frame<'f>) -> Written<'f> {
        match *self {}
    }
}

impl<A: Answer> Answer for &A {
    fn write<'f>(&self, frame: Frame<'f>) -> Written<'f> {
        A::write(self, frame)
    }
}

impl<A: Answer, B: Answer> Answer for Either<A, B> {
    fn write<'f>(&self, frame: Frame<'f>) -> Written<'f> {
        match self {
            Self::First(answer) => answer.write(frame),
            Self::Second(answer) => answer.write(frame),
        }
    }
}

/// A command that gave no answer: its owner's level did not give one. The
/// link refuses it to the host.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Unanswered;

/// What a command gives: its answer and what follows its write.
pub type Ran<A, T> = Result<(A, After<T>), Unanswered>;

/// A set of services, whose observations are answered by the observing value `O`.
pub trait Serve<O> {
    /// The set's commands.
    type Command;
    /// The set's streams, as the link keeps them: closed at first.
    type Streams: Default;
    /// How many there are.
    const STREAMS: usize;
    /// Answers the observation that `asked` is in `frame`, or gives the command, which owns
    /// what it needs of `asked`: another request may come where this one lies.
    fn serve<'f>(
        asked: &Request<'_>,
        observer: &mut O,
        streams: &mut Self::Streams,
        frame: Frame<'f>,
    ) -> Served<'f, Self::Command>;

    /// The host gave `credit` for one of its streams.
    fn credit(streams: &mut Self::Streams, credit: Credit);

    /// Ready once one of the streams has an event that may go. Each that may say something is
    /// polled, since each wakes by itself.
    fn poll_streams(
        streams: &mut Self::Streams,
        observer: &mut O,
        cx: &mut Context<'_>,
    ) -> Poll<()>;

    /// The next event of the stream `at`, one of [`Self::STREAMS`], in the frame at `place`; the
    /// place again where that one has nothing to say.
    ///
    /// # Errors
    /// `place`, for another stream's event.
    fn say<'f>(
        at: usize,
        streams: &mut Self::Streams,
        observer: &mut O,
        place: Place<'f>,
    ) -> Result<Written<'f>, Place<'f>>;
}

/// A command, run on the commanding value `C`. Its answer may borrow from that value: it is
/// written from where it lies, before another command is run.
pub trait Run<C> {
    type Answer<'c>: Answer
    where
        C: 'c;
    type Trap: Traps;
    fn run(self, commander: &mut C) -> impl Future<Output = Ran<Self::Answer<'_>, Self::Trap>>;
}

impl<O> Serve<O> for NoRequests {
    type Command = Infallible;
    type Streams = ();
    const STREAMS: usize = 0;
    fn serve<'f>(
        _: &Request<'_>,
        _: &mut O,
        (): &mut (),
        frame: Frame<'f>,
    ) -> Served<'f, Infallible> {
        Served::Unserved(frame)
    }
    fn credit((): &mut (), _: Credit) {}
    fn poll_streams((): &mut (), _: &mut O, _: &mut Context<'_>) -> Poll<()> {
        Poll::Pending
    }
    fn say<'f>(
        _: usize,
        (): &mut (),
        _: &mut O,
        place: Place<'f>,
    ) -> Result<Written<'f>, Place<'f>> {
        Err(place)
    }
}

impl<C> Run<C> for Infallible {
    type Answer<'c>
        = Infallible
    where
        C: 'c;
    type Trap = Infallible;
    async fn run(self, _commander: &mut C) -> Ran<Infallible, Infallible> {
        match self {}
    }
}

impl<O1, O2, A: Serve<O1>, B: Serve<O2>> Serve<(O1, O2)> for Either<A, B> {
    type Command = Either<A::Command, B::Command>;
    type Streams = (A::Streams, B::Streams);
    const STREAMS: usize = A::STREAMS.saturating_add(B::STREAMS);
    fn serve<'f>(
        asked: &Request<'_>,
        observer: &mut (O1, O2),
        streams: &mut Self::Streams,
        frame: Frame<'f>,
    ) -> Served<'f, Self::Command> {
        let frame = match A::serve(asked, &mut observer.0, &mut streams.0, frame) {
            Served::Observed(written) => return Served::Observed(written),
            Served::Command(command) => return Served::Command(Either::First(command)),
            Served::Undecoded(frame) => return Served::Undecoded(frame),
            Served::Unserved(frame) => frame,
        };
        match B::serve(asked, &mut observer.1, &mut streams.1, frame) {
            Served::Observed(written) => Served::Observed(written),
            Served::Command(command) => Served::Command(Either::Second(command)),
            Served::Undecoded(frame) => Served::Undecoded(frame),
            Served::Unserved(frame) => Served::Unserved(frame),
        }
    }
    fn credit(streams: &mut Self::Streams, credit: Credit) {
        A::credit(&mut streams.0, credit);
        B::credit(&mut streams.1, credit);
    }
    fn poll_streams(
        streams: &mut Self::Streams,
        observer: &mut (O1, O2),
        cx: &mut Context<'_>,
    ) -> Poll<()> {
        let first = A::poll_streams(&mut streams.0, &mut observer.0, cx);
        let second = B::poll_streams(&mut streams.1, &mut observer.1, cx);
        if first.is_ready() { first } else { second }
    }
    fn say<'f>(
        at: usize,
        streams: &mut Self::Streams,
        observer: &mut (O1, O2),
        place: Place<'f>,
    ) -> Result<Written<'f>, Place<'f>> {
        match at.checked_sub(A::STREAMS) {
            None => A::say(at, &mut streams.0, &mut observer.0, place),
            Some(at) => B::say(at, &mut streams.1, &mut observer.1, place),
        }
    }
}

impl<C1, C2, A: Run<C1>, B: Run<C2>> Run<(C1, C2)> for Either<A, B> {
    type Answer<'c>
        = Either<A::Answer<'c>, B::Answer<'c>>
    where
        C1: 'c,
        C2: 'c;
    type Trap = <A::Trap as Traps>::Or<B::Trap>;
    async fn run(self, commander: &mut (C1, C2)) -> Ran<Self::Answer<'_>, Self::Trap> {
        match self {
            Self::First(command) => {
                let (answer, after) = command.run(&mut commander.0).await?;
                Ok((Either::First(answer), after.left()))
            }
            Self::Second(command) => {
                let (answer, after) = command.run(&mut commander.1).await?;
                Ok((Either::Second(answer), after.right::<A::Trap>()))
            }
        }
    }
}
