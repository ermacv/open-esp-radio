//! A lending socket: datagrams kept in the port's own buffers, each under a
//! loan of the socket's credit.
//!
//! A lent buffer goes back to its port when the application drops its
//! [`Lent`], and only then does its loan count itself back, so a credit frees once
//! its memory has. The pool's account finds it at its next look, whichever service has the pool
//! then, or none. Nothing here waits for a buffer: a stop ends the service with loans still out,
//! and they count until they return.

use core::mem::MaybeUninit;
use core::ops::Range;

use crate::boundary::{Queue, Receiver, Sender};
use embassy_futures::select::select4;
use oer_protocols_network_contracts_ethernet::{EthernetFrame, FrameLengthError};
use oer_protocols_network_core::{Arrival, Datagram, LentDatagram, Loan, Remote, Undelivered};

use super::{Socket, SocketClosed, SocketLanes, lanes};

/// A datagram in a port's buffer, lent to the application. Dropping it gives
/// the buffer back to the port, then counts its loan back.
pub struct Lent<'m, B, H> {
    frame: H,
    data: Range<usize>,
    remote: Remote,
    /// After `frame`: fields drop in order, so the buffer is back first.
    _loan: Loan<'m, B>,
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
    pub(crate) lanes: SocketLanes<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS>,
    pub(crate) lent: Queue<Lent<'m, B, H>, RECEIVED>,
}

impl<B, const SIZE: usize, const DEPTH: usize, const RECEIVED: usize, const CREDITS: usize, H>
    LendingLanes<'_, '_, B, SIZE, DEPTH, RECEIVED, CREDITS, H>
{
    /// Made in `place`, where it stays: no socket has it yet.
    pub fn place(place: &mut MaybeUninit<Self>) -> &mut Self {
        place.write(Self {
            lanes: SocketLanes::empty(),
            lent: Queue::empty(),
        })
    }
}

/// The service's end of a lending socket's loans: the lane, which holds as many as its credit.
pub(crate) struct LentEnd<'a, 'm, B, H, const RECEIVED: usize>(
    Sender<'a, Lent<'m, B, H>, RECEIVED>,
);

impl<'m, B, H, const RECEIVED: usize> LentEnd<'_, 'm, B, H, RECEIVED> {
    /// Hand `datagram` to the socket.
    ///
    /// # Errors
    /// The lane had no room: the datagram is dropped, its buffer back with
    /// the port, and its loan counted back.
    pub(crate) fn lend(&mut self, datagram: LentDatagram<'m, B, H>) -> Result<(), LentLaneFull> {
        let LentDatagram {
            remote,
            data,
            frame,
            loan,
            ..
        } = datagram;
        self.0
            .try_send(Lent {
                frame,
                data,
                remote,
                _loan: loan,
            })
            .map_err(|_| LentLaneFull)
    }
}

/// The lent lane had no room.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct LentLaneFull;

/// Split `storage` into the application's socket and the service's ends.
pub(crate) fn lending_lanes<
    'a,
    'm,
    B,
    const SIZE: usize,
    const DEPTH: usize,
    const RECEIVED: usize,
    const CREDITS: usize,
    H,
>(
    storage: &'a mut LendingLanes<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS, H>,
) -> (
    LendingSocket<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS, H>,
    super::ServiceEnd<'a, 'm, B, SIZE, DEPTH, RECEIVED, CREDITS>,
    LentEnd<'a, 'm, B, H, RECEIVED>,
) {
    let LendingLanes {
        lanes: socket_lanes,
        lent,
    } = storage;
    let (socket, end) = lanes(socket_lanes);
    let (sender, receiver) = lent.split();
    (
        LendingSocket {
            socket,
            lent: receiver,
            copy_next: false,
        },
        end,
        LentEnd(sender),
    )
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
    lent: Receiver<'a, Lent<'m, B, H>, RECEIVED>,
    /// The copies' lane goes first at the next receive: the last one took a
    /// loan.
    copy_next: bool,
}

