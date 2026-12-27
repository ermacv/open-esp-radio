//! A socket: what an application holds, and the lanes to the service.

mod lent;

use crate::boundary::{Bell, Queue, Receiver, Sender, put};
use core::cell::Cell;
use core::future::poll_fn;
use core::mem::MaybeUninit;
use core::task::{Context, Poll};
use embassy_futures::select::{select, select3};
use oer_portable_values_bounded::Index;
use oer_protocols_network_core::{Arrival, Block, Outcome, Remote, SendRefusal};

pub(crate) use lent::LendingService;
pub use lent::{LendingLanes, LendingSocket, Lent, Received, RestingLendingLanes};

/// The answers a socket can be owed at once: what it asked ahead, and a close.
const ANSWERS: usize = RESERVE_AHEAD + 1;
/// The most blocks a socket holds or asks for ahead of its sends.
pub const RESERVE_AHEAD: usize = 16;

/// How many blocks one reservation asks for: one to [`RESERVE_AHEAD`]. Its
/// constructors clamp to that range or shrink within it, so no request asks
/// for none or for more than a socket may hold ahead.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Batch(u8);

impl Batch {
    /// The most a request asks for.
    const MOST: Self = {
        if RESERVE_AHEAD == 0 || RESERVE_AHEAD > u8::MAX as usize {
            panic!("a reservation counts its blocks in one byte, at least one");
        }
        Self(RESERVE_AHEAD as u8)
    };

    /// `blocks`, held to one and [`RESERVE_AHEAD`].
    fn clamped(blocks: usize) -> Self {
        match u8::try_from(blocks) {
            Ok(0) => Self(1),
            Ok(blocks) if usize::from(blocks) <= RESERVE_AHEAD => Self(blocks),
            _ => Self::MOST,
        }
    }

    /// What `self` leaves beyond `out`, none when nothing.
    fn beyond(self, out: usize) -> Option<Self> {
        let left = usize::from(self.0).checked_sub(out)?;
        u8::try_from(left).ok().filter(|left| *left != 0).map(Self)
    }

    /// Half of `self`, rounded up: the deficit at which a look-ahead with
    /// blocks still ready asks again.
    const fn half(self) -> usize {
        match self.0.checked_add(1) {
            Some(twice_up) => (twice_up >> 1) as usize,
            None => 128,
        }
    }

    /// The blocks.
    pub(crate) const fn blocks(self) -> usize {
        self.0 as usize
    }

    /// The blocks, as a turn reports them.
    pub(crate) const fn count(self) -> u8 {
        self.0
    }
}

/// What a socket asks of the service.
pub(crate) enum Request<'m, B, const SIZE: usize, const CREDITS: usize> {
    /// Free blocks, each granted on its own as one comes free. The request
    /// ends when all came, or with the socket's close, drop or service.
    Reserve(Batch),
    /// A datagram, under its credit's tag.
    Send {
        tag: Index<CREDITS>,
        remote: Remote,
        block: Block<'m, B, SIZE>,
    },
    /// End the socket.
    Close,
}

impl<B, const SIZE: usize, const CREDITS: usize> Request<'_, B, SIZE, CREDITS> {
    /// The request's kind, as a turn reports it.
    pub(crate) const fn kind(&self) -> crate::RequestKind {
        match self {
            Self::Reserve(batch) => crate::RequestKind::Reserve {
                blocks: batch.count(),
            },
            Self::Send { .. } => crate::RequestKind::Send,
            Self::Close => crate::RequestKind::Close,
        }
    }
}

/// What the service tells a socket.
pub(crate) enum Answer<'m, B, const SIZE: usize> {
    Reserved(Block<'m, B, SIZE>),
    /// The socket's close finished.
    Closed,
}

/// How a datagram ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Sent {
    /// The core refused it; its block went back to the pool.
    Refused(SendRefusal),
    /// The core's outcome.
    Ended(Outcome),
}

/// Whose a credit is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Held {
    /// The next command's.
    Free,
    /// A command's, whose result an observer has the right to.
    Observed,
    /// A command's that still runs, and nobody hears of its result.
    GivenUp,
}

