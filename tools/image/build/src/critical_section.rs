//! The image's critical-section hart, resolved against chip facts.

use std::path::Path;

use oer_tools_chip_profile::Profile;
use serde_json::Value;

use crate::Result;

const KEY: &str = "critical-section-hart";

pub(crate) fn declared(
    parent: oer_tools_os_process::Parent,
    root: &Path,
    package: &str,
    profile: &Profile,
) -> Result<u32> {
    of_metadata(
        &crate::manifest::workspace_metadata(parent, root)?,
        package,
        profile,
    )
}

fn of_metadata(metadata: &Value, package: &str, profile: &Profile) -> Result<u32> {
    let interrupts = profile
        .facts
        .interrupts
        .as_ref()
        .ok_or("critical-section-hart needs the chip's hart facts")?;
    let hart = match crate::manifest::declared(metadata, package, KEY)? {
        Some(Value::String(role)) if role == "boot" => interrupts.boot_hart,
        Some(Value::Number(number)) => number
            .as_u64()
            .and_then(|hart| u32::try_from(hart).ok())
            .ok_or_else(|| format!("{package}: `{KEY}` requires a hart ID or \"boot\""))?,
        _ => return Err(format!("{package}: declare `{KEY}` as a hart ID or \"boot\"").into()),
    };
    if !interrupts.harts.contains(&hart) {
        return Err(format!("{package}: `{KEY}` names hart {hart} outside the chip facts").into());
    }
    Ok(hart)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metadata(value: Value) -> Value {
        serde_json::json!({"packages": [{"name": "image", "metadata": {
            "open-radio": {"critical-section-hart": value}
        }}]})
    }

    #[test]
    fn boot_role_comes_from_facts_and_explicit_ids_are_checked() {
        let mut profile = Profile::tracked("esp32s31").unwrap();
        let interrupts = profile.facts.interrupts.as_mut().unwrap();
        let hart = *interrupts.harts.last().unwrap();
        interrupts.boot_hart = hart;
        assert_eq!(
            of_metadata(&metadata("boot".into()), "image", &profile).unwrap(),
            hart
        );
        assert_eq!(
            of_metadata(&metadata(hart.into()), "image", &profile).unwrap(),
            hart
        );
        for value in [
            Value::Null,
            "BOOT".into(),
            true.into(),
            (-1).into(),
            u32::MAX.into(),
        ] {
            assert!(of_metadata(&metadata(value), "image", &profile).is_err());
        }
        assert!(of_metadata(&metadata("boot".into()), "missing", &profile).is_err());
    }
}
