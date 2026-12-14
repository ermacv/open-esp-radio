//! Physical call sites resolved to keys of the shared callee-summary port.
use super::*;

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum CallKey {
    Address(oer_tools_analysis_riscv_decode::Address<oer_tools_analysis_riscv_decode::Image>),
    Symbol(Vec<u8>),
}
impl CallKey {
    pub fn borrowed(&self) -> Callee<'_> {
        match self {
            Self::Address(a) => Callee::Address(*a),
            Self::Symbol(n) => Callee::Symbol(n),
        }
    }
    pub fn target(target: CallTarget) -> Option<Self> {
        // The catalog's address of the callee.
        target
            .address
            .map(|address| Self::Address(oer_tools_analysis_riscv_decode::Address::new(address)))
            .or_else(|| {
                target
                    .function
                    .and_then(|f| f.name)
                    .or_else(|| target.name.map(String::into_bytes))
                    .map(Self::Symbol)
            })
    }
}

pub(crate) struct CallLinks {
    links: Vec<(u64, CallKey)>,
}
impl CallLinks {
    pub fn new<S>(
        facts: &Facts<'_, S>,
        caller: &LibraryFunction,
        catalog: &Callees,
        c: &mut Work,
    ) -> Result<Self> {
        let mut sites = callees::CallSites::new(facts);
        let mut links = Vec::new();
        for record in facts.records() {
            c.checkpoint(1)?;
            if let FunctionRecord::CallInputs { offset, .. } = record
                && let Some(key) = sites
                    .at(*offset, caller, catalog, c)?
                    .and_then(CallKey::target)
            {
                links.push((*offset, key));
            }
        }
        c.checkpoint(links.len() as u64 * u64::from(links.len().max(1).ilog2() + 1))?;
        links.sort_unstable_by_key(|link| link.0);
        Ok(Self { links })
    }
    pub fn callee(&self, site: u64) -> Option<Callee<'_>> {
        self.links
            .binary_search_by_key(&site, |l| l.0)
            .ok()
            .and_then(|id| self.links.get(id))
            .map(|l| l.1.borrowed())
    }
    pub fn keys(&self) -> impl Iterator<Item = &CallKey> {
        self.links.iter().map(|l| &l.1)
    }
}

/// Resolve both call sites and the scoped function through CallSummaries.
pub(crate) struct Calls<'s> {
    pub links: &'s CallLinks,
    pub summaries: &'s dyn CallSummaries,
}
impl<'s> oer_tools_analysis_blobray_analysis::registers::CallAt<'s> for Calls<'s> {
    fn summary(&self, site: u64) -> Option<&'s CallSummary> {
        self.links
            .callee(site)
            .and_then(|callee| self.summaries.summary(callee))
    }
    fn current(&self) -> Option<&'s CallSummary> {
        self.summaries.current()
    }
}
