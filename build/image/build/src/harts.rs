//! The harts an image runs and the stacks of each, one declaration a hart:
//! `[package.metadata.open-radio.harts]`, a table by hart (`boot`, or the
//! hart's number). An image that declares nothing runs the boot hart alone;
//! a declared secondary hart's stacks come from its stack policy's launch
//! template (`StackPolicy::for_image`), and every other template stays unused.
//!
//! A hart's value says of its two stacks what is not the policy's:
//!
//! - `stack`, its task stack: `region`, `"sram"` or `"psram"` (absent, the
//!   chip's `[memory] stacks`), and the keys below;
//! - `isr-stack`, its interrupt stack, with the keys below;
//! - `margin-percent` in either: the margin above the stack's proven bound, a
//!   whole number of per cent, zero included; absent, the stack policy's;
//! - `bytes` in either, in place of a margin: the size of a stack whose bound is
//!   not proven, the octets it holds above its guard. A declaration of a stack
//!   whose bound is proven fails the link, naming the proof: a size has one source;
//! - `guard` in either: `"placed"` (the default) or `"declined"`. Declined, no
//!   guard bytes are placed, nothing is rounded to a guard and the runtime
//!   compiles no arming code for that hart; an overflow then runs into what lies
//!   below the stack.

use oer_build_chip_facts::RuntimeRegion;
use oer_build_chip_profile::{
    Profile,
    image_harts::{ImageHart, ImageStack, StackGuard, StackSize},
    policy::StackPaint,
};
use serde::Deserialize;
use serde_json::Value;

use crate::Result;

pub(crate) const KEY: &str = "harts";
/// The HIL's agent on the chip, which answers how deep the stacks went.
const AGENT: &str = "oer-hil-agent";

/// A hart's value as the manifest writes it.
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct Written {
    #[serde(default)]
    stack: WrittenStack,
    #[serde(default)]
    isr_stack: WrittenStack,
}

/// A stack's keys, those of both kinds.
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct WrittenStack {
    region: Option<RuntimeRegion>,
    bytes: Option<u32>,
    margin_percent: Option<u32>,
    #[serde(default)]
    guard: StackGuard,
}

impl WrittenStack {
    fn stack(&self) -> core::result::Result<ImageStack, String> {
        let size = match (self.bytes, self.margin_percent) {
            (None, margin_percent) => StackSize::Proven { margin_percent },
            (Some(bytes), None) if bytes >= 16 && bytes % 16 == 0 => StackSize::Declared { bytes },
            (Some(bytes), None) => {
                return Err(format!(
                    "`bytes` is a multiple of 16 above zero, not {bytes}"
                ));
            }
            (Some(_), Some(_)) => {
                return Err(
                    "`bytes` declares a stack whose bound is not proven and `margin-percent` is \
                     above a proven one: a size has one source"
                        .to_owned(),
                );
            }
        };
        Ok(ImageStack {
            size,
            guard: self.guard,
        })
    }
}

/// What an image declares of its harts, in the order of its table.
#[derive(Debug)]
pub(crate) struct Declared(Vec<Hart>);

#[derive(Debug)]
struct Hart {
    /// `boot`, or the hart's number.
    name: String,
    region: Option<RuntimeRegion>,
    stack: ImageStack,
    isr_stack: ImageStack,
}

impl Declared {
    /// What `package` says in its table `declared`.
    ///
    /// # Errors
    ///
    /// The table or a hart's value in it is malformed.
    pub(crate) fn read(package: &str, declared: &Value) -> Result<Self> {
        let entries = declared.as_object().ok_or_else(|| {
            format!("{package}: `{KEY}` is a table by hart (`boot`, or the hart's number)")
        })?;
        let mut harts = Vec::new();
        for (name, value) in entries {
            let refused = |error: String| format!("{package}: `{KEY}.{name}`: {error}");
            let written =
                Written::deserialize(value).map_err(|error| refused(error.to_string()))?;
            if written.isr_stack.region.is_some() {
                return Err(refused(
                    "`isr-stack` has no `region`: an interrupt stack lies in the SRAM".to_owned(),
                )
                .into());
            }
            harts.push(Hart {
                name: name.clone(),
                region: written.stack.region,
                stack: written
                    .stack
                    .stack()
                    .map_err(|error| refused(format!("`stack`: {error}")))?,
                isr_stack: written
                    .isr_stack
                    .stack()
                    .map_err(|error| refused(format!("`isr-stack`: {error}")))?,
            });
        }
        Ok(Self(harts))
    }
}

