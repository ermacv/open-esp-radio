//! The rights of the MAC's four ordinary transmit queues.
//!
//! A queue's right is a value of its type: idle ([`TxIdle`]), the proof the
//! queue holds no chain, or busy ([`TxBusy`]), the chain `K` on it. The MAC
//! core's opening makes the four idle rights once ([`TxQueues`]); a chain's
//! start is lent an idle right and gives the busy one
//! ([`TxChain::start`](crate::radio::ieee80211::dma::transmit::TxChain::start)),
//! which names the chain; an end takes the busy right and gives the idle one
//! back with the chain's release. No queue's state is read to learn whether
//! it is free: the right is that proof.
//!
//! The MAC's reset after a stop ends every queue's chain
//! (`HW_WIFIMAC_RESET_TX_CHAIN_UNCHANGED_20261118`): its transmit part
//! ([`TxStopReset`]) is lent whole to each lent chain's reclaim, which gives
//! the idle right of the queue it was on, then splits into one part a queue
//! ([`TxReset`]), which takes that queue's idle right back. A
//! queue's right never outlives its opening: the next opening makes four new
//! ones.

use core::marker::PhantomData;

use crate::types::MacTxQueueIndex;

/// One of the four ordinary transmit queues, by its type.
pub trait TxQueue: sealed::Sealed {
    /// The queue's index.
    const INDEX: MacTxQueueIndex;
}

mod sealed {
    pub trait Sealed {}
    impl Sealed for super::Queue0 {}
    impl Sealed for super::Queue1 {}
    impl Sealed for super::Queue2 {}
    impl Sealed for super::Queue3 {}
}

/// Transmit queue 0.
#[derive(Debug)]
pub enum Queue0 {}
/// Transmit queue 1.
#[derive(Debug)]
pub enum Queue1 {}
/// Transmit queue 2.
#[derive(Debug)]
pub enum Queue2 {}
/// Transmit queue 3.
#[derive(Debug)]
pub enum Queue3 {}

impl TxQueue for Queue0 {
    const INDEX: MacTxQueueIndex = MacTxQueueIndex::Zero;
}
impl TxQueue for Queue1 {
    const INDEX: MacTxQueueIndex = MacTxQueueIndex::One;
}
impl TxQueue for Queue2 {
    const INDEX: MacTxQueueIndex = MacTxQueueIndex::Two;
}
impl TxQueue for Queue3 {
    const INDEX: MacTxQueueIndex = MacTxQueueIndex::Three;
}

/// The proof that queue `Q` holds no chain: what a chain's start takes.
///
/// Only the MAC core's opening and a chain's end make one:
///
/// ```compile_fail,E0451
/// use oer_chips_esp32s31_hal::radio::ieee80211::tx_queue::{Queue0, TxIdle};
/// let _made = TxIdle::<Queue0> { _queue: core::marker::PhantomData };
/// ```
#[must_use = "a queue's right is given back to the reset of its opening"]
pub struct TxIdle<Q: TxQueue> {
    pub(crate) _queue: PhantomData<fn() -> Q>,
}

impl<Q: TxQueue> TxIdle<Q> {
    pub(crate) const fn new() -> Self {
        Self {
            _queue: PhantomData,
        }
    }
}

/// Queue `Q` holds the chain `K`: what that chain's ends take, by value.
///
/// Only the start of chain `K` on `Q` makes one, and each end takes it or
/// gives it back, so while chain `K` is lent exactly one exists, on the
/// queue the chain's seats were lent on. A right of another chain or of
/// another queue is another type.
///
/// ```compile_fail,E0451
/// use oer_chips_esp32s31_hal::radio::ieee80211::tx_queue::{Queue0, TxBusy};
/// enum Mine {}
/// let _made = TxBusy::<Queue0, Mine> { _on: core::marker::PhantomData };
/// ```
#[must_use = "a chain on the air ends by its completion, an abort or the reset"]
pub struct TxBusy<Q: TxQueue, K> {
    pub(crate) _on: PhantomData<fn() -> (Q, K)>,
}

