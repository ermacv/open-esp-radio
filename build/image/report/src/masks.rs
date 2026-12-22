//! Who masks interrupts and for how long, as the record holds it: the
//! instructions that clear `mstatus.MIE` or write the CLIC's threshold
//! ([`Masks::render`]), and the longest stretches from each root and each
//! masking instruction ([`Stretches::render`]). Reports: they decide
//! nothing.

use serde::{Deserialize, Serialize};

/// The functions of a path a stretch's report lists at most, the largest
/// share first.
pub const STRETCH_FUNCTIONS: usize = 12;
/// The loops of a path a stretch's report lists at most, the most
/// instructions a pass first.
pub const STRETCH_LOOPS: usize = 8;

/// Every instruction of the runtime that masks interrupts, by address.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Masks {
    pub sites: Vec<MaskSite>,
}

/// One masking instruction and the function that holds it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MaskSite {
    pub address: u32,
    pub found: Masking,
    pub function: String,
}

/// What was found at a masking site.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case", tag = "found", deny_unknown_fields)]
pub enum Masking {
    /// An instruction that masks, as it reads, and what it does.
    Mask { instruction: String, does: Mask },
    /// An instruction longer than 32 bits: the rest of its function is not
    /// read.
    Unread,
}

/// What one instruction does to the hart's interrupts.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Mask {
    /// Clears `mstatus.MIE` by an immediate with bit 3.
    ClearsMie,
    /// Clears bits of `mstatus` named by a register.
    ClearsMstatusBits,
    /// Writes `mstatus` whole.
    WritesMstatus,
    /// Writes, sets or clears the CLIC's threshold.
    WritesThreshold,
}

impl Mask {
    /// What the report says it does.
    pub const fn name(self) -> &'static str {
        match self {
            Self::ClearsMie => "clears mstatus.MIE",
            Self::ClearsMstatusBits => "clears mstatus bits by a register",
            Self::WritesMstatus => "writes mstatus",
            Self::WritesThreshold => "writes the threshold",
        }
    }
}

impl Masks {
    /// The text report.
    pub fn render(&self) -> String {
        let mut out = String::from(
            "Instructions that clear mstatus.MIE or write the CLIC threshold (a report, not a check)\naddress\tinstruction\tdoes\tfunction\n",
        );
        if self.sites.is_empty() {
            out.push_str("none\n");
        }
        for site in &self.sites {
            let (instruction, does) = match &site.found {
                Masking::Mask { instruction, does } => (instruction.as_str(), does.name()),
                Masking::Unread => (
                    "longer than 32 bits",
                    "unknown: the rest of the function is not read",
                ),
            };
            push_line!(
                out,
                "{:#010x}\t{instruction}\t{does}\t{}",
                site.address,
                site.function
            );
        }
        out
    }
}

/// The longest stretches of the runtime, in instructions.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Stretches {
    /// From each interrupt handler's and level task's entry to its return.
    pub roots: Vec<RootStretch>,
    /// From each masking instruction on.
    pub masked: Vec<MaskedStretch>,
}

/// The longest stretch from a root's entry to its return.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RootStretch {
    pub label: String,
    pub function: String,
    pub stretch: Stretch,
}

/// The longest stretch from a masking instruction.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MaskedStretch {
    pub address: u32,
    pub instruction: String,
    pub function: String,
    pub path: MaskedPath,
}

/// Where a masked stretch goes.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case", tag = "path", deny_unknown_fields)]
pub enum MaskedPath {
    /// A function the path calls may unmask: the path is not followed, and
    /// these functions are named.
    UnmaskedInCallee { callees: Vec<String> },
    /// The stretch to the next masking instruction in its function, an
    /// unmask, or the return.
    Stretch { stretch: Stretch },
}

/// One longest stretch: its instructions and what makes them up.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Stretch {
    /// The instructions on the path, its start counted: none where no path
    /// ends.
    pub instructions: u64,
    /// Whether the path is longer than counted (a loop, a call not
    /// resolved, a recursion).
    pub at_least: bool,
    /// Each function on the path, the largest share first.
    pub functions: Vec<StretchFunction>,
    /// Each loop on the path, the most instructions a pass first.
    pub loops: Vec<StretchLoop>,
    /// What the path could not follow.
    pub open: Vec<Opening>,
}

/// One function's share of a stretch.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StretchFunction {
    pub function: String,
    /// Its own instructions on the path.
    pub own: u64,
    /// Its instructions and those of what it calls.
    pub entered: u64,
}

/// A loop on a stretch's path, passed once.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StretchLoop {
    pub head: String,
    pub instructions: u64,
    pub calls: bool,
}

/// What a stretch's path could not follow.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case", tag = "open", deny_unknown_fields)]
pub enum Opening {
    /// A call not resolved, where it is.
    Call { at: String },
    /// A recursion, into the function.
    Recursion { into: String },
}

impl Stretch {
    fn count(&self) -> String {
        if self.instructions == 0 {
            "no path from here ends: it does not return".to_owned()
        } else if self.at_least {
            format!("at least {} instructions", self.instructions)
        } else {
            format!("{} instructions", self.instructions)
        }
    }

    fn details(&self, out: &mut String) {
        for function in self.functions.iter().take(STRETCH_FUNCTIONS) {
            push_line!(
                out,
                "    {:>6} own, entered {}: {}",
                function.own,
                function.entered,
                function.function
            );
        }
        if self.functions.len() > STRETCH_FUNCTIONS {
            push_line!(
                out,
                "    and {} functions more",
                self.functions.len().saturating_sub(STRETCH_FUNCTIONS)
            );
        }
        if self.loops.len() > STRETCH_LOOPS {
            push_line!(
                out,
                "    loops: {}, the {STRETCH_LOOPS} with the most instructions a pass:",
                self.loops.len()
            );
        }
        for found in self.loops.iter().take(STRETCH_LOOPS) {
            let calls = if found.calls { ", calls" } else { "" };
            push_line!(
                out,
                "    loop at {}: {} instructions a pass{calls}; bound unknown",
                found.head,
                found.instructions
            );
        }
        for open in &self.open {
            match open {
                Opening::Call { at } => push_line!(out, "    call not resolved at {at}"),
                Opening::Recursion { into } => push_line!(out, "    recursion into {into}"),
            }
        }
    }
}

impl Stretches {
    /// The text report.
    pub fn render(&self) -> String {
        let mut out = String::from(
            "longest stretches, in instructions (not time: a read of a device's word, a wait of \
             the hardware and a memory's speed are not in them); each loop passed once; \
             decides nothing\n",
        );
        push_line!(out, "\nroots: from entry to return");
        for root in &self.roots {
            push_line!(
                out,
                "{} {}: {}",
                root.label,
                root.function,
                root.stretch.count()
            );
            root.stretch.details(&mut out);
        }
        push_line!(
            out,
            "\nmasked: from a masking instruction to the next in its function, an unmask, or the \
             return; where a function the path calls may unmask, that is said instead of a length"
        );
        for masked in &self.masked {
            match &masked.path {
                MaskedPath::UnmaskedInCallee { callees } => push_line!(
                    out,
                    "{:#010x} {} in {}: unmasked in a callee, not followed: {}",
                    masked.address,
                    masked.instruction,
                    masked.function,
                    callees.join(", ")
                ),
                MaskedPath::Stretch { stretch } => {
                    push_line!(
                        out,
                        "{:#010x} {} in {}: {}",
                        masked.address,
                        masked.instruction,
                        masked.function,
                        stretch.count()
                    );
                    stretch.details(&mut out);
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests;
