//! The runtime's futures as the record holds them: every future the
//! image's DWARF describes, its size, the future whose state holds it, and
//! what it holds across each of its waits; and every large value copied in
//! a future's poll, named by what it is where the DWARF says so
//! ([`Futures::render`]). A report: it decides nothing.
//!
//! What is certain and what is a reading:
//!
//! - a future's size, its holder and its members are the compiler's own
//!   layout, as the DWARF states it;
//! - a copy's bytes, its frame and its inline chain are the machine code's
//!   and the DWARF's; the poll it lies in is the innermost function of its
//!   chain whose parameter is that future's `Pin<&mut _>`;
//! - what a copied value is, is a reading: a copy carries no type. A copy
//!   whose innermost function returns a type of exactly its size is read
//!   as that value returned by value; a copy of exactly a future's size,
//!   as that future carried.

use serde::{Deserialize, Serialize};

/// Copies of at least this many bytes in a future's poll are listed.
pub const VALUE_BYTES: u64 = 1024;

/// Futures of at least this many bytes are listed with their waits'
/// members.
pub const HELD_FUTURE_BYTES: u64 = 512;

/// A wait's members of at least this many bytes are listed.
pub const MEMBER_BYTES: u64 = 128;

/// The runtime's futures and the large values its polls copy.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Futures {
    /// The most octets of its own that the stack policy lets a future hold across a wait
    /// (`max_future_own_bytes`).
    pub own_limit: u64,
    /// Every future, largest first.
    pub futures: Vec<Future>,
    /// Every copy of at least [`VALUE_BYTES`] in a future's poll, largest
    /// first.
    pub values: Vec<Value>,
}

/// One future: an `async fn`'s or an `async` block's state.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Future {
    /// The function or block it is the state of, as the DWARF names its
    /// structure without the structure's own name
    /// (`…::image::registered`).
    pub name: String,
    pub kind: Kind,
    pub bytes: u64,
    /// The future whose state holds it across a wait; none for one no
    /// other holds (a task's, made by the task's maker).
    pub holder: Option<String>,
    /// The size of the largest future nested in it across a wait; 0 where it
    /// waits for none.
    pub child: u64,
    /// Each wait: its line, what the future holds of its own across it and the
    /// members of at least [`MEMBER_BYTES`] held across it.
    pub waits: Vec<Wait>,
}

/// What a future is the state of.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    AsyncFn,
    AsyncBlock,
    AsyncClosure,
}

/// One wait of a future (a variant `SuspendK` of its state).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Wait {
    /// `K` of `SuspendK`.
    pub number: u32,
    /// `file:line` of the wait, where the DWARF names it.
    pub source: Option<String>,
    /// The octets of the future's own across it: every member, those too that are
    /// not listed, less the futures nested in them.
    pub own: u64,
    /// The members that bear the name of another one and that the debug information
    /// tells nothing of: they are in no figure here.
    pub unseen: u32,
    /// The members held across it, largest first.
    pub members: Vec<Member>,
}

/// A value a future holds across a wait.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Member {
    pub name: String,
    pub ty: String,
    pub bytes: u64,
}

/// A copy of at least [`VALUE_BYTES`] in a future's poll.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Value {
    pub site: u32,
    pub bytes: u64,
    /// The future whose poll the copy lies in.
    pub poll: String,
    /// The function whose frame holds the copy: the copy's caller.
    pub frame: String,
    /// The inline chain at the copy, innermost first, `file:line` each.
    pub source: Vec<String>,
    /// What the copied value is read as.
    pub reading: Reading,
}

/// What a copied value is read as.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Reading {
    /// The innermost function of the chain, `function`, returns `ty`, of
    /// exactly the copy's size: its result, returned by value.
    Returned { function: String, ty: String },
    /// A future of exactly the copy's size, carried (several where
    /// several have that size).
    Future { futures: Vec<String> },
    /// Neither: a value of that size.
    Unnamed,
}

