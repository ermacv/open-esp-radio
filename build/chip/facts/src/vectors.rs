//! The CPU lines and vector tables of a chip's harts, from its interrupt
//! contract: the geometry the generated entries, tables and stacks follow
//! (their text is `oer-build-chip-render`'s) and the image checks read.

use alloc::{format, string::String};

use crate::{Facts, Result};

/// The CPU lines and vector tables of a chip's harts, as the staged runtime
/// generates its entries and tables from them.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Vectors {
    /// Lines `0..lines`; every line but 0 has an entry.
    pub lines: u32,
    /// The first line a peripheral source may be routed to.
    pub first_source_line: u32,
    /// The levels a line can hold: `1..=levels`.
    pub levels: u32,
    /// Implemented CLIC control bits and the selected MNLBITS.
    pub control_bits: u8,
    pub level_bits: u8,
    pub tie_break: crate::TieBreak,
    /// The harts, `0..harts`: each has its table, one after another.
    pub harts: u32,
    pub boot_hart: u32,
    /// The words of one hart's table.
    pub slots: u32,
    /// The tables' base alignment (`[interrupts] vector-table-alignment-bytes`):
    /// every hart's table lies on it.
    pub table_alignment: u32,
    /// The alignment of the exception entry `mtvec` names in CLIC mode
    /// (`[interrupts] mtvec-alignment-bytes`).
    pub mtvec_alignment: u32,
    /// The stack pointer's alignment at a call (`[staged]
    /// stack-alignment-bytes`): every stack's size is a multiple of it.
    pub stack_alignment: u32,
    /// The hart's pointer ([`crate::Widths::pointer_bytes`]): a table's
    /// word.
    pub pointer_bytes: u32,
    /// The region a hart's task stack lies in where the image names none for
    /// it (`[memory] stacks`).
    pub stacks: crate::RuntimeRegion,
    /// The region of each hart's task stack that the image names.
    pub stack_regions: alloc::collections::BTreeMap<u32, crate::RuntimeRegion>,
    /// The harts the image runs, one bit a hart: what is generated for a
    /// hart (its line entries, its table's words, its secondary entry) is
    /// generated for these alone. [`Vectors::of`] takes every hart of the
    /// chip; an image's build narrows it with [`Vectors::used_by`].
    pub used: u32,
}

impl Vectors {
    /// The vectors of `facts`' interrupt contract. The harts are numbered
    /// from 0 without a gap, since the tables follow one another by hart.
    pub fn of(facts: &Facts) -> Result<Self> {
        let interrupts = facts
            .interrupts
            .as_ref()
            .ok_or_else(|| format!("{}: the vectors need `[interrupts]`", facts.id))?;
        interrupts.validate()?;
        let harts = u32::try_from(interrupts.harts.len()).map_err(|_| "too many HP harts")?;
        if !interrupts.harts.iter().copied().eq(0..harts) {
            return Err(format!("{}: the harts must be 0 to n - 1", facts.id).into());
        }
        if harts > u32::BITS {
            return Err(format!(
                "{}: the stage-two header's used-hart mask is one word, for at most {} harts",
                facts.id,
                u32::BITS
            )
            .into());
        }
        let stacks = facts
            .memory
            .as_ref()
            .ok_or_else(|| format!("{}: the task stacks need `[memory] stacks`", facts.id))?
            .stacks;
        // Hart h's table lies `h` tables after the first: on the alignment
        // only where a table's bytes are a multiple of it.
        let table_alignment = interrupts.vector_table_alignment_bytes;
        if !interrupts
            .vector_table_hart_slots
            .checked_mul(4)
            .is_some_and(|bytes| bytes.is_multiple_of(table_alignment))
        {
            return Err(format!(
                "{}: a hart's vector table is not a multiple of its alignment",
                facts.id
            )
            .into());
        }
        Ok(Self {
            lines: interrupts.lines,
            first_source_line: interrupts.first_source_line,
            levels: interrupts.levels()?,
            control_bits: interrupts.control_bits,
            level_bits: interrupts.level_bits,
            tie_break: interrupts.tie_break,
            harts,
            boot_hart: interrupts.boot_hart,
            slots: interrupts.vector_table_hart_slots,
            table_alignment,
            mtvec_alignment: interrupts.mtvec_alignment_bytes,
            stack_alignment: facts
                .staged
                .as_ref()
                .ok_or_else(|| format!("{}: the stacks need `[staged]`", facts.id))?
                .stack_alignment_bytes,
            pointer_bytes: facts.widths.pointer_bytes,
            stacks,
            stack_regions: alloc::collections::BTreeMap::new(),
            used: 1_u32
                .checked_shl(harts)
                .map_or(u32::MAX, |bit| bit.wrapping_sub(1)),
        })
    }

