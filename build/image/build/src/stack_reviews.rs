//! The reviews an image gives of its own assembly, in
//! `[package.metadata.open-radio]`: `stack-reviews`, a list of tables
//! `{ symbols, source, reason }`. Each explains why its functions have no frame record
//! of the compiler; the stack analysis still proves their frames from the machine code.

use oer_build_image_checks::stack::{CoverageCategory, CoverageReview};
use serde::Deserialize;
use serde_json::Value;

use crate::Result;

const KEY: &str = "stack-reviews";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Review {
    symbols: Vec<String>,
    source: String,
    reason: String,
}

/// The reviews `package` declares in the workspace `metadata`.
///
/// # Errors
///
/// The workspace has no `package`, or the key is malformed.
pub(crate) fn of_metadata(metadata: &Value, package: &str) -> Result<Vec<CoverageReview>> {
    let Some(value) = crate::manifest::declared(metadata, package, KEY)? else {
        return Ok(Vec::new());
    };
    let reviews: Vec<Review> = serde_json::from_value(value.clone()).map_err(|error| {
        format!("{package}: `{KEY}` is a list of {{ symbols, source, reason }}: {error}")
    })?;
    Ok(reviews
        .into_iter()
        .map(|review| CoverageReview {
            symbols: review.symbols,
            category: CoverageCategory::Assembly,
            source: review.source,
            reason: review.reason,
        })
        .collect())
}

/// [`of_metadata`] of the checkout at `root`.
pub(crate) fn declared(
    parent: oer_os_process::Parent,
    root: &std::path::Path,
    package: &str,
) -> Result<Vec<CoverageReview>> {
    of_metadata(&crate::manifest::workspace_metadata(parent, root)?, package)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(open_radio: Value) -> Result<Vec<CoverageReview>> {
        let metadata = serde_json::json!({ "packages": [
            { "name": "image", "metadata": { "open-radio": open_radio } },
        ] });
        of_metadata(&metadata, "image")
    }

    #[test]
    fn an_image_reviews_its_own_assembly_and_says_where_and_why() {
        assert!(read(serde_json::json!({})).unwrap().is_empty());
        let review = serde_json::json!({
            "symbols": ["ext_mask"], "source": "src/cases.rs", "reason": "no frame",
        });
        let [read_back] = read(serde_json::json!({ KEY: [review] }))
            .unwrap()
            .try_into()
            .unwrap();
        assert_eq!(read_back.symbols, ["ext_mask"]);
        assert_eq!(read_back.category, CoverageCategory::Assembly);
        // The category is not the image's to say, and nothing may be left out.
        for wrong in [
            serde_json::json!([{ "symbols": ["s"], "source": "f", "reason": "r", "category": "vector-data" }]),
            serde_json::json!([{ "symbols": ["s"], "source": "f" }]),
        ] {
            assert!(read(serde_json::json!({ KEY: wrong })).is_err());
        }
    }
}
