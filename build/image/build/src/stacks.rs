//! An image's choices for its runtime stacks, in
//! `[package.metadata.open-radio]`. Both kinds, a hart's task stack and its
//! interrupt stack, follow one rule of size: a proven bound sizes the stack
//! with the margin; a stack whose bound is not proven has the size the
//! image declares.
//!
//! - `stack-margin-percent`: the margin above a proven bound, for both
//!   kinds, a whole number of per cent, zero included; absent, the stack
//!   policy's.
//! - `stack` and `isr-stack`: the size of each stack whose bound is not
//!   proven, by hart as `harts` names them (`boot`, or the hart's number):
//!   the bytes the stack holds above its guard. A declaration for a hart
//!   whose bound is proven fails the link, naming the proof: a size has one
//!   source.
//! - `stack-guard` and `isr-stack-guard`: `"placed"` (the default) or
//!   `"declined"`. Declined, no guard bytes are placed, nothing is rounded
//!   to a guard and the runtime compiles no arming code; an overflow then
//!   runs into what lies below the stack.

use oer_build_chip_profile::{
    Profile,
    policy::{StackGuard, StackPaint},
};
use oer_build_image_checks::linker::isr_stacks::DeclaredIsrStack;
use oer_build_image_checks::linker::stack::DeclaredMainStack;
use serde_json::Value;

use crate::Result;

const MARGIN: &str = "stack-margin-percent";
const IRQ: &str = oer_build_image_checks::linker::isr_stacks::DECLARATION;
const TASK: &str = oer_build_image_checks::linker::stack::DECLARATION;
const IRQ_GUARD: &str = "isr-stack-guard";
const TASK_GUARD: &str = "stack-guard";
/// The HIL's agent on the chip, which answers how deep the stacks went.
const AGENT: &str = "oer-hil-agent";

/// What an image chose for its stacks.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct StackChoices {
    /// The margin above a proven bound; `None` takes the stack policy's.
    pub margin_percent: Option<u32>,
    /// The sizes of interrupt stacks whose bound is not proven.
    pub isr_declared: Vec<DeclaredIsrStack>,
    /// The sizes of task stacks whose bound is not proven.
    pub task_declared: Vec<DeclaredMainStack>,
    /// Whether the image places the interrupt stacks' guards.
    pub isr_guard: StackGuard,
    /// Whether the image places the task stacks' guards.
    pub task_guard: StackGuard,
    /// Whether its start paints its stacks. It is no key of the image's: one that links the HIL's
    /// agent is asked how deep they went, and no other is.
    pub paint: StackPaint,
}

/// The choices `package` makes in the workspace `metadata`.
///
/// # Errors
///
/// The workspace has no `package`, or a key is malformed or names a hart
/// outside the chip.
pub(crate) fn of_metadata(
    metadata: &Value,
    package: &str,
    profile: &Profile,
) -> Result<StackChoices> {
    let margin_percent = match crate::manifest::declared(metadata, package, MARGIN)? {
        None => None,
        Some(value) => Some(
            value
                .as_u64()
                .and_then(|percent| u32::try_from(percent).ok())
                .ok_or_else(|| {
                    format!("{package}: `{MARGIN}` is a whole number of per cent, not {value}")
                })?,
        ),
    };
    Ok(StackChoices {
        margin_percent,
        isr_declared: sizes(metadata, package, IRQ, profile)?
            .into_iter()
            .map(|(hart, bytes)| DeclaredIsrStack { hart, bytes })
            .collect(),
        task_declared: sizes(metadata, package, TASK, profile)?
            .into_iter()
            .map(|(hart, bytes)| DeclaredMainStack { hart, bytes })
            .collect(),
        isr_guard: guard(metadata, package, IRQ_GUARD)?,
        task_guard: guard(metadata, package, TASK_GUARD)?,
        paint: if crate::manifest::depends_on(metadata, package, AGENT)? {
            StackPaint::Painted
        } else {
            StackPaint::Plain
        },
    })
}

/// Whether `package` places the guards `key` names.
fn guard(metadata: &Value, package: &str, key: &str) -> Result<StackGuard> {
    match crate::manifest::declared(metadata, package, key)? {
        None => Ok(StackGuard::Placed),
        Some(Value::String(value)) if value == "placed" => Ok(StackGuard::Placed),
        Some(Value::String(value)) if value == "declined" => Ok(StackGuard::Declined),
        Some(other) => {
            Err(format!("{package}: `{key}` is \"placed\" or \"declined\", not {other}").into())
        }
    }
}

