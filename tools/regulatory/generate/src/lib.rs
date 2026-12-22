//! The regulatory domains' data (`protocols/radio/regulatory/facts/domains.toml`):
//! its reading, its comparison with a wireless-regdb `db.txt` it is a subset
//! of, and its render into the tables of `oer-protocols-radio-regulatory`,
//! which that crate's recipe calls.
#![expect(
    clippy::float_arithmetic,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

use std::path::{Path, PathBuf};

pub mod domains;
pub mod regdb;
pub mod render;

pub use domains::Domains;

/// The regulatory crate's recipe: the data at `facts` rendered into
/// `out/domains.rs`; the file read, for the recipe to track.
///
/// # Errors
///
/// The data does not read, or the tables are not written.
pub fn render_into(facts: &Path, out: &Path) -> Result<PathBuf, String> {
    let text =
        std::fs::read_to_string(facts).map_err(|error| format!("{}: {error}", facts.display()))?;
    let domains = Domains::parse(&text).map_err(|error| format!("{}: {error}", facts.display()))?;
    let path = out.join("domains.rs");
    std::fs::write(&path, render::render(&domains)?)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(facts.to_owned())
}
