//! A socket: what an application holds, and the lanes to the service.

mod lent;

use core::cell::Cell;
use core::future::poll_fn;
use core::mem::MaybeUninit;
use core::task::Poll;
use oer_portable_memory_placement::pinned;

use crate::boundary::{Bell, Queue, Receiver, Sender, put};
use embassy_futures::select::{select, select3};
use oer_portable_values_bounded::Index;
use oer_protocols_network_core::{Arrival, Block, Outcome, Pool, Remote, SendRefusal};

pub(crate) use lent::{LateLoans, LentEnd, lending_lanes};
pub use lent::{LendingLanes, LendingSocket, Lent, Received};

/// The answers a socket can be owed at once: what it asked ahead, a close and
/// a stop.
const ANSWERS: usize = RESERVE_AHEAD + 2;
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
pub(crate) enum Request<'m, B, const SIZE: usize> {
    /// Free blocks, each granted on its own as one comes free. The request
    /// ends when all came, or with the socket's close, drop or service.
    Reserve(Batch),
    /// A block back.
    Release(Block<'m, B, SIZE>),
    /// A datagram, under its credit's tag.
    Send {
        tag: u8,
        remote: Remote,
        block: Block<'m, B, SIZE>,
    },
    /// End the socket.
    Close,
}

impl<B, const SIZE: usize> Request<'_, B, SIZE> {
    /// The request's kind, as a turn reports it.
    pub(crate) const fn kind(&self) -> crate::RequestKind {
        match self {
            Self::Reserve(batch) => crate::RequestKind::Reserve {
                blocks: batch.count(),
            },
            Self::Release(_) => crate::RequestKind::Release,
            Self::Send { .. } => crate::RequestKind::Send,
            Self::Close => crate::RequestKind::Close,
        }
    }
}

