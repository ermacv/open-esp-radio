//! The panic sites of the image: each layer's against its budget, and each by its function.

use super::{Cell, Column, Table, escape, named, parts};
use crate::panics::PanicSite;
use crate::{Analyzed, Part};
use std::collections::BTreeMap;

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
    out.push_str("<h3>By function</h3>");
    let mut table = Table::new([
        ("ELF", Column::Text),
        ("layer", Column::Text),
        ("function", Column::Name),
        ("calls", Column::Name),
        ("sites", Column::Number),
        ("from the roots", Column::Text),
    ]);
    for ((elf, class, caller, entry, roots), count) in rows {
        table.row([
            elf.into(),
            escape(class).into(),
            named(caller, 64).into(),
            named(entry, 64).into(),
            count.to_string().into(),
            escape(&roots.join(", ")).into(),
        ]);
    }
    out.push_str(&table.html());
}

pub(super) fn section(out: &mut String, analyzed: &Analyzed) {
    let all = parts(analyzed, |part| match part {
        Part::Panics { elf, panics } => Some((*elf, panics)),
        _ => None,
    });
    if all.is_empty() {
        return;
    }
    out.push_str("<h2 id=\"panics\">Panic sites</h2><div class=\"meta\">The layers with a site or a budget. A panic above its budget refuses the image; only a probe whose subject is a panic has a budget.</div>");
    let mut layers = Table::new([
        ("ELF", Column::Text),
        ("layer", Column::Text),
        ("sites", Column::Number),
        ("budget", Column::Number),
    ]);
    for (elf, panics) in &all {
        for layer in panics
            .layers
            .iter()
            .chain(std::iter::once(&panics.hardware))
            .filter(|layer| layer.sites > 0 || layer.budget > 0)
        {
            layers.row([
                elf.name().into(),
                escape(&layer.name).into(),
                Cell::of(layer.sites.to_string()).state(if layer.sites > layer.budget {
                    "warn"
                } else {
                    ""
                }),
                layer.budget.to_string().into(),
            ]);
        }
    }
    out.push_str(&layers.html());
    let sites: Vec<_> = all
        .iter()
        .flat_map(|(elf, panics)| panics.sites.iter().map(|site| (elf.name(), site)))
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
        for row in [
            "data-head=\"function\">a::pump</td><td class=\"long\" data-head=\"calls\">core::panicking::panic_fmt</td><td class=\"n\" data-head=\"sites\">2</td><td data-head=\"from the roots\">T6, main</td>",
            "data-head=\"function\">b::stop</td>",
        ] {
            assert!(out.contains(row), "{row}\n{out}");
        }
        assert_eq!(out.matches("<tr><td").count(), 2);
        let mut none = String::new();
        table(&mut none, &[]);
        assert_eq!(none, "");
    }
}
