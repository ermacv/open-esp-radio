//! Compiler frame coverage: every function of an image (`oer-build-image-stack`'s
//! inventory) either has a `.stack_sizes` record or exactly one reviewed
//! reason why not. A review explains a missing record; it never supplies a
//! frame, so the bound of a root that reaches such a function still names it
//! when its machine code does not bound it either.

use oer_portable_values_address_space::{Address, Image as Space};
use std::collections::{BTreeMap, BTreeSet};

use oer_build_image_stack::Function;
use serde::{Deserialize, Serialize};

use crate::stack::Result;

/// The coverage reviews of a chip (schema 1), rendered from its facts.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoveragePolicy {
    pub schema: u32,
    pub reviewed: Vec<CoverageReview>,
}

/// Exact symbols without a frame record, and why.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CoverageReview {
    pub symbols: Vec<String>,
    pub category: CoverageCategory,
    pub source: String,
    pub reason: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum CoverageCategory {
    Assembly,
    VectorData,
    CompilerRuntime,
    /// A linker script's section boundary in executable memory: a global
    /// untyped label, which the stack analysis takes for a function.
    LinkerLabel,
}

/// The frame coverage of one image.
#[derive(Clone, Debug, Default)]
pub struct Coverage {
    /// Functions of the image, aliases counted once.
    pub functions: usize,
    /// Of those, the ones with a `.stack_sizes` record.
    pub measured: usize,
    /// Each unmeasured function's address, alias and the review that
    /// explains it.
    pub reviewed: Vec<(u32, String, CoverageCategory)>,
    /// Each unmeasured alias without exactly one review.
    pub unreviewed: Vec<String>,
    /// The functions [`Self::unreviewed`] names, by address: a bound that
    /// reaches one is not proven, its frame being unknown.
    pub unreviewed_at: BTreeMap<Address<Space>, String>,
    /// The reviewed symbols, as the review names them, that explained an
    /// unmeasured function of the image.
    pub applied: BTreeSet<String>,
}

impl CoveragePolicy {
    /// The reviews of the tracked chip `chip`, every hart of it, whatever
    /// harts an image runs: the family's hand-written reviews with the
    /// chip's vector and secondary entries and the bootstrap's text labels,
    /// rendered in memory (`oer_build_chip_render::stacks::coverage`). A
    /// review of an entry an image does not link applies to nothing.
    pub fn of(chip: &str) -> Result<Self> {
        let (facts, _) =
            oer_build_chip_facts::tracked::facts(chip).map_err(|error| error.to_string())?;
        let vectors =
            oer_build_chip_facts::Vectors::of(&facts).map_err(|error| error.to_string())?;
        Self::rendered(chip, &vectors)
    }

    /// The chip's reviews with those the image declares of its own assembly
    /// (`stack-reviews`). An image reviews nothing else: a vector table, a linker's
    /// label and the compiler's runtime are the family's.
    pub fn of_image(chip: &str, own: &[CoverageReview]) -> Result<Self> {
        if let Some(review) = own
            .iter()
            .find(|review| review.category != CoverageCategory::Assembly)
        {
            return Err(format!(
                "an image reviews its own assembly alone: {:?}",
                review.symbols
            )
            .into());
        }
        let mut policy = Self::of(chip)?;
        policy.reviewed.extend_from_slice(own);
        policy.checked("the image's stack reviews")
    }

    /// The reviews rendered for `vectors` of `chip`.
    pub(crate) fn rendered(chip: &str, vectors: &oer_build_chip_facts::Vectors) -> Result<Self> {
        let symbols = oer_build_chip_facts::sections::family()
            .map_err(|error| error.to_string())?
            .link
            .symbols;
        let source = oer_build_chip_render::stacks::coverage(vectors, &symbols)
            .map_err(|error| error.to_string())?;
        Self::parse(&format!("{chip}'s stack coverage"), &source)
    }

    /// The reviews in `source`, which `origin` names in a refusal.
    pub fn parse(origin: &str, source: &str) -> Result<Self> {
        toml::from_str::<Self>(source)
            .map_err(|error| format!("{origin}: {error}"))?
            .checked(origin)
    }

