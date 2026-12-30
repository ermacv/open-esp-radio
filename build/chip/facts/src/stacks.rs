//! The names of the runtime's stacks: every symbol the linker defines for
//! a hart's stack and every variable that carries a stack's size. The
//! generator, the runtime's entry, the chip profile and the image checks
//! take each name from here; the bootstrap's stack is a span of the
//! family's `[[sections]]` ([`crate::sections`]).

use core::fmt::Display;

use alloc::{format, string::String};

use serde::Deserialize;

use crate::Result;

/// One of a hart's two runtime stacks.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd)]
#[serde(rename_all = "kebab-case")]
pub enum Stack {
    /// The hart's main stack, on which its executor and every task of it
    /// run in turn.
    Main,
    /// The stack its interrupt entries switch to.
    Isr,
}

impl Stack {
    /// Both stacks, the interrupt stack first, as the generated fragment
    /// places them.
    pub const ALL: [Self; 2] = [Self::Isr, Self::Main];

    /// The stack's first part in a symbol: the main stack has none, as
    /// `.stack` has none beside `.isr.stack`.
    const fn word(self) -> &'static str {
        match self {
            Self::Main => "",
            Self::Isr => "isr_",
        }
    }

    /// The stack's first part in a variable.
    const fn variable_word(self) -> &'static str {
        match self {
            Self::Main => "",
            Self::Isr => "ISR_",
        }
    }
}

/// Defined in the runtime's first link alone, which the analysis reads and no chip runs: it places no guard yet.
pub const ANALYSIS_LINK: &str = "__runtime_link_for_analysis";

/// A symbol the linker defines for a hart's runtime stack.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Symbol {
    /// The stack's lowest address.
    Bottom(Stack),
    /// The address above its highest byte: the stack pointer's start.
    Top(Stack),
    /// The size of the guard below the stack, an absolute symbol the image
    /// linker defines (zero when the image declines the guard).
    GuardBytes(Stack),
    /// The start of the main stack's guard, below its bottom.
    GuardStart,
    /// The end of the interrupt stack's guard, which starts at its bottom.
    IsrGuardEnd,
    /// The runtime's code watches the guard below the stack: an absolute symbol of the runtime's, defined for no other
    /// stack.
    GuardWatched(Stack),
    /// Whether the interrupt stack was sized from its proven bound (1) or
    /// declared by the image (0), an absolute symbol the image linker
    /// defines.
    IsrSizedFromBound,
}

/// The name of `symbol` of hart `hart`'s stacks. `hart` is the hart's
/// number, or an assembler macro's argument that expands to it.
pub fn symbol(hart: impl Display, symbol: Symbol) -> String {
    let (stack, end) = match symbol {
        Symbol::Bottom(stack) => (stack, "bottom"),
        Symbol::Top(stack) => (stack, "top"),
        Symbol::GuardBytes(stack) => (stack, "guard_bytes"),
        Symbol::GuardStart => (Stack::Main, "guard_start"),
        Symbol::IsrGuardEnd => (Stack::Isr, "guard_end"),
        Symbol::GuardWatched(stack) => (stack, "guard_watched"),
        Symbol::IsrSizedFromBound => (Stack::Isr, "sized_from_bound"),
    };
    format!("__runtime_{}stack_hart{hart}_{end}", stack.word())
}

/// The parts of a size variable's name around its stack's word and its
/// hart.
const HART: &str = "STACK_HART";
const BYTES: &str = "_BYTES";
const REGION: &str = "_REGION";
/// The prefix of a size's environment variable.
const ENVIRONMENT: &str = "OPEN_RADIO_";

/// The linker variable that holds the size of hart `hart`'s `stack`.
pub fn size_variable(hart: impl Display, stack: Stack) -> String {
    format!("{}{HART}{hart}{BYTES}", stack.variable_word())
}

/// The environment variable by which an image gives the size of hart
/// `hart`'s `stack` to the link.
pub fn size_environment(hart: impl Display, stack: Stack) -> String {
    format!("{ENVIRONMENT}{}", size_variable(hart, stack))
}

/// The environment variable by which an image names the region of hart
/// `hart`'s task stack to the link, by [`crate::RuntimeRegion::name`]; unset,
/// it lies where the chip says (`[memory] stacks`).
pub fn region_environment(hart: impl Display) -> String {
    format!("{ENVIRONMENT}{HART}{hart}{REGION}")
}

/// The environment variable by which an image names the region of its
/// `section` to the link, by [`crate::RuntimeRegion::name`]; unset, it lies
/// where the chip says (`[memory] sections`).
pub fn section_environment(section: crate::StandardSection) -> String {
    format!(
        "{ENVIRONMENT}SECTION_{}{REGION}",
        section.name().to_uppercase()
    )
}

/// Whether `key` is an environment variable of an image's layout: of some hart's
/// stack its size ([`size_environment`]) or its region ([`region_environment`]), or the
/// region of a section ([`section_environment`]).
pub fn is_layout_environment(key: &str) -> bool {
    let Some(variable) = key.strip_prefix(ENVIRONMENT) else {
        return false;
    };
    if crate::StandardSection::ALL
        .into_iter()
        .any(|section| section_environment(section) == key)
    {
        return true;
    }
    let hart = |hart: &str| !hart.is_empty() && hart.bytes().all(|c| c.is_ascii_digit());
    if variable
        .strip_prefix(HART)
        .and_then(|rest| rest.strip_suffix(REGION))
        .is_some_and(hart)
    {
        return true;
    }
    Stack::ALL.into_iter().any(|stack| {
        variable
            .strip_prefix(stack.variable_word())
            .and_then(|rest| rest.strip_prefix(HART))
            .and_then(|rest| rest.strip_suffix(BYTES))
            .is_some_and(hart)
    })
}

