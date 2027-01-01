#![no_std]
#![forbid(unsafe_code)]

//! The interrupt matrix, `INTERRUPT_CORE`: a bank a hart, a word a source that says to which of the hart's lines the
//! source goes, and the sources that stand, a bit each.
//!
//! It is the chip's own block: its words are the list of the chip's sources. Which line a source goes to is the
//! image's to say; what a line does is the CLIC's (`ip/riscv/clic`).
//!
//! A route keeps its source's `PASS_LEVEL` field and the reserved bits of its word.

#[cfg(test)]
extern crate std;

use oer_portable_machine_mmio::{At, Fence, Placement};
use oer_portable_machine_riscv::HartId;
use oer_portable_values_bounded::{Index, bits::U32};
/// The words that hold a bit a source.
pub use oer_soc_espressif_esp32s31_pac::INTERRUPT_SOURCE_WORDS as SOURCE_WORDS;
use oer_soc_espressif_esp32s31_pac::{
    Hart, instances,
    interrupt_core::{
        InterruptCore0, InterruptCore0Status, InterruptCore1, InterruptCore1Status, route,
    },
};

#[cfg(test)]
mod tests;

/// A source of the matrix: its route word's index.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Source(Index<{ route::COUNT }>);

/// Every source, source `n` at `n`.
pub const SOURCES: [Source; route::COUNT] = {
    let mut sources = [Source(Index::constant::<0>()); route::COUNT];
    let mut rest: &mut [Source] = &mut sources;
    let mut number = 0;
    while let [source, tail @ ..] = rest {
        *source = match Index::new(number) {
            Ok(index) => Source(index),
            Err(_) => panic!("the source lies inside the matrix"),
        };
        rest = tail;
        number += 1;
    }
    sources
};

/// A line of a hart, as a route names it: its number.
pub type Line = U32<6>;

/// A hart's bank of routes: [`Hart0Routes`] for hart 0, [`Hart1Routes`] for hart 1. Sealed: only those are.
pub trait RouteBank: sealed::Sealed {
    /// The hart whose routes the bank holds.
    const HART: HartId;

    /// Route `source` to `line`.
    fn route(&mut self, source: Source, line: Line);

    /// Route `source` nowhere.
    fn silence(&mut self, source: Source);

    /// Route every source nowhere, the last of it done before any access behind the call.
    fn silence_all(&mut self);
}

mod sealed {
    pub trait Sealed {}
    impl<M: oer_portable_machine_mmio::Placement> Sealed for super::Hart0Routes<M> {}
    impl<M: oer_portable_machine_mmio::Placement> Sealed for super::Hart1Routes<M> {}
}

macro_rules! route_bank {
    ($routes:ident, $bank:ident, $hart:literal, $what:literal) => {
        #[doc = $what]
        pub struct $routes<M: Placement = At<instances::$bank>>($bank<M>);

        impl<M: Placement> $routes<M> {
            /// The bank over its part.
            pub const fn new(bank: $bank<M>) -> Self {
                Self(bank)
            }

            fn set(&mut self, source: Source, map: U32<6>) {
                self.0.modify_route(source.0, |route| {
                    route.set_map(map);
                });
            }
        }

        impl<M: Placement> RouteBank for $routes<M> {
            const HART: HartId = HartId::new($hart);

            fn route(&mut self, source: Source, line: Line) {
                self.set(source, line);
            }

            fn silence(&mut self, source: Source) {
                self.set(source, route::Map::Disconnected.into());
            }

            fn silence_all(&mut self) {
                for &source in &SOURCES {
                    self.silence(source);
                }
                self.0.order(Fence::All);
            }
        }
    };
}

route_bank!(
    Hart0Routes,
    InterruptCore0,
    0,
    "Hart 0's bank, `INTERRUPT_CORE0`."
);
route_bank!(
    Hart1Routes,
    InterruptCore1,
    1,
    "Hart 1's bank, `INTERRUPT_CORE1`."
);

/// The sources that stand at each hart's bank. It reads alone, from any context.
pub struct Pending<
    P0: Placement = At<instances::InterruptCore0>,
    P1: Placement = At<instances::InterruptCore1>,
> {
    hart0: InterruptCore0Status<P0>,
    hart1: InterruptCore1Status<P1>,
}

macro_rules! words {
    ($bank:expr) => {{
        let bank = $bank;
        [
            bank.read_int_status_reg_0().int_status_0(),
            bank.read_int_status_reg_1().int_status_1(),
            bank.read_int_status_reg_2().int_status_2(),
            bank.read_int_status_reg_3().int_status_3(),
            bank.read_int_status_reg_4().int_status_4(),
            bank.read_int_status_reg_5().int_status_5().get(),
        ]
    }};
}

impl<P0: Placement, P1: Placement> Pending<P0, P1> {
    /// Over each hart's status words.
    pub const fn new(hart0: InterruptCore0Status<P0>, hart1: InterruptCore1Status<P1>) -> Self {
        Self { hart0, hart1 }
    }

    /// The sources that stand at `hart`'s bank, a bit each: source `32 * n + k` is bit `k` of word `n`. Never
    /// waits.
    ///
    /// SOURCE: ESP-IDF 4d80c1b2 `interrupt_core0_reg.h`
    /// (`INTERRUPT_CORE0_INT_STATUS_REG_0..5`: sources 0 to 168, one bit each).
    #[inline(always)]
    pub fn of(&self, hart: Hart) -> [u32; SOURCE_WORDS] {
        match hart {
            Hart::H0 => words!(&self.hart0),
            Hart::H1 => words!(&self.hart1),
        }
    }
}
