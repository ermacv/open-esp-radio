//! The entries the hardware or the start-up enters, declared beside the
//! geometry that names them, each with the place that installs it, and the
//! section bounds the layout declares. The image checks verify each against
//! the image and hand the set to the stack analysis.

use alloc::{format, string::String, vec::Vec};

use crate::{Facts, Result, Vectors};

/// Who enters a root, and so where the image must install it.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum RootKind {
    /// The stage's ELF entry point (`e_entry`).
    StageEntry,
    /// The exception entry the stage's entry installs in `mtvec`.
    ExceptionEntry,
    /// The entry of `line` on `hart`, which has a row in the image's interrupt table: word
    /// `hart * slots + line` of the vector table.
    VectorEntry { hart: u32, line: u32 },
    /// The handler the entry of `line` on `hart` calls directly: the
    /// interrupt table's handler of the entry bound to that line.
    Handler { hart: u32, line: u32 },
    /// The entry of every line without a row, on every hart the image runs: each word of the
    /// vector table that no [`Self::VectorEntry`] has.
    UnservedEntry,
    /// The entry a secondary hart's ROM boot word names.
    SecondaryEntry { hart: u32 },
    /// The fault entry a secondary hart's entry installs in `mtvec`.
    SecondaryFault { hart: u32 },
}

/// Whether an image must link a root.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Presence {
    /// Every image of its stage links it.
    Required,
    /// An image links it with what installs it: a secondary hart's
    /// entries, which an image that never starts the hart does not link, and the entry of a
    /// line, which an image without a row for the line does not.
    Linked,
}

/// A declared root: its symbol, who enters it and whether every image
/// links it.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Root {
    pub symbol: String,
    pub kind: RootKind,
    pub presence: Presence,
}

/// The image a set of roots is declared for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stage {
    /// The bootstrap, entered by the second-stage bootloader.
    Bootstrap,
    /// Stage two, the staged runtime.
    Runtime,
}

impl Vectors {
    /// The roots of the generated entries: every line's entry and handler
    /// on every hart, the entry of the lines without a row, and every secondary hart's entry
    /// and fault entry.
    pub fn roots(&self) -> Vec<Root> {
        let mut roots = Vec::from([Root {
            symbol: Self::UNSERVED.into(),
            kind: RootKind::UnservedEntry,
            presence: Presence::Required,
        }]);
        for (hart, line) in self.entries() {
            roots.push(Root {
                symbol: Self::entry(hart, line),
                kind: RootKind::VectorEntry { hart, line },
                presence: Presence::Linked,
            });
        }
        for (hart, line) in self.entries() {
            roots.push(Root {
                symbol: Self::handler(hart, line),
                kind: RootKind::Handler { hart, line },
                presence: Presence::Linked,
            });
        }
        for hart in self.secondaries() {
            roots.push(Root {
                symbol: Self::secondary_entry(hart),
                kind: RootKind::SecondaryEntry { hart },
                presence: Presence::Linked,
            });
            roots.push(Root {
                symbol: Self::secondary_fault(hart),
                kind: RootKind::SecondaryFault { hart },
                presence: Presence::Linked,
            });
        }
        roots
    }
}

/// The roots of `stage`'s image, from `facts`.
pub fn roots(facts: &Facts, stage: Stage) -> Result<Vec<Root>> {
    match stage {
        Stage::Bootstrap => {
            let staged = facts
                .staged
                .as_ref()
                .ok_or_else(|| format!("{}: the bootstrap's roots need `[staged]`", facts.id))?;
            Ok(Vec::from([
                Root {
                    symbol: staged.bootstrap.entry_symbol.clone(),
                    kind: RootKind::StageEntry,
                    presence: Presence::Required,
                },
                Root {
                    symbol: staged.bootstrap.exception_entry_symbol.clone(),
                    kind: RootKind::ExceptionEntry,
                    presence: Presence::Required,
                },
            ]))
        }
        Stage::Runtime => {
            let entry = facts
                .placement
                .as_ref()
                .and_then(|placement| placement.entry.as_ref())
                .ok_or_else(|| {
                    format!("{}: the runtime's roots need `[placement] entry`", facts.id)
                })?;
            let interrupts = facts
                .interrupts
                .as_ref()
                .ok_or_else(|| format!("{}: the runtime's roots need `[interrupts]`", facts.id))?;
            let mut roots = Vec::from([
                Root {
                    symbol: entry.symbol.clone(),
                    kind: RootKind::StageEntry,
                    presence: Presence::Required,
                },
                Root {
                    symbol: interrupts.exception_entry_symbol.clone(),
                    kind: RootKind::ExceptionEntry,
                    presence: Presence::Required,
                },
            ]);
            roots.extend(Vectors::of(facts)?.roots());
            Ok(roots)
        }
    }
}

