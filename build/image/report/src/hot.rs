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
    /// The functions marked hot, those that the image takes first, and the largest first among
    /// each.
    pub hot_functions: Vec<HotFunction>,
    /// The functions outside SRAM the hot code reaches.
    pub hot_code: Vec<Reached>,
    /// The hot code's data in cached memory.
    pub hot_data: CachedData,
    /// The functions that must run without the cache by their mark, each with its reach.
    pub uncached: Vec<UncachedRoot>,
    /// What of the code that must run without the cache, and of its data, lies in the SRAM
    /// by the image's word for a section alone.
    pub by_image: Vec<ByImage>,
    /// The functions in SRAM no interrupt root, no marked and no hot function reach.
    pub unreached_sram: Vec<Unreached>,
}

/// A function marked `#[hot(N)]`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HotFunction {
    pub function: String,
    pub size: u32,
    pub place: Place,
    /// The hot section it lies in; none for one of a level that the image does not take, which
    /// lies with the ordinary code.
    pub section: Option<String>,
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

/// A function that must run without the cache, and what it takes into the SRAM.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct UncachedRoot {
    pub function: String,
    /// Every function it reaches by direct calls, itself included, with its octets, the
    /// largest first. Two roots that reach one function both have it.
    pub code: Vec<(String, u32)>,
    /// The read-only data that the image linker moved for them.
    pub tables: Vec<UncachedTable>,
    /// Those among them that make an indirect call, whose reach is not theirs.
    pub indirect: Vec<String>,
}

/// An input section of read-only data.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct UncachedTable {
    pub section: String,
    pub bytes: u64,
}

impl UncachedRoot {
    fn render(&self, out: &mut String) {
        let code = self.code.iter().fold(0_u64, |sum, (_, bytes)| {
            sum.saturating_add(u64::from(*bytes))
        });
        let tables = self
            .tables
            .iter()
            .fold(0_u64, |sum, table| sum.saturating_add(table.bytes));
        push_line!(
            out,
            "  {}: {code} bytes of code in {} functions, {tables} bytes of tables in {} sections",
            self.function,
            self.code.len(),
            self.tables.len()
        );
        for (function, bytes) in &self.code {
            push_line!(out, "    {bytes:>6} {function}");
        }
        for table in &self.tables {
            push_line!(out, "    {:>6} {}", table.bytes, table.section);
        }
        for function in &self.indirect {
            push_line!(out, "    not followed: an indirect call of {function}");
        }
    }
}

/// A section that the image put into the SRAM (`[package.metadata.open-radio.sections]`),
/// with what lies there by that word alone: an image that takes it back gets this
/// into its strict sections.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ByImage {
    pub section: String,
    pub holds: Held,
}

/// What a section that the image moved holds of the code that must run without the cache.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Held {
    /// The strict functions in it with their octets, the largest first.
    Code(Vec<(String, u32)>),
    /// The addresses in it that the code names whose data must be in no cached memory.
    Data(CachedData),
}

impl ByImage {
    fn render(&self, out: &mut String) {
        let section = &self.section;
        match &self.holds {
            Held::Code(code) => {
                let bytes = code
                    .iter()
                    .fold(0_u64, |sum, (_, bytes)| sum.saturating_add((*bytes).into()));
                push_line!(
                    out,
                    "  .{section}: {bytes} bytes of strict code in {} functions",
                    code.len()
                );
                for (function, bytes) in code {
                    push_line!(out, "    {bytes:>6} {function}");
                }
            }
            Held::Data(data) => {
                push_line!(
                    out,
                    "  .{section}: {} addresses that strict code names, from {} functions",
                    data.functions
                        .iter()
                        .fold(0_usize, |sum, (_, count)| sum.saturating_add(*count)),
                    data.functions.len()
                );
                for (function, count) in &data.functions {
                    push_line!(out, "    {count:>6} {function}");
                }
            }
        }
    }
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
    /// The marked functions in the hot sections: those of the levels the image takes.
    pub fn taken(&self) -> impl Iterator<Item = &HotFunction> {
        self.hot_functions
            .iter()
            .filter(|hot| hot.section.is_some())
    }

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
            "\nhot code: {} functions in the hot sections, {} bytes of the SRAM; {} marked at a \
             level that the image does not take:",
            self.taken().count(),
            self.taken()
                .filter(|hot| hot.place == Place::Sram)
                .fold(0_u64, |sum, hot| sum.saturating_add(hot.size.into())),
            self.hot_functions
                .len()
                .saturating_sub(self.taken().count())
        );
        for hot in &self.hot_functions {
            push_line!(
                out,
                "  {:>6} {} {} {}",
                hot.size,
                hot.place.name(),
                hot.section.as_deref().unwrap_or("not taken"),
                hot.function
            );
        }
        push_line!(
            out,
            "functions they reach outside SRAM (where it lies, function: chain from a hot root):"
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
            "\nfunctions that must run without the cache by their mark, and what each takes into \
             the SRAM (one reached by two is counted by both):"
        );
        for root in &self.uncached {
            root.render(&mut out);
        }
        if self.uncached.is_empty() {
            push_line!(out, "  none");
        }
        if !self.by_image.is_empty() {
            push_line!(
                out,
                "\nstrict code and its data in the SRAM only by the image's word for a section \
                 (without that word the image linker moves them there by themselves):"
            );
            for section in &self.by_image {
                section.render(&mut out);
            }
        }
        push_line!(
            out,
            "\nfunctions in SRAM that no interrupt root, no marked and no hot function reaches: {}",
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
