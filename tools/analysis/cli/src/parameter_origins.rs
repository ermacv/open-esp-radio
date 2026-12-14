//! Human rendering of parameter origins.
use crate::listing::signed_hex;
use oer_tools_analysis_blobray_application::declarations::Checked;
use oer_tools_analysis_blobray_application::parameter_origins::{
    Leaf, Origin, SharedName, Site, Stop, Store, Taken, Term,
};
use oer_tools_analysis_riscv_model::Declared;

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
    let declared = if site.declarations.is_empty() {
        String::new()
    } else {
        format!(
            " declared {}",
            site.declarations
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(",")
        )
    };
    format!(
        "{name} (input {})+{:#x} {} a{}{declared}",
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

/// `store at f (input 0)+0x24, 4 bytes: (result@0x20.a0 Add 0x4)`.
pub fn store_human(store: &Store) -> String {
    let name = store
        .function
        .name
        .as_deref()
        .map(String::from_utf8_lossy)
        .unwrap_or_default();
    format!(
        "store at {name} (input {})+{:#x}, {} bytes: {}",
        store.function.input,
        store.offset,
        store.width,
        term_human(&store.address)
    )
}

/// `shared name f: 2 definitions (inputs 0, 1)`.
/// `declaration 0 (the caller's claim, checked against the stores seen):
/// word 0x100 = 0x7 from SOURCE; 1 agreeing store`.
pub fn declaration_human(
    index: oer_tools_analysis_riscv_model::DeclarationIndex,
    checked: &Checked,
) -> String {
    let claim = match checked.declaration.declared {
        Declared::Word { address, value } => format!("word {address:#x} = {value:#x}"),
        Declared::Bytes { start, length } => format!("bytes {start:#x}:{length:#x}"),
    };
    let mut text = format!(
        "declaration {index} (the caller's claim, checked against the stores seen): {claim} from {}; {} agreeing stores, {} unchecked",
        checked.declaration.source,
        checked.agreeing.len(),
        checked.unchecked.len()
    );
    for store in &checked.unchecked {
        let function = store
            .function
            .name
            .as_deref()
            .map(String::from_utf8_lossy)
            .unwrap_or_default();
        text.push_str(&format!(
            "\n  unchecked: the store at {:#x} in {function} of {}",
            store.offset,
            term_human(&store.value)
        ));
    }
    text
}

pub fn shared_human(shared: &SharedName) -> String {
    format!(
        "shared name {}: {} definitions (inputs {})",
        String::from_utf8_lossy(&shared.name),
        shared.definitions.len(),
        shared
            .definitions
            .iter()
            .map(|function| function.input.to_string())
            .collect::<Vec<_>>()
            .join(", ")
    )
}

fn term_human(term: &Term) -> String {
    match term {
        Term::Constant { value } => format!("{value:#x}"),
        Term::ImageAddress { address } => format!("{address:#x}"),
        Term::Symbol { name, addend } => {
            format!("{}{}", String::from_utf8_lossy(name), signed_hex(*addend))
        }
        Term::Section { section, offset } => format!("section{section}{}", signed_hex(*offset)),
        Term::EntryStack { offset } => format!("sp{}", signed_hex(*offset)),
        Term::EntryArgument { index } => format!("arg{index}"),
        Term::EntryRegister { register } => format!("entry {}", crate::register_name(*register)),
        Term::CallResult { callsite, register } => {
            format!("result@{callsite:#x}.{}", crate::register_name(*register))
        }
        Term::Load { address, width, .. } => format!("[{}]{width}", term_human(address)),
        Term::Integer { op, left, right } => {
            format!("({} {op:?} {})", term_human(left), term_human(right))
        }
        Term::Alternatives { values } => format!(
            "one-of{{{}}}",
            values
                .iter()
                .map(term_human)
                .collect::<Vec<_>>()
                .join(" | ")
        ),
        Term::Unknown => String::from("?"),
    }
}

#[cfg(test)]
mod tests;
