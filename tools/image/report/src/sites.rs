//! The indirect sites each root's bound takes, as the record holds them:
//! where each site is, how many targets it reaches, the fact that gives
//! them and what that fact assumes ([`IndirectSites::render`]).

use serde::{Deserialize, Serialize};

/// Where a site's targets come from: the machine code's own resolutions,
/// then the facts outside it.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub enum Kind {
    JumpTable,
    ValueAnalysis,
    StageTwoEntry,
    FieldType,
    Classes,
}

impl Kind {
    /// Its name in the report.
    pub const fn name(self) -> &'static str {
        match self {
            Self::JumpTable => "JumpTable",
            Self::ValueAnalysis => "ValueAnalysis",
            Self::StageTwoEntry => "StageTwoEntry",
            Self::FieldType => "FieldType",
            Self::Classes => "Classes",
        }
    }
}

/// One indirect site a root's bound takes.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Site {
    pub site: u32,
    /// The function that holds the site, and the site's offset in it.
    pub function: String,
    pub offset: u32,
    /// The distinct functions (or exits) the site reaches.
    pub targets: usize,
    pub facts: Vec<Kind>,
    /// What the facts assume, by name; empty when the targets are proven.
    pub assumptions: Vec<String>,
}

/// One root's (or interrupt level's) taken indirect sites.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Root {
    pub label: String,
    pub root: String,
    /// The bound's state: `proven`, `conditional (…)` or `partial`.
    pub state: String,
    pub sites: Vec<Site>,
    /// The root's sites by fact, in the facts' order; a site with two facts
    /// counts under both.
    pub by_fact: Vec<(Kind, usize)>,
}

/// The distinct sites over every root.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Totals {
    pub sites: usize,
    pub by_fact: Vec<(Kind, usize)>,
    /// Sites by assumption, by its name in the assumptions' order; the sites
    /// without one are proven.
    pub by_assumption: Vec<(String, usize)>,
    pub proven: usize,
}

/// The indirect sites of one ELF's roots.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct IndirectSites {
    pub roots: Vec<Root>,
    pub totals: Totals,
}

impl IndirectSites {
    /// The text report.
    pub fn render(&self) -> String {
        let mut out = String::from(
            "Indirect sites each root's bound takes: the targets, the fact that gives them \
             and what it assumes.\nJumpTable and ValueAnalysis are the machine code's own; \
             the other facts come from outside it.\n",
        );
        for root in &self.roots {
            push_line!(
                out,
                "root {} (`{}`): {}; {} sites{}",
                root.label,
                root.root,
                root.state,
                root.sites.len(),
                counts(&root.by_fact)
            );
            if !root.sites.is_empty() {
                push_line!(out, "  site\ttargets\tfacts\tassumption\tfunction+offset");
            }
            for site in &root.sites {
                let facts: Vec<&str> = site.facts.iter().map(|kind| kind.name()).collect();
                push_line!(
                    out,
                    "  {:#010x}\t{}\t{}\t{}\t{}+{:#x}",
                    site.site,
                    site.targets,
                    facts.join(","),
                    if site.assumptions.is_empty() {
                        "none".to_owned()
                    } else {
                        site.assumptions.join(",")
                    },
                    site.function,
                    site.offset
                );
            }
        }
        let totals = &self.totals;
        push_line!(
            out,
            "totals: {} distinct sites{}",
            totals.sites,
            counts(&totals.by_fact)
        );
        let mut assumptions: Vec<String> = totals
            .by_assumption
            .iter()
            .map(|(assumption, count)| format!("{assumption} {count}"))
            .collect();
        assumptions.push(format!("none {}", totals.proven));
        push_line!(out, "by assumption: {}", assumptions.join(", "));
        out
    }
}

fn counts(by_fact: &[(Kind, usize)]) -> String {
    if by_fact.is_empty() {
        return String::new();
    }
    let counts: Vec<String> = by_fact
        .iter()
        .map(|(kind, count)| format!("{} {count}", kind.name()))
        .collect();
    format!(": {}", counts.join(", "))
}
