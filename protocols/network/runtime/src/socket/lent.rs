//! A lending socket: datagrams kept in the port's own buffers, each under a
//! loan of the socket's credit.
//!
//! A lent buffer goes back to its port when the application drops its
//! [`Lent`], and only then does its loan count itself back, so a credit frees once
//! its memory has. The pool's account finds it at its next look, whichever service has the pool
//! then, or none. Nothing here waits for a buffer: a stop ends the service with loans still out,
//! and they count until they return.

use core::future::poll_fn;
use core::mem::MaybeUninit;
use core::ops::Range;

use crate::boundary::{Queue, Receiver, Sender};
use embassy_futures::select::select3;
use oer_protocols_network_contracts_ethernet::{EthernetFrame, FrameLengthError};
use oer_protocols_network_core::{Arrival, Datagram, LentDatagram, Loan, Remote, Undelivered};

use super::{Ending, RestingLanes, ServiceSide, SideOf, Socket, SocketClosed, SocketLanes};

/// A datagram in a port's buffer, lent to the application. Dropping it gives
/// the buffer back to the port, then counts its loan back.
pub struct Lent<'m, B, H> {
    frame: H,
    data: Range<usize>,
    remote: Remote,
    /// After `frame`: fields drop in order, so the buffer is back first.
    _loan: Loan<'m, B>,
}

impl<'m, B, H> From<LentDatagram<'m, B, H>> for Lent<'m, B, H> {
    fn from(datagram: LentDatagram<'m, B, H>) -> Self {
        let LentDatagram {
            remote,
            data,
            frame,
            loan,
            ..
        } = datagram;
        Self {
            frame,
            data,
            remote,
            _loan: loan,
        }
    }
}

impl<B, H: EthernetFrame> Lent<'_, B, H> {
    /// Who sent it.
    pub const fn remote(&self) -> Remote {
        self.remote
    }

    /// The datagram's data, in the port's buffer.
    ///
    /// # Errors
    /// [`FrameLengthError`]: the buffer no longer holds what the port showed,
    /// which breaks its own contract.
    pub fn data(&mut self) -> Result<&[u8], FrameLengthError> {
        let view = self.frame.view()?;
        view.payload
            .get(self.data.clone())
            .ok_or(FrameLengthError::OutsideStorage)
    }
}

impl<B, H> core::fmt::Debug for Lent<'_, B, H> {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter
            .debug_struct("Lent")
            .field("remote", &self.remote)
            .field("data", &self.data)
            .finish_non_exhaustive()
    }
}