/// The sizes `package` declares under `key`, by hart, sorted.
fn sizes(metadata: &Value, package: &str, key: &str, profile: &Profile) -> Result<Vec<(u32, u32)>> {
    let Some(value) = crate::manifest::declared(metadata, package, key)? else {
        return Ok(Vec::new());
    };
    let interrupts = profile
        .facts
        .interrupts
        .as_ref()
        .ok_or_else(|| format!("`{key}` needs the chip's hart facts"))?;
    let table = value.as_object().ok_or_else(|| {
        format!("{package}: `{key}` is a table of sizes by hart (`boot` or its number)")
    })?;
    let mut declared: Vec<(u32, u32)> = Vec::new();
    for (name, bytes) in table {
        let hart = match name.as_str() {
            "boot" => interrupts.boot_hart,
            number => number.parse::<u32>().map_err(|_| {
                format!("{package}: `{key}` names `{name}`, not `boot` or a hart number")
            })?,
        };
        if !interrupts.harts.contains(&hart) {
            return Err(
                format!("{package}: `{key}` names hart {hart} outside the chip facts").into(),
            );
        }
        if declared.iter().any(|(other, _)| *other == hart) {
            return Err(format!("{package}: `{key}` names hart {hart} twice").into());
        }
        let bytes = bytes
            .as_u64()
            .and_then(|bytes| u32::try_from(bytes).ok())
            .filter(|bytes| *bytes > 0 && bytes % 16 == 0)
            .ok_or_else(|| {
                format!(
                    "{package}: `{key}` sizes `{name}` at {bytes}, not a positive number of \
                     bytes aligned to 16"
                )
            })?;
        declared.push((hart, bytes));
    }
    declared.sort_unstable();
    Ok(declared)
}

/// The choices `package`, in the workspace at `root`, makes.
///
/// # Errors
///
/// As [`of_metadata`], or `cargo metadata` fails.
pub(crate) fn declared(
    parent: oer_os_process::Parent,
    root: &std::path::Path,
    package: &str,
    profile: &Profile,
) -> Result<StackChoices> {
    of_metadata(
        &crate::manifest::workspace_metadata(parent, root)?,
        package,
        profile,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metadata(open_radio: Value) -> Value {
        serde_json::json!({ "packages": [
            { "name": "image", "metadata": { "open-radio": open_radio } },
        ] })
    }

    fn profile() -> Profile {
        Profile::tracked("esp32s31").unwrap()
    }

    #[test]
    fn an_image_that_links_the_hil_s_agent_paints_its_stacks() {
        for (dependency, paint) in [
            ("oer-hil-agent", StackPaint::Painted),
            ("oer", StackPaint::Plain),
        ] {
            let metadata = serde_json::json!({ "packages": [
                { "name": "image", "dependencies": [{ "name": dependency }] },
            ] });
            let choices = of_metadata(&metadata, "image", &profile()).unwrap();
            assert_eq!(choices.paint, paint, "{dependency}");
        }
    }

    #[test]
    fn nothing_declared_takes_the_policy_s_margin_and_declares_no_size() {
        let choices = of_metadata(&metadata(serde_json::json!({})), "image", &profile()).unwrap();
        assert_eq!(choices, StackChoices::default());
    }

    #[test]
    fn a_margin_of_zero_and_sizes_by_the_harts_names_are_read_for_both_kinds() {
        let choices = of_metadata(
            &metadata(serde_json::json!({
                "stack-margin-percent": 0,
                "isr-stack": { "boot": 32768, "1": 4096 },
                "stack": { "1": 8192, "boot": 196608 },
            })),
            "image",
            &profile(),
        )
        .unwrap();
        assert_eq!(choices.margin_percent, Some(0));
        assert_eq!(
            choices.isr_declared,
            [
                DeclaredIsrStack {
                    hart: 0,
                    bytes: 32768
                },
                DeclaredIsrStack {
                    hart: 1,
                    bytes: 4096
                },
            ]
        );
        assert_eq!(
            choices.task_declared,
            [
                DeclaredMainStack {
                    hart: 0,
                    bytes: 196608
                },
                DeclaredMainStack {
                    hart: 1,
                    bytes: 8192
                },
            ]
        );
    }

    #[test]
    fn each_guard_is_placed_unless_the_image_declines_it() {
        for (open_radio, irq, task) in [
            (
                serde_json::json!({}),
                StackGuard::Placed,
                StackGuard::Placed,
            ),
            (
                serde_json::json!({ "isr-stack-guard": "declined" }),
                StackGuard::Declined,
                StackGuard::Placed,
            ),
            (
                serde_json::json!({ "stack-guard": "declined", "isr-stack-guard": "placed" }),
                StackGuard::Placed,
                StackGuard::Declined,
            ),
        ] {
            let choices = of_metadata(&metadata(open_radio), "image", &profile()).unwrap();
            assert_eq!((choices.isr_guard, choices.task_guard), (irq, task));
        }
    }

    #[test]
    fn a_malformed_choice_is_refused_naming_its_key() {
        for (open_radio, key) in [
            (serde_json::json!({ "stack-margin-percent": -1 }), MARGIN),
            (serde_json::json!({ "stack-margin-percent": "10" }), MARGIN),
            (serde_json::json!({ "isr-stack": [32768] }), IRQ),
            (serde_json::json!({ "isr-stack": { "main": 32768 } }), IRQ),
            (serde_json::json!({ "isr-stack": { "7": 32768 } }), IRQ),
            (serde_json::json!({ "isr-stack": { "boot": 0 } }), IRQ),
            (serde_json::json!({ "stack": { "boot": 100 } }), TASK),
            (
                serde_json::json!({ "stack": { "boot": 16, "0": 16 } }),
                TASK,
            ),
            (serde_json::json!({ "stack": "proven" }), TASK),
            (serde_json::json!({ "isr-stack-guard": "none" }), IRQ_GUARD),
            (serde_json::json!({ "stack-guard": false }), TASK_GUARD),
        ] {
            let error = of_metadata(&metadata(open_radio.clone()), "image", &profile())
                .unwrap_err()
                .to_string();
            assert!(error.contains(&format!("`{key}`")), "{open_radio}: {error}");
        }
    }
}
