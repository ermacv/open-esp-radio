//! The harts of an image as its record holds them: each core's stacks
//! ([`Cores::render`] prints the text report).

use serde::{Deserialize, Serialize};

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