/// What a lending socket receives.
#[derive(Debug)]
pub enum Received<'m, B, const SIZE: usize, H> {
    /// A copy in a block of the socket's group: what the device copied for
    /// its form.
    Copied(Datagram<'m, B, SIZE>),
    /// A datagram in the port's own buffer.
    Lent(Lent<'m, B, H>),
    /// A datagram this socket sent did not arrive.
    Undelivered(Undelivered),
}

/// The storage of a lending socket: its lanes, and the lane of its loans.
pub struct LendingLanes<
    'a,
    'm,
    B,
    const SIZE: usize,
    const DEPTH: usize,
    const RECEIVED: usize,
    const CREDITS: usize,
    H,
> {
    lanes: SocketLanes<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS>,
    lent: Queue<Lent<'m, B, H>, RECEIVED>,
    // Made when the lanes are split.
    lane: Option<LentLane<'a, 'm, B, H, RECEIVED>>,
    service: Option<LendingService<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS, H>>,
}

impl<
    'a,
    'm,
    B,
    const SIZE: usize,
    const DEPTH: usize,
    const RECEIVED: usize,
    const CREDITS: usize,
    H,
> LendingLanes<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS, H>
{
    /// Made in `place`, where they stay, for the first socket that has them.
    pub fn place(
        place: &'a mut MaybeUninit<Self>,
    ) -> RestingLendingLanes<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS, H> {
        let Self {
            lanes,
            lent,
            lane,
            service,
        } = place.write(Self {
            lanes: SocketLanes::empty(),
            lent: Queue::empty(),
            lane: None,
            service: None,
        });
        let (tells, hears) = lent.split();
        let lane = &*lane.insert(LentLane { tells, hears });
        let RestingLanes { side, service: end } = lanes.split();
        RestingLendingLanes {
            side,
            service: service.insert(LendingService {
                end,
                lent: LentEnd(lane),
            }),
        }
    }
}

/// A lending socket's lanes that no socket has, as [`RestingLanes`].
pub struct RestingLendingLanes<
    'a,
    'm,
    B,
    const SIZE: usize,
    const DEPTH: usize,
    const RECEIVED: usize,
    const CREDITS: usize,
    H,
> {
    pub(crate) side: SideOf<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS>,
    pub(crate) service: &'a mut LendingService<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS, H>,
}

impl<
    'a,
    'm,
    B,
    const SIZE: usize,
    const DEPTH: usize,
    const RECEIVED: usize,
    const CREDITS: usize,
    H,
> RestingLendingLanes<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS, H>
{
    /// The lending socket's [`RestingLanes::again`].
    pub(crate) fn again(
        side: SideOf<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS>,
        service: &'a mut LendingService<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS, H>,
        ending: Ending<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS>,
    ) -> Self {
        ending.rests(side);
        Self { side, service }
    }

    /// The lending socket's [`RestingLanes::wakes`].
    pub(crate) fn wakes(self) -> LendingWoken<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS, H> {
        let Self { side, service } = self;
        let ending = Ending(service.end.ears);
        let socket = LendingSocket {
            socket: Socket { side: Some(side) },
            lent: service.lent.0,
            next: Next::Loan,
        };
        (socket, service, ending)
    }
}

/// A lending socket, the service's side of its lanes, and what says that the service ended.
pub(crate) type LendingWoken<
    'a,
    'm,
    B,
    const SIZE: usize,
    const DEPTH: usize,
    const RECEIVED: usize,
    const CREDITS: usize,
    H,
> = (
    LendingSocket<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS, H>,
    &'a mut LendingService<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS, H>,
    Ending<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS>,
);

/// The service's side of a lending socket's lanes.
pub(crate) struct LendingService<
    'a,
    'm,
    B,
    const SIZE: usize,
    const DEPTH: usize,
    const RECEIVED: usize,
    const CREDITS: usize,
    H,
> {
    pub(crate) end: &'a mut ServiceSide<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS>,
    pub(crate) lent: LentEnd<'a, 'm, B, H, RECEIVED>,
}

/// The lane of a lending socket's loans, which holds as many as its credit.
struct LentLane<'a, 'm, B, H, const RECEIVED: usize> {
    tells: Sender<'a, Lent<'m, B, H>, RECEIVED>,
    hears: Receiver<'a, Lent<'m, B, H>, RECEIVED>,
}

/// The service's end of that lane.
pub(crate) struct LentEnd<'a, 'm, B, H, const RECEIVED: usize>(
    &'a LentLane<'a, 'm, B, H, RECEIVED>,
);

impl<'m, B, H, const RECEIVED: usize> LentEnd<'_, 'm, B, H, RECEIVED> {
    /// Hand `lent` to the socket.
    ///
    /// # Errors
    /// The lane had no room: the datagram is dropped, its buffer back with
    /// the port, and its loan counted back.
    pub(crate) fn lend(&self, lent: Lent<'m, B, H>) -> Result<(), LentLaneFull> {
        self.0.tells.try_send(lent).map_err(|_| LentLaneFull)
    }
}

/// The lent lane had no room.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct LentLaneFull;

/// Which of a lending socket's two lanes goes first.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Next {
    Loan,
    /// The last receive took a loan.
    Copy,
}

/// What an application holds of a lending socket: a [`Socket`], whose
/// receiving takes lent datagrams too. Its two lanes take turns: while both
/// hold a datagram, receives alternate between them, so a copy waits behind
/// at most one loan, and a loan behind at most one copy. Dropping it drops
/// the lent datagrams it holds, then the socket; a [`Lent`] in the
/// application's hands stays there, and its loan counts until it drops.
pub struct LendingSocket<
    'a,
    'm,
    B,
    const SIZE: usize,
    const DEPTH: usize,
    const RECEIVED: usize,
    const CREDITS: usize,
    H,