/// One credit: its command's result on its way, from the service to the
/// observer.
pub(crate) struct Credit<'a> {
    tells: Sender<'a, Sent, 1>,
    hears: Receiver<'a, Sent, 1>,
    held: Cell<Held>,
}

impl Credit<'_> {
    /// Whether it is a command's that has no result yet.
    fn runs(&self) -> bool {
        self.held.get() != Held::Free && self.hears.is_empty()
    }
}

/// A socket's credits, each a tag for a command: the one place that knows whose
/// they are. The socket, its observers and the service ask it, all tasks of one
/// executor.
pub(crate) struct Credits<'a, const CREDITS: usize> {
    credits: [Credit<'a>; CREDITS],
    bells: Bells,
}

/// What a socket and its observers are told of beside results.
struct Bells {
    /// A credit is free.
    freed: Bell,
    /// The service ended, after every result and answer it had.
    ended: Bell,
}

impl<'a, const CREDITS: usize> Credits<'a, CREDITS> {
    fn new(results: &'a mut [Queue<Sent, 1>; CREDITS]) -> Self {
        Self {
            credits: results.each_mut().map(|result| {
                let (tells, hears) = result.split();
                Credit {
                    tells,
                    hears,
                    held: Cell::new(Held::Free),
                }
            }),
            bells: Bells {
                freed: Bell::new(),
                ended: Bell::new(),
            },
        }
    }

    /// Whether a tag is free for a command.
    pub(crate) fn any_free(&self) -> bool {
        self.free().is_some()
    }

    /// The first free tag, and its credit.
    fn free(&self) -> Option<(Index<CREDITS>, &Credit<'a>)> {
        Index::every()
            .zip(&self.credits)
            .find(|(_, credit)| credit.held.get() == Held::Free)
    }

    /// The command of `tag` ended with `sent`: its observer hears, or, gone, its
    /// credit is free.
    pub(crate) fn tell(&self, tag: Index<CREDITS>, sent: Sent) {
        let credit = tag.entry(&self.credits);
        match credit.held.get() {
            Held::GivenUp => {
                credit.held.set(Held::Free);
                self.bells.freed.ring();
            }
            // Its place is free: the credit is one command's until this is read.
            Held::Observed | Held::Free => put(&credit.tells, sent),
        }
    }

    /// Whether no command has a credit, and so no observer is left to read a result.
    pub(crate) fn all_free(&self) -> bool {
        self.credits
            .iter()
            .all(|credit| credit.held.get() == Held::Free)
    }

    /// `cx` hears of the next credit that is freed.
    pub(crate) fn hears_freed(&self, cx: &mut Context<'_>) {
        while self.bells.freed.poll(cx).is_ready() {
            self.bells.freed.take();
        }
    }

    /// Back to what a new socket's credits are, once [`Self::all_free`].
    fn rests(&self) {
        for credit in &self.credits {
            while credit.hears.try_receive().is_some() {}
        }
        self.bells.freed.take();
        self.bells.ended.take();
    }

    /// Whether the service ended.
    fn is_ended(&self) -> bool {
        self.bells.ended.count() != 0
    }

    /// Wait until it has.
    async fn ended(&self) {
        poll_fn(|cx| self.bells.ended.poll(cx)).await;
    }
}

/// The service's ends that hear, and the credits, which lie in the lanes.
pub(crate) struct Ears<
    'a,
    'm,
    B,
    const SIZE: usize,
    const DEPTH: usize,
    const RECEIVED: usize,
    const CREDITS: usize,
> {
    pub(crate) requests: Receiver<'a, Request<'m, B, SIZE, CREDITS>, DEPTH>,
    /// The socket was dropped: its side, once.
    pub(crate) last: Receiver<'a, SideOf<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS>, 1>,
    pub(crate) credits: &'a Credits<'a, CREDITS>,
}

/// Says the service ended, however it does: at its end, dropped before it
/// ran, or with its task cancelled. Everything the service told comes first. What it never saw is
/// let go with this, and a command among that ends by this.
pub(crate) struct Ending<
    'a,
    'm,
    B,
    const SIZE: usize,
    const DEPTH: usize,
    const RECEIVED: usize,
    const CREDITS: usize,
