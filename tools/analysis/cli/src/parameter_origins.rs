//! Human rendering of parameter origins.
use crate::listing::signed_hex;
use oer_tools_analysis_blobray_application::parameter_origins::{Leaf, Origin, Site, Stop, Taken};

/// `0x7 <- caller+0x10 a2 <- top+0x30 a1`, or `stop: no caller <- …`.
pub fn human(origin: &Origin) -> String {
    let (end, chain) = match origin {
        Origin::Value { value, chain } => (leaf(value), chain),
        Origin::Unknown { chain, stop } => (format!("stop: {}", stop_human(stop)), chain),
    };
    let mut text = end;
    for site in chain {
        text.push_str(" <- ");
        text.push_str(&site_human(site));
    }
    text
}

fn leaf(value: &Leaf) -> String {
    match value {
        Leaf::Constant { value } => format!("{value:#x}"),
        Leaf::ImageAddress { address } => format!("{address:#x}"),
        Leaf::Symbol { name, addend } => {
            format!("{}{}", String::from_utf8_lossy(name), signed_hex(*addend))
        }
        Leaf::Section { section, offset } => format!("section{section}{}", signed_hex(*offset)),
    }
}

fn site_human(site: &Site) -> String {
    let name = site
        .caller
        .name
        .as_deref()
        .map(String::from_utf8_lossy)
        .unwrap_or_default();
    format!(
        "{name} (input {})+{:#x} {} a{}",
        site.caller.input,
        site.offset,
        crate::references::kind_human(site.kind),
        site.argument
    )
}

fn stop_human(stop: &Stop) -> String {
    match stop {
        Stop::Expression { cause } => format!(
            "unknown {}",
            crate::call_arguments::human(
                &oer_tools_analysis_blobray_domain::ArgumentValue::Unknown { cause: *cause }
            )
        ),
        Stop::EntryStack { offset } => format!("the caller's stack sp{}", signed_hex(*offset)),
        Stop::EntryRegister { register } => {
            format!("entry {}", crate::register_name(*register))
        }
        Stop::NoRegisterState => String::from("no register state"),
        Stop::UnnamedCaller => String::from("a caller without a name"),
        Stop::NoCaller => String::from("no caller"),
        Stop::AddressTaken { references } => format!(
            "address taken ({} {})",
            references.len(),
            references
                .iter()
                .map(|taken| match taken {
                    Taken::Relocation { function, offset } => format!(
                        "{}+{offset:#x}",
                        function
                            .name
                            .as_deref()
                            .map(String::from_utf8_lossy)
                            .unwrap_or_default()
                    ),
                    Taken::Stored { .. } => String::from("stored"),
                })
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Stop::Cycle => String::from("a cycle"),
    }
}

#[cfg(test)]
mod tests;
