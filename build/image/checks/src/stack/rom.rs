//! The mask ROM no image may call into (the `rom` row of the chip's address
//! map, `[pma-chain]` of `chip.toml`): no root's walk, which follows calls
//! into the ROM, reaches a function that overlaps the ROM's code. Like the bound, the check covers
//! what the walk resolved; a root's unresolved sites stay in its report.

use oer_build_chip_facts::Region;
use oer_build_image_stack::Bound;

use crate::stack::{Image, Result};

/// Fails naming, for each root of `roots` (a label and its bound) that
/// reaches the ROM's code `forbidden`, the first function it reaches there
/// and the path that reached it.
pub fn audit_forbidden<'a>(
    image: &Image,
    forbidden: Option<Region>,
    roots: impl IntoIterator<Item = (String, &'a Bound)>,
) -> Result<()> {
    let mut reached = Vec::new();
    for (label, bound) in roots {
        if let Some(range) = forbidden {
            let Some(&function) = bound.reached.iter().find(|&&function| {
                let size = image
                    .analysis
                    .functions
                    .get(&function)
                    .map_or(1, |facts| facts.function.size.get().max(1));
                function.get() < range.end() && function.get().saturating_add(size) > range.origin()
            }) else {
                continue;
            };
            let mut path = vec![image.function_at(bound.root)];
            path.extend(
                bound
                    .witness(function)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(callee, _)| image.function_at(callee)),
            );
            reached.push(format!(
                "{label} reaches the ROM's code ({:#010x}..{:#010x}): {}",
                range.origin(),
                range.end(),
                path.join(" -> ")
            ));
        }
    }
    if reached.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "the image calls into ROM no image may call:\n  {}",
            reached.join("\n  ")
        )
        .into())
    }
}