>(pub(crate) &'a Ears<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS>);

impl<'a, 'm, B, const SIZE: usize, const DEPTH: usize, const RECEIVED: usize, const CREDITS: usize>
    Ending<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS>
{
    /// Say it: every command that runs yet ends retired.
    pub(crate) fn says(&self) {
        while self.0.requests.try_receive().is_some() {}
        for tag in Index::every() {
            // One that has its result keeps it.
            if tag.entry(&self.0.credits.credits).runs() {
                self.0.credits.tell(tag, Sent::Ended(Outcome::Retired));
            }
        }
        self.0.credits.bells.ended.ring();
    }

    /// The service has no more to do with the lanes of `side`: leave nothing of its socket in them.
    fn rests(self, side: &mut Side<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS>) {
        let credits = self.0.credits;
        drop(self);
        credits.rests();
        side.rests();
    }
}

impl<B, const SIZE: usize, const DEPTH: usize, const RECEIVED: usize, const CREDITS: usize> Drop
    for Ending<'_, '_, B, SIZE, DEPTH, RECEIVED, CREDITS>
{
    fn drop(&mut self) {
        self.says();
    }
}

/// The socket closed, or its service stopped.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SocketClosed;

/// Why a socket did not take a block.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refusal {
    /// For now: [`Socket::credit`] or [`Socket::room`] say when.
    Busy,
    /// For good.
    Closed,
}

/// A block a socket did not take, back to its caller: let go, it is the pool's.
#[derive(Debug)]
pub struct Refused<'m, B, const SIZE: usize> {
    pub reason: Refusal,
    pub block: Block<'m, B, SIZE>,
}

/// The storage of one socket's lanes and its credits' places, with both ends of them: what moves is
/// a reference to an end.
pub struct SocketLanes<
    'a,
    'm,
    B,
    const SIZE: usize,
    const DEPTH: usize,
    const RECEIVED: usize,
    const CREDITS: usize,
> {
    requests: Queue<Request<'m, B, SIZE, CREDITS>, DEPTH>,
    answers: Queue<Answer<'m, B, SIZE>, ANSWERS>,
    arrivals: Queue<Arrival<'m, B, SIZE>, RECEIVED>,
    /// A dropped socket's last message.
    last: Queue<SideOf<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS>, 1>,
    results: [Queue<Sent, 1>; CREDITS],
    // Made when the lanes are split.
    credits: Option<Credits<'a, CREDITS>>,
    says_last: Option<LastOf<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS>>,
    ears: Option<Ears<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS>>,
    application: Option<Side<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS>>,
    service: Option<ServiceSide<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS>>,
}

impl<'a, 'm, B, const SIZE: usize, const DEPTH: usize, const RECEIVED: usize, const CREDITS: usize>
    SocketLanes<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS>
{
    /// Made in `place`, where they stay, for the first socket that has them.
    pub fn place(
        place: &'a mut MaybeUninit<Self>,
    ) -> RestingLanes<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS> {
        place.write(Self::empty()).split()
    }

    const fn empty() -> Self {
        Self {
            requests: Queue::empty(),
            answers: Queue::empty(),
            arrivals: Queue::empty(),
            last: Queue::empty(),
            results: [const { Queue::empty() }; CREDITS],
            credits: None,
            says_last: None,
            ears: None,
            application: None,
            service: None,
        }
    }

    fn split(&'a mut self) -> RestingLanes<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS> {
        const {
            if CREDITS == 0 || CREDITS > 256 {
                panic!("a socket has a credit, and its tag is one octet");
            }
        };
        let Self {
            requests,
            answers,
            arrivals,
            last,
            results,
            credits,
            says_last,
            ears,
            application,
            service,
        } = self;
        let (request_sender, requests) = requests.split();
        let (answer_sender, answers) = answers.split();
        let (arrival_sender, arrivals) = arrivals.split();
        let (last_sender, last) = last.split();
        let credits = &*credits.insert(Credits::new(results));
        RestingLanes {
            side: application.insert(Side {
                requests: request_sender,
                answers,
                arrivals,
                reserved: [const { None }; RESERVE_AHEAD],
                last: says_last.insert(last_sender),
                credits,
                reserving: 0,
                ahead: Batch::clamped(1),
                life: Life::Open,
            }),
            service: service.insert(ServiceSide {
                ears: ears.insert(Ears {
                    requests,
                    last,
                    credits,
                }),
                answers: answer_sender,
                arrivals: arrival_sender,
            }),
        }
    }
}