/// What the service tells a socket.
pub(crate) enum Answer<'a, 'm, B, const SIZE: usize, const DEPTH: usize> {
    Reserved(Block<'m, B, SIZE>),
    /// The socket's close finished.
    Closed,
    /// The service stopped. What the request lane still holds, it never saw:
    /// the lane comes back.
    Stopped(Receiver<'a, Request<'m, B, SIZE>, DEPTH>),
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
    pub(crate) fn tell(&self, tag: u8, sent: Sent) {
        let Some(credit) = self.credits.get(usize::from(tag)) else {
            return;
        };
        match credit.held.get() {
            Held::GivenUp => {
                credit.held.set(Held::Free);
                self.bells.freed.ring();
            }
            // Its place is free: the credit is one command's until this is read.
            Held::Observed | Held::Free => put(&credit.tells, sent),
        }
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

/// Says the service ended, however it does: at its end, dropped before it
/// ran, or with its task cancelled. Everything the service told comes first,
/// and a command it never saw ends by this.
pub(crate) struct Ending<'a, const CREDITS: usize>(&'a Credits<'a, CREDITS>);

impl<const CREDITS: usize> Drop for Ending<'_, CREDITS> {
    fn drop(&mut self) {
        for credit in &self.0.credits {
            // One that has its result keeps it.
            if credit.hears.is_empty() {
                put(&credit.tells, Sent::Ended(Outcome::Retired));
            }
        }
        self.0.bells.ended.ring();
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
    /// For good; the block goes to the pool's holder.
    Closed,
}

/// A block a socket did not take, back to its caller.
#[derive(Debug)]
pub struct Refused<'m, B, const SIZE: usize> {
    pub reason: Refusal,
    pub block: Block<'m, B, SIZE>,
}

/// The storage of one socket's lanes and its credits' places.
pub struct SocketLanes<
    'a,
    'm,
    B,
    const SIZE: usize,
    const DEPTH: usize,
    const RECEIVED: usize,
    const CREDITS: usize,
> {
    requests: Queue<Request<'m, B, SIZE>, DEPTH>,
    answers: Queue<Answer<'a, 'm, B, SIZE, DEPTH>, ANSWERS>,
    arrivals: Queue<Arrival<'m, B, SIZE>, RECEIVED>,
    /// A dropped socket's last message, used once.
    abandon: Queue<Inbound<'a, 'm, B, SIZE, DEPTH, RECEIVED>, 1>,
    results: [Queue<Sent, 1>; CREDITS],
    /// Made when the lanes are split.
    credits: Option<Credits<'a, CREDITS>>,
}

impl<B, const SIZE: usize, const DEPTH: usize, const RECEIVED: usize, const CREDITS: usize>
    SocketLanes<'_, '_, B, SIZE, DEPTH, RECEIVED, CREDITS>
{
    /// Made in `place`, where it stays: no socket has it yet.
    pub fn place(place: &mut MaybeUninit<Self>) -> &mut Self {
        place.write(Self::empty())
    }

    const fn empty() -> Self {
        Self {
            requests: Queue::empty(),
            answers: Queue::empty(),
            arrivals: Queue::empty(),
            abandon: Queue::empty(),
            results: [const { Queue::empty() }; CREDITS],
            credits: None,
        }
    }
}

/// A socket's lanes in two ends.
pub(crate) type Lanes<
    'a,
    'm,
    B,
    const SIZE: usize,
    const DEPTH: usize,
    const RECEIVED: usize,
    const CREDITS: usize,
> = (
    Socket<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS>,
    ServiceEnd<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS>,
);

/// Split `storage` into the application's socket and the service's end. Only
/// a service binding a socket does this, so no socket exists before its service.
pub(crate) fn lanes<
    'a,
    'm,
    B,
    const SIZE: usize,
    const DEPTH: usize,
    const RECEIVED: usize,
    const CREDITS: usize,
>(
    storage: &'a mut SocketLanes<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS>,
) -> Lanes<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS> {
    const {
        if CREDITS == 0 || CREDITS > 256 {
            panic!("a socket has a credit, and its tag is one octet");
        }
    };
    let SocketLanes {
        requests,
        answers,
        arrivals,
        abandon,
        results,
        credits,
    } = storage;
    let (request_sender, request_receiver) = requests.split();
    let (answer_sender, answer_receiver) = answers.split();
    let (arrival_sender, arrival_receiver) = arrivals.split();
    let (abandon_sender, abandon_receiver) = abandon.split();
    let credits = &*credits.insert(Credits::new(results));
    (
        Socket {
            requests: request_sender,
            inbound: Some(Inbound {
                answers: answer_receiver,
                arrivals: arrival_receiver,
                reserved: [const { None }; RESERVE_AHEAD],
                stopped: None,
            }),
            abandon: abandon_sender,
            credits,
            reserving: 0,
            ahead: Batch::clamped(1),
            life: Life::Open,
        },
        ServiceEnd {
            requests: request_receiver,
            answers: answer_sender,
            arrivals: arrival_sender,
            abandon: abandon_receiver,
            credits,
            ending: Ending(credits),
        },
    )
}

/// The service's end of one socket's lanes.
pub(crate) struct ServiceEnd<
    'a,
    'm,
    B,
    const SIZE: usize,
    const DEPTH: usize,
    const RECEIVED: usize,
    const CREDITS: usize,
> {
    pub(crate) requests: Receiver<'a, Request<'m, B, SIZE>, DEPTH>,
    pub(crate) answers: Sender<'a, Answer<'a, 'm, B, SIZE, DEPTH>, ANSWERS>,
    pub(crate) arrivals: Sender<'a, Arrival<'m, B, SIZE>, RECEIVED>,
    pub(crate) abandon: Receiver<'a, Inbound<'a, 'm, B, SIZE, DEPTH, RECEIVED>, 1>,
    pub(crate) credits: &'a Credits<'a, CREDITS>,
    pub(crate) ending: Ending<'a, CREDITS>,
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

/// What a socket receives on, and the blocks in it: a dropped socket's last
/// message hands all this over, so every block keeps an owner.
pub(crate) struct Inbound<'a, 'm, B, const SIZE: usize, const DEPTH: usize, const RECEIVED: usize> {
    answers: Receiver<'a, Answer<'a, 'm, B, SIZE, DEPTH>, ANSWERS>,
    arrivals: Receiver<'a, Arrival<'m, B, SIZE>, RECEIVED>,
    reserved: [Option<Block<'m, B, SIZE>>; RESERVE_AHEAD],
    /// The request lane, after a stop.
    stopped: Option<Receiver<'a, Request<'m, B, SIZE>, DEPTH>>,
}

/// Give what `requests` holds to `pool`, and name the commands' tags.
pub(crate) fn drain_requests<'m, B, const SIZE: usize, const DEPTH: usize, const BLOCKS: usize>(
    requests: &Receiver<'_, Request<'m, B, SIZE>, DEPTH>,
    pool: &mut Pool<'m, B, SIZE, BLOCKS>,
    mut command: impl FnMut(u8),
) {
    while let Some(request) = requests.try_receive() {
        match request {
            Request::Send { tag, block, .. } => {
                pool.give(block);
                command(tag);
            }
            Request::Release(block) => pool.give(block),
            Request::Reserve(_) | Request::Close => {}
        }
    }
}

impl<'m, B, const SIZE: usize, const DEPTH: usize, const RECEIVED: usize>
    Inbound<'_, 'm, B, SIZE, DEPTH, RECEIVED>
{
    /// Give every block in here to `pool`. The commands of a lane that came
    /// after a stop end by that stop.
    pub(crate) fn drain<const BLOCKS: usize>(mut self, pool: &mut Pool<'m, B, SIZE, BLOCKS>) {
        for block in self.reserved.iter_mut().filter_map(Option::take) {
            pool.give(block);
        }
        while let Some(answer) = self.answers.try_receive() {
            match answer {
                Answer::Reserved(block) => pool.give(block),
                Answer::Stopped(requests) => drain_requests(&requests, pool, |_| {}),
                Answer::Closed => {}
            }
        }
        if let Some(requests) = &self.stopped {
            drain_requests(requests, pool, |_| {});
        }
        while let Some(arrival) = self.arrivals.try_receive() {
            if let Arrival::Datagram(datagram) = arrival {
                pool.give(datagram.block);
            }
        }
    }
}

/// Whether a [`LateSocket`] still brings something home.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LateSocketState {
    /// Its socket, or a loan, is still out.
    Owes,
    /// Nothing is out: it may go.
    Settled,
}

/// What a stop leaves of a socket: if the socket is dropped later, this
/// gives the pool's holder what it held, and a lending socket's loans as
/// their buffers come back.
pub struct LateSocket<'a, 'm, B, const SIZE: usize, const DEPTH: usize, const RECEIVED: usize> {
    pub(crate) abandon: Receiver<'a, Inbound<'a, 'm, B, SIZE, DEPTH, RECEIVED>, 1>,
    /// The socket was dropped, and its lanes drained.
    pub(crate) dropped: bool,
    pub(crate) loans: Option<LateLoans<'a, B, RECEIVED>>,
}

impl<'m, B, const SIZE: usize, const DEPTH: usize, const RECEIVED: usize>
    LateSocket<'_, 'm, B, SIZE, DEPTH, RECEIVED>
{
    /// Bring home what came back: a dropped socket's blocks, and the loans of
    /// lent buffers back with their port.
    pub fn collect<const BLOCKS: usize>(
        &mut self,
        pool: &mut Pool<'m, B, SIZE, BLOCKS>,
    ) -> LateSocketState {
        if !self.dropped
            && let Some(inbound) = self.abandon.try_receive()
        {
            inbound.drain(pool);
            self.dropped = true;
        }
        if let Some(loans) = &mut self.loans {
            loans.collect(pool.loans());
        }
        if self.dropped && self.loans.as_ref().is_none_or(LateLoans::settled) {
            LateSocketState::Settled
        } else {
            LateSocketState::Owes
        }
    }

    /// Ready if anything came back to collect; `cx` hears the next.
    pub(crate) fn poll(&mut self, cx: &mut core::task::Context<'_>) -> Poll<()> {
        let mut ready = false;
        if !self.dropped {
            ready |= {
                pinned!(abandon = self.abandon.ready());
                abandon.poll(cx)
            }
            .is_ready();
        }
        if let Some(loans) = &self.loans {
            ready |= loans.poll(cx).is_ready();
        }
        if ready {
            Poll::Ready(())
        } else {
            Poll::Pending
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

/// What an application holds of a socket. Dropping it aborts the socket
/// without waiting: its accepted commands still reach their results, and its
/// lanes' blocks go back to the pool. A block in the application's hands stays
/// there, for the pool's holder.
pub struct Socket<
    'a,
    'm,
    B,
    const SIZE: usize,
    const DEPTH: usize,
    const RECEIVED: usize,
    const CREDITS: usize,
> {
    requests: Sender<'a, Request<'m, B, SIZE>, DEPTH>,
    /// `None` only inside `drop`.
    inbound: Option<Inbound<'a, 'm, B, SIZE, DEPTH, RECEIVED>>,
    abandon: Sender<'a, Inbound<'a, 'm, B, SIZE, DEPTH, RECEIVED>, 1>,
    credits: &'a Credits<'a, CREDITS>,
    /// Reservations asked and not answered.
    reserving: usize,
    /// The blocks to hold or have asked for ([`Socket::reserve_ahead`]).
    ahead: Batch,
    /// Where the socket is in its life.
    life: Life,
}

impl<B, const SIZE: usize, const DEPTH: usize, const RECEIVED: usize, const CREDITS: usize> Drop
    for Socket<'_, '_, B, SIZE, DEPTH, RECEIVED, CREDITS>
{
    fn drop(&mut self) {
        if let Some(inbound) = self.inbound.take() {
            // This lane's one use, so it has room.
            let _first_use = self.abandon.try_send(inbound);
        }
    }
}

impl<'a, 'm, B, const SIZE: usize, const DEPTH: usize, const RECEIVED: usize, const CREDITS: usize>
    Socket<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS>
{
    /// Take what the service said.
    fn take_answers(&mut self) {
        let Some(inbound) = &mut self.inbound else {
            return;
        };
        while let Some(answer) = inbound.answers.try_receive() {
            match answer {
                Answer::Reserved(block) => {
                    self.reserving = self.reserving.saturating_sub(1);
                    // As many places as a socket may ask for blocks.
                    if let Some(place) = inbound.reserved.iter_mut().find(|place| place.is_none()) {
                        *place = Some(block);
                    }
                }
                Answer::Closed => self.life = Life::Closed,
                Answer::Stopped(requests) => {
                    self.life = Life::Closed;
                    inbound.stopped = Some(requests);
                }
            }
        }
        // After the lane: a service's last answer comes before this word.
        if self.credits.is_ended() {
            self.life = Life::Closed;
        }
    }

    /// Wait for the service's next word, or its end.
    async fn answered(&mut self) {
        if let Some(inbound) = &mut self.inbound {
            let _either = select(inbound.answers.ready(), self.credits.ended()).await;
        }
    }

    /// Hold up to `blocks` ready, at most [`RESERVE_AHEAD`] and at least one,
    /// so a sender runs a batch without a turn of the service for each block.
    /// Taking a block asks again once half of them are gone, ready or asked
    /// for.
    /// They count toward this socket's group while they wait here, and stay
    /// out of every other socket's reach.
    pub fn reserve_ahead(&mut self, blocks: usize) {
        self.ahead = Batch::clamped(blocks);
    }

    /// A reservation that came, if any.
    fn take_reserved(&mut self) -> Option<Block<'m, B, SIZE>> {
        let block = self
            .inbound
            .as_mut()?
            .reserved
            .iter_mut()
            .find_map(Option::take)?;
        self.refill();
        Some(block)
    }

    /// The blocks that came and wait here.
    fn ready(&self) -> usize {
        self.inbound.as_ref().map_or(0, |lanes| {
            lanes
                .reserved
                .iter()
                .filter(|place| place.is_some())
                .count()
        })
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

    /// Ask for what [`Self::reserve_ahead`] leaves out, none being ready.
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

    /// Whether the socket closed or its service stopped.
    pub fn closed(&mut self) -> bool {
        self.take_answers();
        self.life == Life::Closed
    }

    /// Wait for room in the request lane. Nothing can take it but this
    /// socket, so what follows finds it.
    ///
    /// # Errors
    /// [`SocketClosed`]: the service stopped.
    pub async fn room(&mut self) -> Result<(), SocketClosed> {
        loop {
            self.take_answers();
            let Some(inbound) = &mut self.inbound else {
                return Err(SocketClosed);
            };
            if self.credits.is_ended() {
                return Err(SocketClosed);
            }
            if self.requests.free_capacity() != 0 {
                return Ok(());
            }
            let _any = select3(
                self.requests.ready(),
                inbound.answers.ready(),
                self.credits.ended(),
            )
            .await;
        }
    }

    /// Wait until [`Socket::send`] can take a datagram: a free credit and
    /// room in the lane. A credit frees when its observer reads or goes and
    /// its command has ended.
    ///
    /// # Errors
    /// [`SocketClosed`].
    pub async fn credit(&mut self) -> Result<(), SocketClosed> {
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

    /// A free block for a datagram, once the service has one. A cancelled
    /// wait loses nothing: the block waits for the next.
    ///
    /// # Errors
    /// [`SocketClosed`].
    pub async fn reserve(&mut self) -> Result<Block<'m, B, SIZE>, SocketClosed> {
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

    /// [`Self::reserve`] without waiting: the block if it came, or `None`
    /// with the asking under way, for a later call or a [`Self::reserve`].
    ///
    /// # Errors
    /// [`SocketClosed`].
    pub fn try_reserve(&mut self) -> Result<Option<Block<'m, B, SIZE>>, SocketClosed> {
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

    /// Commit a datagram. Writing it into the lane is the acceptance point:
    /// before it a [`Refused`] with the block, after it one result, which
    /// the returned [`Observer`] holds the right to. A command the service
    /// never saw before it stopped ends [`Outcome::Retired`], and its block
    /// comes back through [`Socket::reclaim`].
    ///
    /// # Errors
    /// [`Refused`].
    pub fn send(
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
        permit.send(Request::Send {
            tag: tag.to_u8(),
            remote,
            block,
        });
        Ok(Observer {
            credit,
            bells: &credits.bells,
        })
    }

    /// The next arrival: a datagram, or the word that one this socket sent did not
    /// arrive.
    ///
    /// # Errors
    /// [`SocketClosed`], once all that arrived was read.
    pub async fn receive(&mut self) -> Result<Arrival<'m, B, SIZE>, SocketClosed> {
        loop {
            // In this order: nothing follows a close in the lane.
            self.take_answers();
            let Some(inbound) = &mut self.inbound else {
                return Err(SocketClosed);
            };
            if let Some(arrival) = inbound.arrivals.try_receive() {
                return Ok(arrival);
            }
            if self.life == Life::Closed {
                return Err(SocketClosed);
            }
            let _any = select3(
                inbound.arrivals.ready(),
                inbound.answers.ready(),
                self.credits.ended(),
            )
            .await;
        }
    }

    /// [`Self::receive`] without waiting: the next arrival if one is here.
    pub fn try_receive(&mut self) -> Option<Arrival<'m, B, SIZE>> {
        self.take_answers();
        self.inbound.as_mut()?.arrivals.try_receive()
    }

    /// Give a block back.
    ///
    /// # Errors
    /// [`Refused`].
    pub fn release(&mut self, block: Block<'m, B, SIZE>) -> Result<(), Refused<'m, B, SIZE>> {
        self.take_answers();
        if self.credits.is_ended() {
            return Err(Refused {
                reason: Refusal::Closed,
                block,
            });
        }
        match self.requests.try_reserve() {
            Some(permit) => {
                permit.send(Request::Release(block));
                Ok(())
            }
            None => Err(Refused {
                reason: Refusal::Busy,
                block,
            }),
        }
    }

    /// End the socket, and wait for that. A stop ends it too.
    pub async fn close(&mut self) {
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

    /// Arrivals in the lane.
    #[cfg(test)]
    pub(crate) fn received(&self) -> usize {
        self.inbound
            .as_ref()
            .map_or(0, |lanes| lanes.arrivals.len())
    }

    /// After a stop, the next block its lanes hold, one call each: a
    /// reservation that came, a command or a release the service never saw,
    /// and a datagram not read. It goes to the pool's holder.
    pub fn reclaim(&mut self) -> Option<Block<'m, B, SIZE>> {
        self.take_answers();
        let inbound = self.inbound.as_mut()?;
        let requests = inbound.stopped.as_ref()?;
        if let Some(block) = inbound.reserved.iter_mut().find_map(Option::take) {
            return Some(block);
        }
        while let Some(request) = requests.try_receive() {
            if let Request::Release(block) | Request::Send { block, .. } = request {
                return Some(block);
            }
        }
        while let Some(arrival) = inbound.arrivals.try_receive() {
            if let Arrival::Datagram(datagram) = arrival {
                return Some(datagram.block);
            }
        }
        None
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
