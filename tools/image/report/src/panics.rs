//! The panic sites of one ELF as the record holds them: the distinct sites
//! of each crate layer against its budget, each root's sites, and every
//! site with the roots that reach it ([`Panics::render`]).

use serde::{Deserialize, Serialize};

/// The name of the row of the compiler's resumed-future checks, outside
/// the budgets.
pub const COMPILER_RESUMED: &str = "compiler-async-fn-resumed";

/// One ELF's panic sites.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Panics {
    /// Each crate layer's distinct sites and budget, in the layers' order.
    pub layers: Vec<Budgeted>,
    /// The distinct sites the hardware interrupt contexts reach together,
    /// and their budget.
    pub hardware: Budgeted,
    /// The distinct compiler resumed-future checks, outside the budgets.
    pub resumed: usize,
    /// Each difference from a budget.
    pub warnings: Vec<String>,
    pub roots: Vec<PanicRoot>,
    /// Every distinct site, in address order of its caller and site.
    pub sites: Vec<PanicSite>,
}

/// A count of distinct sites and the budget it is held against.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Budgeted {
    /// The layer's key, or `hardware`.
    pub name: String,
    pub sites: usize,
    pub budget: usize,
}

/// One root's sites.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PanicRoot {
    pub label: String,
    /// Whether it is a hardware interrupt context.
    pub hardware: bool,
    /// Its budgeted sites by layer key, in the layers' order.
    pub by_layer: Vec<(String, usize)>,
    /// Its compiler resumed-future checks.
    pub resumed: usize,
}

/// One panic site.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PanicSite {
    /// The layer key of the function that holds it, or
    /// [`COMPILER_RESUMED`].
    pub class: String,
    pub caller: String,
    pub site: u32,
    pub entry: String,
    /// The labels of the roots that reach it.
    pub roots: Vec<String>,
}

impl Panics {
    /// The text report.
    pub fn render(&self) -> String {
        let mut out = String::new();
        let total = self
            .layers
            .iter()
            .fold(0_usize, |sum, layer| sum.saturating_add(layer.sites));
        push_line!(
            out,
            "panic sites (excluding compiler resumed-future checks, distinct over all roots): {total}"
        );
        out.push_str("layer\tsites\tbudget\n");
        for layer in self.layers.iter().chain([&self.hardware]) {
            push_line!(out, "{}\t{}\t{}", layer.name, layer.sites, layer.budget);
        }
        push_line!(out, "{COMPILER_RESUMED}\t{}\texcluded", self.resumed);
        for warning in &self.warnings {
            push_line!(out, "warning: {warning}");
        }
        out.push_str("roots:\n");
        for root in &self.roots {
            let sites = root
                .by_layer
                .iter()
                .fold(0_usize, |sum, (_, count)| sum.saturating_add(*count));
            let by_layer = if root.by_layer.is_empty() {
                String::new()
            } else {
                format!(
                    " ({})",
                    root.by_layer
                        .iter()
                        .map(|(layer, count)| format!("{layer} {count}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            };
            push_line!(
                out,
                "  {}{}: {sites}{by_layer}; {COMPILER_RESUMED} {}",
                root.label,
                if root.hardware { " (hardware)" } else { "" },
                root.resumed
            );
        }
        out.push_str("sites:\n");
        for site in &self.sites {
            push_line!(
                out,
                "  {}\t{} at {:#010x} calls {}\t[{}]",
                site.class,
                site.caller,
                site.site,
                site.entry,
                site.roots.join(", ")
            );
        }
        out
    }
}