/// A socket's lanes that no socket has: new ones, or those of a socket that is gone for good. A
/// bind takes them.
pub struct RestingLanes<
    'a,
    'm,
    B,
    const SIZE: usize,
    const DEPTH: usize,
    const RECEIVED: usize,
    const CREDITS: usize,
> {
    pub(crate) side: SideOf<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS>,
    pub(crate) service: &'a mut ServiceSide<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS>,
}

impl<'a, 'm, B, const SIZE: usize, const DEPTH: usize, const RECEIVED: usize, const CREDITS: usize>
    RestingLanes<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS>
{
    /// The lanes again of a socket whose `side` came back, and of whose commands nobody has a
    /// credit ([`Credits::all_free`]): nothing of it is in them.
    pub(crate) fn again(
        side: SideOf<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS>,
        service: &'a mut ServiceSide<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS>,
        ending: Ending<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS>,
    ) -> Self {
        ending.rests(side);
        Self { side, service }
    }

    /// Give the application its socket, and the service its end. Only a service binding a socket
    /// does this, so no socket exists before its service.
    pub(crate) fn wakes(self) -> Woken<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS> {
        let Self { side, service } = self;
        let ending = Ending(service.ears);
        (Socket { side: Some(side) }, service, ending)
    }
}

/// A socket, the service's side of its lanes, and what says that the service ended.
pub(crate) type Woken<
    'a,
    'm,
    B,
    const SIZE: usize,
    const DEPTH: usize,
    const RECEIVED: usize,
    const CREDITS: usize,
> = (
    Socket<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS>,
    &'a mut ServiceSide<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS>,
    Ending<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS>,
);

/// The service's side of one socket's lanes.
pub(crate) struct ServiceSide<
    'a,
    'm,
    B,
    const SIZE: usize,
    const DEPTH: usize,
    const RECEIVED: usize,
    const CREDITS: usize,
> {
    pub(crate) ears: &'a Ears<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS>,
    pub(crate) answers: Sender<'a, Answer<'m, B, SIZE>, ANSWERS>,
    pub(crate) arrivals: Sender<'a, Arrival<'m, B, SIZE>, RECEIVED>,
}

/// The right to a datagram's one result, which needs no socket. Reading
/// consumes it, so a result is read once and a credit's next command is out of
/// reach. Dropping it gives the result up; the command still runs to its end,
/// and its credit frees then.
#[must_use = "dropping an observer gives up the datagram's result"]
pub struct Observer<'a> {
    credit: &'a Credit<'a>,
    bells: &'a Bells,
}

impl Observer<'_> {
    /// Wait until [`Self::take`] has the result. A wait may be cancelled and
    /// begun again.
    pub async fn finished(&mut self) {
        poll_fn(|cx| self.credit.hears.poll_ready(cx)).await;
    }

    /// The result.
    ///
    /// # Errors
    /// The command still runs: the observer comes back.
    pub fn take(self) -> Result<Sent, Self> {
        match self.credit.hears.try_receive() {
            Some(sent) => {
                self.frees();
                Ok(sent)
            }
            None => Err(self),
        }
    }

    fn frees(&self) {
        self.credit.held.set(Held::Free);
        self.bells.freed.ring();
    }
}

impl core::fmt::Debug for Observer<'_> {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str("Observer")
    }
}

impl Drop for Observer<'_> {
    fn drop(&mut self) {
        // One whose result was taken has nothing left to give.
        if self.credit.held.get() == Held::Observed {
            match self.credit.hears.try_receive() {
                Some(_) => self.frees(),
                None => self.credit.held.set(Held::GivenUp),
            }
        }
    }
}

