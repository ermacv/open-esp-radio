//! One rest of a hart that another may hold still ([`Resting`](crate::Resting)).

use oer_ip_espressif_systimer_access_order::{Count, Stepped};
use oer_portable_memory_hand_over::{QueueNotify, RestWish, Rester};

/// One rest: said, told, waited for an interrupt, and then held still if the other hart asks and no work came.
///
/// Whatever ends the wait ends the rest: the interrupt's handler runs as the caller unmasks, and the executor goes round and comes here again.
///
/// Held, the hart reads one word of the SRAM until it is let go. That is as long as the other takes the chip down and up: 1.3 ms, and
/// 1.4 s where each try of a way back is used up (`oer-soc-espressif-esp32s31-sleep`, `TRIES`). Its interrupts are masked meanwhile, and
/// what came to them is served behind it.
#[cfg_attr(target_arch = "riscv32", oer_portable_memory_uncached::uncached)]
pub(crate) fn rests(
    rester: &mut Rester<'_, Stepped>,
    until: Option<Count>,
    tells: &impl QueueNotify,
    works: impl Fn() -> bool,
    wait: impl FnOnce(),
) {
    let rest = rester.rest(until);
    tells.notify();
    // Work that came ahead of the word is told by no interrupt any more.
    if rest.wish() == RestWish::None && !works() {
        wait();
    }
    // The wish first, then the work: what comes behind this look is served behind the hold.
    if rest.wish() == RestWish::Still && !works() {
        rest.hold(|| ());
    }
}

#[cfg(test)]
mod tests;
