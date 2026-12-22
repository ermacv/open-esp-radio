//! A block's way home with no socket, and how that way closes.
//!
//! The lane has a place for every block of its pool, so it is never full. Who
//! gives and who takes are tasks of one executor: a block is with its giver or in
//! the lane, and a close comes before a `give` or after it, never within. A `give`
//! that says `Ok` left its block where whoever reads next finds it, and one that
//! refuses still has it.

use core::mem::MaybeUninit;
use core::task::Context;

use oer_protocols_network_core::{Block, Pool};

use crate::boundary::{Bell, Queue, Receiver, Sender};

/// The storage of a way home: a place for every block of a pool.
pub struct ReturnLane<'a, 'm, B, const SIZE: usize, const BLOCKS: usize> {
    blocks: Queue<Block<'m, B, SIZE>, BLOCKS>,
    /// Made when the lane is split.
    home: Option<Home<'a, 'm, B, SIZE, BLOCKS>>,
}

/// Both ends of the lane, for all that share it on one executor.
struct Home<'a, 'm, B, const SIZE: usize, const BLOCKS: usize> {
    gives: Sender<'a, Block<'m, B, SIZE>, BLOCKS>,
    takes: Receiver<'a, Block<'m, B, SIZE>, BLOCKS>,
    /// Final: the receiving end has gone or closed.
    closed: Bell,
}

impl<'a, 'm, B, const SIZE: usize, const BLOCKS: usize> ReturnLane<'a, 'm, B, SIZE, BLOCKS> {
    /// Made in `place`, where it stays: it has no ends yet.
    pub fn place(place: &mut MaybeUninit<Self>) -> &mut Self {
        place.write(Self {
            blocks: Queue::empty(),
            home: None,
        })
    }

    /// The lane's two sides: any number of copies of the [`Returner`], and the
    /// one [`ReturnEnd`], which moves with whoever holds the pool.
    pub fn split(
        &'a mut self,
    ) -> (
        Returner<'a, 'm, B, SIZE, BLOCKS>,
        ReturnEnd<'a, 'm, B, SIZE, BLOCKS>,
    ) {
        let Self { blocks, home } = self;
        let (gives, takes) = blocks.split();
        let home = &*home.insert(Home {
            gives,
            takes,
            closed: Bell::new(),
        });
        (Returner { home }, ReturnEnd { home })
    }
}

impl<'m, B, const SIZE: usize, const BLOCKS: usize> Home<'_, 'm, B, SIZE, BLOCKS> {
    fn is_closed(&self) -> bool {
        self.closed.count() != 0
    }

    fn drain<const POOL: usize>(&self, pool: &mut Pool<'m, B, SIZE, POOL>) -> bool {
        let mut moved = false;
        while let Some(block) = self.takes.try_receive() {
            pool.give(block);
            moved = true;
        }
        moved
    }
}

/// A block that did not go home, back with its caller: the receiving end has
/// gone, for good.
#[derive(Debug)]
pub struct NotHome<'m, B, const SIZE: usize>(pub Block<'m, B, SIZE>);

/// A way home for blocks, to whichever service holds the pool now.
pub struct Returner<'a, 'm, B, const SIZE: usize, const BLOCKS: usize> {
    home: &'a Home<'a, 'm, B, SIZE, BLOCKS>,
}

impl<B, const SIZE: usize, const BLOCKS: usize> Clone for Returner<'_, '_, B, SIZE, BLOCKS> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<B, const SIZE: usize, const BLOCKS: usize> Copy for Returner<'_, '_, B, SIZE, BLOCKS> {}

impl<'m, B, const SIZE: usize, const BLOCKS: usize> Returner<'_, 'm, B, SIZE, BLOCKS> {
    /// Send `block` home. `Ok` is the acceptance point: from there it is the
    /// lane's, for the receiving end, or for [`Self::reclaim`] once that has gone.
    ///
    /// # Errors
    /// [`NotHome`], with the block.
    pub fn give(&self, block: Block<'m, B, SIZE>) -> Result<(), NotHome<'m, B, SIZE>> {
        if self.home.is_closed() {
            return Err(NotHome(block));
        }
        // A place for each block of the pool: there is one for this.
        self.home
            .gives
            .try_send(block)
            .map_err(|full| NotHome(full.0))
    }

    /// Once the lane has closed, a block it still holds, one call each. Open, it
    /// holds them for the receiving end, and this gives none.
    #[must_use]
    pub fn reclaim(&self) -> Option<Block<'m, B, SIZE>> {
        if !self.home.is_closed() {
            return None;
        }
        self.home.takes.try_receive()
    }
}

/// The receiving end of a [`ReturnLane`], which moves with the pool's holder from
/// service to service. Moving it closes nothing: the lane closes when this ends.
pub struct ReturnEnd<'a, 'm, B, const SIZE: usize, const BLOCKS: usize> {
    home: &'a Home<'a, 'm, B, SIZE, BLOCKS>,
}

impl<B, const SIZE: usize, const BLOCKS: usize> Drop for ReturnEnd<'_, '_, B, SIZE, BLOCKS> {
    fn drop(&mut self) {
        self.home.closed.ring();
    }
}

impl<'m, B, const SIZE: usize, const BLOCKS: usize> ReturnEnd<'_, 'm, B, SIZE, BLOCKS> {
    /// Bring home what has arrived; whether anything had.
    pub(crate) fn take_home<const POOL: usize>(&self, pool: &mut Pool<'m, B, SIZE, POOL>) -> bool {
        self.home.drain(pool)
    }

    /// Whether a block waits; `cx` hears the next.
    pub(crate) fn poll_waiting(&self, cx: &mut Context<'_>) -> bool {
        self.home.takes.poll_ready(cx).is_ready()
    }

    /// Close the lane for good and bring its blocks home, so what was accepted
    /// outlives this end in `pool`. A later `give` is refused.
    pub fn close<const POOL: usize>(self, pool: &mut Pool<'m, B, SIZE, POOL>) {
        let _any = self.home.drain(pool);
    }
}

#[cfg(test)]
mod tests;