> {
    socket: Socket<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS>,
    lent: &'a LentLane<'a, 'm, B, H, RECEIVED>,
    /// Whose turn it is at the next receive.
    next: Next,
}

impl<B, const SIZE: usize, const DEPTH: usize, const RECEIVED: usize, const CREDITS: usize, H> Drop
    for LendingSocket<'_, '_, B, SIZE, DEPTH, RECEIVED, CREDITS, H>
{
    fn drop(&mut self) {
        while self.lent.hears.try_receive().is_some() {}
    }
}

impl<
    'a,
    'm,
    B,
    const SIZE: usize,
    const DEPTH: usize,
    const RECEIVED: usize,
    const CREDITS: usize,
    H,
> LendingSocket<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS, H>
{
    /// The socket, for all but receiving.
    pub const fn socket(&mut self) -> &mut Socket<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS> {
        &mut self.socket
    }

    /// The next arrival: a datagram, lent or copied, or the word that one this
    /// socket sent did not arrive.
    ///
    /// # Errors
    /// [`SocketClosed`], once all that arrived was read.
    pub async fn receive(&mut self) -> Result<Received<'m, B, SIZE, H>, SocketClosed> {
        loop {
            // In this order: nothing arrives behind a close.
            if let Some(side) = &self.socket.side {
                side.told.news.take();
            }
            if let Some(received) = self.try_receive() {
                return Ok(received);
            }
            let Some(side) = &mut self.socket.side else {
                return Err(SocketClosed);
            };
            if side.told.is_over() {
                return Err(SocketClosed);
            }
            let _any = select3(
                poll_fn(|cx| self.lent.hears.poll_ready(cx)),
                side.arrivals.ready(),
                side.told.news(),
            )
            .await;
        }
    }

    /// [`Self::receive`] without waiting: the next arrival if one is here, of the two lanes the one
    /// whose turn it is first.
    pub fn try_receive(&mut self) -> Option<Received<'m, B, SIZE, H>> {
        let side = self.socket.side.as_mut()?;
        let copied = || {
            side.arrivals.try_receive().map(|arrival| match arrival {
                Arrival::Datagram(datagram) => Received::Copied(datagram),
                Arrival::Undelivered(word) => Received::Undelivered(word),
            })
        };
        let loaned = || self.lent.hears.try_receive().map(Received::Lent);
        let received = if self.next == Next::Copy {
            copied().or_else(loaned)
        } else {
            loaned().or_else(copied)
        };
        self.next = if let Some(Received::Lent(_)) = received {
            Next::Copy
        } else {
            Next::Loan
        };
        received
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use std::boxed::Box;
    use std::vec::Vec;

    use oer_protocols_ieee802_wire::{EtherType, Eui48};
    use oer_protocols_network_contracts_ethernet::{
        EthernetFrame, EthernetFrameView, FrameLengthError,
    };
    use oer_protocols_network_core::{
        Arrival, BlockStorage, Brand, Datagram, Lender, NetworkClaim, Pool, Remote, claim,
        with_local_network,
    };
    use oer_protocols_network_wire::address::Ipv4Address;

    use super::{LendingLanes, LendingService, LendingSocket, Lent, Received};

    const SIZE: usize = 64;
    const LANE: usize = 16;
    const PEER: Remote = Remote {
        address: Ipv4Address::new([192, 0, 2, 2]),
        port: 7,
    };

    /// A lent buffer of the test's own: its octets are its payload.
    struct Frame(Vec<u8>);

    impl EthernetFrame for Frame {
        fn view(&mut self) -> Result<EthernetFrameView<'_>, FrameLengthError> {
            Ok(EthernetFrameView {
                destination: Eui48::new([2; 6]),
                source: Eui48::new([4; 6]),
                ether_type: EtherType::IPV4,
                payload: &self.0,
            })
        }
    }

    type Socket<'n, B> = LendingSocket<'n, 'n, B, SIZE, 4, LANE, 2, Frame>;

    struct Ends<'n, B> {
        socket: Socket<'n, B>,
        service: &'n mut LendingService<'n, 'n, B, SIZE, 4, LANE, 2, Frame>,
        _ending: super::Ending<'n, 'n, B, SIZE, 4, LANE, 2>,
        pool: Pool<'n, B, SIZE, 1>,
        lender: Lender<B>,
    }

    fn ends<'n, B: Brand + 'n>(right: NetworkClaim<B>) -> Ends<'n, B> {
        let memory = Box::leak(Box::new(BlockStorage::<SIZE, 1>::uninit()));
        let (pool, _brand) = claim(right, memory);
        let mut pool = pool.plain();
        pool.loans().pool(LANE, 0).unwrap();
        let lender = pool.loans().grant(LANE).unwrap();
        let (socket, service, _ending) = LendingLanes::place(Box::leak(Box::new_uninit())).wakes();
        Ends {
            socket,
            service,
            _ending,
            pool,
            lender,
        }
    }

    /// A format copy arrives first, then `LANE` loans.
    fn copy_then_loans<B>(ends: &mut Ends<'_, B>) {
        let mut block = ends.pool.take().unwrap();
        block.fill(b"copy").unwrap();
        assert!(
            ends.service
                .end
                .arrivals
                .try_send(Arrival::Datagram(Datagram {
                    remote: PEER,
                    block,
                }))
                .is_ok()
        );
        for n in 0..LANE {
            let loan = ends.pool.loans().lend(ends.lender).unwrap();
            let datagram = Lent {
                remote: PEER,
                data: 0..1,
                frame: Frame(std::vec![n as u8]),
                _loan: loan,
            };
            ends.service.lent.lend(datagram).unwrap();
        }
    }

    /// What each receive gave: `true` for the copy.
    fn order<'n, B: 'n>(
        receive: impl FnMut() -> Option<Received<'n, B, SIZE, Frame>>,
    ) -> Vec<bool> {
        core::iter::from_fn(receive)
            .map(|received| matches!(received, Received::Copied(_)))
            .collect()
    }

    #[test]
    fn a_copy_behind_loans_comes_within_two_tries() {
        with_local_network(|right| {
            let mut ends = ends(right);
            copy_then_loans(&mut ends);
            let socket = &mut ends.socket;
            let order = order(|| socket.try_receive());
            assert_eq!(order.len(), LANE + 1, "everything comes");
            assert_eq!(order.iter().position(|copy| *copy), Some(1));
        });
    }

    #[test]
    fn a_copy_behind_loans_comes_within_two_receives() {
        with_local_network(|right| {
            let mut ends = ends(right);
            copy_then_loans(&mut ends);
            let socket = &mut ends.socket;
            let cx = &mut core::task::Context::from_waker(core::task::Waker::noop());
            let order = order(|| {
                oer_portable_memory_placement::pinned!(mut receive = socket.receive());
                match receive.as_mut().poll(cx) {
                    core::task::Poll::Ready(received) => received.ok(),
                    core::task::Poll::Pending => None,
                }
            });
            assert_eq!(order.len(), LANE + 1, "everything comes");
            assert_eq!(order.iter().position(|copy| *copy), Some(1));
        });
    }

    #[test]
    fn while_both_lanes_hold_datagrams_receives_alternate() {
        with_local_network(|right| {
            let mut ends = ends(right);
            copy_then_loans(&mut ends);
            let first = ends.socket.try_receive();
            assert!(matches!(first, Some(Received::Lent(_))));
            let Some(Received::Copied(copy)) = ends.socket.try_receive() else {
                panic!("the copy's turn");
            };
            assert_eq!(copy.block.octets(), b"copy");
            // A second copy waits behind one loan only.
            assert!(
                ends.service
                    .end
                    .arrivals
                    .try_send(Arrival::Datagram(copy))
                    .is_ok()
            );
            assert!(matches!(ends.socket.try_receive(), Some(Received::Lent(_))));
            assert!(matches!(
                ends.socket.try_receive(),
                Some(Received::Copied(_))
            ));
            drop(first);
        });
    }
}