/// The harts of `package`, which declares `declared`, on the chip of `profile`, ascending: the boot hart alone where
/// it says nothing.
///
/// # Errors
///
/// The declaration names a hart outside the chip or one twice, or omits the boot hart.
pub(crate) fn of_chip(
    package: &str,
    declared: Option<&Declared>,
    profile: &Profile,
) -> Result<Vec<ImageHart>> {
    let interrupts = profile
        .facts
        .interrupts
        .as_ref()
        .ok_or("`harts` needs the chip's hart facts")?;
    let boot = interrupts.boot_hart;
    let Some(Declared(entries)) = declared else {
        return Ok(vec![ImageHart::plain(boot)]);
    };
    let mut harts: Vec<ImageHart> = Vec::new();
    for entry in entries {
        let hart = match entry.name.as_str() {
            "boot" => boot,
            number => number.parse::<u32>().map_err(|_| {
                format!("{package}: `{KEY}` names `{number}`, not `boot` or a hart's number")
            })?,
        };
        if !interrupts.harts.contains(&hart) {
            return Err(
                format!("{package}: `{KEY}` names hart {hart} outside the chip facts").into(),
            );
        }
        if harts.iter().any(|known| known.hart == hart) {
            return Err(format!("{package}: `{KEY}` names hart {hart} twice").into());
        }
        harts.push(ImageHart {
            hart,
            region: entry.region,
            stack: entry.stack,
            isr_stack: entry.isr_stack,
        });
    }
    if !harts.iter().any(|known| known.hart == boot) {
        return Err(format!("{package}: `{KEY}` omits the boot hart").into());
    }
    harts.sort_unstable_by_key(|known| known.hart);
    Ok(harts)
}

/// Whether the start of `package` paints its stacks. It is no key of the
/// image's: one that links the HIL's agent is asked how deep they went, and no
/// other is.
///
/// # Errors
///
/// The workspace has no `package`.
pub(crate) fn paint(metadata: &Value, package: &str) -> Result<StackPaint> {
    Ok(if crate::manifest::depends_on(metadata, package, AGENT)? {
        StackPaint::Painted
    } else {
        StackPaint::Plain
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn harts(value: Option<&Value>) -> Result<Vec<ImageHart>> {
        let declared = value
            .map(|value| Declared::read("image", value))
            .transpose()?;
        of_chip(
            "image",
            declared.as_ref(),
            &Profile::tracked("esp32s31").unwrap(),
        )
    }

    #[test]
    fn an_image_runs_the_boot_hart_unless_it_declares_more() {
        let boot = ImageHart::plain(0);
        assert_eq!(harts(None).unwrap(), [boot]);
        assert_eq!(harts(Some(&json!({ "boot": {} }))).unwrap(), [boot]);
        assert_eq!(
            harts(Some(&json!({ "1": {}, "boot": {} }))).unwrap(),
            [boot, ImageHart::plain(1)]
        );
    }

    #[test]
    fn each_hart_s_stacks_are_its_own() {
        let read = harts(Some(&json!({
            "boot": {
                "stack": { "region": "sram", "margin-percent": 0 },
                "isr-stack": { "bytes": 32768 },
            },
            "1": { "stack": { "bytes": 8192, "guard": "declined" } },
        })))
        .unwrap();
        let mut first = ImageHart::plain(0);
        first.region = Some(RuntimeRegion::Sram);
        first.stack.size = StackSize::Proven {
            margin_percent: Some(0),
        };
        first.isr_stack.size = StackSize::Declared { bytes: 32768 };
        let mut second = ImageHart::plain(1);
        second.stack = ImageStack {
            size: StackSize::Declared { bytes: 8192 },
            guard: StackGuard::Declined,
        };
        assert_eq!(read, [first, second]);
    }

    #[test]
    fn an_image_that_links_the_hil_s_agent_paints_its_stacks() {
        for (dependency, painted) in [
            ("oer-hil-agent", StackPaint::Painted),
            ("oer", StackPaint::Plain),
        ] {
            let metadata = json!({ "packages": [
                { "name": "image", "dependencies": [{ "name": dependency }] },
            ] });
            assert_eq!(paint(&metadata, "image").unwrap(), painted, "{dependency}");
        }
        // One that begins by another's library links it through that.
        let metadata = json!({ "packages": [
            { "name": "image", "dependencies": [{ "name": "library" }] },
            { "name": "library", "dependencies": [{ "name": "image" }, { "name": "oer-hil-agent" }] },
        ] });
        assert_eq!(paint(&metadata, "image").unwrap(), StackPaint::Painted);
    }

    #[test]
    fn a_malformed_declaration_is_refused_naming_its_hart() {
        for (value, says) in [
            (json!(["boot"]), "`harts` is a table"),
            (json!({ "1": {} }), "omits the boot hart"),
            (json!({ "boot": {}, "2": {} }), "hart 2 outside"),
            (json!({ "boot": {}, "0": {} }), "hart 0 twice"),
            (json!({ "boot": {}, "main": {} }), "`main`"),
            (json!({ "boot": true }), "`harts.boot`"),
            (json!({ "boot": { "stacks": {} } }), "`stacks`"),
            (json!({ "boot": { "stack": 4096 } }), "`harts.boot`"),
            (json!({ "boot": { "stack": { "bytes": 0 } } }), "`stack`"),
            (
                json!({ "boot": { "isr-stack": { "bytes": 100 } } }),
                "`isr-stack`",
            ),
            (
                json!({ "boot": { "stack": { "bytes": 16, "margin-percent": 0 } } }),
                "one source",
            ),
            (
                json!({ "boot": { "stack": { "margin-percent": -1 } } }),
                "`harts.boot`",
            ),
            (
                json!({ "boot": { "stack": { "guard": "none" } } }),
                "`harts.boot`",
            ),
            (
                json!({ "boot": { "stack": { "region": "flash" } } }),
                "`harts.boot`",
            ),
            (
                json!({ "boot": { "isr-stack": { "region": "sram" } } }),
                "no `region`",
            ),
        ] {
            let error = harts(Some(&value)).unwrap_err().to_string();
            assert!(error.contains(says), "{value}: {error}");
        }
    }
}