impl<Q: TxQueue, K> TxBusy<Q, K> {
    pub(crate) const fn new() -> Self {
        Self { _on: PhantomData }
    }
}

/// The four idle rights one opening of the MAC core makes.
#[must_use = "every queue's right is given back to the reset of its opening"]
pub struct TxQueues {
    pub zero: TxIdle<Queue0>,
    pub one: TxIdle<Queue1>,
    pub two: TxIdle<Queue2>,
    pub three: TxIdle<Queue3>,
}

impl TxQueues {
    pub(crate) const fn opened() -> Self {
        Self {
            zero: TxIdle::new(),
            one: TxIdle::new(),
            two: TxIdle::new(),
            three: TxIdle::new(),
        }
    }
}

/// The transmit part of the MAC block's reset after a stop: every queue's
/// chain ended (`HW_WIFIMAC_RESET_TX_CHAIN_UNCHANGED_20261118`). Only
/// [`RadioDomain::reset_stopped_wifi_mac_block`] makes one, beside the
/// receive's part.
///
/// [`RadioDomain::reset_stopped_wifi_mac_block`]: crate::radio::domain::RadioDomain::reset_stopped_wifi_mac_block
///
/// ```compile_fail,E0451
/// use oer_chips_esp32s31_hal::radio::ieee80211::tx_queue::TxStopReset;
/// let _made = TxStopReset { _private: () };
/// ```
#[must_use = "each queue's right of the opening is given back to it"]
pub struct TxStopReset {
    pub(crate) _private: (),
}

/// The reset's part for each queue.
#[must_use = "each queue's right of the opening is given back to it"]
pub struct TxResets {
    pub zero: TxReset<Queue0>,
    pub one: TxReset<Queue1>,
    pub two: TxReset<Queue2>,
    pub three: TxReset<Queue3>,
}

impl TxStopReset {
    /// One part a queue.
    pub fn split(self) -> TxResets {
        let Self { _private: () } = self;
        TxResets {
            zero: TxReset::new(),
            one: TxReset::new(),
            two: TxReset::new(),
            three: TxReset::new(),
        }
    }

    /// Give back the four rights of an opening whose queues hold no chain.
    pub fn retire(self, queues: TxQueues) {
        let TxResets {
            zero,
            one,
            two,
            three,
        } = self.split();
        let TxQueues {
            zero: idle_zero,
            one: idle_one,
            two: idle_two,
            three: idle_three,
        } = queues;
        zero.retire(idle_zero);
        one.retire(idle_one);
        two.retire(idle_two);
        three.retire(idle_three);
    }
}

/// The reset's part for queue `Q`: the queue's chain, if it held one, ended
/// at the reset. A chain lent on the queue was reclaimed before the split
/// ([`TxChain::reclaim`](crate::radio::ieee80211::dma::transmit::TxChain::reclaim)),
/// which gave the queue's idle right; the idle right comes back here.
///
/// ```compile_fail,E0451
/// use oer_chips_esp32s31_hal::radio::ieee80211::tx_queue::{Queue0, TxReset};
/// let _made = TxReset::<Queue0> { _queue: core::marker::PhantomData };
/// ```
#[must_use = "the queue's right of the opening is given back to it"]
pub struct TxReset<Q: TxQueue> {
    pub(crate) _queue: PhantomData<fn() -> Q>,
}

impl<Q: TxQueue> TxReset<Q> {
    const fn new() -> Self {
        Self {
            _queue: PhantomData,
        }
    }

    /// Give back the queue's idle right.
    pub fn retire(self, idle: TxIdle<Q>) {
        let Self { _queue } = self;
        let TxIdle { _queue } = idle;
    }
}

#[cfg(test)]
mod tests;
