//! Actual linked allocations, read from the ELF.

use oer_chips_family_facts::stacks::{self, Stack, Symbol};
use super::{InterruptStacks, Result};
use oer_chips_family_facts::{InterruptContract, Memory};
use oer_portable_address_space::Offset;
use oer_tools_analysis_elf::{Executable, StorageBounds};
use std::collections::BTreeMap;

#[derive(Clone, Debug)]
pub struct LinkedStack {
    pub bottom: u64,
    pub bytes: Offset,
    pub guard_bytes: Offset,
    pub from_bound: bool,
}

pub(crate) fn read(
    elf: &Executable<'_>,
    contract: &InterruptContract,
    memory: &Memory,
) -> Result<BTreeMap<u32, LinkedStack>> {
    contract.harts.iter().map(|&hart| {
        let bottom = stacks::symbol(hart, Symbol::Bottom(Stack::Interrupt));
        let top = stacks::symbol(hart, Symbol::Top(Stack::Interrupt));
        let bounds = StorageBounds::range(elf, &bottom, &top)?
            .ok_or_else(|| format!("the runtime lacks `{bottom}`..`{top}`"))?;
        let guard = elf.address(&stacks::symbol(hart, Symbol::GuardBytes(Stack::Interrupt)))
            .ok_or_else(|| format!("hart {hart}'s IRQ stack lacks its guard size"))?;
        let requested = contract.irq_stack_guard_bytes.get(&hart)
            .ok_or_else(|| format!("hart {hart}'s IRQ stack lacks its guard contract"))?;
        if (guard != 0 && (guard != u64::from(*requested)
                || bounds.capacity <= guard || bounds.start % guard != 0))
            || bounds.capacity % 16 != 0
            || !memory.sram.contains_range(bounds.start, bounds.end) {
            return Err(format!("hart {hart}'s IRQ stack {:#010x}..{:#010x} ({} bytes) must be in SRAM, aligned to 16 bytes and its {guard}-byte guard", bounds.start, bounds.end, bounds.capacity).into());
        }
        // The linked file's numbers, one step inside: the stack's and its
        // guard's extents.
        let bytes = Offset::of_field("IRQ stack", bounds.capacity)?;
        let guard_bytes = Offset::of_field("IRQ stack guard", guard)?;
        let from_bound = elf.address(&stacks::symbol(hart, Symbol::InterruptSizedFromBound)).unwrap_or(0) == 1;
        Ok((hart, LinkedStack { bottom: bounds.start, bytes, guard_bytes, from_bound }))
    }).collect()
}

impl InterruptStacks {
    /// The bytes the ELF allocates to `hart`'s interrupt stack.
    pub fn allocated_bytes(&self, hart: u32) -> Result<Offset> {
        self.allocations
            .get(&hart)
            .map(|stack| stack.bytes)
            .ok_or_else(|| format!("hart {hart} has no linked interrupt stack").into())
    }

    pub fn usable_bytes(&self, hart: u32) -> Result<Offset> {
        self.allocated_bytes(hart)?
            .checked_sub(self.guard_bytes(hart)?)
            .ok_or_else(|| format!("hart {hart}'s IRQ guard exceeds its allocation").into())
    }

    pub(crate) fn guard_bytes(&self, hart: u32) -> Result<Offset> {
        if let Some(stack) = self.allocations.get(&hart) {
            return Ok(stack.guard_bytes);
        }
        self.contract
            .interrupts
            .irq_stack_guard_bytes
            .get(&hart)
            .map(|&guard| Offset::new(guard))
            .ok_or_else(|| format!("hart {hart}'s IRQ stack lacks its guard contract").into())
    }

    /// Each hart's interrupt stack allocation, as the record holds it.
    pub(super) fn allocations(&self) -> Vec<oer_tools_image_report::interrupts::Allocation> {
        use oer_tools_image_report::interrupts::{Allocation, Depth, Measured};
        self.harts
            .iter()
            .map(|hart| {
                let guard = match self.guard_bytes(hart.core) {
                    Ok(guard) => guard,
                    Err(error) => {
                        return Allocation::Unknown {
                            core: hart.core,
                            error: error.to_string(),
                        };
                    }
                };
                let bytes = hart.bytes.unwrap_or(hart.partial);
                let source = if self
                    .allocations
                    .get(&hart.core)
                    .is_some_and(|stack| stack.from_bound)
                {
                    match crate::stack::conditions(
                        &hart.assumptions(),
                        !hart.level_drops().is_empty(),
                    ) {
                        None => "proven bound".to_owned(),
                        Some(conditions) => format!("conditional bound ({conditions})"),
                    }
                } else {
                    "declared size".to_owned()
                };
                Allocation::Allocated {
                    core: hart.core,
                    bound: match hart.bytes {
                        Some(bytes) => Depth::Bound(u64::from(bytes.get())),
                        None => Depth::Partial(u64::from(hart.partial.get())),
                    },
                    margin: self
                        .contract
                        .irq_stack_with_margin(bytes)
                        .ok()
                        .map(|total| total.saturating_sub(u64::from(bytes.get()))),
                    margin_percent: self.contract.irq_margin_percent,
                    guard: guard.get(),
                    allocated: match self.allocated_bytes(hart.core) {
                        Ok(bytes) => Measured::Bytes(u64::from(bytes.get())),
                        Err(error) => Measured::Unknown(error.to_string()),
                    },
                    source,
                }
            })
            .collect()
    }
}