    /// The region the linker script places hart `hart`'s task stack in.
    pub fn stack_region(&self, hart: u32) -> crate::RuntimeRegion {
        self.stack_regions
            .get(&hart)
            .copied()
            .unwrap_or(self.stacks)
    }

    /// The symbol of the entry of `line` on `hart`.
    pub fn entry(hart: u32, line: u32) -> String {
        format!("_runtime_isr_h{hart}_l{line}")
    }

    /// The entry of every line, on every hart, that the image's interrupt table has no row
    /// for.
    pub const UNSERVED: &'static str = "_runtime_isr_unserved";

    /// The level of such a line, the lowest: the HAL's controller writes it, and the stack
    /// analysis counts the entry as a member of it.
    pub const UNSERVED_LEVEL: u32 = 1;

    /// The handler the entry of `line` on `hart` calls: the interrupt table's
    /// handler of the entry bound to that line.
    pub fn handler(hart: u32, line: u32) -> String {
        format!("__oer_interrupt_h{hart}_l{line}")
    }

    /// These vectors for an image that runs the harts of `used` (one bit a
    /// hart, as the stage-two header's used-hart word).
    ///
    /// # Errors
    ///
    /// `used` names a hart outside the chip or leaves out the boot hart.
    pub fn used_by(mut self, used: u32) -> Result<Self> {
        let chip = 1_u32
            .checked_shl(self.harts)
            .map_or(u32::MAX, |bit| bit.wrapping_sub(1));
        if used & !chip != 0 {
            return Err(format!(
                "the used harts {used:#x} name a hart outside the chip's {}",
                self.harts
            )
            .into());
        }
        if used & 1_u32.checked_shl(self.boot_hart).unwrap_or(0) == 0 {
            return Err(format!(
                "the used harts {used:#x} leave out boot hart {}",
                self.boot_hart
            )
            .into());
        }
        self.used = used;
        Ok(self)
    }

    /// Whether the image runs `hart`.
    pub fn runs(&self, hart: u32) -> bool {
        1_u32
            .checked_shl(hart)
            .is_some_and(|bit| self.used & bit != 0)
    }

    /// The harts the image runs, in order.
    pub fn used_harts(&self) -> impl Iterator<Item = u32> + '_ {
        (0..self.harts).filter(move |&hart| self.runs(hart))
    }

    /// The harts whose table `_runtime_mtvt` holds: every hart up to the
    /// highest the image runs, since each hart's table lies at its index.
    pub fn tabled(&self) -> u32 {
        self.used_harts()
            .last()
            .map_or(0, |hart| hart.saturating_add(1))
    }

    /// The lines that have an entry, as `(hart, line)`, hart by hart: every
    /// line but 0 of every hart the image runs.
    pub fn entries(&self) -> impl Iterator<Item = (u32, u32)> + '_ {
        self.used_harts()
            .flat_map(move |hart| (1..self.lines).map(move |line| (hart, line)))
    }

    /// Every hart but the boot hart, in order.
    pub fn secondaries(&self) -> impl Iterator<Item = u32> + '_ {
        self.used_harts()
            .filter(move |hart| *hart != self.boot_hart)
    }

    /// The entry symbol a secondary hart's ROM boot word names.
    pub fn secondary_entry(hart: u32) -> String {
        format!("_runtime_start_h{hart}")
    }

    /// The fault entry a secondary hart's entry installs in `mtvec` before
    /// it installs its own.
    pub fn secondary_fault(hart: u32) -> String {
        format!("_runtime_secondary_fault_h{hart}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::tracked;

    #[test]
    fn vectors_need_harts_numbered_from_zero() {
        let mut facts = tracked("esp32s31");
        facts.interrupts.as_mut().expect("interrupts").harts = alloc::vec![1];
        assert!(Vectors::of(&facts).is_err());
    }

    #[test]
    fn a_vector_table_alignment_that_no_hart_s_table_keeps_is_refused() {
        let mut facts = tracked("esp32s31");
        let interrupts = facts.interrupts.as_mut().unwrap();
        assert_eq!(interrupts.vector_table_alignment_bytes, 64);
        interrupts.vector_table_alignment_bytes = 512;
        assert!(
            Vectors::of(&facts)
                .unwrap_err()
                .to_string()
                .contains("not a multiple of its alignment")
        );
    }
}
