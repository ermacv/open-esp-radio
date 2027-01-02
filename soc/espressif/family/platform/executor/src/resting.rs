//! An executor whose hart may be held still by another.
//!
//! The other hart takes the chip to sleep, and the memory that this one runs from stands without a clock meanwhile. So this hart's wait
//! for work is also its word that it rests, until its next deadline ([`Standstill`](oer_portable_memory_hand_over::Standstill)), and runs
//! from the SRAM. An image whose harts are never held has none of it: it is a form of what an executor waits by, and chosen by type.

use oer_ip_espressif_systimer_access_order::{Count, Stepped};
use oer_portable_machine_riscv::OnHart;
use oer_portable_memory_hand_over::{QueueNotify, Rester};

use crate::{
    WaitsBy,
    binding::Binding,
    own::{Next, Serve},
    rest::rests,
};

/// What executor `SWI` waits by, as `D`, and its hart still where the other asks for it. `N` tells the other hart that this one rests.
///
/// The hart's stack lies in the SRAM: the image's check refuses another.
#[must_use = "its timers wake nobody unless an executor runs by it"]
pub struct Resting<'r, D, N> {
    waits: D,
    rester: Rester<'r, Stepped>,
    tells: N,
}

impl<'r, D, N> Resting<'r, D, N> {
    /// `waits`, with the hart's word in the place of `rester`.
    pub const fn of(waits: D, rester: Rester<'r, Stepped>, tells: N) -> Self {
        Self {
            waits,
            rester,
            tells,
        }
    }
}

impl<'w, B: Binding, const SWI: u8, D: WaitsBy<B, SWI>, N: QueueNotify> WaitsBy<B, SWI>
    for Resting<'w, D, N>
{
    type Served<'r>
        = Served<'r, 'w, D::Served<'r>, N>
    where
        Self: 'r;
    type Rest = (D::Rest, Rester<'w, Stepped>);

    fn serve<'r>(&'r mut self, hart: &'r OnHart<SWI>) -> Self::Served<'r> {
        Served {
            served: self.waits.serve(hart),
            rester: &mut self.rester,
            tells: &self.tells,
        }
    }

    fn rest(self) -> Self::Rest {
        (self.waits.rest(), self.rester)
    }
}

/// [`Resting`] while its executor runs.
pub struct Served<'r, 'w, S, N> {
    served: S,
    rester: &'r mut Rester<'w, Stepped>,
    tells: &'r N,
}

impl<B: Binding, S: Serve<B>, N: QueueNotify> Serve<B> for Served<'_, '_, S, N> {
    fn dispatch(&mut self) {
        self.served.dispatch();
    }

    fn settle(&mut self) -> Next {
        self.served.settle()
    }

    fn until(&self) -> Option<Count> {
        self.served.until()
    }

    fn idle(&mut self, works: impl Fn() -> bool, wait: impl FnOnce()) {
        let until = self.served.until();
        rests(self.rester, until, self.tells, works, wait);
    }
}
