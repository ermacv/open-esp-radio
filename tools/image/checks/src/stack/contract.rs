//! What the checks read from the chip profile and its stack policy: the
//! `[memory]` map, the `[interrupts]` contract and the interrupt stacks'
//! margin.

use oer_tools_analysis_riscv_decode::Offset;
use oer_tools_chip_profile::Profile;

use oer_chips_family_facts::generate::{Root, Stage};
use oer_chips_family_facts::{InterruptContract, Memory};

/// The chip's address map and interrupt contract, and the stack policy's
/// margin above an interrupt stack's proven bound.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Contract {
    pub memory: Memory,
    pub interrupts: InterruptContract,
    /// `stack_margin_percent` of the chip's stack policy.
    pub irq_margin_percent: u32,
    /// The image's stage, and the roots and the layout's bounds the facts
    /// declare for it (`generate::roots`, `generate::layout_bounds`), which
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
        irq_margin_percent: u32,
        stage: Stage,
    ) -> oer_chips_family_facts::Result<Option<Self>> {
        let (Some(memory), Some(interrupts)) = (&profile.facts.memory, &profile.facts.interrupts)
        else {
            return Ok(None);
        };
        let roots = oer_chips_family_facts::generate::roots(&profile.facts, stage)?;
        let bounds = match stage {
            Stage::Runtime => oer_chips_family_facts::generate::layout_bounds(&profile.facts)?,
            Stage::Bootstrap => Vec::new(),
        };
        Ok(Some(Self {
            memory: memory.clone(),
            interrupts: interrupts.clone(),
            irq_margin_percent,
            stage,
            roots,
            bounds,
        }))
    }

    /// What an interrupt stack whose bound is `bound` must hold above its
    /// guard: the bound plus the policy's margin.
    pub fn irq_stack_with_margin(&self, bound: Offset) -> oer_chips_family_facts::Result<u64> {
        // The reported bound leaves the analysis here: the chip's sizing
        // counts the margin in its own width.
        oer_chips_family_facts::irq_stack_with_margin(
            u64::from(bound.get()),
            self.irq_margin_percent,
        )
    }
}

/// The interrupt-stack margin of the tracked chip `id`'s stack policy, for
/// tests that build a [`Contract`] from a tracked profile.
#[cfg(any(test, feature = "test-support"))]
pub(crate) fn tracked_margin(id: &str) -> u32 {
    tracked_policy(id).stack_margin_percent().expect("a margin")
}

#[cfg(any(test, feature = "test-support"))]
fn tracked_policy(id: &str) -> oer_tools_chip_profile::policy::StackPolicy {
    let text = oer_chips_family_facts::tracked::text(&format!("chips/{id}/facts/stack.toml"))
        .expect("a tracked stack policy");
    toml::from_str(text).expect("a stack policy")
}

/// The tracked chip `id`'s profile with its stack policy's interrupt guards
/// written in, as `StackPolicy::runtime_profile` writes them for an image
/// that places them.
#[cfg(any(test, feature = "test-support"))]
pub(crate) fn tracked_profile(id: &str) -> oer_tools_chip_profile::Profile {
    let mut profile = oer_tools_chip_profile::Profile::tracked(id).expect("a tracked profile");
    if let Some(interrupts) = profile.facts.interrupts.as_mut() {
        interrupts.irq_stack_guard_bytes = tracked_policy(id).irq_stack_guard_bytes;
    }
    profile
}
