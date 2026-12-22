//! The harts of an image as its record holds them: the confinement of the
//! critical section to one hart, and each core's stacks. Each part prints
//! its text report ([`CriticalSection::render`], [`Cores::render`]).

use serde::{Deserialize, Serialize};

/// The critical section confined to one hart: each root's verdict, and the
/// functions that hold an entry of the section.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CriticalSection {
    /// The hart the image declares the critical section's.
    pub hart: u32,
    /// Each root (an entry, a handler, an exception) by its label.
    pub roots: Vec<CriticalRoot>,
    /// The functions that hold an entry of the section, out of line or
    /// inlined.
    pub callers: Vec<Caller>,
}

/// One root and why it does not enter the section from another hart.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CriticalRoot {
    pub label: String,
    pub verdict: Confinement,
}

/// Why a root keeps the critical section on its hart.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Confinement {
    /// It runs on the declared hart.
    DeclaredHart,
    /// Its bound reaches no entry of the section.
    ProvenUnreachable,
}

/// A function that holds an entry of the critical section.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Caller {
    pub name: String,
    pub address: u32,
}

impl CriticalSection {
    /// The text report.
    pub fn render(&self) -> String {
        let mut out = String::new();
        push_line!(out, "critical-section-hart={}", self.hart);
        out.push_str("root\tverdict\n");
        for root in &self.roots {
            let verdict = match root.verdict {
                Confinement::DeclaredHart => "declared hart",
                Confinement::ProvenUnreachable => "proven unreachable",
            };
            push_line!(out, "{}\t{verdict}", root.label);
        }
        out.push_str("caller\taddress\n");
        if self.callers.is_empty() {
            out.push_str("none\n");
        }
        for caller in &self.callers {
            push_line!(out, "{}\t{:#010x}", caller.name, caller.address);
        }
        out
    }
}

/// Each core's task and interrupt stacks, and the starters of a core the
/// image links.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Cores {
    pub cores: Vec<Core>,
    /// The functions linked that start a core, by name.
    pub starters: Vec<String>,
}

/// One core's two stacks.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Core {
    pub core: u32,
    pub task: CoreStack,
    pub interrupt: CoreStack,
}

/// One stack of a core.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum CoreStack {
    /// The stack policy declares it unused, and no starter is linked.
    Unused,
    /// Used, and linked with this many bytes.
    Used { bytes: u64 },
    /// Used, and not linked.
    NotLinked,
}

impl Cores {
    /// The text report.
    pub fn render(&self) -> String {
        let describe = |stack: CoreStack| match stack {
            CoreStack::Unused => "unused: 0 bytes, no starter linked".to_owned(),
            CoreStack::Used { bytes } => format!("used: {bytes} bytes"),
            CoreStack::NotLinked => "used: not linked".to_owned(),
        };
        let mut out = String::from("core\ttask stack\tinterrupt stack\n");
        for core in &self.cores {
            push_line!(
                out,
                "{}\t{}\t{}",
                core.core,
                describe(core.task),
                describe(core.interrupt)
            );
        }
        if !self.starters.is_empty() {
            push_line!(out, "linked starters:\n  {}", self.starters.join("\n  "));
        }
        out
    }
}

#[cfg(test)]
mod tests;
