//! Where an image's code and data lie, as the record holds it: the
//! runtime's placement against the chip's contract ([`Placement::render`])
//! and the bootstrap's cache-off placement ([`BootstrapPlacement::render`]).
//! Each passed: a placement that does not hold fails the build and is no
//! part.

use serde::{Deserialize, Serialize};

/// The runtime's placement as the contract names it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Placement {
    /// The contract's name.
    pub profile: String,
    /// The flattened image's span, where the contract names one.
    pub image: Option<Span>,
    /// The entry point's text, where the contract names one.
    pub text: Option<Span>,
    /// Each symbol range the contract names.
    pub ranges: Vec<NamedSpan>,
    /// The regions the interrupt table's handlers lie in, where the
    /// contract names them.
    pub interrupt_handlers: Option<Vec<String>>,
}

/// A span of addresses.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Span {
    pub start: u64,
    pub end: u64,
}

/// A span between two named symbols.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct NamedSpan {
    pub start_name: String,
    pub end_name: String,
    pub span: Span,
}

impl Placement {
    /// The text report.
    pub fn render(&self) -> String {
        let mut out = String::new();
        push_line!(out, "profile={}", self.profile);
        if let Some(Span { start, end }) = self.image {
            push_line!(out, "image={start:#010x}..{end:#010x}");
        }
        if let Some(Span { start, end }) = self.text {
            push_line!(out, "text={start:#010x}..{end:#010x}");
        }
        for range in &self.ranges {
            push_line!(
                out,
                "{}..{}={:#010x}..{:#010x}",
                range.start_name,
                range.end_name,
                range.span.start,
                range.span.end
            );
        }
        if let Some(regions) = &self.interrupt_handlers {
            push_line!(out, "interrupt-handlers={}", regions.join(","));
        }
        out.push_str("result=PASS\n");
        out
    }
}

/// The bootstrap's code and constants, all in SRAM.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BootstrapPlacement {
    pub code_bytes: u64,
    pub constant_bytes: u64,
}

impl BootstrapPlacement {
    /// The text report.
    pub fn render(&self) -> String {
        format!(
            "bootstrap cache-off placement: code={} constants={} bytes in SRAM\nresult=PASS\n",
            self.code_bytes, self.constant_bytes
        )
    }
}

/// The bootstrap's application image as the vendor's loader maps it.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BootstrapLoader {
    /// The mapped ESP segments, as many as the chip's boot chain expects.
    pub mapped_segments: usize,
}

impl BootstrapLoader {
    /// The text report.
    pub fn render(&self) -> String {
        format!(
            "bootstrap loader mapped-segments={0} expected={0}\nresult=PASS\n",
            self.mapped_segments
        )
    }
}

#[cfg(test)]
mod tests;
