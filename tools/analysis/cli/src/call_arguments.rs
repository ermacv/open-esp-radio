//! Human rendering of call argument values.
use crate::listing::signed_hex;
use oer_tools_analysis_blobray_domain::{ArgumentValue, UnknownCause};

/// `0x6b`, `arg0`, `dev_param+0xef`, `one-of{0x2 | 0x40}`, `?load`.
pub fn human(value: &ArgumentValue) -> String {
    match value {
        ArgumentValue::Constant { value } => format!("{value:#x}"),
        ArgumentValue::ImageAddress { address } => format!("{address:#x}"),
        ArgumentValue::Symbol { name, addend } => {
            format!("{}{}", String::from_utf8_lossy(name), signed_hex(*addend))
        }
        ArgumentValue::Section { section, offset } => {
            format!("section{section}{}", signed_hex(*offset))
        }
        ArgumentValue::EntryStack { offset } => format!("sp{}", signed_hex(*offset)),
        ArgumentValue::Alternatives { values } => format!(
            "one-of{{{}}}",
            values.iter().map(human).collect::<Vec<_>>().join(" | ")
        ),
        ArgumentValue::EntryArgument { index } => format!("arg{index}"),
        ArgumentValue::EntryRegister { register } => {
            format!("entry {}", crate::register_name(*register))
        }
        ArgumentValue::Unknown { cause } => match cause {
            UnknownCause::NoValue => String::from("?"),
            UnknownCause::Load => String::from("?load"),
            UnknownCause::CallResult { callsite } => format!("?result@{callsite:#x}"),
            UnknownCause::Arithmetic => String::from("?arithmetic"),
        },
    }
}

#[cfg(test)]
mod tests;
