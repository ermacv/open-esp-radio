//! The image's taken-address fact (`taken.json`): the fact of each link the
//! image's build makes, which [`oer_tools_image_stack::taken::assemble`]
//! assembles from the list the wrapper writes beside the link's output, the
//! same call the link's own analysis makes.
//!
//! A link's unit whose facts are missing or written for another build of
//! its crate is named in its fact; the collector maps it to its Cargo unit
//! and rebuilds it once (`large_values`).

use std::path::Path;

use oer_tools_image_stack::taken::Fact;
use serde::Serialize;

use crate::Result;

/// One link of a stage: its binary and its fact.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct Link {
    pub(crate) stage: String,
    pub(crate) binary: String,
    pub(crate) fact: Fact,
}

#[derive(Serialize)]
struct Image<'a> {
    schema: u32,
    links: &'a [Link],
}

/// The fact of `links` as JSON.
pub(crate) fn fact(links: &[Link]) -> Result<Vec<u8>> {
    Ok(serde_json::to_vec(&Image { schema: 2, links })?)
}

/// Write the fact of `links` into `output` as `taken.json`: a thin line,
/// held by no test.
pub(crate) fn publish(links: &[Link], output: &Path) -> Result<()> {
    std::fs::write(output.join("taken.json"), fact(links)?)?;
    Ok(())
}
