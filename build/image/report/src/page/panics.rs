//! The panic sites of the image: each layer's against its budget, and each by its function.

use super::{escape, named, parts};
use crate::panics::PanicSite;
use crate::{Analyzed, CheckedElf, Part};
use std::collections::BTreeMap;

fn of(elf: CheckedElf) -> &'static str {
    match elf {
        CheckedElf::Runtime => "runtime",
        CheckedElf::Bootstrap => "bootstrap",
    }
}

/// Every site by the function that holds it; those of one function that call the same are one row.
fn table(out: &mut String, sites: &[(&str, &PanicSite)]) {
    if sites.is_empty() {
        return;
    }
    let mut rows = BTreeMap::<_, usize>::new();
    for (elf, site) in sites {
        let count = rows
            .entry((*elf, &site.class, &site.caller, &site.entry, &site.roots))
            .or_default();
        *count = count.saturating_add(1);
    }
    out.push_str("<h3>By function</h3><table><thead><tr><th>ELF</th><th>layer</th><th>function</th><th>calls</th><th class=\"n\">sites</th><th>from the roots</th></tr></thead><tbody>");
    for ((elf, class, caller, entry, roots), count) in rows {
        out.push_str(&format!(
            "<tr><td>{elf}</td><td>{}</td><td class=\"long\">{}</td><td class=\"long\">{}</td><td class=\"n\">{count}</td><td>{}</td></tr>",
            escape(class),
            named(caller, 64),
            named(entry, 64),
            escape(&roots.join(", ")),
        ));
    }
    out.push_str("</tbody></table>");
}

pub(super) fn section(out: &mut String, analyzed: &Analyzed) {
    let all = parts(analyzed, |part| match part {
        Part::Panics { elf, panics } => Some((*elf, panics)),
        _ => None,
    });
    if all.is_empty() {
        return;
    }
    out.push_str("<h2>Panic sites</h2><div class=\"meta\">The layers with a site or a budget; a budget is a target, not a gate.</div><table><thead><tr><th>ELF</th><th>layer</th><th class=\"n\">sites</th><th class=\"n\">budget</th></tr></thead><tbody>");
    for (elf, panics) in &all {
        let elf = of(*elf);
        for layer in panics
            .layers
            .iter()
            .chain(std::iter::once(&panics.hardware))
            .filter(|layer| layer.sites > 0 || layer.budget > 0)
        {
            out.push_str(&format!("<tr><td>{elf}</td><td>{}</td><td class=\"n {}\">{}</td><td class=\"n\">{}</td></tr>",
                escape(&layer.name),
                if layer.sites > layer.budget {
                    "warn"
                } else {
                    ""
                },
                layer.sites,
                layer.budget,
            ));
        }
    }
    out.push_str("</tbody></table>");
    let sites: Vec<_> = all
        .iter()
        .flat_map(|(elf, panics)| panics.sites.iter().map(|site| (of(*elf), site)))
        .collect();
    table(out, &sites);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panic_site_is_named_by_its_function() {
        let site = |caller: &str, site| PanicSite {
            class: "hal".into(),
            caller: caller.into(),
            site,
            entry: "core::panicking::panic_fmt".into(),
            roots: vec!["T6".into(), "main".into()],
        };
        let (first, again, other) = (site("a::pump", 1), site("a::pump", 2), site("b::stop", 3));
        let mut out = String::new();
        table(
            &mut out,
            &[
                ("runtime", &other),
                ("runtime", &first),
                ("runtime", &again),
            ],
        );
        let row = |caller: &str, count: u32| {
            format!(
                "<tr><td>runtime</td><td>hal</td><td class=\"long\"><span title=\"{caller}\">{caller}</span></td><td class=\"long\"><span title=\"core::panicking::panic_fmt\">core::panicking::panic_fmt</span></td><td class=\"n\">{count}</td><td>T6, main</td></tr>"
            )
        };
        assert!(
            out.contains(&format!("{}{}", row("a::pump", 2), row("b::stop", 1))),
            "{out}"
        );
        let mut none = String::new();
        table(&mut none, &[]);
        assert_eq!(none, "");
    }
}