impl Reading {
    /// The reading in a report's words.
    pub fn text(&self) -> String {
        match self {
            Self::Returned { function, ty } => format!("returned by value by {function}: {ty}"),
            Self::Future { futures } => format!("a future of this size: {}", futures.join(", ")),
            Self::Unnamed => "a value of this size".to_owned(),
        }
    }
}

impl Future {
    /// What it holds of its own across a wait: at the wait where that is the most.
    pub fn own(&self) -> u64 {
        self.waits.iter().map(|wait| wait.own).max().unwrap_or(0)
    }

    /// Its size above the largest future nested in it: what the function adds to
    /// the futures around it, the rooms of finished waits and arguments kept beside
    /// their locals among them.
    pub fn added(&self) -> u64 {
        self.bytes.saturating_sub(self.child)
    }

    /// Where it lies and whether it is carried: in its holder's state, or
    /// no holder's; carried where a copy in a poll is read as it.
    pub fn place(&self, values: &[Value]) -> String {
        let carried = values
            .iter()
            .filter(|value| {
                matches!(&value.reading, Reading::Future { futures } if futures.contains(&self.name))
            })
            .count();
        let lies = self.holder.as_ref().map_or_else(
            || "no future holds it".to_owned(),
            |holder| format!("in {holder}'s state"),
        );
        match carried {
            0 => lies,
            count => format!("{lies}; a copy of its size in a poll {count} times (a reading)"),
        }
    }
}

impl Futures {
    /// The text report.
    pub fn render(&self) -> String {
        let mut out = String::new();
        push_line!(
            out,
            "the runtime's futures, from the image's DWARF: {}; copies of at least {VALUE_BYTES} B in a future's poll: {}",
            self.futures.len(),
            self.values.len()
        );
        out.push('\n');
        push_line!(
            out,
            "every future, largest first (bytes, the most it holds of its own across a wait, bytes above its largest future, future, where it lies):"
        );
        for future in &self.futures {
            push_line!(
                out,
                "{}\t{}\t{}\t{}{}\t{}",
                future.bytes,
                future.own(),
                future.added(),
                future.name,
                match future.kind {
                    Kind::AsyncFn => "",
                    Kind::AsyncBlock => " (async block)",
                    Kind::AsyncClosure => " (async closure)",
                },
                future.place(&self.values)
            );
        }
        out.push('\n');
        push_line!(
            out,
            "what each future of at least {HELD_FUTURE_BYTES} B holds across each wait (its own bytes, then the members of at least {MEMBER_BYTES} B):"
        );
        for future in self
            .futures
            .iter()
            .filter(|future| future.bytes >= HELD_FUTURE_BYTES)
        {
            push_line!(out, "{} ({} B):", future.name, future.bytes);
            for wait in &future.waits {
                if wait.members.is_empty() && wait.own < MEMBER_BYTES && wait.unseen == 0 {
                    continue;
                }
                push_line!(
                    out,
                    "  wait {} at {}: {} of its own{}; {}",
                    wait.number,
                    wait.source.as_deref().unwrap_or("?"),
                    wait.own,
                    match wait.unseen {
                        0 => String::new(),
                        unseen => format!(", {unseen} of a doubled name unseen"),
                    },
                    wait.members
                        .iter()
                        .map(|member| format!("{} {} ({})", member.name, member.bytes, member.ty))
                        .collect::<Vec<_>>()
                        .join("; ")
                );
            }
        }
        out.push('\n');
        push_line!(
            out,
            "copies of at least {VALUE_BYTES} B in a future's poll (bytes, the poll's future, the frame, what the value is read as, source innermost first):"
        );
        for value in &self.values {
            push_line!(
                out,
                "{}\t{:#010x}\t{}\t{}\t{}\t{}",
                value.bytes,
                value.site,
                value.poll,
                value.frame,
                value.reading.text(),
                value.source.join(" <- ")
            );
        }
        out
    }
}

#[cfg(test)]
mod tests;