/// The section bounds the runtime's layout declares: both symbols of every
/// `[placement]` range, a per-hart range once for each hart.
pub fn layout_bounds(facts: &Facts) -> Result<Vec<String>> {
    let placement = facts
        .placement
        .as_ref()
        .ok_or_else(|| format!("{}: the layout's bounds need `[placement]`", facts.id))?;
    let harts = Vectors::of(facts)?.harts;
    let mut bounds = Vec::new();
    for rule in &placement.range {
        for symbol in &rule.range {
            if symbol.contains("{hart}") {
                for hart in 0..harts {
                    bounds.push(symbol.replace("{hart}", &format!("{hart}")));
                }
            } else {
                bounds.push(symbol.clone());
            }
        }
    }
    if let Some(entry) = &placement.entry {
        bounds.extend(entry.text.iter().cloned());
    }
    if let Some(image) = &placement.image {
        bounds.push(image.start.clone());
        bounds.push(image.end.clone());
    }
    bounds.sort();
    bounds.dedup();
    Ok(bounds)
}

/// The names of a line family, for tests and tools: every entry of every
/// hart, hart by hart, as [`Vectors::roots`] declares them.
pub fn entry_symbols(vectors: &Vectors) -> Vec<String> {
    vectors
        .roots()
        .into_iter()
        .filter(|root| matches!(root.kind, RootKind::VectorEntry { .. }))
        .map(|root| root.symbol)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::tracked;

    #[test]
    fn the_runtime_roots_are_the_generated_entries_with_the_stage_entries() {
        let facts = tracked("esp32s31");
        let vectors = Vectors::of(&facts).expect("vectors");
        let roots = roots(&facts, Stage::Runtime).expect("roots");
        let named = |kind: RootKind| {
            roots
                .iter()
                .filter(|root| root.kind == kind)
                .map(|root| root.symbol.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(named(RootKind::StageEntry), ["_runtime_start"]);
        assert_eq!(named(RootKind::ExceptionEntry), ["_start_trap"]);
        let entries = (vectors.lines - 1) * vectors.harts;
        for (kind, count) in [("_runtime_isr_h", entries), ("__oer_interrupt_h", entries)] {
            assert_eq!(
                roots
                    .iter()
                    .filter(|root| root.symbol.starts_with(kind))
                    .count(),
                usize::try_from(count).expect("count")
            );
        }
        assert_eq!(
            named(RootKind::VectorEntry { hart: 1, line: 5 }),
            ["_runtime_isr_h1_l5"]
        );
        assert_eq!(
            named(RootKind::Handler { hart: 0, line: 47 }),
            ["__oer_interrupt_h0_l47"]
        );
        for hart in vectors.secondaries() {
            assert_eq!(
                named(RootKind::SecondaryEntry { hart }),
                [format!("_runtime_start_h{hart}")]
            );
            assert_eq!(
                named(RootKind::SecondaryFault { hart }),
                [format!("_runtime_secondary_fault_h{hart}")]
            );
        }
        assert_eq!(named(RootKind::UnservedEntry), [Vectors::UNSERVED]);
        // A secondary hart's entries are linked with the code that starts
        // it, a line's with its row; every other root is linked by every runtime image.
        for root in &roots {
            let linked = !matches!(
                root.kind,
                RootKind::StageEntry | RootKind::ExceptionEntry | RootKind::UnservedEntry
            );
            assert_eq!(
                root.presence,
                if linked {
                    Presence::Linked
                } else {
                    Presence::Required
                },
                "{}",
                root.symbol
            );
        }
        // No line 0 entry: line 0 is the exception entry's.
        assert!(!roots.iter().any(|root| matches!(
            root.kind,
            RootKind::VectorEntry { line: 0, .. } | RootKind::Handler { line: 0, .. }
        )));
    }

    #[test]
    fn the_bootstrap_roots_are_its_entry_and_its_trap() {
        let facts = tracked("esp32s31");
        assert_eq!(
            roots(&facts, Stage::Bootstrap).expect("roots"),
            [
                Root {
                    symbol: "_start".into(),
                    kind: RootKind::StageEntry,
                    presence: Presence::Required,
                },
                Root {
                    symbol: "_bootstrap_trap".into(),
                    kind: RootKind::ExceptionEntry,
                    presence: Presence::Required,
                },
            ]
        );
    }

    #[test]
    fn the_layout_bounds_are_every_range_symbol_once_a_hart() {
        let facts = tracked("esp32s31");
        let bounds = layout_bounds(&facts).expect("bounds");
        for symbol in [
            "__runtime_isr_text_start",
            "__runtime_dma_data_start",
            "__runtime_text_start",
            "__runtime_image_start",
            "__runtime_isr_stack_hart0_top",
            "__runtime_isr_stack_hart1_top",
            "__runtime_stack_hart1_bottom",
        ] {
            assert!(bounds.iter().any(|bound| bound == symbol), "{symbol}");
        }
        assert!(!bounds.iter().any(|bound| bound.contains('{')));
        let mut sorted = bounds.clone();
        sorted.dedup();
        assert_eq!(sorted, bounds);
    }
}
