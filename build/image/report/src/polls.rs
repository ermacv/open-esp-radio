//! The loads that read one address at every turn of a loop with no store,
//! call, fence or `wfi` on the way, as the record holds them
//! ([`Polls::render`]): where each lies, what it reads and what ends its
//! loop. The check `polls` of `oer-build-image-checks` decides over them.

use serde::{Deserialize, Serialize};

/// The runtime's.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Polls {
    /// By address.
    pub polls: Vec<Poll>,
}

/// One load.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Poll {
    pub site: u32,
    /// The function it lies in.
    pub function: String,
    /// Its source line, where the debug information names one.
    pub source: Option<String>,
    pub reads: Reads,
    pub ends: Ends,
}

/// What a load reads.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub enum Reads {
    /// One of these, none of them behind the data cache.
    Uncached { addresses: Vec<u32> },
    /// One of these, one at least behind the data cache.
    Cached { addresses: Vec<u32> },
    /// One of these words of the compiler's jump tables, behind the data cache: the function's own dispatch reads
    /// them, and nobody writes them.
    JumpTable { addresses: Vec<u32> },
    /// A word of the stack the function runs on.
    Stack,
    /// The analysis does not know.
    Unread,
}

/// What ends a loop.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Ends {
    /// What the load reads, or the clock: the loop waits.
    Waits,
    /// A register that moves by itself.
    Counts,
    /// As [`Self::Counts`], and it is proven that the load reads so often at the most.
    CountsTo(u32),
    /// The first turn that reads what the one before read: an atomic update.
    Settles,
}

impl Poll {
    /// What it reads and what ends its loop, in words.
    pub fn text(&self) -> String {
        let of = |addresses: &[u32]| {
            addresses
                .iter()
                .map(|address| format!("{address:#010x}"))
                .collect::<Vec<_>>()
                .join(" or ")
        };
        let reads = match &self.reads {
            Reads::Uncached { addresses } => format!("{}, uncached", of(addresses)),
            Reads::Cached { addresses } => format!("{}, behind the data cache", of(addresses)),
            Reads::JumpTable { addresses } => {
                format!("{}, a jump table behind the data cache", of(addresses))
            }
            Reads::Stack => "its own stack".to_owned(),
            Reads::Unread => "an address that is not read".to_owned(),
        };
        let ends = match self.ends {
            Ends::Waits => "waits".to_owned(),
            Ends::Counts => "counts".to_owned(),
            Ends::CountsTo(most) => format!("counts to {most} at the most"),
            Ends::Settles => "settles".to_owned(),
        };
        format!("{ends}, reads {reads}")
    }
}

impl Polls {
    /// The text report.
    pub fn render(&self) -> String {
        let mut out = String::new();
        push_line!(
            out,
            "the loads that read one address at every turn of a loop without a store, call, fence or wfi: {}",
            self.polls.len()
        );
        push_line!(
            out,
            "(waits: only what it reads, or the clock, ends the loop; counts: a register moves by itself; settles: it ends once two reads agree)"
        );
        out.push('\n');
        for poll in &self.polls {
            push_line!(
                out,
                "{:#010x}\t{}\t{}\t{}",
                poll.site,
                poll.text(),
                poll.function,
                poll.source.as_deref().unwrap_or("?")
            );
        }
        out
    }
}

#[cfg(test)]
mod tests;