/// Where a socket is in its life.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Life {
    Open,
    /// It asked to close: no command follows.
    Closing,
    /// Its close finished, or the service stopped.
    Closed,
}

/// The application's side of a socket's lanes. It stays in their storage: what moves is a reference
/// to it.
pub(crate) struct Side<
    'a,
    'm,
    B,
    const SIZE: usize,
    const DEPTH: usize,
    const RECEIVED: usize,
    const CREDITS: usize,
> {
    requests: Sender<'a, Request<'m, B, SIZE, CREDITS>, DEPTH>,
    answers: Receiver<'a, Answer<'m, B, SIZE>, ANSWERS>,
    arrivals: Receiver<'a, Arrival<'m, B, SIZE>, RECEIVED>,
    /// The blocks that came and wait here.
    reserved: [Option<Block<'m, B, SIZE>>; RESERVE_AHEAD],
    /// Where this goes as its socket goes.
    last: &'a LastOf<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS>,
    credits: &'a Credits<'a, CREDITS>,
    /// Reservations asked and not answered.
    reserving: usize,
    /// The blocks to hold or have asked for ([`Socket::reserve_ahead`]).
    ahead: Batch,
    /// Where the socket is in its life.
    life: Life,
}

/// A reference to a side, which is what crosses as a socket goes.
pub(crate) type SideOf<
    'a,
    'm,
    B,
    const SIZE: usize,
    const DEPTH: usize,
    const RECEIVED: usize,
    const CREDITS: usize,
> = &'a mut Side<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS>;

/// Where a side goes back by.
type LastOf<
    'a,
    'm,
    B,
    const SIZE: usize,
    const DEPTH: usize,
    const RECEIVED: usize,
    const CREDITS: usize,
> = Sender<'a, SideOf<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS>, 1>;

impl<'a, 'm, B, const SIZE: usize, const DEPTH: usize, const RECEIVED: usize, const CREDITS: usize>
    Side<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS>
{
    /// Let go what is in here: nobody reads these lanes any more.
    fn empties(&mut self) {
        while self.answers.try_receive().is_some() {}
        while self.arrivals.try_receive().is_some() {}
        self.reserved = [const { None }; RESERVE_AHEAD];
    }

    /// Back to what a new socket's side is.
    fn rests(&mut self) {
        self.empties();
        self.reserving = 0;
        self.ahead = Batch::clamped(1);
        self.life = Life::Open;
    }

    /// Take what the service said.
    fn take_answers(&mut self) {
        while let Some(answer) = self.answers.try_receive() {
            match answer {
                Answer::Reserved(block) => {
                    self.reserving = self.reserving.saturating_sub(1);
                    // As many places as a socket may ask for blocks.
                    if let Some(place) = self.reserved.iter_mut().find(|place| place.is_none()) {
                        *place = Some(block);
                    }
                }
                Answer::Closed => self.life = Life::Closed,
            }
        }
        // After the lane: a service's last answer comes before this word.
        if self.credits.is_ended() {
            self.life = Life::Closed;
        }
    }

    /// Wait for the service's next word, or its end.
    async fn answered(&mut self) {
        let _either = select(self.answers.ready(), self.credits.ended()).await;
    }

    /// [`Socket::reserve_ahead`].
    fn reserve_ahead(&mut self, blocks: usize) {
        self.ahead = Batch::clamped(blocks);
    }

    /// A reservation that came, if any.
    fn take_reserved(&mut self) -> Option<Block<'m, B, SIZE>> {
        let block = self.reserved.iter_mut().find_map(Option::take)?;
        self.refill();
        Some(block)
    }

    /// The blocks that came and wait here.
    fn ready(&self) -> usize {
        self.reserved.iter().flatten().count()
    }

    /// A block was taken: ask again once half the look-ahead is gone, ready
    /// or asked for, so the request goes while the rest still cover the
    /// sender. With a look-ahead of sixteen, a sender that takes the same c
    /// blocks between two turns never finds none ready after its first for
    /// c of 1 to 10, 12 and 16; for other bursts, or a larger burst after a
    /// smaller one (sixteen after nine), a send can still find none and wait
    /// for the next request. A look-ahead of one block asks when it finds
    /// none, as before. A closed socket asks for nothing.
    fn refill(&mut self) {
        if self.ahead.blocks() == 1 || self.life != Life::Open || self.credits.is_ended() {
            return;
        }
        self.ask(self.ready(), self.ahead.half());
    }

    /// Ask for what [`Socket::reserve_ahead`] leaves out, none being ready.
    fn ask_ahead(&mut self) {
        self.ask(self.ready(), 1);
    }

    /// Ask, in one request, for what the look-ahead lacks beyond the `held`
    /// ready and those asked for, if that is at least `least`. Only a socket
    /// that holds and asked for nothing may take the lane's last place: a
    /// release or a send needs it more than blocks nobody waits for.
    fn ask(&mut self, held: usize, least: usize) {
        let out = held.saturating_add(self.reserving);
        let Some(batch) = self
            .ahead
            .beyond(out)
            .filter(|batch| batch.blocks() >= least)
        else {
            return;
        };
        if out != 0 && self.requests.free_capacity() <= 1 {
            return;
        }
        if self.requests.try_send(Request::Reserve(batch)).is_ok() {
            self.reserving = self.reserving.saturating_add(batch.blocks());
        }
    }

    /// [`Socket::closed`].
    fn closed(&mut self) -> bool {
        self.take_answers();
        self.life == Life::Closed
    }

    /// [`Socket::room`].
    async fn room(&mut self) -> Result<(), SocketClosed> {
        loop {
            self.take_answers();
            if self.credits.is_ended() {
                return Err(SocketClosed);
            }
            if self.requests.free_capacity() != 0 {
                return Ok(());
            }
            let _any = select3(
                self.requests.ready(),
                self.answers.ready(),
                self.credits.ended(),
            )
            .await;
        }
    }

    /// [`Socket::credit`].
    async fn credit(&mut self) -> Result<(), SocketClosed> {
        self.take_answers();
        if self.life != Life::Open {
            return Err(SocketClosed);
        }
        let credits = self.credits;
        while !credits.any_free() && !credits.is_ended() {
            // What rang before is seen above.
            credits.bells.freed.take();
            poll_fn(|cx| {
                let freed = credits.bells.freed.poll(cx).is_ready();
                if freed | credits.bells.ended.poll(cx).is_ready() {
                    Poll::Ready(())
                } else {
                    Poll::Pending
                }
            })
            .await;
        }
        if credits.is_ended() {
            return Err(SocketClosed);
        }
        self.room().await
    }

    /// [`Socket::reserve`].
    async fn reserve(&mut self) -> Result<Block<'m, B, SIZE>, SocketClosed> {
        loop {
            self.take_answers();
            if let Some(block) = self.take_reserved() {
                return Ok(block);
            }
            if self.life != Life::Open {
                return Err(SocketClosed);
            }
            if self.reserving == 0 {
                self.room().await?;
                self.ask_ahead();
            }
            self.answered().await;
        }
    }

    /// [`Socket::try_reserve`].
    fn try_reserve(&mut self) -> Result<Option<Block<'m, B, SIZE>>, SocketClosed> {
        self.take_answers();
        let held = self.take_reserved();
        if held.is_some() {
            return Ok(held);
        }
        if self.life != Life::Open || self.credits.is_ended() {
            return Err(SocketClosed);
        }
        self.ask_ahead();
        Ok(None)
    }

    /// [`Socket::send`].
    fn send(
        &mut self,
        remote: Remote,
        block: Block<'m, B, SIZE>,
    ) -> Result<Observer<'a>, Refused<'m, B, SIZE>> {
        self.take_answers();
        if self.life != Life::Open || self.credits.is_ended() {
            return Err(Refused {
                reason: Refusal::Closed,
                block,
            });
        }
        let credits = self.credits;
        let (Some((tag, credit)), Some(permit)) = (credits.free(), self.requests.try_reserve())
        else {
            return Err(Refused {
                reason: Refusal::Busy,
                block,
            });
        };
        credit.held.set(Held::Observed);
        permit.send(Request::Send { tag, remote, block });
        Ok(Observer {
            credit,
            bells: &credits.bells,
        })
    }

    /// [`Socket::receive`].
    async fn receive(&mut self) -> Result<Arrival<'m, B, SIZE>, SocketClosed> {
        loop {
            // In this order: nothing follows a close in the lane.
            self.take_answers();
            if let Some(arrival) = self.arrivals.try_receive() {
                return Ok(arrival);
            }
            if self.life == Life::Closed {
                return Err(SocketClosed);
            }
            let _any = select3(
                self.arrivals.ready(),
                self.answers.ready(),
                self.credits.ended(),
            )
            .await;
        }
    }

    /// [`Socket::try_receive`].
    fn try_receive(&mut self) -> Option<Arrival<'m, B, SIZE>> {
        self.take_answers();
        self.arrivals.try_receive()
    }

    /// [`Socket::close`].
    async fn close(&mut self) {
        loop {
            self.take_answers();
            if self.life == Life::Closed {
                return;
            }
            if self.life == Life::Open {
                if self.room().await.is_err() {
                    return;
                }
                if self.requests.try_send(Request::Close).is_ok() {
                    self.life = Life::Closing;
                }
            }
            self.answered().await;
        }
    }
}