impl<B, const SIZE: usize, const DEPTH: usize, const RECEIVED: usize, const CREDITS: usize, H> Drop
    for LendingSocket<'_, '_, B, SIZE, DEPTH, RECEIVED, CREDITS, H>
{
    fn drop(&mut self) {
        while self.lent.try_receive().is_some() {}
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
            // In this order: nothing follows a close in the lanes.
            self.socket.take_answers();
            if let Some(received) = self.take() {
                return Ok(received);
            }
            if self.socket.life == super::Life::Closed {
                return Err(SocketClosed);
            }
            let _any = select4(
                self.lent.ready(),
                self.socket.arrivals.ready(),
                self.socket.answers.ready(),
                self.socket.credits.ended(),
            )
            .await;
        }
    }

    /// [`Self::receive`] without waiting: the next arrival if one is here.
    pub fn try_receive(&mut self) -> Option<Received<'m, B, SIZE, H>> {
        self.socket.take_answers();
        self.take()
    }

    /// The next datagram of the two lanes, the one whose turn it is first.
    fn take(&mut self) -> Option<Received<'m, B, SIZE, H>> {
        let lent = &self.lent;
        let copies = &self.socket.arrivals;
        let copied = || {
            copies.try_receive().map(|arrival| match arrival {
                Arrival::Datagram(datagram) => Received::Copied(datagram),
                Arrival::Undelivered(word) => Received::Undelivered(word),
            })
        };
        let loaned = || lent.try_receive().map(Received::Lent);
        let received = if self.copy_next {
            copied().or_else(loaned)
        } else {
            loaned().or_else(copied)
        };
        self.copy_next = matches!(received, Some(Received::Lent(_)));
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
        Arrival, BlockStorage, Brand, Datagram, NetworkClaim, Pool, Remote, claim,
        with_local_network,
    };
    use oer_protocols_network_wire::address::Ipv4Address;

    use super::{LendingLanes, LendingSocket, LentDatagram, LentEnd, Received, lending_lanes};
    use crate::socket::ServiceEnd;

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
        end: ServiceEnd<'n, 'n, B, SIZE, 4, LANE, 2>,
        lent: LentEnd<'n, 'n, B, Frame, LANE>,
        pool: Pool<'n, B, SIZE, 1>,
    }

    fn ends<'n, B: Brand + 'n>(right: NetworkClaim<B>) -> Ends<'n, B> {
        let memory = Box::leak(Box::new(BlockStorage::<SIZE, 1>::uninit()));
        let (pool, _brand) = claim(right, memory);
        let mut pool = pool.plain();
        pool.loans().pool(LANE, 0).unwrap();
        pool.loans().grant(0, LANE).unwrap();
        let storage = LendingLanes::place(Box::leak(Box::new_uninit()));
        let (socket, end, lent) = lending_lanes(storage);
        Ends {
            socket,
            end,
            lent,
            pool,
        }
    }

    /// A format copy arrives first, then `LANE` loans.
    fn copy_then_loans<B>(ends: &mut Ends<'_, B>) {
        let mut block = ends.pool.take().unwrap();
        block.fill(b"copy").unwrap();
        assert!(
            ends.end
                .arrivals
                .try_send(Arrival::Datagram(Datagram {
                    remote: PEER,
                    block,
                }))
                .is_ok()
        );
        for n in 0..LANE {
            let loan = ends.pool.loans().lend(0).unwrap();
            let datagram = LentDatagram {
                flow: 0,
                remote: PEER,
                data: 0..1,
                frame: Frame(std::vec![n as u8]),
                loan,
            };
            ends.lent.lend(datagram).unwrap();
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
            assert!(ends.end.arrivals.try_send(Arrival::Datagram(copy)).is_ok());
            assert!(matches!(ends.socket.try_receive(), Some(Received::Lent(_))));
            assert!(matches!(
                ends.socket.try_receive(),
                Some(Received::Copied(_))
            ));
            drop(first);
        });
    }
}
