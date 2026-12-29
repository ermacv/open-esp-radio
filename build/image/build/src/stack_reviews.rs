//! The reviews an image gives of its own assembly, in
//! `[package.metadata.open-radio]`: `stack-reviews`, a list of tables
//! `{ symbols, source, reason }`. Each explains why its functions have no frame record
//! of the compiler; the stack analysis still proves their frames from the machine code.

use oer_build_image_checks::stack::{CoverageCategory, CoverageReview};
use serde::Deserialize;
use serde_json::Value;

use crate::Result;

pub(crate) const KEY: &str = "stack-reviews";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Review {
    symbols: Vec<String>,
    source: String,
    reason: String,
}

/// The reviews that `package` declares, none where it says nothing.
///
/// # Errors
///
/// The key is malformed.
pub(crate) fn read(package: &str, declared: Option<&Value>) -> Result<Vec<CoverageReview>> {
    let Some(value) = declared else {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_image_reviews_its_own_assembly_and_says_where_and_why() {
        assert!(read("image", None).unwrap().is_empty());
        let review = serde_json::json!({
            "symbols": ["ext_mask"], "source": "src/cases.rs", "reason": "no frame",
        });
        let [read_back] = read("image", Some(&serde_json::json!([review])))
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
            assert!(read("image", Some(&wrong)).is_err());
        }
    }
}