/// What the first, analysis-only link places for every used interrupt stack
/// (`analysis_isr_stack_bytes` of the chip's stack policy): a placeholder to
/// link and analyse with, no limit and no fact of the chip.
pub fn analysis_isr_stack_bytes(policy: &str) -> Result<u32> {
    let table: toml::Table =
        toml::from_str(policy).map_err(|error| format!("the chip's stack policy: {error}"))?;
    table
        .get("analysis_isr_stack_bytes")
        .and_then(toml::Value::as_integer)
        .and_then(|bytes| u32::try_from(bytes).ok())
        .filter(|bytes| *bytes >= 16 && bytes % 16 == 0)
        .ok_or_else(|| {
            "the chip's stack policy needs `analysis_isr_stack_bytes`, a u32 of at least 16 \
             bytes aligned to 16"
                .into()
        })
}

/// What the first, analysis-only link places for every used task stack
/// (`analysis_stack_bytes` of the chip's stack policy): a placeholder
/// to link and analyse with, no limit and no fact of the chip.
pub fn analysis_stack_bytes(policy: &str) -> Result<u32> {
    let table: toml::Table =
        toml::from_str(policy).map_err(|error| format!("the chip's stack policy: {error}"))?;
    table
        .get("analysis_stack_bytes")
        .and_then(toml::Value::as_integer)
        .and_then(|bytes| u32::try_from(bytes).ok())
        .filter(|bytes| *bytes >= 16 && bytes % 16 == 0)
        .ok_or_else(|| {
            "the chip's stack policy needs `analysis_stack_bytes`, a u32 of at least 16 \
             bytes aligned to 16"
                .into()
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_symbol_names_its_hart_and_its_stack() {
        assert_eq!(
            symbol(1, Symbol::Top(Stack::Main)),
            "__runtime_stack_hart1_top"
        );
        assert_eq!(
            symbol(0, Symbol::IsrGuardEnd),
            "__runtime_isr_stack_hart0_guard_end"
        );
        assert_eq!(
            symbol("\\hart\\()", Symbol::Top(Stack::Main)),
            "__runtime_stack_hart\\hart\\()_top"
        );
        assert_eq!(size_variable(0, Stack::Isr), "ISR_STACK_HART0_BYTES");
        assert_eq!(
            size_environment(1, Stack::Main),
            "OPEN_RADIO_STACK_HART1_BYTES"
        );
    }

    #[test]
    fn only_a_stack_s_size_is_a_size_environment() {
        assert!(is_layout_environment("OPEN_RADIO_STACK_HART1_BYTES"));
        assert!(is_layout_environment("OPEN_RADIO_ISR_STACK_HART12_BYTES"));
        assert!(is_layout_environment(&region_environment(1)));
        assert!(!is_layout_environment("OPEN_RADIO_STACK_HART_REGION"));
        assert!(is_layout_environment("OPEN_RADIO_SECTION_BSS_REGION"));
        assert!(!is_layout_environment("OPEN_RADIO_SECTION_REGION"));
        assert!(!is_layout_environment("OPEN_RADIO_STACK_GUARDS"));
        assert!(!is_layout_environment("OPEN_RADIO_ISR_STACK_HART_BYTES"));
        assert!(!is_layout_environment("OPEN_RADIO_STACK_HARTX_BYTES"));
        assert!(!is_layout_environment("OPEN_RADIO_LAYOUT_SEED"));
    }

    #[test]
    fn the_analysis_placeholder_is_the_policy_s_and_refuses_a_misaligned_one() {
        for id in tracked_ids() {
            let policy = crate::tracked::text(&format!("soc/espressif/{id}/facts/stack.toml"))
                .expect("policy");
            assert_eq!(analysis_isr_stack_bytes(policy).unwrap(), 0x8000);
        }
        for refused in [
            "",
            "analysis_isr_stack_bytes = 8",
            "analysis_isr_stack_bytes = 0x8008",
        ] {
            let error = analysis_isr_stack_bytes(refused).unwrap_err().to_string();
            assert!(error.contains("analysis_isr_stack_bytes"), "{error}");
        }
    }

    #[test]
    fn the_task_placeholder_is_the_policy_s_and_refuses_a_misaligned_one() {
        for id in tracked_ids() {
            let policy = crate::tracked::text(&format!("soc/espressif/{id}/facts/stack.toml"))
                .expect("policy");
            assert_eq!(analysis_stack_bytes(policy).unwrap(), 0x4000);
        }
        for refused in [
            "",
            "analysis_stack_bytes = 8",
            "analysis_stack_bytes = 0x4008",
        ] {
            let error = analysis_stack_bytes(refused).unwrap_err().to_string();
            assert!(error.contains("analysis_stack_bytes"), "{error}");
        }
    }

    fn tracked_ids() -> Vec<&'static str> {
        crate::tracked::ids()
    }
}
