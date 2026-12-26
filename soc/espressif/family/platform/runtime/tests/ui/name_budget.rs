#![no_std]

#[cfg(not(ui_reject))]
const TEXT: &str = "éééééééééééééééééééééééééééééééé";
#[cfg(ui_reject)]
const TEXT: &str = "ééééééééééééééééééééééééééééééééx";

pub const REASON: oer_soc_espressif_family_platform_runtime::Name<{ TEXT.len() }> = oer_soc_espressif_family_platform_runtime::name!(TEXT); // ui-error@outside: E0080: evaluation panicked: a name fits its budget, and a budget the most of a name