    /// The policy whose every review names its symbols, a source and a reason, and no
    /// symbol twice.
    fn checked(self, origin: &str) -> Result<Self> {
        if self.schema != 1
            || self.reviewed.iter().any(|review| {
                review.symbols.is_empty()
                    || review.symbols.iter().any(|symbol| symbol.trim().is_empty())
                    || review.source.trim().is_empty()
                    || review.reason.trim().is_empty()
            })
        {
            return Err(format!(
                "{origin}: a coverage review needs schema 1, exact symbols, a source and a reason"
            )
            .into());
        }
        let mut names = BTreeSet::new();
        for review in &self.reviewed {
            for symbol in &review.symbols {
                if !names.insert(without_crate_disambiguators(symbol)) {
                    return Err(format!("overlapping stack coverage review: {symbol}").into());
                }
            }
        }
        Ok(self)
    }

    /// The coverage of `functions` by the frame records `sizes`. An image
    /// without any record fails: it was not compiled with
    /// `-Z emit-stack-sizes`.
    pub fn coverage(
        &self,
        functions: &[Function],
        sizes: &BTreeMap<Address<Space>, oer_portable_values_address_space::Offset>,
    ) -> Result<Coverage> {
        if sizes.is_empty() {
            return Err(
                "the image has no `.stack_sizes` records; compile it with `-Z emit-stack-sizes`"
                    .into(),
            );
        }
        let mut coverage = Coverage {
            functions: functions.len(),
            ..Coverage::default()
        };
        for function in functions {
            if sizes.contains_key(&function.address) {
                coverage.measured += 1;
                continue;
            }
            for raw in &function.names {
                let name = demangled(raw);
                let stable = without_crate_disambiguators(&name);
                let reviews: Vec<&CoverageReview> = self
                    .reviewed
                    .iter()
                    .filter(|review| {
                        review
                            .symbols
                            .iter()
                            .any(|symbol| without_crate_disambiguators(symbol) == stable)
                    })
                    .collect();
                match reviews.as_slice() {
                    [review] => {
                        coverage.applied.extend(
                            review
                                .symbols
                                .iter()
                                .filter(|symbol| without_crate_disambiguators(symbol) == stable)
                                .cloned(),
                        );
                        coverage
                            .reviewed
                            .push((function.address.get(), name, review.category));
                    }
                    _ => {
                        coverage
                            .unreviewed_at
                            .insert(function.address, name.clone());
                        coverage.unreviewed.push(format!(
                            "{name} at {:#010x}: {} coverage reviews (expected one)",
                            function.address,
                            reviews.len()
                        ))
                    }
                }
            }
        }
        Ok(coverage)
    }
}

/// A symbol as reviews name it: demangled with its crate disambiguators.
fn demangled(raw: &str) -> String {
    rustc_demangle::try_demangle(raw)
        .map(|name| name.to_string())
        .unwrap_or_else(|_| raw.to_owned())
}

/// `name` without its v0 crate disambiguators: an unpadded hexadecimal
/// number of up to 16 digits in brackets after a crate name, which changes
/// with the consumer's build. The full definition, type arguments, closure
/// identity and const parameters stay.
pub(crate) fn without_crate_disambiguators(name: &str) -> String {
    let mut result = String::new();
    let mut rest = name;
    while let Some(open) = rest.find('[') {
        result.push_str(&rest[..open]);
        rest = &rest[open..];
        let disambiguator_end = rest.find(']').filter(|end| {
            (2..=17).contains(end)
                && rest.as_bytes()[1..*end].iter().all(u8::is_ascii_hexdigit)
                && rest[*end + 1..].starts_with("::")
                && result
                    .as_bytes()
                    .last()
                    .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
        });
        if let Some(end) = disambiguator_end {
            rest = &rest[end + 1..];
        } else {
            result.push('[');
            rest = &rest[1..];
        }
    }
    result.push_str(rest);
    result
}
