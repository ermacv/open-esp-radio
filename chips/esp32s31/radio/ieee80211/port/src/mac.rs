//! The MAC bank's interrupt handler and what it raises: the latch of what it
//! saw, the first fatal word kept, and the receive keeper's pend.

use oer_chips_esp32s31_hal::radio::ieee80211::registers::{MacInterruptSeen, MacInterruptSeenSet};
use oer_chips_esp32s31_hal::system::owner::MacInterruptEventRegisters;
use oer_chips_esp32s31_hal::types::{MacInterruptRawSnapshot, MacInterruptSnapshot};
use oer_chips_family_platform_interrupt_table::{Entry, Here, Pend, PendLine};
use oer_portable_hand_over::{
    AffineSpscQueue, AffineSpscReceiver, AffineSpscSender, Latch, LatchRaise, LatchTake,
};

/// The MAC bank's event words as its handler reads them: RAW, then STATUS,
/// and the acknowledgement of one sample. The HAL's event registers are the
/// product's; a test gives its own.
pub trait MacEvents {
    /// A sample of RAW.
    type Raw;
    /// A sample of STATUS.
    type Status;
    /// Sample RAW.
    fn raw(&self) -> Self::Raw;
    /// Sample STATUS.
    fn status(&self) -> Self::Status;
    /// The fatal assertion's word in a RAW sample, when it holds one.
    fn fatal_word(raw: &Self::Raw) -> Option<u32>;
    /// What a STATUS sample holds.
    fn seen(status: &Self::Status) -> MacInterruptSeenSet;
    /// Acknowledge a RAW sample, which holds every status bit sampled with
    /// it.
    fn acknowledge_raw(&mut self, raw: Self::Raw);
    /// Acknowledge a STATUS sample.
    fn acknowledge_status(&mut self, status: Self::Status);
}

impl MacEvents for MacInterruptEventRegisters {
    type Raw = MacInterruptRawSnapshot;
    type Status = MacInterruptSnapshot;

    fn raw(&self) -> MacInterruptRawSnapshot {
        self.mac_interrupt_raw()
    }

    fn status(&self) -> MacInterruptSnapshot {
        self.mac_interrupt_status()
    }

    fn fatal_word(raw: &MacInterruptRawSnapshot) -> Option<u32> {
        raw.fatal_assertion_raw()
    }

    fn seen(status: &MacInterruptSnapshot) -> MacInterruptSeenSet {
        status.observation().seen()
    }

    fn acknowledge_raw(&mut self, raw: MacInterruptRawSnapshot) {
        self.acknowledge_mac_interrupt_raw(raw);
    }

    fn acknowledge_status(&mut self, status: MacInterruptSnapshot) {
        self.acknowledge_mac_interrupts(status);
    }
}

/// What the MAC handler raises: the latch of what it saw, the first fatal
/// word (a queue of depth one: a reservation refused means an earlier word
/// is kept), and the receive keeper's pend: the keeper's level task `T`,
/// raised by the handler of entry `R` and the task `X` below it, through
/// line `L`.
pub struct MacRaise<T, R, X, L> {
    seen: LatchRaise<MacInterruptSeenSet>,
    fatal: AffineSpscSender<'static, u32, 1>,
    keeper: Pend<T, R, X, L, 0>,
    pend_on: KeeperPendOn,
}

/// The receive events that pend the keeper, as the composition gives them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeeperPendOn {
    /// `RxSuccess` and `Auxiliary`.
    ReceiveAndAuxiliary,
    /// `RxSuccess` alone.
    Receive,
}

impl KeeperPendOn {
    /// Whether `seen` pends the keeper.
    fn pends(self, seen: MacInterruptSeenSet) -> bool {
        seen.contains(MacInterruptSeen::RxSuccess)
            || (self == Self::ReceiveAndAuxiliary && seen.contains(MacInterruptSeen::Auxiliary))
    }
}

/// What the MAC handler raised, as its reader takes it.
pub struct MacSeen {
    seen: LatchTake<MacInterruptSeenSet>,
    fatal: AffineSpscReceiver<'static, u32, 1>,
}

impl MacSeen {
    /// Everything the handler saw since the last take.
    pub fn take(&mut self) -> MacInterruptSeenSet {
        self.seen.take()
    }

    /// The fatal word kept, the place free again for the next.
    pub fn fatal_word(&mut self) -> Option<u32> {
        self.fatal.try_receive().ok()
    }
}

/// The handler's two ends over their places, split once, with the keeper's
/// pend.
pub fn mac_hand_over<T, R, X, L>(
    seen: &'static mut Latch<MacInterruptSeenSet>,
    fatal: &'static mut AffineSpscQueue<u32, 1>,
    keeper: Pend<T, R, X, L, 0>,
    pend_on: KeeperPendOn,
) -> (MacRaise<T, R, X, L>, MacSeen) {
    let (raise, take) = seen.split();
    let (send, receive) = fatal.split();
    (
        MacRaise {
            seen: raise,
            fatal: send,
            keeper,
            pend_on,
        },
        MacSeen {
            seen: take,
            fatal: receive,
        },
    )
}

/// The MAC bank's handler: RAW and STATUS sampled, what they hold latched,
/// the sample acknowledged, and the keeper pended from this handler's
/// witness (`here`) for the receive events the composition names
/// ([`KeeperPendOn`]). A fatal assertion's RAW word is kept, the
/// first until its reader takes it, and the RAW sample is acknowledged after
/// it, so the line goes quiet with nothing observed lost; a later one is
/// seen as `FatalWordNotKept`. Not established: whether an acknowledged
/// fatal cause rises again at once; if it does, this handler is entered
/// without end until the bank's enable is masked.
pub fn wifi_interrupt<E, T, R, X, L>(
    events: &mut E,
    raise: &mut MacRaise<T, R, X, L>,
    here: Here<'_, R>,
) where
    E: MacEvents,
    T: Entry,
    R: Entry,
    X: Entry,
    L: PendLine<0>,
{
    let raw = events.raw();
    let status = events.status();
    let seen = E::seen(&status);
    match E::fatal_word(&raw) {
        Some(word) => {
            let fatal = match raise.fatal.try_reserve() {
                Ok(permit) => {
                    permit.send(word);
                    MacInterruptSeen::FatalAssertion.set()
                }
                // A reservation refused: an earlier word is kept.
                Err(_) => MacInterruptSeen::FatalAssertion
                    .set()
                    .union(MacInterruptSeen::FatalWordNotKept.set()),
            };
            raise.seen.raise(seen.union(fatal));
            events.acknowledge_raw(raw);
        }
        None => {
            raise.seen.raise(seen);
            events.acknowledge_status(status);
        }
    }
    if raise.pend_on.pends(seen) {
        raise.keeper.from_handler(&here);
    }
}

#[cfg(test)]
mod tests;