/// What an application holds of a socket. Dropping it aborts the socket
/// without waiting: its accepted commands still reach their results, and what
/// it has not read is let go. A block in the application's hands is its own.
/// Its lanes are the service's again then ([`Service::take_lanes`](crate::Service::take_lanes)).
pub struct Socket<
    'a,
    'm,
    B,
    const SIZE: usize,
    const DEPTH: usize,
    const RECEIVED: usize,
    const CREDITS: usize,
> {
    /// `None` only inside `drop`, which gives it away.
    side: Option<SideOf<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS>>,
}

impl<B, const SIZE: usize, const DEPTH: usize, const RECEIVED: usize, const CREDITS: usize> Drop
    for Socket<'_, '_, B, SIZE, DEPTH, RECEIVED, CREDITS>
{
    fn drop(&mut self) {
        if let Some(side) = self.side.take() {
            // Nobody reads these lanes any more: an open socket's service puts nothing in them once
            // it heard this, and it hears this before it would.
            side.empties();
            let last = side.last;
            put(last, side);
        }
    }
}

impl<'a, 'm, B, const SIZE: usize, const DEPTH: usize, const RECEIVED: usize, const CREDITS: usize>
    Socket<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS>
{
    /// Hold up to `blocks` ready, at most [`RESERVE_AHEAD`] and at least one,
    /// so a sender runs a batch without a turn of the service for each block.
    /// Taking a block asks again once half of them are gone, ready or asked
    /// for.
    /// They count toward this socket's group while they wait here, and stay
    /// out of every other socket's reach.
    pub fn reserve_ahead(&mut self, blocks: usize) {
        if let Some(side) = &mut self.side {
            side.reserve_ahead(blocks);
        }
    }

    /// Whether the socket closed or its service stopped.
    pub fn closed(&mut self) -> bool {
        match &mut self.side {
            Some(side) => side.closed(),
            None => true,
        }
    }

    /// Wait for room in the request lane. Nothing can take it but this
    /// socket, so what follows finds it.
    ///
    /// # Errors
    /// [`SocketClosed`]: the service stopped.
    pub async fn room(&mut self) -> Result<(), SocketClosed> {
        match &mut self.side {
            Some(side) => side.room().await,
            None => Err(SocketClosed),
        }
    }

    /// Wait until [`Socket::send`] can take a datagram: a free credit and
    /// room in the lane. A credit frees when its observer reads or goes and
    /// its command has ended.
    ///
    /// # Errors
    /// [`SocketClosed`].
    pub async fn credit(&mut self) -> Result<(), SocketClosed> {
        match &mut self.side {
            Some(side) => side.credit().await,
            None => Err(SocketClosed),
        }
    }

    /// A free block for a datagram, once the service has one. A cancelled
    /// wait loses nothing: the block waits for the next.
    ///
    /// # Errors
    /// [`SocketClosed`].
    pub async fn reserve(&mut self) -> Result<Block<'m, B, SIZE>, SocketClosed> {
        match &mut self.side {
            Some(side) => side.reserve().await,
            None => Err(SocketClosed),
        }
    }

    /// [`Self::reserve`] without waiting: the block if it came, or `None`
    /// with the asking under way, for a later call or a [`Self::reserve`].
    ///
    /// # Errors
    /// [`SocketClosed`].
    pub fn try_reserve(&mut self) -> Result<Option<Block<'m, B, SIZE>>, SocketClosed> {
        match &mut self.side {
            Some(side) => side.try_reserve(),
            None => Err(SocketClosed),
        }
    }

    /// Commit a datagram. Writing it into the lane is the acceptance point:
    /// before it a [`Refused`] with the block, after it one result, which
    /// the returned [`Observer`] holds the right to. A command the service
    /// never saw before it stopped ends [`Outcome::Retired`].
    ///
    /// # Errors
    /// [`Refused`].
    pub fn send(
        &mut self,
        remote: Remote,
        block: Block<'m, B, SIZE>,
    ) -> Result<Observer<'a>, Refused<'m, B, SIZE>> {
        match &mut self.side {
            Some(side) => side.send(remote, block),
            None => Err(Refused {
                reason: Refusal::Closed,
                block,
            }),
        }
    }

    /// The next arrival: a datagram, or the word that one this socket sent did not
    /// arrive.
    ///
    /// # Errors
    /// [`SocketClosed`], once all that arrived was read.
    pub async fn receive(&mut self) -> Result<Arrival<'m, B, SIZE>, SocketClosed> {
        match &mut self.side {
            Some(side) => side.receive().await,
            None => Err(SocketClosed),
        }
    }

    /// [`Self::receive`] without waiting: the next arrival if one is here.
    pub fn try_receive(&mut self) -> Option<Arrival<'m, B, SIZE>> {
        match &mut self.side {
            Some(side) => side.try_receive(),
            None => None,
        }
    }

    /// End the socket, and wait for that. A stop ends it too.
    pub async fn close(&mut self) {
        if let Some(side) = &mut self.side {
            side.close().await;
        }
    }

    /// Arrivals in the lane.
    #[cfg(test)]
    pub(crate) fn received(&self) -> usize {
        self.side.as_ref().map_or(0, |side| side.arrivals.len())
    }
}

