//! The names of the runtime's stacks: every symbol the linker defines for
//! a hart's stack and every variable that carries a stack's size. The
//! generator, the runtime's entry, the chip profile and the image checks
//! take each name from here; the bootstrap's stack is a span of the
//! family's `[[sections]]` ([`crate::sections`]).

use core::fmt::Display;

use alloc::{format, string::String};

use serde::Deserialize;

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
        Symbol::IsrSizedFromBound => (Stack::Isr, "sized_from_bound"),
    };
    format!("__runtime_{}stack_hart{hart}_{end}", stack.word())
}

/// The parts of a size variable's name around its stack's word and its
/// hart.
const HART: &str = "STACK_HART";
const BYTES: &str = "_BYTES";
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

/// Whether `key` is the environment variable of some hart's stack size
/// ([`size_environment`]).
pub fn is_size_environment(key: &str) -> bool {
    let Some(variable) = key.strip_prefix(ENVIRONMENT) else {
        return false;
    };
    Stack::ALL.into_iter().any(|stack| {
        variable
            .strip_prefix(stack.variable_word())
            .and_then(|rest| rest.strip_prefix(HART))
            .and_then(|rest| rest.strip_suffix(BYTES))
            .is_some_and(|hart| !hart.is_empty() && hart.bytes().all(|c| c.is_ascii_digit()))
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
        assert!(is_size_environment("OPEN_RADIO_STACK_HART1_BYTES"));
        assert!(is_size_environment("OPEN_RADIO_ISR_STACK_HART12_BYTES"));
        assert!(!is_size_environment("OPEN_RADIO_TASK_STACK_GUARD"));
        assert!(!is_size_environment("OPEN_RADIO_ISR_STACK_HART_BYTES"));
        assert!(!is_size_environment("OPEN_RADIO_STACK_HARTX_BYTES"));
        assert!(!is_size_environment("OPEN_RADIO_LAYOUT_SEED"));
    }
}
