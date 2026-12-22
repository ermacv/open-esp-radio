//! The indirect sites each root's bound takes, read from the bound itself
//! ([`Bound::sites`]): where each site is, how many targets it reaches, the
//! fact that gives them and what that fact assumes. It never walks the call
//! graph or resolves a site again. The record holds them
//! ([`oer_build_image_report::sites`]), which prints the report.

use std::collections::BTreeMap;

use oer_build_image_report::sites::{IndirectSites, Kind, Root, Site, Totals};
use oer_build_image_stack::{Assumption, Bound, CodeFact, Fact, SiteSource};

use super::{Image, bound_state};

fn of_code(fact: CodeFact) -> Kind {
    match fact {
        CodeFact::JumpTable => Kind::JumpTable,
        CodeFact::ValueAnalysis => Kind::ValueAnalysis,
    }
}

fn of_fact(fact: Fact) -> Kind {
    match fact {
        Fact::StageTwoEntry => Kind::StageTwoEntry,
        Fact::FieldType => Kind::FieldType,
        Fact::Classes => Kind::Classes,
    }
}

/// The indirect sites of one ELF's roots, gathered root by root.
#[derive(Clone, Debug, Default)]
pub struct Report {
    roots: Vec<Root>,
    /// Each root's sites' assumptions as the analysis names them, by site.
    assumed: BTreeMap<u32, Vec<Assumption>>,
}

impl Report {
    /// Whether no root was added.
    pub fn is_empty(&self) -> bool {
        self.roots.is_empty()
    }

    /// Add `bound`'s sites as the root `label`.
    pub fn add(&mut self, image: &Image, label: &str, bound: &Bound) {
        let mut sites = Vec::new();
        let mut by_fact: BTreeMap<Kind, usize> = BTreeMap::new();
        for (&address, taken) in &bound.sites {
            let facts: Vec<Kind> = match &taken.source {
                SiteSource::Code(fact) => vec![of_code(*fact)],
                SiteSource::Facts(facts) => facts.iter().map(|&fact| of_fact(fact)).collect(),
            };
            for &kind in &facts {
                let count = by_fact.entry(kind).or_insert(0);
                *count = count.saturating_add(1);
            }
            let (function, offset) = image
                .containing(address)
                .unwrap_or_else(|| (format!("{address:#010x}"), 0));
            let assumptions: Vec<Assumption> = taken.source.assumptions().into_iter().collect();
            sites.push(Site {
                site: address.get(),
                function,
                offset,
                targets: taken.targets,
                facts,
                assumptions: assumptions
                    .iter()
                    .map(|assumption| assumption.name().to_owned())
                    .collect(),
            });
            self.assumed.insert(address.get(), assumptions);
        }
        let root = image
            .containing(bound.root)
            .map_or_else(|| format!("{:#010x}", bound.root), |(name, _)| name);
        self.roots.push(Root {
            label: label.to_owned(),
            root,
            state: bound_state(
                bound.bytes,
                &bound.assumptions,
                !bound.level_drops.is_empty(),
            ),
            sites,
            by_fact: by_fact.into_iter().collect(),
        });
    }

    /// The record's part: every root, and the totals over the distinct
    /// sites.
    pub fn part(self) -> IndirectSites {
        let distinct: BTreeMap<u32, &Site> = self
            .roots
            .iter()
            .flat_map(|root| root.sites.iter())
            .map(|site| (site.site, site))
            .collect();
        let mut by_fact: BTreeMap<Kind, usize> = BTreeMap::new();
        let mut by_assumption: BTreeMap<Assumption, usize> = BTreeMap::new();
        let mut proven = 0_usize;
        for site in distinct.values() {
            for &kind in &site.facts {
                let count = by_fact.entry(kind).or_insert(0);
                *count = count.saturating_add(1);
            }
            let assumed = self.assumed.get(&site.site).map_or(&[][..], Vec::as_slice);
            for &assumption in assumed {
                let count = by_assumption.entry(assumption).or_insert(0);
                *count = count.saturating_add(1);
            }
            if assumed.is_empty() {
                proven = proven.saturating_add(1);
            }
        }
        let totals = Totals {
            sites: distinct.len(),
            by_fact: by_fact.into_iter().collect(),
            by_assumption: by_assumption
                .into_iter()
                .map(|(assumption, count)| (assumption.name().to_owned(), count))
                .collect(),
            proven,
        };
        IndirectSites {
            roots: self.roots,
            totals,
        }
    }
}