#[cfg(test)]
mod tests {
    use super::{Batch, Credits, Held, RESERVE_AHEAD};
    use crate::boundary::Queue;

    /// Every tag of the most credits a socket may have is given out, the last
    /// among them.
    #[test]
    fn the_last_of_the_most_credits_has_its_tag() {
        let mut results = [const { Queue::empty() }; 256];
        let credits = Credits::new(&mut results);
        for tag in 0..=u8::MAX {
            let (given, credit) = credits.free().expect("a credit is left");
            assert_eq!(given.to_u8(), tag);
            credit.held.set(Held::Observed);
        }
        assert!(!credits.any_free());
    }

    #[test]
    fn a_batch_asks_for_one_to_the_look_ahead() {
        assert_eq!(Batch::clamped(0).blocks(), 1);
        assert_eq!(Batch::clamped(5).blocks(), 5);
        assert_eq!(Batch::clamped(usize::MAX).blocks(), RESERVE_AHEAD);
        let ahead = Batch::clamped(RESERVE_AHEAD);
        assert_eq!(ahead.beyond(0), Some(ahead));
        assert_eq!(ahead.beyond(3).map(Batch::blocks), Some(RESERVE_AHEAD - 3));
        assert_eq!(ahead.beyond(RESERVE_AHEAD), None, "nothing left to ask");
        assert_eq!(ahead.beyond(RESERVE_AHEAD + 1), None, "more out than ahead");
        assert_eq!(ahead.half(), RESERVE_AHEAD / 2);
        assert_eq!(Batch::clamped(1).half(), 1);
        assert_eq!(Batch::clamped(5).half(), 3);
    }
}
