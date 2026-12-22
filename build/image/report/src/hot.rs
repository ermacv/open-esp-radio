//! Hot code calling cold, and code in SRAM nothing hot reaches, as the
//! record holds it ([`HotReach::render`]). A report: it decides nothing.

use serde::{Deserialize, Serialize};

/// Where a function lies.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Place {
    Sram,
    Rom,
    Psram,
    Flash,
    Other,
}

impl Place {
    /// Its name in the reports.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Sram => "SRAM",
            Self::Rom => "ROM",
            Self::Psram => "PSRAM",
            Self::Flash => "flash XIP",
            Self::Other => "other",
        }
    }
}

/// The interrupt and hot code's reach out of SRAM, and SRAM code nothing
/// hot reaches.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HotReach {
    /// The interrupt code outside SRAM, as the interrupt check found it,
    /// each by the interrupt context that reaches it.
    pub interrupt_code: Vec<(String, Reached)>,
    /// The interrupt code's data in cached memory.
    pub interrupt_data: CachedData,
    /// The functions in the hot sections.
    pub hot_functions: usize,
    /// The functions outside SRAM the hot code reaches.
    pub hot_code: Vec<Reached>,
    /// The hot code's data in cached memory.
    pub hot_data: CachedData,
    /// The functions in SRAM no interrupt root and no hot function reach.
    pub unreached_sram: Vec<Unreached>,
}

/// A function outside SRAM a root reaches, and the chain to it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Reached {
    pub place: Place,
    pub function: String,
    /// The functions from the root to it.
    pub chain: Vec<String>,
}

/// The addresses in cached memory code reads, by relocation: each reading
/// function and how many distinct addresses it reads, the most first.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CachedData {
    pub functions: Vec<(String, usize)>,
}

/// A function in SRAM nothing hot reaches.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Unreached {
    pub function: String,
    pub size: u32,
    /// Whether it lies in `.isr.text`.
    pub isr: bool,
}

impl CachedData {
    fn render(&self, out: &mut String, whose: &str) {
        let total = self
            .functions
            .iter()
            .fold(0_usize, |sum, (_, count)| sum.saturating_add(*count));
        push_line!(
            out,
            "{whose} code's data in cached memory, by relocation: {total} addresses from {} \
             functions",
            self.functions.len()
        );
        for (function, count) in &self.functions {
            push_line!(out, "  {count:>5} {function}");
        }
    }
}

impl HotReach {
    /// The text report.
    pub fn render(&self) -> String {
        let mut out = String::from(
            "hot code calling cold, and SRAM code nothing hot reaches: calls by the stack \
             analysis' call graph, data by relocations (a read through a pointer the code is \
             passed is not seen, so each list is at least what it shows); decides nothing\n",
        );
        push_line!(
            out,
            "\ninterrupt code outside SRAM, as the interrupt check found it:"
        );
        for (context, reached) in &self.interrupt_code {
            push_line!(
                out,
                "  {context}: {} {}: {}",
                reached.place.name(),
                reached.function,
                reached.chain.join(" -> ")
            );
        }
        if self.interrupt_code.is_empty() {
            push_line!(out, "  none");
        }
        self.interrupt_data.render(&mut out, "interrupt");
        push_line!(
            out,
            "\nhot code: {} functions in the hot sections; functions they reach outside SRAM \
             (where it lies, function: chain from a hot root):",
            self.hot_functions
        );
        for reached in &self.hot_code {
            push_line!(
                out,
                "  {} {}: {}",
                reached.place.name(),
                reached.function,
                reached.chain.join(" -> ")
            );
        }
        if self.hot_code.is_empty() {
            push_line!(out, "  none");
        }
        self.hot_data.render(&mut out, "hot");
        push_line!(
            out,
            "\nfunctions in SRAM that no interrupt root and no hot function reaches: {}",
            self.unreached_sram.len()
        );
        for unreached in &self.unreached_sram {
            let isr_mark = if unreached.isr { " (.isr.text)" } else { "" };
            push_line!(
                out,
                "  {:>6} {}{isr_mark}",
                unreached.size,
                unreached.function
            );
        }
        out
    }
}

#[cfg(test)]
mod tests;
