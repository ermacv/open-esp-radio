//! What the checks read from the chip profile and its stack policy: the
//! `[memory]` map, the `[interrupts]` contract and the interrupt stacks'
//! margin.

use std::collections::BTreeMap;

use oer_build_chip_profile::Profile;
use oer_portable_values_address_space::Offset;

use oer_build_chip_facts::roots::{Root, Stage};
use oer_build_chip_facts::{InterruptContract, Memory};

/// The chip's address map and interrupt contract, and the stack policy's
/// margin above an interrupt stack's proven bound.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Contract {
    pub memory: Memory,
    pub interrupts: InterruptContract,
    /// Each hart's, the image's or the chip's stack policy's.
    pub isr_margins: BTreeMap<u32, u32>,
    /// The image's stage, and the roots and the layout's bounds the facts
    /// declare for it (`oer_build_chip_facts::roots::roots`, `layout_bounds`), which
    /// the image is checked to hold.
    pub stage: Stage,
    pub roots: Vec<Root>,
    pub bounds: Vec<String>,
}

impl Contract {
    /// The contract `profile` names for an image of `stage`, with its stack
    /// policy's interrupt-stack margin; `None` when it names no `[memory]`
    /// map or no `[interrupts]` contract.
    ///
    /// # Errors
    ///
    /// The facts declare no roots for `stage`.
    pub fn of(
        profile: &Profile,
        isr_margins: BTreeMap<u32, u32>,
        stage: Stage,
    ) -> oer_build_chip_facts::Result<Option<Self>> {
        let (Some(memory), Some(interrupts)) = (&profile.facts.memory, &profile.facts.interrupts)
        else {
            return Ok(None);
        };
        let roots = oer_build_chip_facts::roots::roots(&profile.facts, stage)?;
        let bounds = match stage {
            Stage::Runtime => oer_build_chip_facts::roots::layout_bounds(&profile.facts)?,
            Stage::Bootstrap => Vec::new(),
        };
        Ok(Some(Self {
            memory: memory.clone(),
            interrupts: interrupts.clone(),
            isr_margins,
            stage,
            roots,
            bounds,
        }))
    }

    /// The margin of hart `hart`'s interrupt stack, in percent.
    ///
    /// # Errors
    ///
    /// The contract was read for no such hart.
    pub fn isr_margin(&self, hart: u32) -> oer_build_chip_facts::Result<u32> {
        self.isr_margins
            .get(&hart)
            .copied()
            .ok_or_else(|| format!("hart {hart}'s interrupt stack has no margin").into())
    }

    /// What hart `hart`'s interrupt stack whose bound is `bound` must hold
    /// above its guard: the bound plus its margin.
    pub fn isr_stack_with_margin(
        &self,
        hart: u32,
        bound: Offset,
    ) -> oer_build_chip_facts::Result<u64> {
        // The reported bound leaves the analysis here: the chip's sizing
        // counts the margin in its own width.
        oer_build_chip_facts::isr_stack_with_margin(u64::from(bound.get()), self.isr_margin(hart)?)
    }
}

/// The interrupt-stack margin of the tracked chip `id`'s stack policy, for
/// tests that build a [`Contract`] from a tracked profile.
#[cfg(any(test, feature = "test-support"))]
pub(crate) fn tracked_margins(id: &str) -> BTreeMap<u32, u32> {
    tracked_policy(id).isr_margins().expect("margins")
}

#[cfg(any(test, feature = "test-support"))]
fn tracked_policy(id: &str) -> oer_build_chip_profile::policy::StackPolicy {
    let text = oer_build_chip_facts::tracked::text(&format!("soc/espressif/{id}/facts/stack.toml"))
        .expect("a tracked stack policy");
    toml::from_str(text).expect("a stack policy")
}

/// The tracked chip `id`'s profile with its stack policy's interrupt guards
/// written in, as `StackPolicy::runtime_profile` writes them for an image
/// that places them.
#[cfg(any(test, feature = "test-support"))]
pub(crate) fn tracked_profile(id: &str) -> oer_build_chip_profile::Profile {
    let mut profile = oer_build_chip_profile::Profile::tracked(id).expect("a tracked profile");
    if let Some(interrupts) = profile.facts.interrupts.as_mut() {
        interrupts.isr_stack_guard_bytes = tracked_policy(id).isr_stack_guard_bytes;
    }
    profile
}
