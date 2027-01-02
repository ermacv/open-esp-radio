//! What hart 1 holds of its own: every line of its interrupt controller, every route of
//! its bank, and the machine words its start wrote. Read before a run opens a line and
//! after it closed them.

use oer_ip_riscv_clic_block::registers::{Lines, LinesWords, ip};
use oer_portable_machine_mmio::{At, Block};
use oer_portable_machine_riscv::{read_mintstatus, read_mscratch, read_mtvec, read_mtvt};
use oer_portable_values_bounded::Index;
use oer_soc_espressif_esp32s31_pac::{
    instances,
    interrupt_core::{InterruptCore1, InterruptCore1Claim, route},
};

/// The bytes of a line that are compared: its enable, its attributes and its level.
const LINES: usize = ip::COUNT;
const WORDS: usize = LINES + route::COUNT + 4;

/// The probe's second claim of hart 1's controller and bank, which only reads.
pub struct Own {
    lines: Lines<1, At<instances::Clic>>,
    routes: InterruptCore1,
}

impl Own {
    /// Made on hart 1: the controller's addresses reach the hart that reads them.
    pub fn claim() -> Self {
        #[expect(
            unsafe_code,
            clippy::disallowed_methods,
            reason = "the probe's second claim of hart 1's controller, which it only reads"
        )]
        // SAFETY: the words are the root's, whose owner is the router in hart 1's root; the
        // letter of `assume_owned`'s contract is not kept. This claim never leaves the
        // module, stores nothing, and is read on hart 1 alone, whose root does not run
        // meanwhile; a read of these words has no effect. The blocks are volatile accesses
        // at fixed addresses with no reference to memory.
        let (clic, bank) = unsafe {
            oer_portable_machine_mmio::assume_owned::<(
                Block<At<instances::Clic>, LinesWords>,
                InterruptCore1Claim,
            )>()
        };
        Self {
            lines: Lines::new(clic),
            routes: InterruptCore1::new(bank),
        }
    }

    fn read(&self) -> impl Iterator<Item = u32> {
        let lines = (0..LINES).filter_map(|line| {
            let line = Index::new(line).ok()?;
            let attributes = self.lines.read_attr(line);
            Some(
                u32::from(self.lines.read_ie(line).ie())
                    | attributes.shv().register_bits() << 8
                    | attributes.trig().register_bits() << 8
                    | attributes.mode().get() << 14
                    | u32::from(self.lines.read_ctl(line).ctl()) << 16,
            )
        });
        let routes = (0..route::COUNT).filter_map(|source| {
            Some(self.routes.read_route(Index::new(source).ok()?).map().get())
        });
        let machine = [
            read_mtvec(),
            read_mtvt(),
            read_mscratch(),
            read_mintstatus(),
        ]
        .into_iter()
        .map(|word| u32::try_from(word).unwrap_or(u32::MAX));
        lines.chain(routes).chain(machine)
    }
}

/// They, as they were at one time.
pub struct Words([u32; WORDS]);

/// A word that is not as it was.
#[derive(Clone, Copy)]
pub struct Differs {
    /// Its place among the words read.
    pub at: u32,
    pub was: u32,
    pub is: u32,
}

impl Words {
    pub const fn unread() -> Self {
        Self([0; WORDS])
    }

    pub fn read(&mut self, own: &Own) {
        for (word, read) in self.0.iter_mut().zip(own.read()) {
            *word = read;
        }
    }

    /// How many are not zero.
    pub fn set(&self) -> u32 {
        self.0
            .iter()
            .fold(0, |set, word| set.saturating_add(u32::from(*word != 0)))
    }

    /// How many words of `own` are not as they were, and the first of them.
    pub fn compare(&self, own: &Own) -> (u32, Option<Differs>) {
        let mut differing = 0_u32;
        let mut first = None;
        for ((was, is), at) in self.0.iter().copied().zip(own.read()).zip(0..) {
            if was != is {
                differing = differing.saturating_add(1);
                first = first.or(Some(Differs { at, was, is }));
            }
        }
        (differing, first)
    }
}
